use std::collections::HashSet;

use blance_common::{Id, Key as KeyRef, Ms, OrderId, Req};
use blance_money::Micros;

use super::*;

const NOW: Ms = Ms::new(1_798_009_200_000);

fn key_id() -> Id<KeyRef> {
    "key_7Kq2mZ0aBcDeFgHi".parse().unwrap()
}

fn request_id() -> Id<Req> {
    "req_0a1B2c3D4e5F6g7H".parse().unwrap()
}

fn key() -> Key {
    Key {
        id: key_id(),
        name: "my-app".to_owned(),
        kind: KeyKind::Normal,
        tile: 3,
        prefix: "sk-blc-7Kq2".to_owned(),
        last4: "9fWx".to_owned(),
        state: KeyState::NearCap,
        cap_idr_micro: Micros::rupiah(100_000),
        cap_period: CapPeriod::Month,
        spent_idr_micro: Micros::rupiah(81_000),
        held_idr_micro: Micros::rupiah(2_880),
        left_idr_micro: Micros::rupiah(16_120),
        period_started_at: NOW,
        period_ends_at: Some(NOW),
        models: None,
        addresses: Some(vec!["203.0.113.0/24".to_owned()]),
        expires_at: None,
        last_used_at: Some(NOW),
        created_at: NOW,
        made_by: Some(MadeBy { id: "dev_7Kq2mZ0aBcDeFgHi".to_owned(), name: Some("laptop".to_owned()) }),
        version: 4,
    }
}

#[test]
fn every_code_is_unique_complete_and_survives_the_edge() {
    let names: HashSet<&str> = codes::ALL.iter().map(|c| c.as_str()).collect();
    assert_eq!(names.len(), codes::ALL.len());
    for code in codes::ALL {
        let info = code.info();
        assert!(info.code.chars().all(|c| c.is_ascii_lowercase() || c == '_'), "{code}");
        assert!(info.says.ends_with('.') && info.fix.ends_with('.'), "{code}");
        assert!(!info.says.contains('!') && !info.fix.contains('!'), "{code}");
        for http in [code.http(false), code.http(true)] {
            assert!((400..=503).contains(&http) || http == 529, "{code}: {http}");
            assert!(!matches!(http, 502 | 504 | 520..=527), "{code}: Cloudflare would replace {http}");
        }
        assert_eq!(Code::parse(info.code), Some(*code));
    }
    assert_eq!((Code::ProviderBusy.http(true), Code::ProviderBusy.http(false)), (529, 503));
}

#[test]
fn sdks_retry_only_what_can_get_better() {
    for code in codes::ALL {
        let retried_by_sdks = matches!(code.info().http, 408 | 409 | 429 | 500..);
        let error = ApiError::new(*code);
        if code.info().retry == codes::Retry::No {
            assert_eq!(error.should_retry, Some(false), "{code}");
        } else {
            assert!(retried_by_sdks, "{code} says later, but no SDK would try again");
        }
    }
    let wait = ApiError::new(Code::CreditReserved).after(15);
    assert_eq!((wait.retry_after, wait.should_retry), (Some(15), Some(true)));
}

