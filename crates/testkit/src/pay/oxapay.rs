use std::ops::Deref;

use http::{HeaderMap, HeaderValue};
use serde_json::{Value, json};

use super::callback::{Callback, Signing};
use super::deal::{Deal, PayState, text};
use super::sign;
use super::till::{Books, Merchant, Operation, Provider, Till};
use crate::net::{Call, Plain, json_answer, lock};

/// OxaPay: invoices, reading one, the history and signed JSON callbacks.
#[derive(Debug)]
pub struct MockOxapay(Till);

impl Deref for MockOxapay {
    type Target = Till;

    fn deref(&self) -> &Till {
        &self.0
    }
}

impl MockOxapay {
    /// Starts it on a free port.
    pub async fn start() -> Self {
        // The key of the merchant also signs the callbacks.
        let merchant = Merchant { code: "", api_key: "TEST-MERCHANT-KEY-000000", private_key: "" };
        Self(Till::start(Provider::Oxapay, merchant).await)
    }

    /// `OXAPAY_MERCHANT_KEY`
    pub fn merchant_key(&self) -> &str {
        self.merchant().api_key
    }

    /// What arrives on the chain, in ten-thousandths of the invoice: 10,000 is exact, 9,000 is a tenth short.
    pub fn receives(&self, order: &str, ten_thousandths: i64) {
        self.edit(order, |deal| deal.received = ten_thousandths);
    }
}

fn envelope(http: u16, status: u16, message: &str, data: &Value) -> Plain {
    let body = json!({"data": data, "message": message, "error": {}, "status": status, "version": "1.0.0"});
    json_answer(http, &body)
}

fn no(status: u16, message: &str) -> Plain {
    envelope(status, status, message, &json!({}))
}

fn yes(data: &Value) -> Plain {
    envelope(200, 200, "Operation completed successfully!", data)
}

pub(super) fn answer(books: &Books, operation: Operation, call: &Call, path: &str) -> Plain {
    if call.header("merchant_api_key").as_deref() != Some(books.merchant.api_key) {
        // Seen at the real service: the status line and the number in the body differ.
        return envelope(
            403,
            401,
            "The provided merchant API key is invalid. Please verify and try again.",
            &json!({}),
        );
    }
    match operation {
        Operation::Create => create(books, &call.json()),
        Operation::List => list(books, call),
        _ => {
            let track = path.trim_start_matches("/payment/");
            match books.find(|deal| deal.reference == track) {
                Some(deal) => yes(&deal.as_read(view(books, &deal, state(deal.state)))),
                None => no(404, "Payment not found"),
            }
        }
    }
}

fn create(books: &Books, body: &Value) -> Plain {
    let Some(amount) = body["amount"].as_i64().filter(|amount| *amount > 0) else { return no(400, "Invalid amount") };
    if body["currency"] != "IDR" {
        return no(400, "Invalid currency");
    }
    // Nothing personal goes to this provider, so the stand-in takes nothing personal.
    if ["email", "thanks_message", "customer_name", "phone"].iter().any(|field| body.get(field).is_some()) {
        return no(400, "The stand-in refuses personal data");
    }
    let minutes = body["lifetime"].as_i64().unwrap_or(60);
    if !(15..=2_880).contains(&minutes) {
        return no(400, "The lifetime must be between 15 and 2880");
    }
    if body["sandbox"] != true {
        return no(400, "The stand-in is a sandbox; the field sandbox must be true");
    }
    let now = books.now();
    let deal = Deal {
        order: text(body, "order_id"),
        reference: Provider::Oxapay.new_reference(),
        amount,
        state: PayState::Waiting,
        method: String::new(),
        callback_url: text(body, "callback_url"),
        return_url: text(body, "return_url"),
        created_at: now,
        expires_at: now + minutes * 60,
        paid_at: None,
        signature_version: 1,
        received: 10_000,
        request: body.clone(),
        reads_as: None,
    };
    let data = json!({
        "track_id": deal.reference, "payment_url": books.checkout_url(&deal.reference),
        "expired_at": deal.expires_at, "date": now,
    });
    if books.add(deal) { yes(&data) } else { no(400, "The order_id was used before") }
}

fn state(state: PayState) -> &'static str {
    match state {
        PayState::Waiting => "waiting",
        PayState::Paying => "paying",
        PayState::Paid => "paid",
        PayState::Underpaid => "underpaid",
        PayState::ManuallyAccepted => "manual_accept",
        PayState::Expired | PayState::Failed => "expired",
        PayState::Refunding => "refunding",
        PayState::Refunded => "refunded",
    }
}

/// Dollars with four digits behind the point, from ten-thousandths of a dollar.
fn dollars(ten_thousandths: i64) -> Value {
    let text = format!("{}.{:04}", ten_thousandths / 10_000, ten_thousandths % 10_000);
    text.parse::<f64>().map_or(Value::Null, Value::from)
}

