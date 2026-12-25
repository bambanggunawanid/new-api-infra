+++
title = "Coding tools"
summary = "Use Claude Code, Codex, OpenCode, Zed, VS Code, Continue, Cline, Aider and llm with your key. You set an address and a key."
group = "Get started"
order = 5
updated = 2026-12-23
+++

## Before you start

A coding tool needs three things: a base URL, a key and a model ID.

| What | Value |
|---|---|
| Base URL for tools that use the Anthropic format | `{{ api }}` |
| Base URL for tools that use the OpenAI format | `{{ api }}/v1` |
| Key | A key from [Keys](/app/keys), with a cap you choose |
| Model ID | An ID from [Models and pricing](/docs/models) |

Make one key per tool. Each tool then has its own cap, and you can pause one without stopping the others.

A model works only in a tool whose endpoint it supports. The [model list](/docs/models#models) names the endpoints of each model. Two cases are common:

- Codex uses `/v1/responses`. Claude models do not work there.
- OpenAI's current models refuse tools on `/v1/chat/completions`. In a tool that uses this endpoint, choose another model, for example a Claude model.

{% set with_one_command %}## Set up with one command

{% if released.cli %}The [command line](/docs/command-line) can set up a tool for you. Sign in once, then name the tool:{% else %}The command line is not released yet. When it is, it can set up a tool for you: you sign in once, then name the tool.{% endif %}

```bash
blance login
blance setup claude-code
```

`blance setup` does this:

1. It takes the key of this computer, which `blance login` made. All tools that you set up this way spend from this one key and share its cap.
2. It shows the exact change and asks before it writes.
3. It makes a copy of the file, with the date, and changes only its own entries.

To give a tool a cap of its own, add `--cap`:

```bash
blance setup claude-code --cap 30000
```

The new key has to fit into the amount you allowed at sign-in, and at first the key of this computer takes all of it. The command then asks whether it may take a part of that cap for the tool. If you allowed Rp 50.000 a month, Rp 20.000 stay with this computer in this example.

This makes a key for the tool, named for example "claude-code on budi-laptop", with a cap of Rp 30.000 a month, and stores it in the keychain of your system. If there is not enough room even so, nothing is changed and the command says so. The rule is explained under [Allowance](/docs/account-api#allowance). If you sign in with `blance login --device`, tick the box that lets this computer change keys, or `--cap` cannot make one.

| Option | What it does |
|---|---|
| `--cap 50000` | Makes a key for this tool, with this cap in rupiah for each month. |
| `--print` | Shows the change and writes nothing. |
| `--undo` | Removes the entries that `blance setup` made, and nothing else. A key that `--cap` made stays: the command prints the line that deletes it. |

What it does for each tool:

| Tool | What `blance setup` does |
|---|---|
| Claude Code | Changes `~/.claude/settings.json`. |
| Codex | Changes `~/.codex/config.toml`. |
| OpenCode | Changes `~/.config/opencode/opencode.json`, or `opencode.jsonc`. |
| Zed | Changes Zed's `settings.json`. You enter the key in Zed. |
| Continue | Changes Continue's `config.yaml`. |
| llm, Aider | Prints the lines for your shell. |
| VS Code, Cline | Prints the steps. These tools keep the key themselves. |
| OpenAI and Anthropic SDKs | Prints the environment variables. |

Claude Code and Codex do not get the key itself. They get the command `blance token`, which prints the key when the tool asks for it. The key stays in the keychain and is not in the settings file.

{% endset %}{% if released.cli %}{{ with_one_command }}{% endif %}## Claude Code

{% set claude_with_blance %}### Set up Claude Code with blance

`blance setup claude-code` writes these entries to `~/.claude/settings.json`:

```json settings.json
{
  "apiKeyHelper": "blance token claude-code",
  "env": {
    "ANTHROPIC_BASE_URL": "{{ api }}",
    "CLAUDE_CODE_ENABLE_GATEWAY_MODEL_DISCOVERY": "1",
    "ANTHROPIC_DEFAULT_OPUS_MODEL": "YOUR_OPUS_MODEL",
    "ANTHROPIC_DEFAULT_SONNET_MODEL": "YOUR_SONNET_MODEL",
    "ANTHROPIC_DEFAULT_HAIKU_MODEL": "YOUR_HAIKU_MODEL"
  }
}
```

The three model lines get IDs from the model list. With a small balance it also sets `CLAUDE_CODE_MAX_OUTPUT_TOKENS` to `16000`. See [Long answers and your balance](#long-answers-and-your-balance).

To use these settings once, without changing a file:

```bash
blance run claude
```

{% endset %}{% if released.cli %}{{ claude_with_blance }}{% endif %}### Set up Claude Code by hand

To try it in one terminal window:

```bash
export ANTHROPIC_BASE_URL="{{ api }}"
export ANTHROPIC_AUTH_TOKEN="YOUR_API_KEY"
export CLAUDE_CODE_ENABLE_GATEWAY_MODEL_DISCOVERY=1
claude
```

To keep it, put the same names into the `env` block of `~/.claude/settings.json`:

```json settings.json
{
  "env": {
    "ANTHROPIC_BASE_URL": "{{ api }}",
    "ANTHROPIC_AUTH_TOKEN": "YOUR_API_KEY",
    "CLAUDE_CODE_ENABLE_GATEWAY_MODEL_DISCOVERY": "1"
  }
}
```

- Leave `/v1` out of the base URL. Claude Code adds it.
- Use `ANTHROPIC_AUTH_TOKEN`. With `ANTHROPIC_API_KEY`, Claude Code asks for approval first, and an existing Claude login can be used instead of your key.
- With model discovery on, `/model` in Claude Code lists the Claude models that your key may use.
- Do not put the key into `.claude/settings.json` inside a project. That file is often committed.

{% if not released.cli %}{{ claude_with_blance }}{% endif %}### What is different in Claude Code

Tools that run at the model's maker, such as its web search, are not offered here. A request that contains one is refused with [`feature_not_offered`](/docs/errors#feature_not_offered). The message names the tool. The full list is under [Refused fields and tools](/docs/messages#refused-fields-and-tools).

The costs that Claude Code shows in `/model` and `/cost` are worked out from the list of the model's maker, not from ours. What you pay stands in [Models and pricing](/docs/models) and on [Requests](/app/requests).

### Undo the Claude Code setup

By hand: remove the lines above from `~/.claude/settings.json`, or close the terminal window if you used `export`. With the command line: `blance setup claude-code --undo`.

## Codex

Codex uses `/v1/responses`. Choose an OpenAI model from the model list. Codex warns "Model metadata not found" when it does not know a model, for example `gpt-5.4-mini`. The model works all the same, but Codex cannot adapt to it.

{% set codex_with_blance %}### Set up Codex with blance

`blance setup codex` writes this to `~/.codex/config.toml`:

```toml config.toml
model = "YOUR_OPENAI_MODEL"
model_provider = "blance"
web_search = "disabled"

[model_providers.blance]
name = "{{ brand }}"
base_url = "{{ api }}/v1"
wire_api = "responses"
requires_openai_auth = false

[model_providers.blance.auth]
command = "/absolute/path/blance"
args = ["token", "codex"]
```

The web search of the model's maker is not offered here, so it is switched off.

{% endset %}{% if released.cli %}{{ codex_with_blance }}{% endif %}### Set up Codex by hand

Without the command line, Codex can read the key from an environment variable. Use `env_key` and leave the `auth` table out. The two do not work together.

```toml config.toml
model = "YOUR_OPENAI_MODEL"
model_provider = "blance"
web_search = "disabled"

[model_providers.blance]
name = "{{ brand }}"
base_url = "{{ api }}/v1"
wire_api = "responses"
requires_openai_auth = false
env_key = "BLANCE_API_KEY"
```

```bash
export BLANCE_API_KEY="YOUR_API_KEY"
codex
```

The first three lines must stand above the first line in square brackets.

To leave your own `config.toml` as it is, save the same text as `~/.codex/blance.config.toml` and start Codex with this profile:

```bash
codex --profile blance
```

{% if not released.cli %}{{ codex_with_blance }}{% endif %}### Undo the Codex setup

By hand: remove the lines at the top and the `[model_providers.blance]` tables from `config.toml`, or delete `blance.config.toml`. With the command line: `blance setup codex --undo`.

## OpenCode

Add a provider to `~/.config/opencode/opencode.json`:

```json opencode.json
{
  "providers": {
    "blance": {
      "name": "{{ brand }}",
      "package": "@opencode/ai/providers/openai-compatible",
      "settings": {
        "baseURL": "{{ api }}/v1"
      },
      "env": ["BLANCE_API_KEY"],
      "discovery": { "format": "openai" },
      "models": {
        "YOUR_MODEL": {}
      }
    }
  }
}
```

Set the key before you start OpenCode:

```bash
export BLANCE_API_KEY="YOUR_API_KEY"
```

With `discovery`, OpenCode reads the model list from the API, but only after it has started. `opencode run` does not wait for that and says "Model unavailable" for a model that is not under `models`. `blance setup opencode` enters all models that your key may use. To undo, remove the `blance` entry.

This is the form of OpenCode 2. OpenCode 1, for example from the npm package `opencode-ai`, passes over it without a word. If no model of ours is in the list, look at `opencode --version` and update.

## Zed

Add this to Zed's `settings.json`. The base URL has no `/v1`.

```json settings.json
{
  "language_models": {
    "anthropic_compatible": {
      "{{ brand }}": {
        "api_url": "{{ api }}",
        "available_models": [
          {
            "name": "YOUR_MODEL",
            "display_name": "YOUR_MODEL",
            "max_tokens": 200000,
            "max_output_tokens": 32000,
            "capabilities": { "tools": true, "images": true }
          }
        ]
      }
    }
  }
}
```

Set `max_tokens` to the context size of the model and `max_output_tokens` to its largest answer, or less. Both are in the model list. The two numbers above are examples.

Enter the key in Zed's settings for language models. Zed stores it in the keychain. Do not put it into `settings.json`. To undo, remove the entry and delete the key in Zed.

## VS Code

VS Code keeps the key in its own secret store, so you set it up there:

1. Run the command **Chat: Manage Language Models**.
2. Select **Add Models**, then **Custom Endpoint**.
3. Enter a group name, a display name and your key. As the API type, choose **messages**.
4. VS Code opens `chatLanguageModels.json`. Add the model to the entry it made, then save:

```json chatLanguageModels.json
{
  "vendor": "customendpoint",
  "apiType": "messages",
  "models": [
    {
      "id": "YOUR_MODEL",
      "name": "YOUR_MODEL",
      "url": "{{ api }}/v1/messages",
      "toolCalling": true,
      "vision": true,
      "maxInputTokens": 200000,
      "maxOutputTokens": 32000
    }
  ]
}
```

Leave the lines that VS Code wrote for the key as they are. The `url` is the full path. The two limits are examples: take the values of your model from the model list. To undo, remove the entry in the same place.

## Continue

Add a model to Continue's `config.yaml`:

```yaml config.yaml
models:
  - name: YOUR_MODEL
    provider: openai
    model: YOUR_MODEL
    apiBase: {{ api }}/v1
    apiKey: YOUR_API_KEY
```

The key stands in this file. Do not commit the file or share it. To undo, remove the model from the list.

## Cline

In Cline's settings:

1. **API Provider:** OpenAI Compatible
2. **Base URL:** `{{ api }}/v1`
3. **API Key:** your key
4. **Model:** an ID from the model list

To undo, choose your earlier provider again.

## Aider

Aider sends a temperature with every request, and most current models take none. Without the next line, the answer is "This model has a fixed temperature." Add it to `~/.aider.model.settings.yml`:

```yaml .aider.model.settings.yml
- {"name": "openai/YOUR_MODEL", "use_temperature": false}
```

Then start Aider with your key and the model:

```bash
export OPENAI_API_BASE="{{ api }}/v1"
export OPENAI_API_KEY="YOUR_API_KEY"
aider --model openai/YOUR_MODEL
```

Write `openai/` before the model ID, for every model. It names the format, not the maker. To undo, remove the two variables and the line.

## llm

Store the key under the name `blance`, then add the endpoint with a model:

```bash
llm keys set blance
llm openai endpoint add {{ api }}/v1 -m YOUR_MODEL --key blance
llm -m YOUR_MODEL "Say hello"
```

## Other tools

A tool works when you can set its base URL and its key, and when it uses one of the formats in [SDKs and compatibility](/docs/sdks). Gemini CLI uses Google's format, which is not offered here.

{% if not released.cli %}{{ with_one_command }}{% endif %}## Long answers and your balance

Coding tools ask for long answers. Claude Code asks for up to 128.000 output tokens in one request, and the most a request can cost is [held](/docs/billing#what-is-held) while it runs.

An example, with an example price of Rp 368.520 per one million output tokens:

| Longest answer | Held for the output of one running request |
|---|---|
| 128.000 tokens | Rp 47.170,56 |
| 16.000 tokens | Rp 5.896,32 |

When your balance or cap is too small for the length the tool asks for, the limit is [lowered](/docs/limits#lowered-answer-limit) to a length you can pay, and an answer can end early. If this happens often, raise the cap, add credit, or ask for shorter answers. In Claude Code:

```bash
export CLAUDE_CODE_MAX_OUTPUT_TOKENS=16000
```

If a request is refused, the tool shows our message. [Not enough money](/docs/errors#not-enough-money) explains the codes for the cap and the balance.
