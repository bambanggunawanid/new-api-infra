use std::ops::Deref;

use http::{HeaderMap, HeaderValue};
use rand::RngExt as _;
use serde_json::{Value, json};

use super::callback::{Callback, Signing};
use super::deal::{Deal, PayState, text};
use super::sign;
use super::till::{Books, Merchant, Operation, Provider, Till};
use crate::net::{Call, Plain, json_answer, lock};

/// Code, name, group, least and most rupiah.
const CHANNELS: &[(&str, &str, &str, i64, i64)] = &[
    ("QRIS", "QRIS by ShopeePay", "E-Wallet", 1_000, 5_000_000),
    ("QRIS2", "QRIS", "E-Wallet", 1_000, 5_000_000),
    ("BRIVA", "BRI Virtual Account", "Virtual Account", 10_000, 10_000_000),
    ("BNIVA", "BNI Virtual Account", "Virtual Account", 10_000, 10_000_000),
    ("MANDIRIVA", "Mandiri Virtual Account", "Virtual Account", 10_000, 10_000_000),
    ("BCAVA", "BCA Virtual Account", "Virtual Account", 10_000, 10_000_000),
    ("PERMATAVA", "Permata Virtual Account", "Virtual Account", 10_000, 10_000_000),
    ("OVO", "OVO", "E-Wallet", 1_000, 10_000_000),
    ("DANA", "DANA", "E-Wallet", 1_000, 10_000_000),
    ("SHOPEEPAY", "ShopeePay", "E-Wallet", 1_000, 10_000_000),
    // Not on our list: the code under test must leave it out.
    ("ALFAMART", "Alfamart", "Convenience Store", 10_000, 2_500_000),
];

/// Tripay's fee in every example.
const FEE: i64 = 1_450;

/// Tripay's sandbox: `/merchant/payment-channel`, `/transaction/create`, `/transaction/detail`,
/// `/merchant/transactions` and signed JSON callbacks.
#[derive(Debug)]
pub struct MockTripay(Till);

impl Deref for MockTripay {
    type Target = Till;

    fn deref(&self) -> &Till {
        &self.0
    }
}

impl MockTripay {
    /// Starts it on a free port.
    pub async fn start() -> Self {
        let merchant = Merchant { code: "T0001", api_key: "DEV-mock-api-key", private_key: "mock-private-key" };
        Self(Till::start(Provider::Tripay, merchant).await)
    }

    /// `TRIPAY_MERCHANT_CODE`
    pub fn merchant_code(&self) -> &str {
        self.merchant().code
    }

    /// `TRIPAY_API_KEY`
    pub fn api_key(&self) -> &str {
        self.merchant().api_key
    }

    /// `TRIPAY_PRIVATE_KEY`
    pub fn private_key(&self) -> &str {
        self.merchant().private_key
    }
}

fn no(message: &str) -> Plain {
    json_answer(400, &json!({"success": false, "message": message}))
}

fn yes(data: &Value) -> Plain {
    json_answer(200, &json!({"success": true, "message": "", "data": data}))
}

pub(super) fn answer(books: &Books, operation: Operation, call: &Call) -> Plain {
    match call.header("authorization").as_deref().and_then(|value| value.strip_prefix("Bearer ")) {
        None => {
            return no("Undefined Authorization token. Please add to your request header 'Authorization: Bearer \
                       your_api_key_here'");
        }
        Some(key) if key != books.merchant.api_key => return no("Invalid API Key"),
        Some(_) => {}
    }
    match operation {
        Operation::Channels => channels(),
        Operation::Create => create(books, &call.json()),
        Operation::Read => {
            let reference = call.query_value("reference").unwrap_or_default();
            match books.find(|deal| deal.reference == reference) {
                Some(deal) => yes(&deal.as_read(view(books, &deal))),
                None => no("Transaction not found"),
            }
        }
        Operation::List => list(books, call),
    }
}

