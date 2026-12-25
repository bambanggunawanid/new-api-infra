//! One example of everything that the server can send.

use blance_common::{Id, Ms, OrderId};
use blance_money::Micros;
use blance_shapes::*;

pub const TOKEN: &str = "blc_at_0123456789ABCDEFGHIJKLMNOPQRSTUV000000";
pub const KEY: &str = "sk-blc-0123456789ABCDEFGHIJKLMNOPQRSTUV000000";
pub const REQUEST: &str = "req_0a1B2c3D4e5F6g7H";

pub fn now() -> Ms {
    Ms::new(1_798_009_200_000)
}

pub fn key_id() -> Id<blance_common::Key> {
    "key_7Kq2mZ0aBcDeFgHi".parse().unwrap()
}

pub fn request_id() -> Id<blance_common::Req> {
    REQUEST.parse().unwrap()
}

pub fn site_info(port: u16) -> SiteInfo {
    SiteInfo {
        api_base: format!("http://127.0.0.1:{port}"),
        site: format!("http://localhost:{port}"),
        name: "BlanceAI".into(),
        oauth: OAuthPaths::default(),
        clients: ClientVersions {
            cli: Some(Versions { latest: "1.2.0".into(), minimum: "0.9.0".into() }),
            desktop: None,
        },
        telegram_bot: None,
        downloads: Some(format!("http://127.0.0.1:{port}/dl")),
    }
}

pub fn me(text: &str) -> Me {
    Me {
        id: "usr_4Tz9QwErTyUiOp12".parse().unwrap(),
        username: text.into(),
        display_name: text.into(),
        email: Some(text.into()),
        time_zone: "Asia/Jakarta".into(),
        language: "en".into(),
        country: blance_common::Country::parse("ID"),
        scopes: Scope::ALL.to_vec(),
        device: Some(DeviceRef {
            id: "dev_4Tz9QwErTyUiOp12".parse().unwrap(),
            name: text.into(),
            key_id: Some(key_id()),
        }),
    }
}

pub fn balance() -> Balance {
    Balance {
        balance_idr_micro: Micros::rupiah(125_000),
        held_idr_micro: Micros::rupiah(2_880),
        free_idr_micro: Micros::rupiah(122_120),
        running_requests: 1,
    }
}

pub fn card(id: &str, endpoints: &[Endpoint], text: &str) -> ModelCard {
    ModelCard {
        id: id.into(),
        name: format!("Model {id}"),
        maker: text.into(),
        description: text.into(),
        context_tokens: 200_000,
        max_output_tokens: 32_000,
        input: vec!["text".into(), "image".into()],
        features: vec!["tools".into()],
        endpoints: endpoints.to_vec(),
        price: Price { input_idr_per_mtok: 48_900, output_idr_per_mtok: 244_500, ..Price::default() },
        retires_at: None,
        available: true,
    }
}

pub fn key(text: &str) -> Key {
    Key {
        id: key_id(),
        name: text.into(),
        kind: KeyKind::Device,
        tile: 3,
        prefix: "sk-blc-0123".into(),
        last4: "0000".into(),
        state: KeyState::Working,
        cap_idr_micro: Micros::rupiah(50_000),
        cap_period: CapPeriod::Month,
        spent_idr_micro: Micros::rupiah(81),
        held_idr_micro: Micros::ZERO,
        left_idr_micro: Micros::rupiah(49_919),
        period_started_at: now(),
        period_ends_at: None,
        models: Some(vec![text.into()]),
        addresses: None,
        expires_at: None,
        last_used_at: Some(now()),
        created_at: now(),
        made_by: None,
        version: 4,
    }
}

pub fn row(id: &str, state: RequestState, text: &str) -> RequestRow {
    RequestRow {
        id: id.parse().unwrap(),
        at: now(),
        key_id: key_id(),
        key_name: text.into(),
        model: "m".into(),
        endpoint: Endpoint::Messages,
        streamed: true,
        state,
        http_status: Some(200),
        error_code: None,
        input_tokens: 1204,
        cached_tokens: 0,
        output_tokens: 312,
        cost_idr_micro: Micros::new(5_995_140),
        held_idr_micro: Micros::ZERO,
        first_token_ms: Some(640),
        total_ms: Some(4180),
        estimated: false,
    }
}

