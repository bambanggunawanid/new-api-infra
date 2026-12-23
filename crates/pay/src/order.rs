//! An order as the database has it, and the only way to change its state.

use blance_common::{Country, Ms, OrderId, UserId};
use blance_money::Micros;
use blance_shapes::{Live, Notice, OrderState};
use blance_store::names::{PayMethod, PayMode, PayProvider, Word};
use blance_store::outbox::To;
use blance_store::{Conn, StoreError, Tx};
use rusqlite::{OptionalExtension as _, Row};
use serde_json::Value;

use crate::PayError;
use crate::adapter::Question;
use crate::state::{By, is_open, may_move};
use crate::trail::{event, tell};

/// A payment. The fields from `last_error` on are for operators: a customer's page must not show them.
#[derive(Clone, Debug, PartialEq)]
pub struct Order {
    pub id: OrderId,
    pub user: UserId,
    pub method: PayMethod,
    pub provider: PayProvider,
    pub mode: PayMode,
    pub channel: Option<String>,
    /// Whole rupiah: what the customer pays, and what is added (PAR-202).
    pub rupiah: i64,
    pub state: OrderState,
    pub provider_ref: Option<String>,
    checkout_url: Option<String>,
    /// Account number or payment code.
    pub pay_code: Option<String>,
    /// What the QR code says; we draw it ourselves.
    pub qr_text: Option<String>,
    pub signature_version: Option<i64>,
    pub created_at: Ms,
    pub updated_at: Ms,
    pub expires_at: Ms,
    pub credited_at: Option<Ms>,
    pub credited: Micros,
    pub taken_back: Micros,
    /// When the provider was asked for the last time.
    pub checked_at: Option<Ms>,
    pub country: Option<Country>,
    pub notice_version: Option<String>,
    pub notice_at: Option<Ms>,
    pub last_error: Option<String>,
    pub provider_state: Option<String>,
    pub checks: i64,
    /// What the provider keeps, when it says so.
    pub fee: Option<Micros>,
    pub review: Option<Review>,
    pub alert: Option<String>,
    /// `{"rupiah": 57000, "share": "0.95", "stable_total": "3.09", "txs": […]}`, see `arrived.rs`.
    pub received: Option<Value>,
    /// The entry of the ledger that an operator had already added by hand.
    pub linked_ledger_id: Option<i64>,
    /// When the provider sent a signed message whose question it has not answered yet.
    pub told_at: Option<Ms>,
    /// The provider's number in that message.
    pub(crate) told_ref: Option<String>,
}

macro_rules! reviews {
    ($($name:ident = $word:literal, $says:literal;)*) => {
        /// Why a payment waits for the decision of an operator: `orders.review_reason`.
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        pub enum Review { $($name),* }

        impl Review {
            /// Every reason.
            pub const ALL: &'static [Self] = &[$(Self::$name),*];
            /// The word in the database.
            pub const fn as_str(self) -> &'static str { match self { $(Self::$name => $word),* } }
            /// A sentence for the operators.
            pub const fn says(self) -> &'static str { match self { $(Self::$name => $says),* } }
        }
    };
}

reviews! {
    AmountMismatch = "amount_mismatch", "The provider reports another amount than the order has.";
    CurrencyMismatch = "currency_mismatch", "The provider reports another currency than rupiah.";
    ValueUnknown = "value_unknown", "The provider does not say how much of the invoice arrived.";
    OtherCoin = "other_coin", "Something else than USDT or USDC arrived.";
    Underpaid = "underpaid", "Less arrived than was to be paid.";
    Overpaid = "overpaid", "More arrived than was to be paid.";
    ManualAccept = "manual_accept", "Somebody accepted this payment by hand at the provider.";
    DuplicateReference = "duplicate_reference", "The provider gave a reference that another order already has.";
    BalanceLimit = "balance_limit", "The balance would be larger than an account may have.";
    AccountErased = "account_erased", "The account was erased before the money arrived.";
    LedgerConflict = "ledger_conflict", "The ledger already has credit for this order, with another amount or account.";
    Unreadable = "unreadable", "This version cannot read why the payment waits.";
}

/// Why a payment failed (PAR-088).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Failure {
    /// The payment page could not be made. There was nothing to pay.
    NotStarted,
    /// The provider says that the payment did not go through.
    NotPaid,
}

