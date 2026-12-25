//! The customer's side of a payment: start it, look at it, cancel it.

use std::sync::Arc;
use std::time::Duration;

use blance_accounts::Customer;
use blance_common::{Network, OrderId, UserId};
use blance_shapes::{Code, OrderState};
use blance_store::names::PayMethod;
use blance_vault::Domain;
use data_encoding::HEXLOWER;
use tokio::sync::oneshot;

use crate::adapter::{AdapterError, Adapters, Contact};
use crate::ask::Patience;
use crate::begin::{Checked, insert, store_checkout, store_failure, take_over};
use crate::contact::{account_email, hide, is_email, phone_digits};
use crate::order::Order;
use crate::state::By;
use crate::{Pay, PayError};

/// Starting a payment waits this long for the first list of channels; the provider's own limit is shorter.
const FOR_THE_LIST: Duration = Duration::from_secs(20);
/// While a customer looks, the provider is asked again after so long (PAR-235).
const ASK_AGAIN: Duration = Duration::from_secs(15);

/// What the customer chose.
#[derive(Clone)]
pub struct NewOrder {
    pub method: PayMethod,
    /// Whole rupiah (PAR-196).
    pub rupiah: i64,
    /// Needed where the customer picks it: [`crate::MethodOption::picks_channel`].
    pub channel: Option<String>,
    /// Another address for the receipt than the confirmed one of the account.
    pub email: Option<String>,
    pub phone: Option<String>,
    /// The box under the notice about crypto is ticked.
    pub accepts_notice: bool,
    /// The hidden field `_once`: one order for each form, however often it is sent.
    pub form: String,
}

/// It is printed without the customer and without the form's token.
impl std::fmt::Debug for NewOrder {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let mut fields = f.debug_struct("NewOrder");
        fields.field("method", &self.method).field("rupiah", &self.rupiah).field("channel", &self.channel);
        fields.finish_non_exhaustive()
    }
}

impl Pay {
    /// Starts a payment. When this returns, the customer can pay at [`Order::checkout_url`].
    ///
    /// The order is written before the provider is called, and once it is written the rest happens also when the
    /// customer's browser goes away (PAR-194).
    pub async fn start(self: &Arc<Self>, who: &Customer, new: NewOrder, from: &Network) -> Result<Order, PayError> {
        let now = self.store.now();
        self.attempts.count(&who.id.to_string(), now).map_err(PayError::RateLimited)?;
        let form = self.form_key(who.user, &new.form)?;
        let known = form.clone();
        if let Some(order) = self.store.read(move |c| Order::by_form(c, &known)).await? {
            return self.go_on(same_order(order, &new)?).await;
        }
        let checked = self.check(who, &new, from, form).await?;
        let (pay, user) = (Arc::clone(self), who.user);
        let (order, is_new) = self
            .to_the_end(async move {
                let contact = checked.contact.clone().unwrap_or_default();
                let (order, is_new) = pay.store.write(move |tx| insert(tx, user, &checked)).await?;
                Ok((if is_new { pay.create_at_provider(order, contact).await? } else { order }, is_new))
            })
            .await?;
        if is_new { Ok(order) } else { same_order(order, &new) }
    }

