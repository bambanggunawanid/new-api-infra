use std::ops::Deref;

use http::{HeaderMap, HeaderValue};
use serde_json::{Value, json};

use super::callback::{Callback, Signing};
use super::deal::{Deal, PayState, text};
use super::sign;
use super::till::{Books, Merchant, Operation, Provider, Till};
use crate::net::{Call, Plain, json_answer};

/// How far the time in a request may be off.
const MOST_SKEW_MS: i64 = 300_000;

/// Duitku POP's sandbox: `createInvoice`, `transactionStatus` and signed form callbacks. It has no list.
#[derive(Debug)]
pub struct MockDuitku(Till);

impl Deref for MockDuitku {
    type Target = Till;

    fn deref(&self) -> &Till {
        &self.0
    }
}

impl MockDuitku {
    /// Starts it on a free port.
    pub async fn start() -> Self {
        let merchant = Merchant { code: "DS1", api_key: "mock-duitku-key", private_key: "" };
        Self(Till::start(Provider::Duitku, merchant).await)
    }

    /// `DUITKU_MERCHANT_CODE`
    pub fn merchant_code(&self) -> &str {
        self.merchant().code
    }

    /// `DUITKU_API_KEY`
    pub fn api_key(&self) -> &str {
        self.merchant().api_key
    }
}

fn no(status: u16, message: &str) -> Plain {
    json_answer(status, &json!({"Message": message}))
}

pub(super) fn answer(books: &Books, operation: Operation, call: &Call) -> Plain {
    match operation {
        Operation::Create => create(books, call),
        _ => status(books, &call.json()),
    }
}

fn create(books: &Books, call: &Call) -> Plain {
    let header = |name: &str| call.header(name).unwrap_or_default();
    let (code, time) = (header("x-duitku-merchantcode"), header("x-duitku-timestamp"));
    if code != books.merchant.code {
        return no(404, "Merchant not found");
    }
    let version = match header("x-duitku-signature-version").as_str() {
        "" | "1" => 1,
        "2" => 2,
        _ => return no(401, "Wrong signature"),
    };
    let expected = sign::duitku_request(books.merchant.api_key, &code, &time, &call.body, version);
    let skew = time.parse::<i64>().map_or(i64::MAX, |sent| (sent - books.now_millis()).abs());
    if header("x-duitku-signature") != expected || skew > MOST_SKEW_MS {
        return no(401, "Wrong signature");
    }
    let body = call.json();
    let Some(amount) = body["paymentAmount"].as_i64() else { return no(400, "paymentAmount is required") };
    if amount < 10_000 {
        return no(400, "Minimum Payment 10000 IDR");
    }
    for field in ["merchantOrderId", "productDetails", "email", "callbackUrl", "returnUrl"] {
        if text(&body, field).is_empty() {
            return no(400, &format!("{field} is required"));
        }
    }
    let name = text(&body, "customerVaName");
    if name.chars().count() > 20 || name.chars().any(|c| !(c.is_ascii_alphanumeric() || " .".contains(c))) {
        return no(400, "customerVaName is not valid");
    }
    if let Some(items) = body["itemDetails"].as_array()
        && items.iter().map(|item| item["price"].as_i64().unwrap_or(0)).sum::<i64>() != amount
    {
        return no(409, "payment amount must match the total of itemDetails");
    }
    let now = books.now();
    let deal = Deal {
        order: text(&body, "merchantOrderId"),
        reference: Provider::Duitku.new_reference(),
        amount,
        state: PayState::Waiting,
        method: String::new(),
        callback_url: text(&body, "callbackUrl"),
        return_url: text(&body, "returnUrl"),
        created_at: now,
        expires_at: now + body["expiryPeriod"].as_i64().unwrap_or(1_440) * 60,
        paid_at: None,
        signature_version: version,
        received: 10_000,
        request: body.clone(),
        reads_as: None,
    };
    let data = json!({
        "merchantCode": code, "reference": deal.reference, "paymentUrl": books.checkout_url(&deal.reference),
        "statusCode": "00", "statusMessage": "SUCCESS",
    });
    if books.add(deal) { json_answer(200, &data) } else { no(409, "Duplicate merchantOrderId") }
}

fn status(books: &Books, body: &Value) -> Plain {
    let (code, order) = (text(body, "merchantCode"), text(body, "merchantOrderId"));
    if code != books.merchant.code {
        return no(404, "Merchant not found");
    }
    if text(body, "signature") != sign::duitku_status(books.merchant.api_key, &code, &order) {
        return no(401, "Wrong signature");
    }
    let Some(deal) = books.find(|deal| deal.order == order) else { return no(400, "Transaction not found") };
    let (state, words) = match deal.state {
        PayState::Paid | PayState::ManuallyAccepted => ("00", "SUCCESS"),
        PayState::Waiting | PayState::Paying | PayState::Underpaid => ("01", "PROCESS"),
        // Duitku has one number for everything that will not be paid any more.
        PayState::Failed | PayState::Expired | PayState::Refunding | PayState::Refunded => ("02", "FAILED"),
    };
    json_answer(
        200,
        &deal.as_read(json!({
            "merchantOrderId": deal.order, "reference": deal.reference, "amount": deal.amount.to_string(),
            "fee": "700.00", "statusCode": state, "statusMessage": words,
        })),
    )
}

pub(super) fn callback(merchant: &Merchant, message: &Callback, change: impl Fn(&mut Value)) -> (HeaderMap, Vec<u8>) {
    let deal = &message.deal;
    let paid = matches!(deal.state, PayState::Paid | PayState::ManuallyAccepted);
    let publisher: String = deal.reference.chars().filter(char::is_ascii_digit).collect();
    let mut fields = json!({
        "merchantCode": merchant.code, "amount": deal.amount.to_string(), "merchantOrderId": deal.order,
        "productDetail": "Account credit", "additionalParam": "", "paymentCode": "NQ",
        "resultCode": if paid { "00" } else { "01" }, "merchantUserId": "", "reference": deal.reference,
        "publisherOrderId": format!("NQ{publisher}"), "settlementDate": "2026-12-24", "issuerCode": "93600014",
    });
    change(&mut fields);
    let version = message.version.unwrap_or(deal.signature_version);
    let field = |name: &str| text(&fields, name);
    let signature = match message.signing {
        Signing::Right => Some(sign::duitku_callback(merchant.api_key, field, version)),
        Signing::WrongKey => Some(sign::duitku_callback("not-the-api-key", field, version)),
        Signing::Missing => None,
        Signing::Md5 => Some(sign::duitku_callback_md5(
            merchant.api_key,
            &field("merchantCode"),
            &field("amount"),
            &field("merchantOrderId"),
        )),
    };
    let mut form = url::form_urlencoded::Serializer::new(String::new());
    for (name, value) in fields.as_object().into_iter().flatten() {
        form.append_pair(name, value.as_str().unwrap_or_default());
    }
    if let Some(signature) = signature {
        form.append_pair("signature", &signature);
    }
    let mut headers = HeaderMap::new();
    headers.insert("content-type", HeaderValue::from_static("application/x-www-form-urlencoded"));
    (headers, form.finish().into_bytes())
}
