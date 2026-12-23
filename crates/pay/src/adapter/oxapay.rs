//! OxaPay: invoices in rupiah that are paid in USDT or USDC. The key of the merchant also signs the callbacks, and these
//! carry no time, so a callback alone proves nothing.

use blance_common::{Ms, Origin};
use blance_store::names::{PayMode, PayProvider};
use http::HeaderMap;
use reqwest::Method;
use serde_json::{Value, json};

use super::web::{CREATE, READ, Web};
use super::{
    AdapterError, BadSignature, Callback, Checkout, PaymentState, ProviderPayment, ProviderStatus, Question, Received,
    amount, label, pick, seconds, sign,
};
use crate::Order;
use crate::config::{Config, OxapayConfig};
use crate::number::{Decimal, text, whole};

/// Pages of 100 payments that are read at most when payments are compared after a restore.
const MOST_PAGES: u32 = 200;
const FACTS: [&str; 12] = [
    "track_id",
    "type",
    "amount",
    "currency",
    "status",
    "order_id",
    "expired_at",
    "date",
    "value",
    "sent_value",
    "under_paid_coverage",
    "fee_paid_by_payer",
];

pub struct Oxapay {
    own: OxapayConfig,
    web: Web,
    site: Origin,
    callback_url: String,
}

impl Oxapay {
    pub(super) fn new(own: OxapayConfig, config: &Config) -> Result<Self, AdapterError> {
        let web = Web::new("OxaPay", "https://api.oxapay.com/v1", own.base.as_ref())?;
        Ok(Self { own, web, site: config.site.clone(), callback_url: config.callback_url(PayProvider::Oxapay) })
    }

    pub(super) const fn mode(&self) -> PayMode {
        self.own.mode
    }

    /// The part `data` of an answer.
    async fn call(&self, request: reqwest::RequestBuilder, time: std::time::Duration) -> Result<Value, AdapterError> {
        let request = request.header("merchant_api_key", self.own.merchant_key.expose());
        let mut reply = self.web.send(request, time).await?;
        // The status line and the number in the body can differ; only both together are a yes.
        if reply.status != 200 || whole(&reply.body["status"]) != Some(200) || !reply.body["data"].is_object() {
            let (said, error) = (text(&reply.body["message"]), &reply.body["error"]);
            let said = format!("OxaPay answered HTTP {}: {said} {}", reply.status, text(&error["type"]));
            let status = if reply.status == 200 { 400 } else { reply.status };
            return Err(AdapterError::new(said.trim(), true, Some(status)));
        }
        Ok(reply.body["data"].take())
    }

    pub(super) async fn create(&self, order: &Order) -> Result<Checkout, AdapterError> {
        let id = order.id.as_str();
        // Nothing personal goes to the crypto processor: no address, no name (PAR-242).
        let body = json!({
            "amount": order.rupiah,
            "currency": "IDR",
            "lifetime": (order.expires_at.since(order.created_at).as_secs() / 60).max(15),
            "fee_paid_by_payer": 0,
            "under_paid_coverage": 1,
            "mixed_payment": true,
            "callback_url": self.callback_url,
            "return_url": self.site.at(&format!("/pay/return/?o={id}")),
            "order_id": id,
            "description": label(order.rupiah),
            "sandbox": self.own.mode == PayMode::Sandbox,
        });
        let data = self.call(self.web.ask(Method::POST, "/payment/invoice").json(&body), CREATE).await?;
        Ok(Checkout {
            reference: text(&data["track_id"]),
            link: text(&data["payment_url"]),
            pay_code: None,
            qr_text: None,
            expires_at: seconds(&data["expired_at"]),
            fee: None,
            record: pick(&data, &["track_id", "payment_url", "expired_at", "date"]),
        })
    }

    pub(super) async fn read(&self, about: &Question) -> Result<ProviderStatus, AdapterError> {
        let track = about.reference.as_deref().unwrap_or_default();
        // It becomes a part of the address, so nothing but letters and digits may stand in it.
        if track.is_empty() || !track.bytes().all(|b| b.is_ascii_alphanumeric()) {
            return Err(AdapterError::unsent("the order has no usable number of OxaPay"));
        }
        let data = self.call(self.web.ask(Method::GET, &format!("/payment/{track}")), READ).await?;
        let word = text(&data["status"]).to_ascii_lowercase();
        let is_rupiah = is_rupiah(&data);
        Ok(ProviderStatus {
            state: state(&word),
            order: text(&data["order_id"]),
            reference: text(&data["track_id"]),
            amount: amount(&data["amount"]).filter(|_| is_rupiah),
            is_rupiah,
            word,
            fee: None,
            received: Some(received(&data)),
            record: pick(&data, &FACTS),
        })
    }

    pub(super) fn verify(&self, headers: &HeaderMap, body: &[u8]) -> Result<Callback, BadSignature> {
        let given = headers.get("hmac").and_then(|value| value.to_str().ok()).unwrap_or_default();
        if !sign::is_same(&sign::hmac_sha512(self.own.merchant_key.expose(), body), given) {
            return Err(BadSignature("the signature is wrong or missing"));
        }
        let data: Value = serde_json::from_slice(body).map_err(|_| BadSignature("the message is not JSON"))?;
        let word = text(&data["status"]).to_ascii_lowercase();
        Ok(Callback {
            order: text(&data["order_id"]),
            reference: text(&data["track_id"]),
            state: state(&word),
            word,
            amount: amount(&data["amount"]).filter(|_| is_rupiah(&data)),
            is_other: !text(&data["type"]).eq_ignore_ascii_case("invoice"),
            record: pick(&data, &FACTS),
        })
    }

