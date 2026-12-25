//! Tripay, "closed payment": QRIS, virtual accounts and e-wallets, chosen on our own page.

use blance_common::{Ms, Origin};
use blance_store::names::{PayMode, PayProvider};
use http::HeaderMap;
use reqwest::Method;
use serde_json::{Value, json};

use super::web::{CREATE, READ, Web};
use super::{
    AdapterError, BadSignature, Callback, Channel, Checkout, Contact, PaymentState, ProviderPayment, ProviderStatus,
    Question, amount, fee, label, pick, seconds, sign,
};
use crate::Order;
use crate::config::{Config, TripayConfig};
use crate::number::{text, whole};

/// Channels that send the payment request to a phone. Tripay says only "required for some channels".
const PHONE: [&str; 1] = ["OVO"];
/// Pages of 50 payments that are read at most when payments are compared after a restore.
const MOST_PAGES: u32 = 400;
const FACTS: [&str; 10] = [
    "reference",
    "merchant_ref",
    "payment_method",
    "amount",
    "fee_merchant",
    "fee_customer",
    "amount_received",
    "status",
    "paid_at",
    "expired_time",
];

pub struct Tripay {
    own: TripayConfig,
    web: Web,
    site: Origin,
    callback_url: String,
}

impl Tripay {
    pub(super) fn new(own: TripayConfig, config: &Config) -> Result<Self, AdapterError> {
        let base = match own.mode {
            PayMode::Sandbox => "https://tripay.co.id/api-sandbox",
            PayMode::Production => "https://tripay.co.id/api",
        };
        let web = Web::new("Tripay", base, own.base.as_ref())?;
        Ok(Self { own, web, site: config.site.clone(), callback_url: config.callback_url(PayProvider::Tripay) })
    }

    pub(super) const fn mode(&self) -> PayMode {
        self.own.mode
    }

    async fn call(&self, request: reqwest::RequestBuilder, time: std::time::Duration) -> Result<Value, AdapterError> {
        let reply = self.web.send(request.bearer_auth(self.own.api_key.expose()), time).await?;
        if reply.status != 200 || reply.body["success"] != true {
            let said = text(&reply.body["message"]);
            // A plain "no" comes with 200 or 400; both are an answer, not an outage.
            let status = if reply.status == 200 { 400 } else { reply.status };
            return Err(AdapterError::new(
                format!("Tripay answered HTTP {}: {said}", reply.status),
                true,
                Some(status),
            ));
        }
        Ok(reply.body)
    }

    pub(super) async fn channels(&self) -> Result<Vec<Channel>, AdapterError> {
        let body = self.call(self.web.ask(Method::GET, "/merchant/payment-channel"), READ).await?;
        let Some(found) = body["data"].as_array() else {
            return Err(AdapterError::odd("Tripay answered without a list of channels"));
        };
        let short = |value: &Value| -> String { text(value).chars().filter(|c| !c.is_control()).take(60).collect() };
        let channel = |code: &String| {
            let found = found.iter().find(|c| text(&c["code"]).eq_ignore_ascii_case(code) && c["active"] != false)?;
            let name = short(&found["name"]);
            Some(Channel {
                code: code.clone(),
                name: if name.is_empty() { code.clone() } else { name },
                group: short(&found["group"]),
                least: whole(&found["minimum_amount"]).unwrap_or(0).max(0),
                most: whole(&found["maximum_amount"]).unwrap_or(0).max(0),
                needs_phone: PHONE.contains(&code.as_str()),
            })
        };
        Ok(self.own.channels.iter().filter_map(channel).collect())
    }

    pub(super) async fn create(&self, order: &Order, contact: &Contact) -> Result<Checkout, AdapterError> {
        let id = order.id.as_str();
        let amount = order.rupiah.to_string();
        let parts = [self.own.merchant_code.as_bytes(), id.as_bytes(), amount.as_bytes()];
        let mut body = json!({
            "method": order.channel,
            "merchant_ref": id,
            "amount": order.rupiah,
            "customer_name": contact.name.chars().take(50).collect::<String>(),
            "customer_email": contact.email,
            "order_items": [{"sku": "CREDIT", "name": label(order.rupiah), "price": order.rupiah, "quantity": 1}],
            "callback_url": self.callback_url,
            "return_url": self.site.at(&format!("/pay/return/?o={id}")),
            "expired_time": order.expires_at.get() / 1_000,
            "signature": sign::hmac_sha256(self.own.private_key.expose(), &parts),
        });
        if let Some(phone) = &contact.phone {
            body["customer_phone"] = phone.clone().into();
        }
        let answer = self.call(self.web.ask(Method::POST, "/transaction/create").json(&body), CREATE).await?;
        let data = &answer["data"];
        if data["merchant_ref"].is_string() && data["merchant_ref"] != id {
            return Err(AdapterError::odd("Tripay answered about another order"));
        }
        let filled = |name: &str| Some(text(&data[name])).filter(|t| !t.is_empty() && t.len() <= 1_000);
        let mut record = pick(data, &FACTS);
        record["checkout_url"] = data["checkout_url"].clone();
        Ok(Checkout {
            reference: text(&data["reference"]),
            link: filled("checkout_url").or_else(|| filled("pay_url")).unwrap_or_default(),
            pay_code: filled("pay_code"),
            qr_text: filled("qr_string"),
            expires_at: seconds(&data["expired_time"]),
            fee: fee(&data["fee_merchant"]),
            record,
        })
    }

