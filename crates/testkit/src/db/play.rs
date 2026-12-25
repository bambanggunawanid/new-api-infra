//! Many requests at given times: they are reserved and settled by the ledger as in the service, only faster.

use blance_common::{Id, Key, KeyId, Ms, Req, UserId};
use blance_money::{Ask, Micros, Usage};
use blance_shapes::{Code, Endpoint};
use blance_store::ledger::{self, Admission, Ending, Reserve, Settle};
use blance_store::{StoreError, Tx};

use super::{TestDb, TestKey, TestModel};

/// A request of the past. Requests with the same moment go into one transaction.
#[derive(Clone, Debug)]
pub struct Played {
    pub id: Id<Req>,
    pub at: Ms,
    /// Milliseconds until it ended.
    pub lasts: i64,
    /// Milliseconds until the first token. `None`: it never came.
    pub first_byte: Option<i64>,
    pub key: KeyId,
    pub model: TestModel,
    pub usage: Usage,
    /// Reserved before it was sent. At least the cost.
    pub hold: Micros,
    pub ending: Ending,
    /// Why it failed.
    pub code: Option<Code>,
}

impl Played {
    /// A streamed answer that went well: `usage` for `cost`, half as much again reserved.
    pub fn ok(at: Ms, key: &TestKey, model: &TestModel, usage: Usage, cost: Micros) -> Self {
        Self {
            id: Id::random(),
            at,
            lasts: 2_000,
            first_byte: Some(400),
            key: key.row,
            model: model.clone(),
            usage,
            hold: Micros::new(cost.get() + cost.get() / 2),
            ending: Ending::Ok,
            code: None,
        }
    }

    fn reserve(&self) -> Reserve {
        Reserve {
            id: self.id,
            key: self.key,
            model: self.model.id,
            provider: self.model.provider,
            price: self.model.price,
            endpoint: Endpoint::Chat,
            streamed: true,
            ask: ask(self.hold, self.usage.output),
            country: None,
            ip: Some("203.0.113.7".to_owned()),
            client: Some("openai-python".to_owned()),
        }
    }

    fn settle(&self, tx: &Tx) -> Result<(), StoreError> {
        let request = tx
            .prepare_cached("SELECT id FROM requests WHERE public_id = ?1")?
            .query_row([self.id], |r| r.get(0).map(blance_common::RequestId))?;
        let status = self.code.map_or(200, |code| code.info().http);
        let settle = Settle {
            usage: self.usage,
            http_status: Some(status),
            error_code: self.code.map(|code| code.as_str().to_owned()),
            stop_reason: (self.ending == Ending::Ok).then(|| "stop".to_owned()),
            first_byte_at: self.first_byte.map(|ms| Ms::new(self.at.get() + ms)),
            core_us: Some(700),
            ..Settle::new(request, self.ending)
        };
        ledger::settle(tx, &settle)?;
        Ok(())
    }
}

/// Holds exactly this much and asks for an answer of a usual length, or of this many tokens when it became longer.
pub(super) fn ask(hold: Micros, output: u64) -> Ask {
    let limit = output.max(4_096);
    let part = Micros::of_tokens(limit, 1);
    Ask { input: hold.minus_or_zero(part), output_rate: 1, asked: limit, floor: limit }
}

/// Requests of one key that were refused with the same code, and the facts of the newest one.
#[derive(Clone, Debug)]
pub struct NewRefusals {
    pub key: Option<KeyId>,
    pub code: Code,
    /// A model id from the catalogue, or empty.
    pub model: String,
    pub at: Vec<Ms>,
    pub tokens: Option<u64>,
    pub limit: Option<u64>,
    pub needed: Option<Micros>,
    pub left: Option<Micros>,
}

impl TestDb {
    /// Runs these requests at their times. The clock moves along and stays at the last end.
    pub async fn play(&self, requests: Vec<Played>) {
        #[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
        enum Step {
            End(usize),
            Start(usize),
        }
        let mut steps: Vec<(Ms, Step)> = Vec::with_capacity(requests.len() * 2);
        for (n, request) in requests.iter().enumerate() {
            steps.push((request.at, Step::Start(n)));
            steps.push((Ms::new(request.at.get() + request.lasts), Step::End(n)));
        }
        steps.sort_unstable();
        let requests = std::sync::Arc::new(requests);
        for moment in steps.chunk_by(|a, b| a.0 == b.0) {
            self.clock.set(moment[0].0);
            let (requests, steps) = (requests.clone(), moment.iter().map(|s| s.1).collect::<Vec<_>>());
            self.write(move |tx| {
                for step in steps {
                    match step {
                        Step::End(n) => requests[n].settle(tx)?,
                        Step::Start(n) => match ledger::reserve(tx, &requests[n].reserve())? {
                            Admission::Reserved(_) => {}
                            Admission::Refused(refusal) => panic!("{:?} was refused: {refusal:?}", requests[n]),
                        },
                    }
                }
                Ok(())
            })
            .await;
        }
    }

    /// Writes down refused requests, one row for each hour, as the server counts them.
    pub async fn refusals(&self, user: UserId, new: NewRefusals) {
        self.write(move |tx| {
            let mut statement = tx.prepare_cached(
                "INSERT INTO refusals (user_id, hour, key_id, code, model, count, first_at, last_at, http_status,
                                       last_request, last_tokens, last_limit, last_needed, last_left)
                 VALUES (?1, ?2, ?3, ?4, ?5, 1, ?6, ?6, ?7, ?8, ?9, ?10, ?11, ?12)
                 ON CONFLICT DO UPDATE SET count = count + 1, last_at = excluded.last_at,
                                           last_request = excluded.last_request",
            )?;
            let stored = |n: Option<u64>| n.and_then(|n| i64::try_from(n).ok());
            for at in &new.at {
                statement.execute(rusqlite::params![
                    user,
                    at.get() - at.get().rem_euclid(3_600_000),
                    new.key.unwrap_or(KeyId(0)),
                    new.code.as_str(),
                    new.model,
                    at,
                    new.code.info().http,
                    Id::<Req>::random(),
                    stored(new.tokens),
                    stored(new.limit),
                    new.needed,
                    new.left,
                ])?;
            }
            Ok(())
        })
        .await;
    }

    /// The row number of a key.
    pub async fn key_row(&self, id: Id<Key>) -> KeyId {
        self.read(move |c| Ok(c.query_row("SELECT id FROM api_keys WHERE public_id = ?1", [id], |r| r.get(0))?)).await
    }
}

/// Random-looking numbers that are the same in every run.
pub(super) struct Dice(u64);

impl Dice {
    pub(super) const fn new(seed: u64) -> Self {
        Self(seed)
    }

    /// A number from 0 up to, but without, `below`.
    pub(super) fn roll(&mut self, below: u64) -> u64 {
        // Splitmix64
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        (z ^ (z >> 31)) % below.max(1)
    }

    /// One of these, as often as its weight says.
    pub(super) fn pick(&mut self, weights: &[u64]) -> usize {
        let mut roll = self.roll(weights.iter().sum());
        for (n, weight) in weights.iter().enumerate() {
            if roll < *weight {
                return n;
            }
            roll -= weight;
        }
        0
    }
}
