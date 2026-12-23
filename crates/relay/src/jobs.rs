//! Work that the model API wants done regularly (80-server.md 2).

use std::sync::Arc;
use std::time::Duration;

use blance_common::{Job, Ms, Schedule};
use blance_shapes::Notice;
use blance_store::StoreError;
use blance_store::jobs::minute;
use blance_store::ledger::open_holds;
use blance_store::names::ProviderState;
use http::{HeaderMap, Method};

use crate::headers::{self, Extra};
use crate::presets;
use crate::provider::{Pieces, check_options};
use crate::relay::Relay;
use crate::route::Way;

const MINUTE: Schedule = Schedule::Every(Duration::from_secs(60));
/// A provider that got nothing for this long is asked something, so that its connections stay awake.
const QUIET: Duration = Duration::from_secs(50);

impl Relay {
    /// The jobs of the model API.
    pub fn jobs(self: &Arc<Self>) -> Vec<Job> {
        let relay = |work: fn(Arc<Self>, Ms) -> futures_util::future::BoxFuture<'static, Result<(), String>>| {
            let relay = self.clone();
            move |now| work(relay.clone(), now)
        };
        vec![
            Job::everywhere("provider_lines", MINUTE, relay(|relay, now| Box::pin(relay.keep_lines(now)))),
            Job::everywhere("forgotten_holds", MINUTE, relay(|relay, now| Box::pin(relay.close_forgotten(now)))),
            Job::everywhere("speed", MINUTE, relay(|relay, now| Box::pin(relay.write_speed(now)))),
            Job::active("provider_keys", MINUTE, relay(|relay, _| Box::pin(async move { relay.try_failed().await }))),
            Job::active("end_users", MINUTE, relay(|relay, now| Box::pin(relay.keep_profiles(now)))),
            Job::active(
                "model_refresh",
                Schedule::DailyWib { hour: 4, minute: 0 },
                relay(|relay, now| Box::pin(relay.refresh_models(now))),
            ),
        ]
    }

    /// Opens connections to new providers, closes those to old ones, and asks quiet ones something cheap: the next customer
    /// must not pay for a handshake across the ocean.
    async fn keep_lines(self: Arc<Self>, now: Ms) -> Result<(), String> {
        let catalogue = self.store.catalogue();
        self.providers.refresh(&catalogue);
        self.guests.sweep(now);
        for provider in catalogue.providers.iter().filter(|p| p.state == ProviderState::On) {
            if let Err(why) = check_options(&provider.options) {
                tracing::warn!(provider = provider.name, why, "the options of a provider do not count");
            }
        }
        for upstream in self.providers.all() {
            let provider = upstream.name.clone();
            let lines = f64::from(u32::try_from(upstream.connections()).unwrap_or(u32::MAX));
            metrics::gauge!("upstream_connections", "provider" => provider.clone()).set(lines);
            metrics::counter!("upstream_dials_total", "provider" => provider).absolute(upstream.dials());
            let hello = catalogue
                .provider(upstream.id)
                .filter(|provider| provider.state == ProviderState::On)
                .and_then(|provider| presets::provider(&provider.preset)?.hello.as_deref());
            let Some(hello) = hello.filter(|_| upstream.quiet_for() >= QUIET) else { continue };
            let extra = Extra { version: None, count_thinking: false, profile: None };
            let head = headers::outgoing(&HeaderMap::new(), Way::Native, upstream.wire(), &extra);
            let scheme = if upstream.target.is_https { "https" } else { "http" };
            let url = format!("{scheme}://{}{hello}", upstream.target.authority());
            // It needs no key. What it answers does not matter, only that the connection works.
            let _ = self.ask(&upstream, (Method::HEAD, &url), head, None, Pieces::default()).await;
        }
        Ok(())
    }

    /// A hold that belongs to no running request must never happen. If it does, the credit comes back.
    async fn close_forgotten(self: Arc<Self>, now: Ms) -> Result<(), String> {
        let (open, oldest) = self.store.read(open_holds).await.map_err(|error| error.to_string())?;
        metrics::gauge!("holds_open").set(f64::from(u32::try_from(open).unwrap_or(u32::MAX)));
        metrics::gauge!("holds_oldest_seconds").set(oldest.map_or(0.0, |oldest| now.since(oldest).as_secs_f64()));
        let running = self.running.rows();
        let closed = self.store.release_forgotten(running).await.map_err(|error| error.to_string())?;
        if closed.is_empty() { Ok(()) } else { Err(format!("{} holds belonged to no request", closed.len())) }
    }

    /// Keeps the numbers of the last minute for the operators' charts.
    async fn write_speed(self: Arc<Self>, now: Ms) -> Result<(), String> {
        let speed = self.numbers.close_minute();
        let number = |value: u64| i64::try_from(value).unwrap_or(i64::MAX);
        let mut rows: Vec<(String, i64)> = Vec::new();
        for (name, value) in [("core_p50_us", speed.own_p50), ("core_p95_us", speed.own_p95)] {
            rows.extend(value.map(|value| (name.to_owned(), number(value))));
        }
        for (provider, value) in &speed.first_byte_p95 {
            rows.push((format!("first_byte_p95_ms:{}", provider.0), number(value.div_ceil(1_000))));
        }
        if rows.is_empty() {
            return Ok(());
        }
        let written = self.store.write(move |tx| {
            let rows: Vec<(&str, i64)> = rows.iter().map(|(name, value)| (name.as_str(), *value)).collect();
            // The minute that has just ended.
            minute(tx, now.minus(Duration::from_secs(60)), &rows)
        });
        written.await.map_err(|error| error.to_string())
    }

    /// Compares the catalogue with what each provider offers now: takes over the day a model retires, and tells the operators
    /// about models that are gone.
    async fn refresh_models(self: Arc<Self>, now: Ms) -> Result<(), String> {
        let catalogue = self.store.catalogue();
        let mut problems = Vec::new();
        for provider in catalogue.providers.iter().filter(|p| p.state == ProviderState::On) {
            let offered = match self.remote_models(provider.id).await {
                Ok(offered) => offered,
                Err(error) => {
                    problems.push(format!("{}: {error}", provider.name));
                    continue;
                }
            };
            for model in &catalogue.models {
                let mut routes = model.routes.iter().filter(|r| r.enabled && r.provider == provider.id);
                let Some(route) = routes.next() else { continue };
                let Some(found) = offered.iter().find(|m| m.id == route.upstream_model) else {
                    let what = format!("{} does not list the model {} any more.", provider.name, route.upstream_model);
                    let dedupe = format!("gone:{}:{}", route.id, now.get() / 604_800_000);
                    self.tell_operators(Notice::Oddity { what }, dedupe);
                    continue;
                };
                if let Some(at) = found.retires_at.filter(|at| Some(*at) != model.retires_at) {
                    let id = model.id;
                    let written = self.store.write(move |tx| {
                        let sql = "UPDATE models SET retires_at = ?2, updated_at = ?3 WHERE id = ?1";
                        tx.prepare_cached(sql)?.execute((id, at, tx.now()))?;
                        Ok::<_, StoreError>(())
                    });
                    written.await.map_err(|error| error.to_string())?;
                }
            }
        }
        if problems.is_empty() { Ok(()) } else { Err(problems.join("; ")) }
    }
}
