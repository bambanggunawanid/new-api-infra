# How it is built, and why

For the next programmer. What an owner does is in `docs/RUNBOOK.md`; how to build and test is in `README.md`.

One Rust server sells access to AI models in rupiah. Customers pay first, make API keys, and send requests in the format of
Anthropic or OpenAI. Neither a balance nor a key may ever go below zero. The order of importance, when two aims
disagree: no money error, no leaked secret, true sentences, no failed request during a deploy, little added delay, flat
memory, a good-looking page.

## 1. The way of a request

```
client ─► Cloudflare ─► tunnel ─► edge-proxy (nginx) ─► core (blance-server) ─► model maker
                                  door :80   API          :8080  public
                                  door :8080 website
owner  ─► tailnet ─► tailscale serve :8443 ─► 127.0.0.1:8082 ─► ops-proxy (nginx) ─► core :9090 operators
bot (blance-bot) ───────────────────────────────────────────────────────────────► core :9091 internal
                                                          core ─► SQLite, one file
```

nginx is the only proxy, never Traefik. No port of the machine is open to the internet. cloudflared and Tailscale only dial out, and the one published port is
`127.0.0.1:8082`. Every container has a fixed address, and each listener of the server accepts one neighbour only:

| Listener | Accepts | Everybody else |
|---|---|---|
| `:8080` public: website, model API, `/api/v1`, `/oauth`, payment callbacks | edge-proxy; the `Host` must fit the door | 421 |
| `:9090` operators' console, `/readyz`, `/metrics` | ops-proxy; the last two only from the container itself | 403 |
| `:9091` for the Telegram bot | the bot, with its password | 404 |

What a request says about itself (address, country, tailnet login) counts only when that neighbour wrote it. nginx empties
the same headers when they come from outside.

## 2. Crates

Packages are called `blance-<name>` and lie in `crates/<name>`. Dependencies point downwards only.

| Layer | Crate | Holds |
|---|---|---|
| no input or output | `common` | clock, Jakarta calendar, ids, `Secret`, settings reader, `Network`, jobs, stop token |
| | `money` | `Micros`, prices, cost, `grant`, amounts as text |
| | `vault` | seals and opens secrets, keyed hashes |
| | `shapes` | types of the account API, live events, receipts, **the one list of error codes** |
| | `wire` | both model formats: scanner, reader of streams, usage, conversions |
| | `tiles`, `markdown` | the tile pictures; Markdown to safe HTML |
| data | `store` | SQLite: one writer, readers, migrations, ledger, catalogue, settings, outbox, leases, live events |
| rules | `accounts` | passwords, sessions, keys, devices, operators, audit, stops, mail, import, privacy |
| | `relay` | the model API: admission, choice of maker, streaming, settlement |
| | `pay` | orders, Tripay, Duitku, OxaPay, top-up codes, comparison with the providers |
| | `views` | read-only questions behind the pages |
| pages and doors | `ui` | templates, layouts, styles, fonts, scripts, security headers |
| | `web`, `site`, `ops`, `api` | customer console; landing page, docs and terms; operators' console; account API and sign-in for programs |
| programs | `server` | `blance-server`: puts everything together, binds the listeners, runs jobs and host commands |
| | `bot`, `cli`, `desktop` | `blance-bot`, `blance`, `blance-desktop`; all on `client` |
| | `ctl` | `blancectl`: deploy, way back, backup, restore, checks, watch |
| tests | `testkit`, `e2e`, `bench` | stand-ins for everything outside, the finished programs together, load |

- **There is no shared application state.** Each crate has its own handle and builds its own router
  (`relay::routes(Arc<Relay>)`). Only `server` binds ports. The place where a new router is joined is
  `crates/server/src/house.rs`.
- `testkit` never uses `relay`, `pay`, `web`, `ops`, `api` or `server`: a stand-in must not share a mistake with what it checks.
- `desktop` is a workspace of its own, with its own lock file, because it needs a newer Rust and a graphics library.
- `ctl` never opens the database. It asks commands of the server, so only one program knows the tables.
- **The programs are Rust, but not all that is compiled into them.** AWS-LC (TLS, C and assembler) is in every program, SQLite and jemalloc
  (C) are in the server, zstd (C) is in `blancectl`. The desktop app also uses the graphics and font libraries of the system. nginx,
  cloudflared and Litestream are programs of others in their own containers.

## 3. Money