pub fn receipt(id: &str, state: RequestState) -> Receipt {
    Receipt {
        request: row(id, state, "bad"),
        lines: vec![Line {
            kind: LineKind::Input,
            tokens: 1204,
            rate_idr_per_mtok: 2445,
            cost_idr_micro: Micros::new(2_943_780),
        }],
        long_price: false,
        thinking_tokens: 0,
        held_first_idr_micro: Micros::rupiah(24),
        held_last_idr_micro: Micros::rupiah(24),
        returned_idr_micro: Micros::rupiah(18),
        limit_asked: Some(1024),
        limit_sent: Some(1024),
        stop_reason: Some("end_turn".into()),
    }
}

pub fn stream_receipt() -> StreamReceipt {
    StreamReceipt {
        kind: StreamReceipt::EVENT.into(),
        request_id: request_id(),
        cost_idr_micro: Micros::new(5_995_140),
        balance_idr_micro: Some(Micros::rupiah(124_994)),
        key_left_idr_micro: Micros::rupiah(49_913),
        input_tokens: 1204,
        output_tokens: 312,
    }
}

pub fn floor(text: &str) -> Floor {
    Floor {
        start: now(),
        now: now(),
        time_zone: "Asia/Jakarta".into(),
        opening_idr_micro: Micros::rupiah(100),
        credits: vec![],
        before_idr_micro: Micros::ZERO,
        days: vec![FloorDay {
            date: "2026-12-23".into(),
            starts_at: now(),
            spent: vec![FloorSpend { key_id: key_id(), amount_idr_micro: Micros::rupiah(40) }],
        }],
        held_idr_micro: Micros::ZERO,
        running_requests: 0,
        free_idr_micro: Micros::rupiah(60),
        pace_idr_micro: Micros::rupiah(6),
        lasts_until: None,
        too_early: true,
        keys: vec![FloorKey { id: key_id(), name: text.into(), tile: 3 }],
    }
}

pub fn usage(text: &str) -> UsageReport {
    let sums = Usage { requests: 3, cost_idr_micro: Micros::rupiah(9), ..Usage::default() };
    UsageReport {
        from: now(),
        to: now(),
        time_zone: "Asia/Jakarta".into(),
        total: sums,
        groups: vec![UsageGroup { id: "m".into(), name: text.into(), usage: sums }],
    }
}

pub fn token_answer(port: u16) -> TokenAnswer {
    TokenAnswer {
        access_token: TOKEN.into(),
        token_type: "Bearer".into(),
        expires_in: 7_776_000,
        scope: "account:read keys:read keys:write".into(),
        api_key: KEY.into(),
        api_base: format!("http://127.0.0.1:{port}"),
    }
}

/// One event of every kind.
pub fn live(text: &str) -> Vec<Live> {
    vec![
        Live::Admitted { request: row(REQUEST, RequestState::Running, text) },
        Live::FirstByte {
            request_id: request_id(),
            at: now(),
            input_tokens: Some(12),
            held_idr_micro: Micros::rupiah(4),
        },
        Live::Progress { request_id: request_id(), output_tokens: 7, cost_idr_micro: Micros::rupiah(1) },
        Live::Settled { request: row(REQUEST, RequestState::Ok, text) },
        Live::Refused { request_id: request_id(), key_id: key_id(), at: now(), code: text.into(), model: text.into() },
        Live::KeyState { key: key(text) },
        Live::KeyDeleted { key_id: key_id() },
        Live::Balance { balance: balance() },
        Live::PaymentState { order_id: OrderId::new(now()), state: OrderState::Credited, amount_idr: 50_000 },
        Live::Resync,
    ]
}

/// A model's answer as our server sends it: `Halo dunia 🙂`, then the receipt.
pub fn answer_stream() -> String {
    let receipt = serde_json::to_string(&stream_receipt()).unwrap();
    [
        r#"event: message_start
data: {"type":"message_start","message":{"id":"msg_1","model":"m","usage":{"input_tokens":1200,"cache_read_input_tokens":4,"output_tokens":1}}}"#,
        r#"event: content_block_start
data: {"type":"content_block_start","index":0,"content_block":{"type":"text","text":""}}"#,
        "event: ping\ndata: {\"type\": \"ping\"}",
        r#"event: content_block_delta
data: {"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"Halo "}}"#,
        r#"event: content_block_delta
data: {"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"dunia 🙂"}}"#,
        "event: content_block_stop\ndata: {\"type\":\"content_block_stop\",\"index\":0}",
        r#"event: message_delta
data: {"type":"message_delta","delta":{"stop_reason":"end_turn"},"usage":{"output_tokens":312}}"#,
        "event: message_stop\ndata: {\"type\":\"message_stop\"}",
        &format!("event: blance_receipt\ndata: {receipt}"),
        "",
    ]
    .join("\n\n")
}