/// The invoice in ten-thousandths of a dollar, at Rp 18,426 for a dollar, and what arrived of it.
fn value(deal: &Deal) -> (i64, i64) {
    let invoice = deal.amount * 10_000 / 18_426;
    (invoice, invoice * deal.received / 10_000)
}

fn view(books: &Books, deal: &Deal, state: &str) -> Value {
    let (invoice, sent) = value(deal);
    json!({
        "track_id": deal.reference, "type": "invoice", "amount": deal.amount, "currency": "IDR", "status": state,
        "mixed_payment": true, "callback_url": deal.callback_url, "description": "Account credit", "email": "",
        "fee_paid_by_payer": 0, "lifetime": (deal.expires_at - deal.created_at) / 60, "order_id": deal.order,
        "under_paid_coverage": 1, "return_url": deal.return_url, "thanks_message": "",
        "expired_at": deal.expires_at, "date": deal.created_at, "value": dollars(invoice), "sent_value": dollars(sent),
        "txs": transfers(deal, books.now()),
    })
}

fn transfers(deal: &Deal, now: i64) -> Vec<Value> {
    let (invoice, sent) = value(deal);
    let status = match deal.state {
        PayState::Paying => "confirming",
        PayState::Paid | PayState::Underpaid | PayState::ManuallyAccepted => "confirmed",
        _ => return Vec::new(),
    };
    vec![json!({
        "status": status, "tx_hash": "a1b2c3", "amount": dollars(sent), "sent_amount": dollars(sent),
        "received_amount": dollars(sent), "value": dollars(invoice), "sent_value": dollars(sent), "currency": "USDT",
        "network": "Tron Network", "sender_address": "TSenderExample", "address": "TReceiverExample", "rate": 1,
        "confirmations": if status == "confirmed" { 21 } else { 3 }, "auto_convert": {"processed": false},
        "auto_withdrawal": {"processed": false}, "date": now,
    })]
}

fn list(books: &Books, call: &Call) -> Plain {
    let number = |name: &str| call.query_value(name).and_then(|value| value.parse::<i64>().ok());
    let wanted = call.query_value("status").unwrap_or_default().to_lowercase();
    if !matches!(wanted.as_str(), "" | "paying" | "paid") {
        return no(400, "The status filter knows only Paying and Paid");
    }
    let mut found: Vec<Deal> = lock(&books.deals)
        .iter()
        .filter(|deal| number("from_date").is_none_or(|from| deal.created_at >= from))
        .filter(|deal| number("to_date").is_none_or(|to| deal.created_at <= to))
        .filter(|deal| wanted.is_empty() || state(deal.state) == wanted)
        .filter(|deal| call.query_value("track_id").is_none_or(|track| deal.reference == track))
        .cloned()
        .collect();
    if call.query_value("sort_type").as_deref() != Some("asc") {
        found.reverse();
    }
    let at_least_one = |name: &str, otherwise: usize| {
        number(name).and_then(|n| usize::try_from(n).ok()).filter(|n| *n > 0).unwrap_or(otherwise)
    };
    let (page, size) = (at_least_one("page", 1), at_least_one("size", 10));
    let (total, last_page) = (found.len(), found.len().div_ceil(size).max(1));
    let rows: Vec<Value> = found
        .iter()
        .skip((page - 1) * size)
        .take(size)
        .map(|deal| deal.as_read(view(books, deal, state(deal.state))))
        .collect();
    yes(&json!({"list": rows, "meta": {"page": page, "last_page": last_page, "total": total}}))
}

pub(super) fn callback(merchant: &Merchant, message: &Callback, change: impl Fn(&mut Value)) -> (HeaderMap, Vec<u8>) {
    let deal = &message.deal;
    let (invoice, sent) = value(deal);
    // Callbacks write the state with a capital letter, the read-back does not.
    let mut state = state(deal.state).to_owned();
    if let Some(first) = state.get_mut(..1) {
        first.make_ascii_uppercase();
    }
    let mut body = json!({
        "track_id": deal.reference, "status": state, "type": "invoice", "module_name": "OxaPay", "amount": deal.amount,
        "value": dollars(invoice), "sent_value": dollars(sent), "currency": "IDR", "order_id": deal.order, "email": "",
        "note": "", "fee_paid_by_payer": 0, "under_paid_coverage": 1, "description": "Account credit",
        "date": deal.created_at, "txs": transfers(deal, deal.paid_at.unwrap_or(deal.created_at)),
    });
    change(&mut body);
    let body = body.to_string().into_bytes();
    let mut headers = HeaderMap::new();
    headers.insert("content-type", HeaderValue::from_static("application/json"));
    let key = match message.signing {
        Signing::Missing => return (headers, body),
        Signing::WrongKey => "not-the-merchant-key",
        Signing::Right | Signing::Md5 => merchant.api_key,
    };
    let signature = sign::oxapay_callback(key, &body);
    headers.insert("hmac", HeaderValue::from_str(&signature).expect("hex is a valid header"));
    (headers, body)
}