#[test]
fn an_error_body() {
    let mut error = ApiError::with(Code::ConfirmInBrowser, "Raise the cap on the website.").at("cap_idr_micro");
    error.detail.url = Some("https://example.com/app/keys/key_7Kq2mZ0aBcDeFgHi".to_owned());
    insta::assert_json_snapshot!(error.body(Some(request_id())), @r#"
    {
      "error": {
        "code": "confirm_in_browser",
        "message": "Raise the cap on the website.",
        "param": "cap_idr_micro",
        "details": {
          "url": "https://example.com/app/keys/key_7Kq2mZ0aBcDeFgHi"
        }
      },
      "request_id": "req_0a1B2c3D4e5F6g7H"
    }
    "#);
    // A client from last year reads a code it has never heard of.
    let body: ErrorBody =
        serde_json::from_str(r#"{"error":{"code":"new_in_2028","message":"Hello."},"more":1}"#).unwrap();
    assert_eq!(body.error.code, "new_in_2028");
}

#[test]
fn a_key_has_whole_numbers_and_plain_names() {
    insta::assert_json_snapshot!(key(), @r#"
    {
      "id": "key_7Kq2mZ0aBcDeFgHi",
      "name": "my-app",
      "kind": "normal",
      "tile": 3,
      "prefix": "sk-blc-7Kq2",
      "last4": "9fWx",
      "state": "near_cap",
      "cap_idr_micro": 100000000000,
      "cap_period": "month",
      "spent_idr_micro": 81000000000,
      "held_idr_micro": 2880000000,
      "left_idr_micro": 16120000000,
      "period_started_at": "2026-12-23T07:00:00.000Z",
      "period_ends_at": "2026-12-23T07:00:00.000Z",
      "models": null,
      "addresses": [
        "203.0.113.0/24"
      ],
      "expires_at": null,
      "last_used_at": "2026-12-23T07:00:00.000Z",
      "created_at": "2026-12-23T07:00:00.000Z",
      "made_by": {
        "id": "dev_7Kq2mZ0aBcDeFgHi",
        "name": "laptop"
      },
      "version": 4
    }
    "#);
}

#[test]
fn a_change_tells_absent_from_null() {
    let change: KeyChange = serde_json::from_str(r#"{"version":4,"models":null,"cap_idr_micro":5000000}"#).unwrap();
    assert_eq!(change.models, Some(None), "remove the limit");
    assert_eq!(change.expires_at, None, "leave it as it is");
    assert_eq!(change.cap_idr_micro, Some(Micros::rupiah(5)));
    let text = serde_json::to_string(&KeyChange {
        version: 4,
        expires_at: Some(None),
        switch: Some(KeySwitch::Paused),
        ..KeyChange::default()
    })
    .unwrap();
    assert_eq!(text, r#"{"version":4,"switch":"paused","expires_at":null}"#);
    assert_eq!(serde_json::from_str::<KeyChange>(&text).unwrap().expires_at, Some(None));
}

#[test]
fn a_new_key_without_a_cap_is_readable_so_that_it_can_be_refused_politely() {
    let key: NewKey = serde_json::from_str(r#"{"name":"ci"}"#).unwrap();
    assert_eq!((key.cap_idr_micro, key.cap_period), (None, CapPeriod::Total));
    assert!(serde_json::from_str::<NewKey>(r#"{"name":"ci","cap_idr_micro":1.5}"#).is_err());
}

#[test]
fn live_events_carry_their_name_and_facts() {
    let events = [
        Live::Balance { balance: Balance { balance_idr_micro: Micros::rupiah(5), ..Balance::default() } },
        Live::PaymentState {
            order_id: "TU-20261223-7KQ2MZ".parse::<OrderId>().unwrap(),
            state: OrderState::Credited,
            amount_idr: 100_000,
        },
        Live::Progress { request_id: request_id(), output_tokens: 214, cost_idr_micro: Micros::rupiah(185) },
        Live::KeyState { key: key() },
        Live::Resync,
    ];
    for event in events {
        let json = serde_json::to_value(&event).unwrap();
        assert_eq!(json["event"], event.name());
        assert_eq!(serde_json::from_value::<Live>(json).unwrap(), event);
    }
}

#[test]
fn the_floor_adds_up_or_says_by_how_much_not() {
    let mut floor = Floor {
        start: NOW,
        now: NOW,
        time_zone: "Asia/Jakarta".to_owned(),
        opening_idr_micro: Micros::rupiah(100),
        credits: vec![FloorCredit { at: NOW, amount_idr_micro: Micros::rupiah(50) }],
        before_idr_micro: Micros::rupiah(10),
        days: vec![FloorDay {
            date: "2026-12-23".to_owned(),
            starts_at: NOW,
            spent: vec![FloorSpend { key_id: key_id(), amount_idr_micro: Micros::rupiah(40) }],
        }],
        held_idr_micro: Micros::rupiah(5),
        running_requests: 1,
        free_idr_micro: Micros::rupiah(95),
        pace_idr_micro: Micros::rupiah(40),
        lasts_until: None,
        too_early: true,
        keys: vec![FloorKey { id: key_id(), name: "my-app".to_owned(), tile: 0 }],
    };
    assert_eq!(floor.difference(), Micros::ZERO);
    floor.free_idr_micro = Micros::rupiah(94);
    assert_eq!(floor.difference(), Micros::rupiah(1));
}

#[test]
fn scopes_are_a_closed_list() {
    assert_eq!(Scope::parse_list("keys:read account:read keys:read"), Some(vec![Scope::AccountRead, Scope::KeysRead]));
    assert_eq!(Scope::parse_list("account:read keys:reveal"), None); // names-ok: a scope that must never come back
    assert_eq!(serde_json::to_string(&Scope::KeysWrite).unwrap(), "\"keys:write\"");
    assert_eq!(serde_json::to_string(&OAuthCode::AuthorizationPending).unwrap(), "\"authorization_pending\"");
}

#[test]
fn names_for_the_database_read_back() {
    for period in CapPeriod::ALL {
        assert_eq!(CapPeriod::parse(period.as_str()), Some(period));
        assert_eq!(serde_json::to_value(period).unwrap(), period.as_str());
    }
    for state in RequestState::ALL {
        assert_eq!(RequestState::parse(state.as_str()), Some(state));
        assert_eq!(serde_json::to_value(state).unwrap(), state.as_str());
    }
    for state in OrderState::ALL {
        assert_eq!(OrderState::parse(state.as_str()), Some(state));
        assert_eq!(serde_json::to_value(state).unwrap(), state.as_str());
    }
    for endpoint in Endpoint::ALL {
        assert_eq!(Endpoint::parse(endpoint.as_str()), Some(endpoint));
        assert!(endpoint.path().starts_with("/v1/"));
    }
    for kind in NoticeKind::ALL {
        assert_eq!(NoticeKind::parse(kind.as_str()), Some(*kind));
        assert!(kind.valid_hours() > 0);
    }
}

#[test]
fn a_notice_keeps_its_secret_out_of_logs_but_not_out_of_its_mail() {
    let notice = Notice::PasswordReset { link: Private("https://example.com/reset?t=abc".to_owned()), minutes: 30 };
    assert_eq!(format!("{notice:?}"), "PasswordReset { link: [private], minutes: 30 }");
    let json = serde_json::to_string(&notice).unwrap();
    assert_eq!(json, r#"{"kind":"password_reset","link":"https://example.com/reset?t=abc","minutes":30}"#);
    let read: Notice = serde_json::from_str(&json).unwrap();
    assert_eq!((read.kind(), read.kind().sender()), (NoticeKind::PasswordReset, Sender::CustomerMail));
    assert_eq!(serde_json::to_string(&Notice::AccountErased {}).unwrap(), r#"{"kind":"account_erased"}"#);
}

#[test]
fn answers_with_secrets_do_not_print_them() {
    let created = KeyCreated { key: key(), secret: "sk-blc-hunter2".to_owned() };
    let token = TokenAnswer {
        access_token: "blc_at_hunter2".to_owned(),
        token_type: "Bearer".to_owned(),
        expires_in: 1,
        scope: "account:read".to_owned(),
        api_key: "sk-blc-hunter2".to_owned(),
        api_base: "https://api.example.com".to_owned(),
    };
    let start = DeviceStart {
        device_code: "hunter2".to_owned(),
        user_code: "hunter2".to_owned(),
        verification_uri: "https://example.com/device".to_owned(),
        expires_in: 600,
        interval: 5,
    };
    assert!(!format!("{created:?}{token:?}{start:?}").contains("hunter2"));
}

#[test]
fn a_site_of_an_older_server_is_still_understood() {
    let text = r#"{"api_base":"https://api.example.com","site":"https://example.com","name":"X",
        "oauth":{"authorize":"/authorize","token":"/oauth/token","device_code":"/oauth/device/code","revoke":"/oauth/revoke"},
        "clients":{"cli":{"latest":"1.0.0","minimum":"0.9.0"}}}"#;
    let info: SiteInfo = serde_json::from_str(text).unwrap();
    assert_eq!((&info.telegram_bot, &info.downloads), (&None, &None));
    assert_eq!((info.oauth, info.clients.desktop), (OAuthPaths::default(), None));
}