fn channels() -> Plain {
    let all: Vec<Value> = CHANNELS
        .iter()
        .map(|(code, name, group, least, most)| {
            json!({
                "group": group, "code": code, "name": name, "type": "direct",
                "fee_merchant": {"flat": 750, "percent": 0.7}, "fee_customer": {"flat": 0, "percent": 0},
                "total_fee": {"flat": 750, "percent": "0.70"}, "minimum_fee": 0, "maximum_fee": 0,
                "minimum_amount": least, "maximum_amount": most,
                "icon_url": format!("https://assets.example/{code}.png"), "active": *code != "PERMATAVA",
            })
        })
        .collect();
    json_answer(200, &json!({"success": true, "message": "Success", "data": all}))
}

fn create(books: &Books, body: &Value) -> Plain {
    let order = text(body, "merchant_ref");
    let Some(amount) = body["amount"].as_i64() else { return no("The amount field is required") };
    let expected = sign::tripay_request(books.merchant.private_key, books.merchant.code, &order, amount);
    if text(body, "signature") != expected {
        return no("Invalid signature");
    }
    let method = text(body, "method");
    let Some(channel) = CHANNELS.iter().find(|channel| channel.0 == method && channel.0 != "PERMATAVA") else {
        return no("Payment channel is not enabled");
    };
    if amount < channel.3 || amount > channel.4 {
        return no("The amount is outside the limits of the channel");
    }
    if text(body, "customer_name").is_empty() || !text(body, "customer_email").contains('@') {
        return no("customer_name and customer_email are required");
    }
    // Tripay says only "required for some channels". OVO sends the request to a phone, so it cannot work without.
    if method == "OVO" && text(body, "customer_phone").is_empty() {
        return no("customer_phone is required for this channel");
    }
    let empty = Vec::new();
    let items = body["order_items"].as_array().unwrap_or(&empty);
    let sum: i64 = items.iter().map(|i| i["price"].as_i64().unwrap_or(0) * i["quantity"].as_i64().unwrap_or(0)).sum();
    if items.iter().any(|item| text(item, "name").is_empty()) || sum != amount {
        return no("Total amount of items does not match");
    }
    let now = books.now();
    let deal = Deal {
        order,
        reference: Provider::Tripay.new_reference(),
        amount,
        state: PayState::Waiting,
        method,
        callback_url: text(body, "callback_url"),
        return_url: text(body, "return_url"),
        created_at: now,
        expires_at: body["expired_time"].as_i64().unwrap_or(now + 86_400),
        paid_at: None,
        signature_version: 1,
        received: 10_000,
        request: body.clone(),
        reads_as: None,
    };
    if deal.expires_at <= now {
        return no("expired_time is in the past");
    }
    let mut data = view(books, &deal);
    data["instructions"] = json!([{"title": "Pay", "steps": ["Open the app", "Scan the code"]}]);
    data["order_items"] = body["order_items"].clone();
    if books.add(deal) { yes(&data) } else { no("Duplicate merchant_ref") }
}

fn state(state: PayState) -> &'static str {
    match state {
        PayState::Waiting | PayState::Paying | PayState::Underpaid => "UNPAID",
        PayState::Paid | PayState::ManuallyAccepted => "PAID",
        PayState::Expired => "EXPIRED",
        PayState::Failed => "FAILED",
        PayState::Refunding | PayState::Refunded => "REFUND",
    }
}

/// A payment as `create` and `detail` show it.
fn view(books: &Books, deal: &Deal) -> Value {
    let name = CHANNELS.iter().find(|channel| channel.0 == deal.method).map_or("", |channel| channel.1);
    let scan = deal.method.starts_with("QRIS");
    json!({
        "reference": deal.reference, "merchant_ref": deal.order, "payment_selection_type": "static",
        "payment_method": deal.method, "payment_name": name, "customer_name": deal.request["customer_name"],
        "customer_email": deal.request["customer_email"], "customer_phone": deal.request["customer_phone"],
        "callback_url": deal.callback_url, "return_url": deal.return_url, "amount": deal.amount,
        "fee_merchant": FEE, "fee_customer": 0, "total_fee": FEE, "amount_received": deal.amount - FEE,
        "pay_code": if scan { Value::Null } else { json!("57585748548596587") }, "pay_url": null,
        "checkout_url": books.checkout_url(&deal.reference), "status": state(deal.state),
        "expired_time": deal.expires_at, "paid_at": deal.paid_at,
        "qr_string": if scan { json!("00020101021226mock5303360540") } else { Value::Null },
        "qr_url": if scan { json!(format!("https://assets.example/qr/{}.png", deal.reference)) } else { Value::Null },
    })
}

