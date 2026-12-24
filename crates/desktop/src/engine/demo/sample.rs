//! The account and the conversations of the demo. All amounts add up, because the floor is tested with them.

use std::time::Duration;

use blance_common::{Id, Key as KeyRef, Ms, Zone};
use blance_money::Micros;
use blance_shapes::{
    CapPeriod, Endpoint, Floor, FloorCredit, FloorDay, FloorKey, FloorSpend, Key, KeyKind, KeyState, ModelCard, Price,
    RequestRow, RequestState,
};

use super::answers;
use crate::engine::Start;
use crate::model::{
    Answer, Conversation, ConversationId, Draft, End, FileRef, Message, MessageId, Place, Preset, PresetId, Receipt,
    Said, Settings, day_of,
};

/// What is left in the demo's account.
pub const BALANCE: Micros = Micros::rupiah(202_268);
/// Held by requests of other programs, which run as long as the demo.
pub const HELD: Micros = Micros::rupiah(2_880);
/// How many those are.
pub const RUNNING: u32 = 3;

/// Wednesday 23 December 2026, 16:54 in Jakarta: the moment every picture shows.
pub fn moment() -> Ms {
    Ms::parse("2026-12-23T09:54:26Z").unwrap_or(Ms::new(0))
}

const DAY: Duration = Duration::from_secs(86_400);

struct Row {
    id: &'static str,
    name: &'static str,
    kind: KeyKind,
    prefix: &'static str,
    last4: &'static str,
    cap: i64,
    period: CapPeriod,
    state: KeyState,
    /// Rupiah on each of the seven days, today last.
    days: [i64; 7],
    /// Spent in the present period of the cap.
    spent: i64,
}

const KEYS: [Row; 6] = [
    Row {
        id: "key_Prod7Kq2mZ0aBcDe",
        name: "production-backend",
        kind: KeyKind::Normal,
        prefix: "sk-blc-7Kq2",
        last4: "ZxmK",
        cap: 407_500,
        period: CapPeriod::Month,
        state: KeyState::Working,
        days: [15_460, 17_900, 6_400, 5_100, 16_320, 21_000, 19_340],
        spent: 297_964,
    },
    Row {
        id: "key_Batch4Rw8xN1vTyU",
        name: "batch-import",
        kind: KeyKind::Normal,
        prefix: "sk-blc-08Ta",
        last4: "q7Lw",
        cap: 48_900,
        period: CapPeriod::Total,
        state: KeyState::AtCap,
        days: [0, 0, 0, 0, 20_450, 28_450, 0],
        spent: 48_900,
    },
    Row {
        id: "key_Stage9Lp3cQ6hJkM",
        name: "staging",
        kind: KeyKind::Normal,
        prefix: "sk-blc-kq4C",
        last4: "R2pd",
        cap: 32_600,
        period: CapPeriod::Month,
        state: KeyState::NearCap,
        days: [2_100, 1_200, 0, 0, 2_343, 4_600, 5_000],
        spent: 28_851,
    },
    Row {
        id: "key_Mobil2Df5gS7wEzX",
        name: "mobile-app-test",
        kind: KeyKind::Normal,
        prefix: "sk-blc-LIhi",
        last4: "m0Vb",
        cap: 8_150,
        period: CapPeriod::Total,
        state: KeyState::Paused,
        days: [2_641, 0, 1_500, 0, 0, 0, 0],
        spent: 7_759,
    },
    Row {
        id: "key_Rina1Desk6tUvWxY",
        name: "rina-laptop",
        kind: KeyKind::Device,
        prefix: "sk-blc-3Rn8",
        last4: "h5Tz",
        cap: 50_000,
        period: CapPeriod::Month,
        state: KeyState::Working,
        days: [0, 1_900, 2_300, 0, 3_100, 2_400, 2_700],
        spent: 22_800,
    },
    Row {
        id: "key_Anal8Yb4nH0oPqRs",
        name: "analytics-worker",
        kind: KeyKind::Normal,
        prefix: "sk-blc-KNGg",
        last4: "c2Vx",
        cap: 163_000,
        period: CapPeriod::Month,
        state: KeyState::Unused,
        days: [0; 7],
        spent: 0,
    },
];

