# ATP — Agent Token Proxy

**[简体中文](README.zh-CN.md)** · [Download](https://github.com/weavejam/atp/releases/latest) · [Install](#install) · [Agent guides](#agent-guides) · [Model mapping](#model-mapping) · [MIT](LICENSE)

Keep your coding agent. Choose a model available to your GitHub Copilot account.

ATP is a local proxy and a three-letter command. Run Claude Code or Codex in your
project without replacing the client's default provider. ATP starts the proxy,
selects the requested account and routes requests to Copilot. The client gets a
local key, not your GitHub token. **Local proxy does not mean local inference:**
requests, including code the agent sends, go to GitHub Copilot.

## First run

[Install ATP](#install), then start either agent. In 0.4 an interactive first launch with no configured ATP account or default offers Local, Cloud or Cancel. Cloud sends project data to the Hub you select; only use a trusted server. CI and pipelines do not answer prompts.

```sh
atp claude          # start Claude Code in this directory
atp codex           # or start Codex instead
atp status          # inspect the proxy from another terminal
```

```sh
atp doctor           # local checks, no model call
atp login            # official ATP Hub; use --server URL for self-hosting
atp use cloud        # set a default explicitly; use local to switch back
atp claude --local   # override once, without changing the default
atp whoami --cloud   # check assigned models
```

`atp login --local` launches the [official Copilot CLI login](https://docs.github.com/copilot/reference/cli-command-reference). That does not grant ATP a GitHub credential or guarantee access to models. Local mode needs its own authorized configuration. If a CLI is missing, ATP asks before npm installation. See [login and routing](docs/cloud.md), [usage reports](docs/usage.md), or run `atp skill` offline.

| Client | How ATP connects | Scope |
| --- | --- | --- |
| Claude Code | `atp claude` · Anthropic Messages | Current launch |
| Codex CLI | `atp codex` · OpenAI Responses | Current launch |
| Codex desktop | `atp setup codex` | Persistent; revert with `atp setup codex --undo` |
| [OpenCode (experimental)](docs/opencode.md) | Custom Anthropic provider | Text streaming tested with a simulated upstream |
| Other agents | `atp serve` · `/v1/messages` or `/v1/responses` | Manual integration; [protocol limits](#what-is-supported) apply |

ATP does **not** expose `/v1/chat/completions`. An “OpenAI-compatible” setting alone is not enough.

> ⚠️ This uses Copilot's API outside a GitHub-supported client. It is not
> supported by GitHub or Anthropic, and Copilot's abuse detection applies.
> Pooling seats of several people, or a company seat, is a terms-of-service and
> policy question: check before relying on it.

## Update

With ATP 0.3.1 or later and a public release available:

```sh
atp update --check    # compare versions only
atp update            # install the latest stable release
```

ATP checks the GitHub release asset's SHA-256 digest before installation. Standard system paths use MSI, PKG or DEB and may require administrator approval. Portable installations replace the executable in place. Restart existing proxy instances when convenient. Upgrading from 0.3.0? Use the [installer](#install) once first.

## Hub invitations

After `atp login`, check `atp whoami`, then run `atp activate` without arguments in a private terminal. Paste the code or same-Hub link at the hidden prompt and confirm with `yes`. Never send invitations to an agent. Managers need a **separate** `atp invite login` before `atp invite create --name pilot`, `atp invite list` or `atp invite revoke ID`. Creation shows each invitation only once. Finish with `atp invite logout`. See [invitation options and permissions](docs/invite.md) or `atp skill invite`.

## Agent guides

`atp skill` prints a short offline index. Load only the relevant page with
`atp skill codex`, for example. Other topics: `start`, `claude`, `accounts`,
`models`, `proxy`, `troubleshoot`. Reading a guide requires no login or running proxy.

```sh
atp skill install          # offer a small guide for detected clients
atp skill install codex    # target claude, codex or copilot
atp skill install --all    # include clients not yet installed
atp skill status           # inspect paths without changing them
atp skill uninstall        # remove unchanged guides only (optional client name)
```

The guide points to the installed ATP binary for current instructions. It lives in
`skills/atp/SKILL.md` under `~/.claude`, `~/.agents` (Codex) or `~/.copilot`.
Changes require interactive confirmation. Custom files are never overwritten.

## Install

[Download the latest release](https://github.com/weavejam/atp/releases/latest). Choose MSI or ZIP on Windows, DEB or tar.gz on Linux, and Universal ZIP or PKG (when available) on macOS. The PKG installs to `/usr/local/bin/atp`.

On first use, `atp claude` and `atp codex` check PATH before starting the proxy.
If the requested CLI is missing, ATP offers to run `npm install -g @anthropic-ai/claude-code`
or `npm install -g @openai/codex` and continues with your original arguments after installation.
Only `y` or `yes` confirms. Enter cancels. This requires Node.js with npm; you can also install
the CLI yourself. In CI or with redirected stdin or stderr, ATP prints the manual command instead.

### One command: install, sign in and activate

Run the command for your OS in a private terminal. Inspect [install.ps1](install.ps1) or [install.sh](install.sh) before running. These user-level scripts need neither administrator rights nor GitHub CLI. They verify the stable release archive against `SHA256SUMS` before replacing ATP.

**Windows x64 · PowerShell 5.1+**

```powershell
& ([scriptblock]::Create([IO.StreamReader]::new((iwr -UseBasicParsing 'https://github.com/weavejam/atp/releases/latest/download/install.ps1').RawContentStream).ReadToEnd())) -Login
```

**macOS (Apple Silicon / Intel) and Linux x86_64**

```sh
curl -fsSL 'https://github.com/weavejam/atp/releases/latest/download/install.sh' | sh -s -- --login
```

Use the optional invite field in the browser or type `y` at the terminal activation prompt after device approval. The hidden `atp activate` prompt accepts a short code or a same-Hub link. Type `yes` to redeem. Never include invitations in commands. The device code is separate. Cloud routing is opt-in and requires available models. [Invitation guide](docs/invite.md).

Omit `-Login` / `--login` for install only. For a trusted self-hosted Hub add `-Server https://hub.example` or `--server https://hub.example`. Use `-NoBrowser` / `--no-browser` for manual browser navigation. `ATP_VERSION=0.5.0` pins the downloaded version. Windows uses `%LOCALAPPDATA%\atp\bin`; on macOS/Linux add `~/.local/bin` to PATH if needed (`export PATH="$HOME/.local/bin:$PATH"`). Linux needs an unlocked Secret Service keyring and compatible glibc (v0.5.0 runs on Ubuntu 24.04, not 22.04). From source: `cargo build --release --manifest-path rust/Cargo.toml`.

Or system-wide packages from the [release](https://github.com/weavejam/atp/releases) (admin rights; use
either these or the installers above, not both):

```sh
# Windows: C:\Program Files\atp, on the system PATH; uninstall in Settings -> Apps
gh release download --repo weavejam/atp --pattern '*.msi' --output atp.msi && msiexec /i atp.msi
# Debian / Ubuntu: /usr/bin/atp
gh release download --repo weavejam/atp --pattern '*.deb' --output atp.deb && sudo apt install ./atp.deb
# macOS: /usr/local/bin/atp
gh release download --repo weavejam/atp --pattern '*.pkg' --output atp.pkg && open atp.pkg
```

## Accounts and commands

**Automatic discovery.** With no stored accounts, atp uses the GitHub logins already on
the machine:

- Copilot CLI (read from the OS credential store);
- the VS Code Copilot extension;
- every `gh` CLI user;
- `COPILOT_GITHUB_TOKEN` / `GH_TOKEN` / `GITHUB_TOKEN`.

It verifies each with GitHub and keeps one token per login. `atp account discover` shows
what it found, and `--import` stores those logins. Set `ATP_AUTO_DISCOVER=0` to turn this off.

```sh
atp claude                            # starts the proxy if needed, runs Claude Code through it
atp claude -p "fix the tests" --model claude-haiku-5-5   # any claude arguments pass through
atp codex                             # OpenAI Codex CLI through the same proxy (model: the opus mapping)
atp codex exec --approve-for-me "..." # any codex arguments pass through
atp setup codex [--undo]              # once: Codex CLI + ChatGPT/Codex desktop app use atp by default

atp account discover [--import]       # logins found on this machine
atp account add                       # GitHub device flow (Copilot's OAuth app)
atp account add --from-gh example-user          # reuse a gh CLI login
echo ghu_xxx | atp account add --token-stdin --name work
atp account import ~/.copilot/accounts/tokens.json   # {"name": "ghu_..."} pool file
atp account list [--check]            # --check: plan and premium requests left, from GitHub
atp account remove work

atp token                             # the local key (credential helper; starts the proxy if needed)
atp status | atp stop | atp models [--account NAME] | atp serve
```

**Credentials stay in atp.** The proxy listens only on localhost and requires a local key,
which `atp token` prints. Clients get the key by running `atp token` themselves, as a
credential helper, so no client configuration ever contains a token:

| Client | Credential helper setting |
|---|---|
| Claude Code | `apiKeyHelper` (in the settings file that `atp claude` writes) |
| Codex CLI | `[model_providers.atp.auth] command` (per run in `atp codex`) |
| ChatGPT / Codex desktop app | the same Codex setting, written once into `~/.codex/config.toml` by `atp setup codex` |

`atp token` also starts the proxy if it isn't running, so the desktop app needs nothing else
running. Set `ATP_AUTH=off` to drop the key check (tests).

**Choosing accounts per run.** Leading proxy options of `atp claude` go to the
proxy, and the rest (or everything after `--`) goes to claude:

```sh
atp claude --account alice,bob -p "..."                 # only these stored accounts
atp claude --github-token "me:$(gh auth token)" -- -p "..."   # this token only, no stored accounts
atp claude --map opus=gpt-6.2-sol                        # different model mapping
```

Each distinct combination runs as its own proxy instance, on a port derived from
its options (`--port` to pin one), so runs with different accounts never mix.
`atp serve` takes the same options (`--github-token` is repeatable and
comma-separated, or set `ATP_GITHUB_TOKENS`). Tokens reach background instances
through the environment, never the command line. Stored tokens live in
`~/.atp/accounts.json` (set `ATP_HOME` to move it), with no further protection
than your user profile.

**Routing.** Each (Claude Code session, upstream model) pair is pinned to one account,
so Copilot's prompt cache stays warm. Measured: 87.8% of a session's later input
tokens were cache reads, against 23.7% on its first request. The first request picks
among the healthy accounts whose `/models` include the model, using a rendezvous hash.
That choice is stable across restarts and when accounts are added. The session moves
only when its account fails:

- 429: cooldown per `Retry-After`;
- quota: 1 h cooldown;
- 401/403: 10 min cooldown after a credential refresh;
- model unavailable: that account is marked as not serving the model.

After moving, the session stays on the new account. If every account that serves the
model is cooling down, the client gets an immediate 429 with `Retry-After`. Stored
tokens are exchanged for Copilot tokens, and the exchange also returns the account's
API base (individual, business or enterprise). Tokens the exchange refuses, such as
`gh` CLI tokens, are used directly.

## Bun bridge (reference implementation)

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

```sh
NO_PROXY=127.0.0.1,localhost BRIDGE_CMD="rust/target/release/atp.exe serve" bun test test/conformance.test.ts
bun test test/multiaccount.test.ts    # atp accounts, stickiness, failover (mock GitHub + Copilot)
```

## Opus 5.5 vs gpt-6.3-astra through atp (eval/)

`eval/run.ts` runs the same Claude Code task twice from a fresh repo: once on Claude
Opus 5.5, once on `gpt-6.3-astra` through the bridge. Six tasks (bug fix through a
regex engine and an exact `json.loads` clone), 3 runs each, are graded by hidden tests.
The hidden tests were validated against reference solutions. `eval/judge.ts` then runs
a blind, order-swapped pairwise review by both models (2026-12-23):

| | Opus 5.5 | gpt-6.3-astra via atp |
|---|---|---|
| Hidden tests, perfect runs | 15/18 (3 × one L3 error-position edge case) | 18/18 |
| Mean wall time | 458 s (L5 runs hit the 30 min cap while still fuzzing correct code) | 140 s |
| Blind review, Opus judge | preferred 30/36 | 6/36 |
| Blind review, astra judge | 11/36 | preferred 25/36 |

The judges mostly prefer their own model. Where both agree:
- **L1:** astra is better. All three Opus runs kept an `encode('ascii','ignore')` that
  silently drops separators such as em dashes in `slugify`.
- **L6:** Opus is better. Its parser is an iterative CPython-faithful scanner with
  `bytes`/BOM handling, matching messages and much heavier fuzzing.