**Unit.** An integer count of micro-rupiah, `Micros(i64)`: Rp 1 is 1.000.000. A price is rupiah per million tokens, which is
the same number as micro-rupiah per token. So a cost is `tokens × price`: no rounding, no floating point. Rounding happens
only when a number is shown. There is no exchange rate in the running system; the price helper turns dollars into rupiah once,
when an operator saves a price.

**A request reserves the most it can cost, then pays what it did cost.**

1. *Reserve*, before anything is sent: `input bound × dearest input price + answer limit × output price`. The bound comes from
   the bytes of the request. The server always sends an answer limit, the one that was reserved. `blance_money::grant` decides
   how much a key and a balance allow, and lowers a long limit when little money is left.
2. *Resize*, when the maker reports the real input: the hold shrinks, or grows if there is room.
3. *Settle*, however the request ends: the hold goes, the real cost is charged, the row and the hourly totals are written.
   It runs exactly once, because only one caller can delete the hold.

The charge is never more than the hold. What a wrong estimate left over is our loss (`requests.absorbed`), shown to the operator,
and the account is counted exactly by the maker from then on.

**The settlement is queued before the last piece of the answer goes out**, so the next request of the same customer always
sees it. If our server dies, a job releases the holds of the dead server; the customer pays nothing for those requests.

**The ledger only grows.** Every change of a balance that is not usage is one row, and `UNIQUE (kind, ref)` makes a source
count once: an order number, a code, the number of a form. A payment and its credit are one transaction. Money that arrives
twice, late or after a cancel therefore cannot count twice and cannot get lost.

**The books are checked** every night, by `blance-server doctor`, and after every step of the property tests
(`store::ledger::check`): balance ≥ 0, held ≤ balance, holds equal their sums, balance equals ledger minus usage, no cost above
its hold, no hold without a running request.

## 4. The database

SQLite, one file, compiled in. The reasons: one machine, one writer is enough by a wide margin, a backup is one file, and there
is no second service that can fail. The price is that everything runs on one machine.

- All writes go through one thread (`Store::write`). It collects what waits into one commit, and each caller runs in its own
  savepoint, so one mistake takes back only itself.
- Every commit is synchronised to the disk. No answer, event or call to a provider happens before the commit has returned.
- Reads use up to 8 read-only connections on the blocking pool.
- SQL lives in the crate that owns the feature. Money moves only through `store::ledger`, whose functions take the open
  transaction.
- Two servers share the file during a deploy. So the database is the only authority for money, keys, stops and jobs. What a server
  keeps in memory (settings, catalogue) is at most a second old and is never used to decide about money.
- SQLite must be 3.51.3 or newer: older ones can lose data when two programs share a file. A test looks.

**Migrations** (`crates/store/migrations`) run at the start of a server. Each says which program version can still work with the result. A
migration only adds; removing comes one release later. That is what makes a rollback possible.

## 5. The model API

- Anthropic's Messages format is forwarded byte for byte. The scanner finds the few fields it must read or replace and
  leaves the rest alone. OpenAI's formats stand beside it. Only Chat for Claude models and Messages for OpenAI models are
  converted; every other mix is refused with the address that works.
- What cannot be bounded in cost, or could reach stored things of others, is refused with the name of the field. Tool types are a
  list of what is allowed.
- Each piece of a stream goes out as it arrives; a copy is read for the usage.
- **Silence is broken by us.** Cloudflare cuts a request without a byte after about two minutes. After 90 s without a status the server
  sends 200 and then a sign of life every 15 s, also for answers that are not streamed (spaces before the JSON).
- The server never sends 502, 504 or 520 to 527, because Cloudflare replaces them with its own page.
- One more attempt goes to another route only when the maker took nothing and the customer has seen nothing.
- **One customer cannot switch a maker off for everybody.** A 401 or 403 from a maker is checked with a probe first. Problems of our own
  account there pause the maker and reach the operator, not the customer.
- Customers see neither the maker's request number nor anything about our organisation there.

A maker serves customers only when its approval for resale is recorded, and only for the countries on its list. The owner's own
accounts (`users.internal`) skip the approval, never the countries.

## 6. Who may do what

- Customers and operators are different tables, cookies, listeners and pages.
- **Secrets are sealed** (XChaCha20-Poly1305) with data keys, and those with the master key from `.env`. The place of a value (table, column,
  row, owner) is part of the seal, so a value copied to another row does not open. The master key is never in a backup.
- API keys are found by a keyed hash and are sealed besides, so that a customer can show a key again.
- `/api/v1` takes only tokens for programs, never a cookie or an API key. A token can never widen spending beyond the amount that was
  approved in the browser.
