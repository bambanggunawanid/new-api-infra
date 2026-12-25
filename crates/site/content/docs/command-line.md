+++
title = "Command line"
summary = "The program blance: sign in, ask a model, see your balance and requests, manage keys and set up coding tools from the terminal."
group = "Apps and account API"
order = 15
updated = 2026-12-23
+++

## Install

{% if not released.cli %}The command line is not released yet, so there is nothing to install today. This page describes the program that is coming. Until then, use the [API](/docs/quickstart) directly.

{% endif %}The page [Apps](/apps) has the install line and the download for your system, with checksums. It also says what your system shows when a file is not signed.

Check that it works:

```bash
blance --version
```

## Sign in

```bash
blance login
```

Your browser opens. The page shows the name of the program and of your computer, and what the program may do. Choose how much this computer may spend and for which period, then select Allow.

Signing in does two things:

- It gives this computer access to your account data, such as the balance and the list of requests.
- It creates a key for this computer, with the cap you chose. `blance ask` and `blance chat` spend with this key. You see it under [Keys](/app/keys), and you can pause it there or change its cap.

The program cannot pay, and it cannot change your password or your e-mail address.

### On a computer without a browser

```bash
blance login --device
```

The program shows a code of eight letters. On another device, open `{{ site }}/device`, sign in and type the code. The code is valid for 10 minutes.

> **Note.** Type a code only if you started the sign-in yourself, on a computer you control. We never send you such a code, not by chat, e-mail or phone. It appears only on the computer where you started the sign-in.

In this way of signing in, the right to change keys is a separate box on the page. It is not ticked. Tick it if you want to create keys or [set up coding tools](/docs/coding-tools) from this computer.

### On servers and in CI

Set an API key in the environment:

```bash
export BLANCE_API_KEY="YOUR_API_KEY"
blance ask "Summarise this log" < build.log
```

An API key can use models. It cannot read your balance, your requests or your keys. For those, sign in, or use a personal token with the [account API](/docs/account-api).

You can also store a key without putting it on the command line. `--with-key` reads it from standard input:

```bash
blance login --with-key < key.txt
```

### Sign out

`blance logout` ends the access of this computer. To end the access of a computer you no longer have, open [Devices](/app/account/devices) and remove it.

> **Note.** Both stop the key of that computer and the keys that were made with its sign-in, the keys of your coding tools included.

Access also ends after 90 days without use, and after one year in any case. Then sign in again.

## Ask one question

```bash
blance ask "What does this error mean?" < build.log
```

Text from standard input is added below your question. The answer goes to standard output. Tokens and cost go to standard error, so they do not get into a file or a pipe:

```text Example
1.204 in, 312 out, Rp 6,00
```

| Option | What it does |
|---|---|
| `-m MODEL` | Uses this model. |
| `-s TEXT` | Sets the system prompt. |
| `-f FILE` | Adds a file. Can be used several times. |
| `-c` | Continues the last conversation. |
| `--resume ID` | Continues this conversation. |
| `--max-tokens N` | Sets the longest answer. |
| `--max-cost 500` | Lowers the longest answer until the request cannot cost more than this, in rupiah. It says so before sending. |
| `--raw` | Prints the answer without formatting. |
| `--no-save` | Does not store the conversation. |

Use it in a pipe:

```bash
git diff | blance ask -q "Write a commit message" | git commit -F -
```

With `--json` you get the facts as well:

```json Example
{
  "text": "The build failed because ...",
  "model": "example-model",
  "stop_reason": "end_turn",
  "usage": { "input_tokens": 1204, "output_tokens": 312 },
  "cost_idr_micro": 5995140
}
```

Amounts in JSON are in micro-rupiah: divide by 1.000.000 to get rupiah.

## Chat

```bash
blance chat
```

The top line shows the model, the cost of this chat and your balance.

| Key | What it does |
|---|---|
| Enter | Sends the message. |
| Alt+Enter | Starts a new line. |
| Esc | Stops the answer. You pay for the input and for what was written until then. |
| Page Up, Page Down | Scrolls. End goes back to the newest line. |
| Ctrl+O | Changes the model. |
| Ctrl+N | Starts a new chat. |
| Ctrl+Y | Copies the last code block. |
| F1 | Shows the help. |
| Ctrl+C | Stops the answer. Quits when nothing runs. |

You can also type `/file`, `/model`, `/new`, `/save` and `/cost`.

`blance chat --plain` works line by line, without a full screen. Use it with a screen reader or on a slow connection.

### Where conversations are

Conversations stay on your computer, one file per conversation. We do not store them.{% if '/docs/desktop' not in withheld %} The [desktop app](/docs/desktop) uses the same folder.{% endif %}

