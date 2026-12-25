# The programs of others against our server

One command:

```bash
crates/e2e/clients/run.sh
```

It installs the four official SDKs (Python and Node.js, Anthropic and OpenAI), Claude Code, Codex, OpenCode, Aider,
Continue, Cline and `llm` into `target/clients` (3 GB), builds our own programs, starts the finished server with a stand-in for the makers of the models, and
lets every one of these programs work with it. Nothing leaves the machine after the installation, no key of anybody is
used, and no home folder is touched: every program gets an empty one.

Whether the releases of this week still work is what the workflow `weekly` asks at GitHub every Sunday. The same here:

```bash
crates/e2e/clients/run.sh --newest
```

When that is green, put the new versions into `package.json` and `requirements.txt` here and into the table "Versions"
of `crates/site/content/docs/sdks.md`; a test compares the three.

Another tool by hand: `crates/e2e/clients/run.sh --serve` starts the server for four minutes, prints its address and a key,
and at the end every request that came. Nobody has tried Zed and VS Code in this way: they have no program for the
terminal. Of Continue and Cline the programs for the terminal are tested, not the extensions for editors.

## What is proven

| File in `../tests/clients` | What it does | Gate |
|---|---|---|
| `wire.rs` | recorded requests of Claude Code and Codex, the money rules, lists, wrong base addresses, browsers | E08, E12, E18 |
| `sdks.rs` | the four SDKs: answers, streams, tools, several turns, long answers, counting, leaving, broken streams, 402 and 429 | E08, E12, E18 |
| `errors.rs` | all 29 documented errors of the model API as each SDK shows them, and how often it asks | E08 |
| `docs.rs` | every block of code on the documentation pages, links, anchors, the files for machines | E35 |
| `setup.rs` | `blance setup` and `--undo` on settings as people have them | E37 |
| `claude.rs`, `codex.rs` | the two tools themselves, set up with our command and by hand | E08, E12, E37 |
| `screen.rs` | the same two with their own screens: the first start, no login, a question, the list of models | E37 |
| `tools.rs` | OpenCode, Aider, Continue and Cline with the blocks of the page and with our command | E35, E37 |

`honest.rs` is behind all of them: a tap stands at both doors of the server and writes down every byte. What a program
sent has to be what the maker got, but for the few changes that `honest.rs` lists, and the answer has to come back unchanged.

Tests that need the programs of others are marked `#[ignore]`, so `cargo xtask e2e` runs the rest without the internet.

## When something is red

- `drivers/` has one small program for each SDK. It reads one question as JSON from each line and answers with a line. You
  can start it by hand: `CLIENT_BASE=http://127.0.0.1:8080 CLIENT_KEY=sk-blc-... target/clients/py/bin/python
  crates/e2e/clients/drivers/anthropic_sdk.py`, then `{"do": "models"}`.
- "nobody sent this" from `honest.rs`: the server has changed a request, or the program now sends something that the
  recorded requests in `crates/testkit/fixtures` do not have yet.
- "the maker would have refused these": the stand-in is as strict as the real services. Look into their reference first;
  when a field is new there, `crates/testkit/src/model/check.rs` has the lists.
- One test alone: `crates/e2e/clients/run.sh -E 'test(e37_codex)' --no-capture`
