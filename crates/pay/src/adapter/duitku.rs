//! Duitku POP: banks, QRIS and e-wallets, chosen on Duitku's own page.

use blance_common::{Ms, Origin, SharedClock};
use blance_store::names::{PayMode, PayProvider};
use bytes::Bytes;
use reqwest::{Method, RequestBuilder};
use serde_json::{Value, json};

use super::web::{CREATE, READ, Web};
use super::{
    AdapterError, BadSignature, Callback, Checkout, Contact, PaymentState, ProviderStatus, Question, amount, fee,
    label, pick, sign,
};
use crate::Order;
use crate::config::{Config, DuitkuConfig};
use crate::number::text;

pub struct Duitku {
    own: DuitkuConfig,
    web: Web,
    site: Origin,
    callback_url: String,
    clock: SharedClock,
}

impl Duitku {
    pub(super) fn new(own: DuitkuConfig, config: &Config, clock: SharedClock) -> Result<Self, AdapterError> {
        let base = match own.mode {
            PayMode::Sandbox => "https://api-sandbox.duitku.com",
            PayMode::Production => "https://api-prod.duitku.com",
        };
        let web = Web::new("Duitku", base, own.base.as_ref())?;
        Ok(Self { own, web, site: config.site.clone(), callback_url: config.callback_url(PayProvider::Duitku), clock })
    }

    pub(super) const fn mode(&self) -> PayMode {
        self.own.mode
    }

    /// The form of signature that new orders are made with; it is kept on the order.
    pub(crate) const fn version(&self) -> i64 {
        self.own.version
    }

    async fn call(&self, request: RequestBuilder, time: std::time::Duration) -> Result<Value, AdapterError> {
        let reply = self.web.send(request.header("content-type", "application/json"), time).await?;
        if reply.status != 200 || !reply.body.is_object() {
            let said = text(&reply.body["Message"]);
            return Err(AdapterError::new(
                format!("Duitku answered HTTP {}: {said}", reply.status),
                true,
                Some(reply.status),
            ));
        }
        Ok(reply.body)
    }

    pub(super) async fn create(&self, order: &Order, contact: &Contact) -> Result<Checkout, AdapterError> {
        // Letters, digits, space and dot, at most 20: what a bank prints on a virtual account.
        let name: String =
            contact.name.chars().filter(|c| c.is_ascii_alphanumeric() || " .".contains(*c)).take(20).collect();
        let mut body = json!({
            "paymentAmount": order.rupiah,
            "merchantOrderId": order.id,
            "productDetails": label(order.rupiah),
            "email": contact.email,
            "customerVaName": if name.trim().is_empty() { "Customer" } else { &name },
            "itemDetails": [{"name": "Account credit", "price": order.rupiah, "quantity": 1}],
            "callbackUrl": self.callback_url,
            // Duitku appends its own words to this address.
            "returnUrl": self.site.at("/pay/return/"),
            "expiryPeriod": (order.expires_at.since(order.created_at).as_secs() / 60).max(1),
        });
        if let Some(phone) = &contact.phone {
            body["phoneNumber"] = phone.chars().filter(char::is_ascii_digit).collect::<String>().into();
        }
        // Written once: version 2 signs a hash of exactly these bytes.
        let body = body.to_string().into_bytes();
        let time = self.clock.now().get().to_string();
        let version = order.signature_version.unwrap_or(self.own.version);
        let hash = if version == 2 { sign::sha256(&body) } else { String::new() };
        let parts = [self.own.merchant_code.as_bytes(), time.as_bytes(), hash.as_bytes()];
        let mut ask = self
            .web
            .ask(Method::POST, "/api/merchant/createInvoice")
            .header("x-duitku-merchantcode", &self.own.merchant_code)
            .header("x-duitku-timestamp", &time)
            .header("x-duitku-signature", sign::hmac_sha256(self.own.api_key.expose(), &parts));
        if version == 2 {
            ask = ask.header("x-duitku-signature-version", "2");
        }
        let data = self.call(ask.body(body), CREATE).await?;
        if text(&data["statusCode"]) != "00" {
            let said = format!("Duitku refused the payment: {}", text(&data["statusMessage"]));
            return Err(AdapterError::new(said, true, Some(400)));
        }
        Ok(Checkout {
            reference: text(&data["reference"]),
            link: text(&data["paymentUrl"]),
            pay_code: None,
            qr_text: None,
            expires_at: None,
            fee: None,
            record: pick(&data, &["reference", "statusCode", "statusMessage", "paymentUrl"]),
        })
    }