```bash
blance history list
blance history show ID
blance history export ID
blance history delete ID
blance history clear
```

## Balance, usage and requests

| Command | What it shows |
|---|---|
| `blance balance` | The balance, and what is held for running requests. In a terminal with colours it also draws the floor of tiles from the page Home. |
| `blance usage --days 7` | Usage of the last 7 days. `--month` shows this month. Add `--by day`, `--by model` or `--by key`. |
| `blance requests --limit 20` | The last requests. `--failed` shows only those that failed. |
| `blance models` | The models. `--search TEXT` searches, `--input image` shows models that read images. |
| `blance prices MODEL` | The prices of a model, in rupiah per one million tokens. |

```text Example
$ blance balance
Balance  Rp 125.000
Held     Rp 2.880   1 running request
```

## Keys

```bash
blance keys
blance keys create ci --cap 50000 --period month
blance keys show ci
blance keys pause ci
blance keys resume ci
blance keys cap ci 100000
blance keys delete ci
```

- Every key needs a cap. Without `--period`, the cap counts everything the key ever spends. `day`, `week` and `month` start again at 00:00 WIB.
- `--models` limits the key to certain models, separated by commas.
- `create` prints the new key to standard output and everything else to standard error.
- `blance keys reveal ci` opens the page of the key in your browser. The program itself cannot show an existing key.
- Write amounts as `50000`, `50.000` or `"Rp 50.000"`. `50k` is refused, because it is easy to misread.
- Commands that delete something ask first. In a script, add `--yes`.

You can pause, delete, rename and limit every key. Creating a key, raising a cap and resuming a key are different, because they let more money be spent. They work only for keys made with this sign-in, and only up to the amount you allowed at sign-in. At first the key of this computer takes all of that amount. When you create another key for the same period, the program asks whether it may take a part of that cap. For everything else, the program shows the page where you confirm it. The rule is explained under [Allowance](/docs/account-api#allowance).

## Coding tools

`blance setup claude-code` and `blance setup codex` set up a tool with the key of this computer. With `--cap 50000` the tool gets a key of its own, with that cap for each month. `blance run claude` starts a tool with our settings and changes no file. `blance token NAME` prints one stored key, for tools that call it. See [Coding tools](/docs/coding-tools).

## Settings

The settings are in `config.toml`. `blance config path` shows where it is, on Linux `~/.config/blance/config.toml`.

```toml config.toml
model = "YOUR_MODEL"
theme = "auto"          # auto, light, dark or none
save_history = true
update_check = true
```

`blance config set model YOUR_MODEL` changes a value, and `blance config get model` shows it.

An option on the command line comes first, then the environment, then the file. The program never reads settings from a project folder: a copied project could otherwise point it to another server.

| Variable | Meaning |
|---|---|
| `BLANCE_API_KEY` | The key for model requests. |
| `BLANCE_MODEL` | The model. |
| `BLANCE_BASE_URL` | The address of the site, for example `{{ site }}`. |
| `BLANCE_CONFIG_DIR` | Another folder for settings. |
| `BLANCE_NO_UPDATE_CHECK=1` | Does not look for a new version. |
| `NO_COLOR` | No colours. |

### Where your sign-in is stored

In the keychain of your system: Keychain on macOS, Credential Manager on Windows, Secret Service on Linux. Where there is none, it is stored in `credentials.json` in the settings folder, readable only by you. The program tells you which one it used.

A sign-in belongs to one server address and is never sent to another one.

## Use it in scripts

`--json` gives JSON, `-q` prints only the result, `-y` answers yes, `--no-color` prints without colours.

| Exit code | Meaning |
|---|---|
| 0 | Done. |
| 1 | Failed. |
| 2 | The command was not written correctly. |
| 3 | The balance or the cap does not allow it. |
| 4 | You need to sign in. |
| 5 | The network or the model's maker did not answer, or the answer was cut off. |
| 130 | Stopped with Ctrl+C. |

An error has two lines: what happened, and what to do. With `--json` it goes to standard error as JSON, with the error code and the request ID. The codes are on the page [Errors](/docs/errors).

`blance completions SHELL` prints the completions for your shell.

## Update

`blance update` installs a new version, if you installed the program with our script. It checks the signature first. If you used a package manager, it prints the right command instead. `blance update --check` only looks.

Once a day at most, the program looks for a new version and prints one line. It does not do this in CI. Switch it off with `update_check = false`.

## If something does not work

`blance doctor` checks the address, the clock, the connection, your sign-in, the keychain and the tools you set up.

The program sends no usage statistics. Requests carry its version, your operating system and the processor type. The name of your computer is sent once, at sign-in. `blance login --name NAME` sends another one.