    /// Runs this to its end also when nobody waits for the result any more.
    async fn to_the_end<T: Send + 'static>(
        &self,
        work: impl Future<Output = Result<T, PayError>> + Send + 'static,
    ) -> Result<T, PayError> {
        let (done, result) = oneshot::channel();
        self.stop.spawn_to_the_end(async move {
            let _ = done.send(work.await);
        });
        result.await.unwrap_or_else(|_| {
            tracing::error!("starting a payment ended without a result");
            Err(PayError::Internal)
        })
    }

    /// The same form again. When the server died before it asked the provider, the payment page is made now.
    async fn go_on(self: &Arc<Self>, order: Order) -> Result<Order, PayError> {
        if order.state != OrderState::Created {
            return Ok(order);
        }
        let (pay, id) = (Arc::clone(self), order.id);
        self.to_the_end(async move {
            match pay.store.write(move |tx| take_over(tx, id)).await? {
                (order, Some(contact)) => pay.create_at_provider(order, contact).await,
                (order, None) => Ok(order),
            }
        })
        .await
    }

    /// The form token as it is stored: nobody can use the token of somebody else, and none can be read from the database.
    fn form_key(&self, user: UserId, form: &str) -> Result<String, PayError> {
        if !(8..=100).contains(&form.len()) {
            return Err(Code::InvalidRequest.into());
        }
        let text = format!("order|{}|{form}", user.0);
        Ok(HEXLOWER.encode(&self.store.vault().mac(Domain::FormToken, text.as_bytes())))
    }

    /// Everything that can be said without counting this customer's other orders.
    async fn check(
        self: &Arc<Self>,
        who: &Customer,
        new: &NewOrder,
        from: &Network,
        form: String,
    ) -> Result<Checked, PayError> {
        if new.rupiah <= 0 {
            return Err(Code::AmountInvalid.into());
        }
        let is_crypto = new.method == PayMethod::Crypto;
        if is_crypto && self.config.crypto && !self.is_crypto_allowed(from.country) {
            return Err(Code::CryptoNotAllowed.into());
        }
        let offer = self.offer(new.method, from.country).ok_or(Code::MethodUnavailable)?;
        let adapter = self.adapter(offer.provider).ok_or(Code::MethodUnavailable)?;
        if is_crypto && !new.accepts_notice {
            return Err(Code::CryptoNoticeRequired.into());
        }
        if new.rupiah < offer.least {
            return Err(PayError::AmountTooLow(offer.least));
        }
        if new.rupiah > offer.most {
            return Err(PayError::AmountTooHigh(offer.most));
        }
        let (contact, channel) = if is_crypto {
            (None, None)
        } else {
            let contact = self.contact(who, new).await?;
            let channel = if offer.picks_channel { Some(self.channel(new, &contact).await?) } else { None };
            (Some(contact), channel)
        };
        Ok(Checked {
            method: new.method,
            provider: offer.provider,
            mode: adapter.mode(),
            rupiah: new.rupiah,
            channel,
            contact,
            signature_version: if let Adapters::Duitku(duitku) = adapter { Some(duitku.version()) } else { None },
            country: from.country.map(|c| c.to_string()),
            form,
        })
    }

    /// The account's confirmed address, unless another one was typed (PAR-241, PAR-205).
    async fn contact(&self, who: &Customer, new: &NewOrder) -> Result<Contact, PayError> {
        let filled =
            |text: &Option<String>| text.as_deref().map(str::trim).filter(|t| !t.is_empty()).map(str::to_owned);
        let email = match filled(&new.email) {
            Some(typed) if is_email(&typed) => typed,
            Some(_) => return Err(Code::EmailInvalid.into()),
            None => {
                let user = who.user;
                self.store.read(move |c| account_email(c, user)).await?.ok_or(Code::EmailRequired)?
            }
        };
        let phone = match filled(&new.phone) {
            Some(typed) => Some(phone_digits(&typed).ok_or(Code::PhoneInvalid)?),
            None => None,
        };
        Ok(Contact { name: who.username.clone(), email, phone })
    }

    async fn channel(self: &Arc<Self>, new: &NewOrder, contact: &Contact) -> Result<String, PayError> {
        let code = new.channel.as_deref().map(|c| c.trim().to_ascii_uppercase()).filter(|c| !c.is_empty());
        let code = code.ok_or(Code::ChannelRequired)?;
        let channels = self.channels(new.rupiah, FOR_THE_LIST).await?;
        let channel = channels.into_iter().find(|c| c.code == code).ok_or(Code::ChannelInvalid)?;
        if channel.needs_phone && contact.phone.is_none() {
            return Err(Code::PhoneRequired.into());
        }
        Ok(channel.code)
    }

    /// Asks the provider for a payment page and stores it. Never leaves the order in `created` (PAR-194).
    async fn create_at_provider(&self, order: Order, contact: Contact) -> Result<Order, PayError> {
        let id = order.id;
        let _turn = self.turns.soon(id, Duration::from_secs(5)).await;
        let Some(adapter) = self.adapter(order.provider) else { return Err(PayError::Internal) };
        let made = adapter
            .create(&order, &contact)
            .await
            .map_err(|error| AdapterError { text: hide(&contact, &error.text), ..error });
        if let Err(error) = &made {
            tracing::warn!(order = %id, provider = %order.provider, sent = error.sent, %error, "no payment page was made");
            self.note_trouble(order.provider, error).await;
        }
        let made = made.map_err(|error| {
            let maybe =
                if error.sent { " The provider may have made a payment page that nobody has seen." } else { "" };
            format!("{error}.{maybe}")
        });
        self.write_surely(id, move |tx| match &made {
            Ok(checkout) => store_checkout(tx, id, checkout),
            Err(why) => store_failure(tx, id, why),
        })
        .await?
        .ok_or_else(|| Code::PaymentUnavailable.into())
    }

    /// Ends an open payment. Money that arrives all the same is still credited (PAR-209).
    pub async fn cancel(&self, who: &Customer, id: OrderId) -> Result<Order, PayError> {
        let user = who.user;
        self.store
            .write(move |tx| {
                let mut order = Order::own(tx, user, id)?;
                if !order.is_open() {
                    return Err(Code::NotCancellable.into());
                }
                order.go(tx, OrderState::Cancelled, By::Itself, "customer", "Cancelled by the customer.")?;
                Ok(order)
            })
            .await
    }

    /// The customer's own payment. With `refresh` the provider is asked when a waiting payment was not checked for 15 s
    /// (PAR-235); nobody waits for a question that somebody else is asking.
    pub async fn view(&self, who: &Customer, id: OrderId, refresh: bool) -> Result<Order, PayError> {
        let (user, now) = (who.user, self.store.now());
        self.looks.count(&who.id.to_string(), now).map_err(PayError::RateLimited)?;
        let order = self.store.read(move |c| Order::own(c, user, id)).await?;
        let is_old = order.checked_at.is_none_or(|at| now.since(at) >= ASK_AGAIN);
        if !refresh || order.state != OrderState::Pending || !is_old {
            return Ok(order);
        }
        let Ok(_permit) = self.questions.try_acquire() else { return Ok(order) };
        // The page shows what is known when the provider does not answer.
        if let Err(error) = self.refresh(id, "customer", Patience::None, None).await {
            tracing::warn!(order = %id, %error, "a look at a payment could not ask");
        }
        self.store.read(move |c| Order::own(c, user, id)).await
    }

    /// The same for the customer's own page: what is known, without waiting for a provider that hangs. The provider is asked
    /// when nobody has for 15 seconds, and not about a payment that began only now. What it says is in the answer when it
    /// comes within `patience`; later it is told as a live event.
    pub async fn look(self: &Arc<Self>, who: &Customer, id: OrderId, patience: Duration) -> Result<Order, PayError> {
        let order = self.view(who, id, false).await?;
        let known_at = order.checked_at.unwrap_or(order.created_at);
        if order.state != OrderState::Pending || self.store.now().since(known_at) < ASK_AGAIN {
            return Ok(order);
        }
        let (done, asked) = oneshot::channel();
        let pay = Arc::clone(self);
        self.stop.spawn(async move {
            // More looks than questions at once: the rounds of the server ask then.
            let Ok(_permit) = pay.questions.try_acquire() else { return };
            if let Err(error) = pay.refresh(id, "customer", Patience::None, None).await {
                tracing::warn!(order = %id, %error, "a look at a payment could not ask");
            }
            let _ = done.send(());
        });
        if !matches!(tokio::time::timeout(patience, asked).await, Ok(Ok(()))) {
            return Ok(order);
        }
        let user = who.user;
        self.store.read(move |c| Order::own(c, user, id)).await
    }
}

/// The order this form has made before. Another wish on the same form is a mistake, not a second order.
fn same_order(order: Order, new: &NewOrder) -> Result<Order, PayError> {
    let same_channel =
        order.channel.is_none() || order.channel == new.channel.as_ref().map(|c| c.trim().to_uppercase());
    if order.method == new.method && order.rupiah == new.rupiah && same_channel {
        Ok(order)
    } else {
        Err(PayError::FormUsed)
    }
}