fn key_id(text: &str) -> Id<KeyRef> {
    text.parse().unwrap_or_else(|_| Id::random())
}

/// The key this app spends with.
pub fn own_key() -> Id<KeyRef> {
    key_id("key_Rina1Desk6tUvWxY")
}

/// One key from its parts.
pub(super) fn key(
    id: &str,
    (name, kind, tile): (&str, KeyKind, u32),
    (prefix, last4): (&str, &str),
    (cap, period, spent): (Micros, CapPeriod, Micros),
    state: KeyState,
    now: Ms,
) -> Key {
    Key {
        id: key_id(id),
        name: name.to_owned(),
        kind,
        tile,
        prefix: prefix.to_owned(),
        last4: last4.to_owned(),
        state,
        cap_idr_micro: cap,
        cap_period: period,
        spent_idr_micro: spent,
        held_idr_micro: Micros::ZERO,
        left_idr_micro: cap.minus_or_zero(spent),
        period_started_at: now.minus(DAY * 22),
        period_ends_at: (period != CapPeriod::Total).then(|| now.plus(DAY * 8)),
        models: None,
        addresses: None,
        expires_at: None,
        last_used_at: spent.is_positive().then(|| now.minus(Duration::from_secs(40))),
        created_at: now.minus(DAY * 40),
        made_by: None,
        version: 1,
    }
}

/// The keys of the account.
pub fn keys(now: Ms) -> Vec<Key> {
    KEYS.iter()
        .zip(0u32..)
        .map(|(r, tile)| {
            let amounts = (Micros::rupiah(r.cap), r.period, Micros::rupiah(r.spent));
            key(r.id, (r.name, r.kind, tile), (r.prefix, r.last4), amounts, r.state, now)
        })
        .collect()
}

/// The floor at the moment of the pictures.
pub fn floor() -> Floor {
    floor_with(BALANCE, HELD, RUNNING)
}

/// The floor with another balance. What the demo itself spends is only taken off the gold.
pub(super) fn floor_with(balance: Micros, held: Micros, running: u32) -> Floor {
    let now = moment();
    let zone = Zone::jakarta();
    let start = zone.day_start_plus(now, -6);
    let days: Vec<FloorDay> = (0..7)
        .map(|n| {
            let at = zone.day_start_plus(now, n - 6);
            let of = |r: &Row| usize::try_from(n).ok().and_then(|n| r.days.get(n)).copied().unwrap_or(0);
            let mut spent: Vec<FloorSpend> = KEYS
                .iter()
                .filter(|r| of(r) > 0)
                .map(|r| FloorSpend { key_id: key_id(r.id), amount_idr_micro: Micros::rupiah(of(r)) })
                .collect();
            spent.sort_by_key(|s| std::cmp::Reverse(s.amount_idr_micro));
            FloorDay { date: day_of(at, &zone).iso(), starts_at: at, spent }
        })
        .collect();
    let spent: Micros = days.iter().flat_map(|d| &d.spent).map(|s| s.amount_idr_micro).sum();
    let credit = Micros::rupiah(300_000);
    let pace = Micros::new(spent.get() / 7);
    Floor {
        start,
        now,
        time_zone: "Asia/Jakarta".to_owned(),
        opening_idr_micro: balance + spent - credit,
        credits: vec![FloorCredit { at: start, amount_idr_micro: credit }],
        before_idr_micro: Micros::ZERO,
        days,
        held_idr_micro: held,
        running_requests: running,
        free_idr_micro: balance.minus_or_zero(held),
        pace_idr_micro: pace,
        lasts_until: Some(now.plus(DAY * u32::try_from(balance.get() / pace.get().max(1)).unwrap_or(0))),
        too_early: false,
        keys: KEYS
            .iter()
            .zip(0u32..)
            .map(|(r, tile)| FloorKey { id: key_id(r.id), name: r.name.to_owned(), tile })
            .collect(),
    }
}