const COLUMNS: &str =
    "id, user_id, method, provider, provider_mode, channel, rupiah, state, provider_ref, checkout_url,
    pay_code, qr_text, signature_version, created_at, updated_at, expires_at, credited_at, credited, taken_back,
    checked_at, country, notice_version, notice_at, last_error, provider_state, checks, fee, review_reason, alert,
    received, linked_ledger_id, told_at, told_ref";

impl Order {
    fn read(r: &Row<'_>) -> rusqlite::Result<Self> {
        let review: Option<String> = r.get(27)?;
        let received: Option<String> = r.get(29)?;
        Ok(Self {
            id: r.get(0)?,
            user: r.get(1)?,
            method: r.get(2)?,
            provider: r.get(3)?,
            mode: r.get(4)?,
            channel: r.get(5)?,
            rupiah: r.get(6)?,
            state: r.get::<_, Word<OrderState>>(7)?.0,
            provider_ref: r.get(8)?,
            checkout_url: r.get(9)?,
            pay_code: r.get(10)?,
            qr_text: r.get(11)?,
            signature_version: r.get(12)?,
            created_at: r.get(13)?,
            updated_at: r.get(14)?,
            expires_at: r.get(15)?,
            credited_at: r.get(16)?,
            credited: r.get(17)?,
            taken_back: r.get(18)?,
            checked_at: r.get(19)?,
            country: r.get::<_, Option<String>>(20)?.as_deref().and_then(Country::parse),
            notice_version: r.get(21)?,
            notice_at: r.get(22)?,
            last_error: r.get(23)?,
            provider_state: r.get(24)?,
            checks: r.get(25)?,
            fee: r.get(26)?,
            review: review.map(|w| Review::ALL.iter().copied().find(|x| x.as_str() == w).unwrap_or(Review::Unreadable)),
            alert: r.get(28)?,
            received: received.and_then(|text| serde_json::from_str(&text).ok()),
            linked_ledger_id: r.get(30)?,
            told_at: r.get(31)?,
            told_ref: r.get(32)?,
        })
    }

    pub(crate) fn find(c: &Conn, id: OrderId) -> Result<Option<Self>, StoreError> {
        let sql = format!("SELECT {COLUMNS} FROM orders WHERE id = ?1");
        Ok(c.prepare_cached(&sql)?.query_row([id], Self::read).optional()?)
    }

    pub(crate) fn need(c: &Conn, id: OrderId) -> Result<Self, PayError> {
        Self::find(c, id)?.ok_or(PayError::NotFound)
    }

    /// The customer's own order. Somebody else's is not found, just as one that does not exist (PAR-207).
    pub(crate) fn own(c: &Conn, who: UserId, id: OrderId) -> Result<Self, PayError> {
        Self::find(c, id)?.filter(|order| order.user == who).ok_or(PayError::NotFound)
    }

    pub(crate) fn by_form(c: &Conn, form: &str) -> Result<Option<Self>, StoreError> {
        let sql = format!("SELECT {COLUMNS} FROM orders WHERE form_token = ?1");
        Ok(c.prepare_cached(&sql)?.query_row([form], Self::read).optional()?)
    }

    /// The provider's payment page, while it can be paid.
    pub fn checkout_url(&self) -> Option<&str> {
        self.checkout_url.as_deref().filter(|_| is_open(self.state))
    }

    /// Whether it still waits for the customer.
    pub const fn is_open(&self) -> bool {
        is_open(self.state)
    }

    /// Why it failed; `None`: it did not.
    pub fn failure(&self) -> Option<Failure> {
        let failed = self.state == OrderState::Failed;
        failed.then_some(if self.provider_ref.is_some() { Failure::NotPaid } else { Failure::NotStarted })
    }

    /// Whole rupiah that arrived, as far as the provider confirms it now.
    pub fn arrived(&self) -> Option<i64> {
        self.arrived_as("rupiah")
    }

    /// Whether a part arrived once that nobody has dealt with, also when the provider does not speak of it any more.
    pub(crate) fn had_arrived(&self) -> bool {
        self.arrived().or(self.arrived_as("before")).is_some()
    }

    fn arrived_as(&self, name: &str) -> Option<i64> {
        self.received.as_ref()?.get(name)?.as_i64().filter(|rupiah| Micros::from_rupiah(*rupiah).is_ok())
    }

    /// What the provider is asked about this order, under this number of its own.
    pub(crate) fn question(&self, reference: Option<String>) -> Question {
        let (order, mode, rupiah) = (self.id, self.mode, Some(self.rupiah));
        Question { order, reference, mode, rupiah, expires_at: self.expires_at }
    }

