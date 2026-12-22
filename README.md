# copilot-claude-bridge

Run **Claude Code** on **GitHub Copilot** models. A local proxy that speaks the
Anthropic Messages API to Claude Code and the OpenAI Responses API to
`api.githubcopilot.com`, so e.g. `gpt-6.3-astra` can stand in for Opus.

> ⚠️ This uses Copilot's API outside a GitHub-supported client. It is not
> supported by GitHub or Anthropic, and Copilot's abuse detection applies.
> Check your Copilot plan's terms (and your employer's policy for a company
> seat) before relying on it.

## Quick start

Requirements: [Bun](https://bun.sh) ≥ 1.3, `gh` signed in to an account with a
Copilot plan, Claude Code.

```powershell
cd D:\copilot-claude-bridge; bun install
$env:COPILOT_GH_USER = 'example-user'      # gh account to bill (default: active account)
.\bin\claude-copilot.ps1                    # interactive; any claude args pass through
```

`bin/claude-copilot` is the bash equivalent. The launcher starts the bridge in
the background if it is not already running (log in `~/.copilot-claude-bridge/`),
writes `~/.copilot-claude-bridge/claude-settings.json`, and runs
`claude --settings <that file>`. Your normal `claude` is untouched.

## Model mapping

Claude Code keeps using Anthropic model ids (so its context-window, effort and
compaction logic stay correct); the bridge maps by family:

| Claude Code asks for | Copilot model (default) | Override |
|---|---|---|
| `claude-opus-*` (main loop, `[1m]`) | `gpt-6.3-astra` | `MAP_OPUS` |
| `claude-sonnet-*` (subagents, `[1m]`) | `gpt-6.2-sol` | `MAP_SONNET` |
| `claude-haiku-*` (titles, background) | `gpt-5.4-nano` | `MAP_HAIKU` |

Or `MODEL_MAP='{"opus":"…","sonnet":"…","haiku":"…"}'`. To list the models your account
can use, run `curl -H "Authorization: Bearer $(gh auth token)" -H "Copilot-Integration-Id: vscode-chat" https://api.githubcopilot.com/models`.
Only models whose `supported_endpoints` include `/responses` work.

## What is supported

| Claude Code feature | How |
|---|---|
| Streaming, tool use, parallel tools | Responses `function_call` ↔ `tool_use`; names > 64 chars aliased deterministically |
| Thinking / effort | `output_config.effort` → `reasoning.effort`. Encrypted reasoning is carried in the thinking block's `signature` and replayed on the next turn (same model only). Copilot returns no reasoning *summaries*, so thinking blocks are empty. |
| Tool search (MCP deferral) | `defer_loading` tools withheld until a `tool_reference` / `tool_addition` names them |
| WebSearch | `web_search_20250305` → Copilot `web_search`; results come back as `server_tool_use` + text + `web_search_tool_result` |
| Images, PDFs (also inside tool results) | `input_image`, `input_file` |
| Structured output | `output_config.format` → `text.format` |
| Context overflow | mapped to `prompt is too long: N tokens > M maximum`, so Claude Code compacts |
| `count_tokens` | o200k tokenizer |
| Esc / abort | a client disconnect cancels the Copilot request, so no more tokens are spent |
| Long silent reasoning | `ping` events every 10 s |
| 429 / 5xx | retried with `Retry-After` / backoff before streaming starts |
| Usage | JSONL log + `GET /usage?days=7` |

Not supported: Anthropic server tools other than web search (code execution and others) and
citations blocks. `/cost` is inaccurate because Claude Code prices tokens at Claude rates.

## Proxies

Loopback must bypass any HTTP proxy. Otherwise Claude Code's requests go through the
proxy, which keeps the upstream connection open after you press Esc. The
launcher puts `127.0.0.1,localhost` in `NO_PROXY`. The bridge itself honors
`HTTPS_PROXY` for its connection to GitHub; Bun's fetch reads it at startup.

## Configuration

| Env | Default | |
|---|---|---|
| `PORT` / `BIND` | `4142` / `127.0.0.1` | listen address |
| `GH_USER` | active `gh` account | whose token (`gh auth token --user`) |
| `COPILOT_TOKEN` | – | static token instead of `gh` |
| `COPILOT_HOST` | `https://api.githubcopilot.com` | |
| `EXTRA_INSTRUCTIONS` | – | appended to every system prompt |
| `PING_MS`, `UPSTREAM_RETRIES`, `MAX_OUTPUT_TOKENS` | `10000`, `3`, `128000` | |
| `USAGE_LOG` | `~/.copilot-claude-bridge/usage.jsonl` | `""` disables |
| `DEBUG_LOG` | – | per-request JSONL diagnostics |

## Development

```sh
bun run typecheck
bun run test          # black-box conformance suite against a mock Copilot
```

The suite drives the bridge over HTTP only, so it can also check other
implementations: `BRIDGE_CMD="path/to/binary" bun test`. The translation
contract is in [docs/SPEC.md](docs/SPEC.md).