/// The models the demo sells.
pub fn models() -> Vec<ModelCard> {
    let card = |id: &str, name: &str, maker: &str, about: &str, price: (i64, i64), context: u64| ModelCard {
        id: id.to_owned(),
        name: name.to_owned(),
        maker: maker.to_owned(),
        description: about.to_owned(),
        context_tokens: context,
        max_output_tokens: 32_000,
        input: ["text", "image", "pdf"].map(str::to_owned).to_vec(),
        features: vec!["tools".to_owned()],
        endpoints: vec![Endpoint::Messages, Endpoint::Chat],
        price: Price { input_idr_per_mtok: price.0, output_idr_per_mtok: price.1, ..Price::default() },
        retires_at: None,
        available: true,
    };
    let mut all = vec![
        card(
            "claude-sonnet-5-6",
            "Claude Sonnet 5.6",
            "Anthropic",
            "Strong at code and long texts",
            (48_900, 244_500),
            1_000_000,
        ),
        card(
            "claude-opus-5-6",
            "Claude Opus 5.6",
            "Anthropic",
            "For the hardest questions",
            (81_500, 407_500),
            1_000_000,
        ),
        card("claude-haiku-5-5", "Claude Haiku 5.5", "Anthropic", "Quick and cheap", (16_300, 81_500), 200_000),
        card("gpt-5-5", "GPT-5.5", "OpenAI", "Good all round", (28_500, 228_200), 400_000),
        card("gpt-5-mini", "GPT-5 mini", "OpenAI", "Small jobs in large numbers", (4_100, 32_600), 400_000),
    ];
    if let Some(last) = all.last_mut() {
        last.input.pop();
    }
    all
}

/// The last requests of all keys.
pub fn requests(now: Ms) -> Vec<RequestRow> {
    let row = |ago: u64, key: usize, model: &str, (input, output): (u64, u64), cost: i64, ms: i64| {
        let key = KEYS.get(key).unwrap_or(&KEYS[0]);
        let refused = cost == 0;
        RequestRow {
            id: format!("req_Sample{ago:010}").parse().unwrap_or_else(|_| Id::random()),
            at: now.minus(Duration::from_secs(ago)),
            key_id: key_id(key.id),
            key_name: key.name.to_owned(),
            model: model.to_owned(),
            endpoint: Endpoint::Messages,
            streamed: true,
            state: if refused { RequestState::Failed } else { RequestState::Ok },
            http_status: Some(if refused { 402 } else { 200 }),
            error_code: refused.then(|| "api_key_spend_limit_exceeded".to_owned()),
            input_tokens: input,
            cached_tokens: 0,
            output_tokens: output,
            cost_idr_micro: Micros::rupiah(cost),
            held_idr_micro: Micros::ZERO,
            first_token_ms: Some(480),
            total_ms: Some(ms),
            estimated: false,
        }
    };
    vec![
        row(4, 0, "claude-sonnet-5-6", (2_705, 1_313), 453, 13_100),
        row(24, 0, "gpt-5-mini", (7_809, 1_890), 94, 22_000),
        row(45, 2, "claude-haiku-5-5", (1_214, 283), 43, 2_100),
        row(66, 1, "gpt-5-mini", (1_902, 0), 0, 40),
        row(192, 4, "claude-sonnet-5-6", (1_204, 388), 154, 3_100),
        row(420, 0, "claude-sonnet-5-6", (3_310, 902), 382, 9_400),
        row(611, 2, "claude-haiku-5-5", (2_040, 517), 75, 3_000),
    ]
}

/// A receipt with a cost in whole rupiah.
pub(super) fn receipt(request: &str, cost: i64, input: u64, output: u64, millis: i64) -> Receipt {
    Receipt { request: request.to_owned(), cost: Some(Micros::rupiah(cost)), input, output, millis }
}