    /// Credit of this payment that can still be taken back.
    pub fn left(&self) -> Micros {
        self.credited.minus_or_zero(self.taken_back)
    }

    /// Changes the state and writes the line of the trail; with it the amounts, because the table lets nothing be
    /// credited without its amount. A move that is not in the table is a mistake of ours, and nothing changes.
    pub(crate) fn go(&mut self, tx: &Tx, to: OrderState, by: By, actor: &str, note: &str) -> Result<(), PayError> {
        let from = self.state;
        if !may_move(from, to, by) {
            tracing::error!(order = %self.id, ?from, ?to, "an order was to make a move that does not exist");
            return Err(PayError::Internal);
        }
        let changed = tx
            .prepare_cached(
                "UPDATE orders SET state = ?3, updated_at = ?4, credited = ?5, taken_back = ?6, credited_at = ?7
                 WHERE id = ?1 AND state = ?2",
            )?
            .execute((self.id, Word(from), Word(to), tx.now(), self.credited, self.taken_back, self.credited_at))?;
        if changed != 1 {
            return Err(blance_shapes::Code::OrderChanged.into());
        }
        (self.state, self.updated_at) = (to, tx.now());
        event(tx, self.id, Some(from), Some(to), actor, note)?;
        tx.emit(self.user, Live::PaymentState { order_id: self.id, state: to, amount_idr: self.rupiah });
        tracing::info!(order = %self.id, from = from.as_str(), to = to.as_str(), actor, rupiah = self.rupiah, "order");
        Ok(())
    }

    /// Notes something in the trail without a change of state.
    pub(crate) fn remark(&self, tx: &Tx, actor: &str, note: &str) -> Result<(), StoreError> {
        event(tx, self.id, Some(self.state), None, actor, note)
    }

    /// Whether this sentence stands in the trail already: each cause is told once (PAR-221).
    pub(crate) fn was_noted(&self, c: &Conn, note: &str) -> Result<bool, StoreError> {
        let sql = "SELECT EXISTS (SELECT 1 FROM order_events WHERE order_id = ?1 AND note = ?2)";
        Ok(c.prepare_cached(sql)?.query_row((self.id, note), |r| r.get(0))?)
    }

    /// Tells the operators about something that no rule can solve, once for each cause.
    pub(crate) fn raise(&mut self, tx: &Tx, actor: &str, what: &str) -> Result<bool, StoreError> {
        if self.was_noted(tx, what)? {
            return Ok(false);
        }
        let alert = self.alert.take().map_or_else(|| what.to_owned(), |old| format!("{old}\n{what}"));
        self.set_alert(tx, Some(alert))?;
        self.remark(tx, actor, what)?;
        let notice = Notice::OrderAlert {
            order_id: self.id,
            amount_idr: self.rupiah,
            provider: self.provider.to_string(),
            alert: what.to_owned(),
        };
        let cause = tx.vault().mac(blance_vault::Domain::FormToken, what.as_bytes());
        tell(tx, To::Operators, &notice, &format!("alert:{}:{}", self.id, data_encoding::HEXLOWER.encode(&cause[..8])));
        Ok(true)
    }

    pub(crate) fn set_alert(&mut self, tx: &Tx, alert: Option<String>) -> Result<(), StoreError> {
        tx.prepare_cached("UPDATE orders SET alert = ?2, updated_at = ?3 WHERE id = ?1")?.execute((
            self.id,
            &alert,
            tx.now(),
        ))?;
        self.alert = alert;
        Ok(())
    }

    /// Takes one cause out of an alert, by its beginning; others stay.
    pub(crate) fn drop_alert(&mut self, tx: &Tx, cause: &str) -> Result<(), StoreError> {
        let Some(alert) = self.alert.as_deref().filter(|alert| alert.lines().any(|line| line.starts_with(cause)))
        else {
            return Ok(());
        };
        let rest: Vec<&str> = alert.lines().filter(|line| !line.starts_with(cause)).collect();
        let rest = (!rest.is_empty()).then(|| rest.join("\n"));
        self.set_alert(tx, rest)
    }

    pub(crate) fn set_received(&mut self, tx: &Tx, received: Value) -> Result<(), StoreError> {
        tx.prepare_cached("UPDATE orders SET received = ?2 WHERE id = ?1")?.execute((self.id, received.to_string()))?;
        self.received = Some(received);
        Ok(())
    }
}