    pub(super) async fn read(&self, about: &Question) -> Result<ProviderStatus, AdapterError> {
        let Some(reference) = &about.reference else {
            return Err(AdapterError::unsent("the order has no reference of Tripay"));
        };
        let ask = self.web.look("/transaction/detail", &[("reference", reference)]);
        let answer = self.call(ask, READ).await?;
        let data = &answer["data"];
        if !data.is_object() {
            return Err(AdapterError::odd("Tripay answered without a payment"));
        }
        let word = text(&data["status"]).to_ascii_uppercase();
        Ok(ProviderStatus {
            state: state(&word),
            order: text(&data["merchant_ref"]),
            reference: text(&data["reference"]),
            amount: for_the_order(&data["amount"], &data["fee_customer"], about.rupiah),
            is_rupiah: true,
            word,
            fee: fee(&data["fee_merchant"]),
            received: None,
            record: pick(data, &FACTS),
        })
    }

    pub(super) fn verify(&self, headers: &HeaderMap, body: &[u8]) -> Result<Callback, BadSignature> {
        let header = |name: &str| headers.get(name).and_then(|v| v.to_str().ok()).unwrap_or_default().trim();
        let expected = sign::hmac_sha256(self.own.private_key.expose(), &[body]);
        if !sign::is_same(&expected, header("x-callback-signature")) {
            return Err(BadSignature("the signature is wrong or missing"));
        }
        let data: Value = serde_json::from_slice(body).map_err(|_| BadSignature("the message is not JSON"))?;
        let word = text(&data["status"]).to_ascii_uppercase();
        Ok(Callback {
            order: text(&data["merchant_ref"]),
            reference: text(&data["reference"]),
            state: state(&word),
            word,
            amount: for_the_order(&data["total_amount"], &data["fee_customer"], None),
            is_other: header("x-callback-event") != "payment_status" || whole(&data["is_closed_payment"]) != Some(1),
            record: pick(
                &data,
                &[
                    "reference",
                    "merchant_ref",
                    "payment_method_code",
                    "total_amount",
                    "fee_merchant",
                    "fee_customer",
                    "amount_received",
                    "is_closed_payment",
                    "status",
                    "paid_at",
                ],
            ),
        })
    }

    pub(super) async fn list(&self, from: Ms, to: Ms) -> Result<Vec<ProviderPayment>, AdapterError> {
        let mut found = Vec::new();
        for page in 1..=MOST_PAGES {
            let number = page.to_string();
            let query = [("page", number.as_str()), ("per_page", "50"), ("sort", "desc"), ("status", "PAID")];
            let answer = self.call(self.web.look("/merchant/transactions", &query), READ).await?;
            let Some(rows) = answer["data"].as_array() else {
                return Err(AdapterError::odd("Tripay answered without a list of payments"));
            };
            let made = |row: &Value| seconds(&row["created_at"]);
            for row in rows.iter().filter(|row| made(row).is_none_or(|at| at >= from && at <= to)) {
                let word = text(&row["status"]).to_ascii_uppercase();
                let (name, address) = (text(&row["customer_name"]), text(&row["customer_email"]));
                found.push(ProviderPayment {
                    order: text(&row["merchant_ref"]),
                    reference: text(&row["reference"]),
                    amount: for_the_order(&row["amount"], &row["fee_customer"], None),
                    state: state(&word),
                    word,
                    // The user name is ours, and it is how the operator finds the customer.
                    contact: format!("{name}, {}", crate::mask::email(&address)),
                    record: pick(row, &FACTS),
                });
            }
            // Newest first: once a whole page is older, everything after it is older too.
            let is_past = rows.iter().all(|row| made(row).is_some_and(|at| at < from));
            if is_past || whole(&answer["pagination"]["last_page"]).is_none_or(|last| i64::from(page) >= last) {
                return Ok(found);
            }
        }
        Err(AdapterError::odd("Tripay lists more payments than can be compared at once; begin at a later time"))
    }
}

/// The amount of the order. When the customer pays the fee, Tripay may include it: then either form must be `wanted`
/// exactly. Of a payment whose order is not known, only what is left without the fee is sure to be the order.
fn for_the_order(paid: &Value, fee: &Value, wanted: Option<i64>) -> Option<i64> {
    let paid = amount(paid)?;
    let Some(less) = whole(fee).filter(|fee| *fee > 0).and_then(|fee| paid.checked_sub(fee)) else { return Some(paid) };
    match wanted {
        Some(wanted) => Some(if paid != wanted && less == wanted { less } else { paid }),
        None => Some(less).filter(|less| *less > 0),
    }
}

fn state(word: &str) -> PaymentState {
    match word {
        "UNPAID" => PaymentState::Waiting,
        "PAID" => PaymentState::Paid,
        "EXPIRED" => PaymentState::Expired,
        "FAILED" => PaymentState::Failed,
        "REFUND" => PaymentState::Refunded,
        _ => PaymentState::Unknown,
    }
}