    pub(super) async fn list(&self, from: Ms, to: Ms) -> Result<Vec<ProviderPayment>, AdapterError> {
        let (from, to) = ((from.get() / 1_000).to_string(), (to.get() / 1_000 + 1).to_string());
        let mut found = Vec::new();
        for page in 1..=MOST_PAGES {
            let number = page.to_string();
            // Without the filter for "paid": it would leave out what was underpaid or accepted by hand.
            let query = [
                ("from_date", from.as_str()),
                ("to_date", to.as_str()),
                ("sort_by", "create_date"),
                ("sort_type", "desc"),
                ("size", "100"),
                ("page", number.as_str()),
            ];
            let data = self.call(self.web.look("/payment", &query), READ).await?;
            let Some(rows) = data["list"].as_array() else {
                return Err(AdapterError::odd("OxaPay answered without a list of payments"));
            };
            found.extend(rows.iter().filter_map(|row| {
                let word = text(&row["status"]).to_ascii_lowercase();
                state(&word).means_money().then(|| ProviderPayment {
                    order: text(&row["order_id"]),
                    reference: text(&row["track_id"]),
                    amount: amount(&row["amount"]).filter(|_| is_rupiah(row)),
                    state: state(&word),
                    word,
                    contact: String::new(),
                    record: pick(row, &FACTS),
                })
            }));
            if whole(&data["meta"]["last_page"]).is_none_or(|last| i64::from(page) >= last) {
                return Ok(found);
            }
        }
        Err(AdapterError::odd("OxaPay lists more payments than can be compared at once; begin at a later time"))
    }
}

fn is_rupiah(data: &Value) -> bool {
    text(&data["currency"]).eq_ignore_ascii_case("IDR")
}

fn state(word: &str) -> PaymentState {
    match word {
        "new" | "waiting" | "paying" => PaymentState::Waiting,
        "paid" => PaymentState::Paid,
        "manual_accept" => PaymentState::Accepted,
        "underpaid" => PaymentState::Underpaid,
        "expired" => PaymentState::Expired,
        "refunding" | "refunded" => PaymentState::Refunded,
        _ => PaymentState::Unknown,
    }
}

/// What arrived, for the rule about the value and for the operator.
pub(super) fn received(data: &Value) -> Received {
    let none = Vec::new();
    let transfers = data["txs"].as_array().unwrap_or(&none);
    let is_stable = |tx: &Value| ["USDT", "USDC"].iter().any(|coin| text(&tx["currency"]).eq_ignore_ascii_case(coin));
    let sent = |tx: &Value| Decimal::read(&tx["amount"]).or_else(|| Decimal::read(&tx["sent_amount"]));
    let confirmed = || transfers.iter().filter(|tx| text(&tx["status"]).eq_ignore_ascii_case("confirmed"));
    let stable = confirmed().filter(|tx| is_stable(tx)).filter_map(sent).fold(Decimal::ZERO, Decimal::plus);
    let row = |tx: &Value| {
        let mut row = pick(tx, &["tx_hash", "currency", "network", "status", "confirmations"]);
        row["amount"] = sent(tx).map(|a| a.to_string()).into();
        row
    };
    let rows: Vec<Value> = transfers.iter().take(20).map(row).collect();
    let share = share(data).or_else(|| share_of_transfers(transfers));
    Received {
        share,
        is_other_coin: confirmed().any(|tx| !is_stable(tx)),
        has_transfers: confirmed().next().is_some(),
        facts: json!({"share": share.map(|s| s.to_string()), "stable_total": stable.to_string(), "txs": rows}),
    }
}

/// Value sent ÷ value of the invoice, both in US dollars (PAR-227).
fn share(data: &Value) -> Option<Decimal> {
    Decimal::read(&data["sent_value"])?.share_of(Decimal::read(&data["value"])?)
}

/// The same from single transfers. Whether `value` is the whole invoice or this transfer's part of it is not written
/// anywhere: with several transfers the reading that finds a difference wins, and a person looks at it.
fn share_of_transfers(transfers: &[Value]) -> Option<Decimal> {
    let pairs: Vec<(Decimal, Decimal)> = transfers
        .iter()
        .filter_map(|tx| {
            Some((Decimal::read(&tx["sent_value"])?, Decimal::read(&tx["value"]).filter(|v| v.is_positive())?))
        })
        .collect();
    let (_, first) = pairs.first()?;
    let sent = pairs.iter().fold(Decimal::ZERO, |sum, pair| sum.plus(pair.0));
    let value = if pairs.iter().all(|pair| pair.1 == *first) {
        *first
    } else {
        pairs.iter().fold(Decimal::ZERO, |sum, pair| sum.plus(pair.1))
    };
    sent.share_of(value)
}