/// Everything the demo's disk knows.
pub(super) fn start(now: Ms) -> Start {
    let mut conversations = conversations(now);
    // Like the real start: only the heads. The messages come when a conversation is opened.
    for c in &mut conversations {
        c.unload();
    }
    let half = Draft { text: "Compare it with a queue inside the database".to_owned(), ..Draft::default() };
    Start {
        settings: Settings { model: Some("claude-sonnet-5-6".to_owned()), ..Settings::default() },
        presets: presets(),
        conversations,
        drafts: vec![(Place::Conversation(ConversationId::new("retry")), half)],
        folder: ("~/.local/share/blance".to_owned(), 114_000_000),
        crash: None,
        no_keychain: false,
    }
}

/// The saved presets.
pub fn presets() -> Vec<Preset> {
    let preset = |id: &str, name: &str, model: &str, instructions: &str, longest| Preset {
        id: PresetId::new(id),
        name: name.to_owned(),
        model: Some(model.to_owned()),
        instructions: instructions.to_owned(),
        longest,
        files: Vec::new(),
    };
    vec![
        preset(
            "review",
            "Code review",
            "claude-sonnet-5-6",
            "You review code. Name the most serious problem first.",
            None,
        ),
        preset(
            "translate",
            "Terjemahan",
            "claude-haiku-5-5",
            "Translate between Indonesian and English. Keep names.",
            Some(4_000),
        ),
        preset("mail", "Short mails", "gpt-5-mini", "Write mails of at most five sentences.", Some(600)),
    ]
}

/// The conversations with all messages.
pub fn conversations(now: Ms) -> Vec<Conversation> {
    let ago = |minutes: u64| now.minus(Duration::from_secs(minutes * 60));
    let spec = FileRef {
        name: "webhook-spec.pdf".to_owned(),
        sha256: "demo-spec".to_owned(),
        bytes: 312_400,
        mime: "application/pdf".to_owned(),
    };
    let mut retry = build(
        "retry",
        "Retry policy for webhooks",
        ago(3),
        &[
            (answers::RETRY_QUESTION, answers::RETRY, (4_120, 1_042)),
            (answers::DEAD_QUESTION, answers::DEAD, (5_310, 318)),
        ],
    );
    retry.pinned = true;
    let mut messages = retry.messages().to_vec();
    if let Some(Said::Question { files, .. }) = messages.first_mut().map(|m| &mut m.said) {
        files.push(spec);
    }
    // The first answer was asked for twice; the older one is still there.
    if let Some(first) = messages.get(1).cloned() {
        let older = Message {
            id: MessageId::new("retry-older"),
            at: ago(19),
            said: Said::Answer(Answer::from_history(
                "claude-haiku-5-5",
                "Retry five times with a growing pause, then stop and tell somebody.\n",
                End::Finished,
                Some(receipt("req_SampleOlder00001", 68, 4_120, 14, 1_900)),
            )),
            ..first
        };
        messages.insert(1, older);
    }
    retry.load(messages);
    retry.cost = cost_of(&retry);

    let mut all = vec![
        retry,
        build(
            "lease",
            "Terjemahan kontrak sewa",
            ago(26),
            &[(
                "Terjemahkan pasal 4 ke bahasa Inggris, dengan gaya hukum yang biasa.",
                "**Article 4. Payment**\n\nThe Lessee shall pay the rent in advance, no later than the *fifth* day of each month, \
                 by transfer to the account named by the Lessor in writing.\n\nI kept \u{201c}Penyewa\u{201d} as *Lessee* and \
                 \u{201c}Pemberi Sewa\u{201d} as *Lessor*, as in your first three articles.\n",
                (2_204, 612),
            )],
        ),
        build(
            "cohort",
            "SQL: monthly cohort table",
            ago(172),
            &[("How do I get a monthly cohort table in SQL?", answers::RETRY, (980, 402))],
        ),
        build(
            "lifetimes",
            "Rust lifetimes, explained",
            ago(314),
            &[("Explain lifetimes with one small example.", answers::DEAD, (1_310, 690))],
        ),
        build(
            "notes",
            "Draft: release notes 2.4",
            ago(60 * 30),
            &[("Turn this list into release notes.", answers::DEAD, (890, 155))],
        ),
        build(
            "tax",
            "PPN untuk jasa digital",
            ago(60 * 53),
            &[("Kapan PPN dikenakan untuk jasa digital?", answers::DEAD, (610, 410))],
        ),
        build(
            "invoice",
            "Invoice wording",
            ago(60 * 24 * 5),
            &[(
                "A polite line for a late invoice?",
                "\u{201c}This invoice was due on 12 December. Could you tell us when we can expect it?\u{201d}\n",
                (18, 0),
            )],
        ),
        build(
            "names",
            "Names for the billing service",
            ago(60 * 24 * 12),
            &[("Ten names for a billing service, please.", answers::DEAD, (120, 96))],
        ),
    ];
    // One was cut off when the app closed, so that this moment can be seen as well.
    if let Some(tax) = all.iter_mut().find(|c| c.id.as_str() == "tax") {
        let mut messages = tax.messages().to_vec();
        if let Some(last) = messages.last_mut() {
            let text = "PPN dikenakan ketika jasa **dimanfaatkan di dalam daerah pabean**, juga bila penyedianya";
            let receipt = receipt("req_SampleCut0000001", 212, 610, 96, 4_000);
            last.said = Said::Answer(Answer::from_history("claude-sonnet-5-6", text, End::CutOff, Some(receipt)));
        }
        tax.load(messages);
        tax.cost = cost_of(tax);
    }
    all
}