    pub(super) async fn read(&self, about: &Question) -> Result<ProviderStatus, AdapterError> {
        let id = about.order.as_str();
        let parts = [self.own.merchant_code.as_bytes(), id.as_bytes()];
        let body = json!({
            "merchantCode": self.own.merchant_code, "merchantOrderId": id,
            "signature": sign::hmac_sha256(self.own.api_key.expose(), &parts),
        });
        let ask = self.web.ask(Method::POST, "/api/merchant/transactionStatus").body(body.to_string());
        let data = self.call(ask, READ).await?;
        let word = text(&data["statusCode"]);
        Ok(ProviderStatus {
            state: state(&word, about.expires_at, self.clock.now()),
            order: text(&data["merchantOrderId"]),
            reference: text(&data["reference"]),
            amount: amount(&data["amount"]),
            is_rupiah: true,
            word,
            fee: fee(&data["fee"]),
            received: None,
            record: pick(&data, &["merchantOrderId", "reference", "amount", "fee", "statusCode", "statusMessage"]),
        })
    }

    pub(super) fn verify(&self, body: &[u8], version: &dyn Fn(&str) -> Option<i64>) -> Result<Callback, BadSignature> {
        let fields = fields(body);
        let field = |name: &str| fields.iter().find(|(n, _)| n == name).map_or("", |(_, value)| value.as_str());
        let given = field("signature").trim();
        if given.len() == 32 {
            return Err(BadSignature("the old MD5 form is not accepted"));
        }
        if field("merchantCode") != self.own.merchant_code {
            return Err(BadSignature("the message is for another merchant"));
        }
        let mut signed = vec!["merchantCode", "amount", "merchantOrderId"];
        // The version of the order counts, not what the message suggests (PAR-226).
        if version(field("merchantOrderId")).unwrap_or(self.own.version) == 2 {
            signed.extend(["reference", "paymentCode", "resultCode", "publisherOrderId"]);
        }
        let parts: Vec<&[u8]> = signed.iter().map(|name| field(name).as_bytes()).collect();
        if !sign::is_same(&sign::hmac_sha256(self.own.api_key.expose(), &parts), given) {
            return Err(BadSignature("the signature is wrong or missing"));
        }
        let kept = [
            "merchantCode",
            "amount",
            "merchantOrderId",
            "paymentCode",
            "resultCode",
            "reference",
            "publisherOrderId",
            "settlementDate",
            "issuerCode",
        ];
        let record = kept.iter().filter(|name| !field(name).is_empty()).map(|n| ((*n).to_owned(), field(n).into()));
        let word = field("resultCode").to_owned();
        Ok(Callback {
            order: field("merchantOrderId").to_owned(),
            reference: field("reference").to_owned(),
            // Here "01" means failed, other than in the answer to a question.
            state: if word == "00" { PaymentState::Paid } else { PaymentState::Failed },
            word,
            amount: amount(&field("amount").into()),
            is_other: false,
            record: Value::Object(record.collect()),
        })
    }
}

/// "02" is failed, expired or cancelled. Before our own deadline it cannot be the time, so the payment did not go through.
fn state(word: &str, expires_at: Ms, now: Ms) -> PaymentState {
    match word {
        "00" => PaymentState::Paid,
        "01" => PaymentState::Waiting,
        "02" if now < expires_at => PaymentState::Failed,
        "02" => PaymentState::Expired,
        _ => PaymentState::Unknown,
    }
}

/// The form of a callback, at most 100 fields.
fn fields(body: &[u8]) -> Vec<(String, String)> {
    url::form_urlencoded::parse(body).take(100).map(|(name, value)| (name.into_owned(), value.into_owned())).collect()
}

pub(super) fn claimed_order(body: &Bytes) -> Option<String> {
    fields(body).into_iter().find(|(name, _)| name == "merchantOrderId").map(|(_, value)| value)
}
