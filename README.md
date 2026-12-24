# BlanceAI

A prepaid shop for AI models. Customers buy credit in rupiah, make API keys, and use them with the programs they already have, in the
format of Anthropic or OpenAI. Every key has a cap that it cannot pass, and no balance can go below zero.

Everything is Rust: one server with the website, the customer console, the operators' console and the model API; a command line, a
desktop app, a Telegram bot, and a tool that runs it all on one small machine.

| Read | For |
|---|---|
| [docs/RUNBOOK.md](docs/RUNBOOK.md) | the owner: from an empty machine to the first paid request, every day, and when something breaks |
| [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) | the programmer: how it is built, and why |
| [docs/MEASUREMENTS.md](docs/MEASUREMENTS.md) | both: how fast it is, how much memory it takes, and how that was measured |
| [.env.example](.env.example) | every setting of the machine |

## Try it here

You need Rust (the version in `rust-toolchain.toml` is loaded by itself) and a C compiler for SQLite and the TLS library.

```bash
cargo xtask try
```

This builds the programs, starts the server with stand-ins for everything outside (models, payment providers, mail), and prints the addresses, a
customer with credit and an API key, and an invitation for the operators' console. Nothing leaves your computer. Ctrl-C ends it and removes its data.

## Test it

```bash
cargo install --locked cargo-nextest cargo-deny     # once
cargo nextest run --workspace                       # everything but the end-to-end tests
cargo xtask e2e                                     # the finished programs together
cargo xtask e2e -E 'test(/^e29/)'                   # some of them
cargo xtask live -E 'test(e40)'                     # deploys on a whole machine with Docker of its own
crates/bench/compare.sh                             # speed against the old gateway; docs/MEASUREMENTS.md
make check                                          # what a pull request is checked for
```

Tests need no internet and no fixed port. Those with a browser use Chromium if it is installed, or the one that `CHROMIUM` names; without it they are skipped. Those of `deploy/` and `blancectl` need Docker.

| `cargo xtask …` | |
|---|---|
| `names` | finds old names for things that have a new one |
| `parity` | lists what the first version could do and no test names yet |
| `young` | lists dependencies that are younger than 7 days |
| `sealed <program>` | fails when a program was built for tests |

The desktop app is a workspace of its own: `cd crates/desktop && cargo run -- --demo`. `cargo xtask desktop` runs it against the real server.

## Where things are

| | |
|---|---|
| `crates/` | all code; the table is in [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md#2-crates) |
| `crates/site/content/` | landing page, terms, privacy policy and the documentation for customers, as Markdown |
| `crates/relay/presets/` | makers and models that the console knows by name |
| `deploy/` | containers, nginx, timers, preparation of the machine, installers |
| `.github/workflows/` | checks, signed image, deploy, programs for customers |
| `xtask/` | tools for working on the code |

## Rules that do not bend

- `.env`, databases and keys are never committed. The real settings are only on the server.
- No port beyond `127.0.0.1`. No `tailscale funnel`. No image without its digest.
- No key without a cap. No credit without a confirmed payment, a code, or an operator with a note.
- Money is counted in whole numbers.
- A customer's prompts and answers are neither stored nor logged.