/// A conversation from long ago, only its head.
pub(super) fn old(n: usize, now: Ms) -> Conversation {
    let at = now.minus(Duration::from_secs(3_600 * (n as u64 + 400)));
    let id = ConversationId::new(format!("old-{n:05}"));
    let mut out =
        Conversation::new(id, format!("Question number {n} about something"), "claude-haiku-5-5".to_owned(), at);
    out.cost = Micros::rupiah(40 + (n as i64 * 37) % 900);
    out.unload();
    out
}

/// One conversation from questions, answers and tokens. The cost follows from the price of the first model.
fn build(id: &str, title: &str, at: Ms, turns: &[(&str, &str, (u64, u64))]) -> Conversation {
    let model = "claude-sonnet-5-6";
    let price = models().first().map(|m| m.price).unwrap_or_default();
    let mut out = Conversation::new(ConversationId::new(id), title.to_owned(), model.to_owned(), at);
    let mut parent = None;
    for (n, (question, answer, (input, output))) in turns.iter().enumerate() {
        let (q, a) = (MessageId::new(format!("{id}-q{n}")), MessageId::new(format!("{id}-a{n}")));
        let said = Said::Question { text: (*question).into(), files: Vec::new() };
        out.add(Message { id: q.clone(), parent: parent.take(), at, said });
        let cost =
            Micros::of_tokens(*input, price.input_idr_per_mtok) + Micros::of_tokens(*output, price.output_idr_per_mtok);
        let receipt = Receipt {
            request: format!("req_Sample{:010}", n + 1),
            cost: Some(cost),
            input: *input,
            output: *output,
            millis: 900 + i64::try_from(*output).unwrap_or(0) * 9,
        };
        let said = Said::Answer(Answer::from_history(model, answer, End::Finished, Some(receipt)));
        out.add(Message { id: a.clone(), parent: Some(q), at, said });
        parent = Some(a);
    }
    out.cost = cost_of(&out);
    out
}

fn cost_of(c: &Conversation) -> Micros {
    c.messages().iter().filter_map(|m| m.answer()).filter_map(Answer::cost).sum()
}