fn list(books: &Books, call: &Call) -> Plain {
    let number = |name: &str, otherwise: usize| {
        call.query_value(name).and_then(|value| value.parse().ok()).filter(|n| *n > 0).unwrap_or(otherwise)
    };
    let (page, per_page) = (number("page", 1), number("per_page", 25));
    if per_page > 50 {
        return no("The per page may not be greater than 50");
    }
    let mut found: Vec<Value> = lock(&books.deals)
        .iter()
        .map(|deal| {
            let mut row = view(books, deal);
            if let Some(row) = row.as_object_mut() {
                // The list has other names for the times than the detail.
                row.shift_remove("expired_time");
                row.insert("expired_at".to_owned(), deal.expires_at.into());
                row.insert("created_at".to_owned(), deal.created_at.into());
                row.insert("note".to_owned(), Value::Null);
            }
            deal.as_read(row)
        })
        .filter(|row| {
            [
                ("reference", "reference"),
                ("merchant_ref", "merchant_ref"),
                ("method", "payment_method"),
                ("status", "status"),
            ]
            .iter()
            .all(|(asked, field)| call.query_value(asked).is_none_or(|wanted| row[field] == wanted.as_str()))
        })
        .collect();
    let sort = call.query_value("sort").unwrap_or_else(|| "desc".to_owned());
    if sort == "desc" {
        found.reverse();
    }
    let (total, last_page) = (found.len(), found.len().div_ceil(per_page).max(1));
    let rows: Vec<Value> = found.into_iter().skip((page - 1) * per_page).take(per_page).collect();
    let from = (page - 1) * per_page + 1;
    json_answer(
        200,
        &json!({
            "success": true, "message": "",
            "data": rows,
            "pagination": {
                "sort": sort, "offset": {"from": from, "to": from + per_page - 1}, "current_page": page,
                "previous_page": (page > 1).then(|| page - 1), "next_page": (page < last_page).then_some(page + 1),
                "last_page": last_page, "per_page": per_page, "total_records": total,
            },
        }),
    )
}

pub(super) fn callback(merchant: &Merchant, message: &Callback, change: impl Fn(&mut Value)) -> (HeaderMap, Vec<u8>) {
    let deal = &message.deal;
    let name = CHANNELS.iter().find(|channel| channel.0 == deal.method).map_or("", |channel| channel.1);
    let mut body = json!({
        "reference": deal.reference, "merchant_ref": deal.order, "payment_method": name,
        "payment_method_code": deal.method, "total_amount": deal.amount, "fee_merchant": FEE, "fee_customer": 0,
        "total_fee": FEE, "amount_received": deal.amount - FEE, "is_closed_payment": 1,
        "status": state(deal.state), "paid_at": deal.paid_at, "note": null,
    });
    change(&mut body);
    let body = body.to_string().into_bytes();
    let mut headers = HeaderMap::new();
    headers.insert("content-type", HeaderValue::from_static("application/json"));
    let event = message.event.as_deref().unwrap_or("payment_status");
    headers.insert("x-callback-event", HeaderValue::from_str(event).expect("a plain event name"));
    let key = match message.signing {
        Signing::Missing => return (headers, body),
        Signing::WrongKey => "not-the-private-key",
        Signing::Right | Signing::Md5 => merchant.private_key,
    };
    let signature = sign::tripay_callback(key, &body);
    headers.insert("x-callback-signature", HeaderValue::from_str(&signature).expect("hex is a valid header"));
    (headers, body)
}

impl Provider {
    /// A new number in the provider's own form.
    pub(crate) fn new_reference(self) -> String {
        let number = rand::rng().random_range(100_000_000_000_u64..999_999_999_999);
        match self {
            Self::Tripay => format!("DEV-T{number}MOCK"),
            Self::Duitku => format!("DXXXXS{number}MOCK"),
            Self::Oxapay => number.to_string(),
        }
    }
}