- Every POST needs a form token and our own origin; the exceptions are one constant list, and a test walks all routes.
- Every page escapes everything. There are no inline scripts or styles; the headers forbid them.
- Operators need a second factor. Dangerous actions ask for a fresh code, show before and after, and refuse when the state has
  changed since the page was opened. Each writes a row into `audit_log`, whose rows are chained by a hash.
- Sign-in, sign-up and reset never tell whether somebody has an account.

## 7. Two servers at once

`core-blue` and `core-green` are the same image. A deploy starts the idle one, checks it, lets nginx switch, watches for five minutes, and
only then stops the old one. What makes that safe:

- **A lease `active`** says which server runs the jobs (mail, payments, alerts, clean-up). `blancectl` moves it with the traffic; if its
  holder dies, the other takes it. No job runs on two servers.
- Each server has a random name and renews its own lease every 5 s. Another server declares it dead only after watching the
  same value for 45 s on its own clock.
- A server that is told to stop goes on until its answers are done, at most 15 minutes. `blancectl` tells it only when no nginx worker from
  before the switch is left, because such a worker may send it one more request.
- Live streams close at the switch and connect again. Between two servers, balances and key states are compared once a second.
- Styles and scripts carry a hash in their name. A server that does not know a hash gives its own current file.
- A server is killed, never paused: a paused one can hold the write lock.

`blancectl` is a state machine without input or output (`crates/ctl/src/deploy/drive.rs` and `machine.rs`) and a thin layer that acts. The state is
saved before each step, so an interrupted deploy ends in one of two good places.

## 8. Backup and restore

`VACUUM INTO` makes a whole copy while the server runs. The server checks the books of the copy, then it is packed and sealed to the
owner's public key with `age`. The private key is not on the machine. A continuous copy to a bucket (Litestream) is optional and is not
sealed by us. Litestream makes whatever database it finds the newest state of the bucket, so `blancectl` starts it only for an empty bucket,
or for one that a note on this machine (`litestream/buckets`) names as the copy of this database. A restore writes that note.

A restore signs everybody out, switches off every operator but one, and stops all selling until an owner lifts it. **The journal**
(`/journal/closed.jsonl`) is a file outside of the database with one line for each key, account, operator, code or stop that was closed.
A restore replays it, so a key that was deleted after the backup does not come back to life.

## 9. Settings

Two places and no third. `/opt/blance/.env` holds what a machine needs: addresses, secrets, payment and mail accounts, versions. Only `blancectl`
reads it, and it gives the server and the bot files with only their names. Everything that an owner changes while selling
(prices, limits, packs, sign-up, texts) is in the database and changes in the console within a second.

The server checks all settings at start, names every problem at once, and does not start with a wrong one.

## 10. Rules for a change

- `unsafe` is forbidden. In code that serves people, `unwrap`, `expect`, `panic` and `print` are errors of the build.
- Everything has a limit: queues, bodies, caches, time, retries.
- Time comes from `blance_common::Clock`. Tests move it; no test sleeps.
- A library error is an enum. What a person sees has a code from `shapes`, one plain sentence, and what to do next. Detail goes to
  the log, and the log holds no key, prompt, answer, name or address.
- One thing has one name. `cargo xtask names` finds the names that lost.
- A fault gets a test that fails first.
- A new dependency needs a reason beside it in the root `Cargo.toml`, a licence from `deny.toml`, and an age of 7 days.
- `// PAR-123` marks a behaviour that the first version of the service had and customers may rely on; `xtask/parity.txt` is the list, and
  `cargo xtask parity` says which have no test. The first version itself (a Go gateway and a Python payment service) is only in the
  history of git, before the commit "Remove the old gateway, its payment service, consoles, website and scripts".
- Remarks such as `35-security.md 2` or `E42` name chapters and proofs of the plan that this was built from. The plan is not in the
  repository. Where a remark is not clear without it, the code and its test count.

**Where to begin**

| To change | Look at |
|---|---|
| what a request costs or may cost | `crates/money`, then `crates/store/src/ledger` |
| a field of a model format | `crates/wire`, then `crates/relay` |
| a new model or maker | `crates/relay/presets/*.toml`; everything else is done in the console |
| a payment provider | `crates/pay`, one adapter per provider; the order rules do not change |
| a page | `crates/web`, `crates/site` or `crates/ops` with their `templates/`; parts in `crates/ui` |
| an error text | `crates/shapes`, the list of codes; the docs page is made from it |
| nginx, containers, timers | `deploy/`, then `deploy/check.sh` and `deploy/test/edge.sh` |
| a step of the deploy | `crates/ctl/src/deploy` |
