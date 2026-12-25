# ATP Hub (Rust CLI)

Signing in and selecting a default are separate. `atp use` shows the default (initially `local`). `atp use cloud` or `atp use local` persists it for new `claude`, `codex`, `serve`, `status`, `stop`, `models` and `token` commands. `--local` or `--cloud` overrides it for one invocation only. Pass the flag before any client-specific arguments. A failed or expired cloud login never falls back to local accounts. In cloud mode, prompts, attachments and tool results go to the selected Hub. Use only a Hub you trust. Existing sessions keep their original source. Re-run `atp setup codex` for legacy desktop configurations to explicitly pin their helper to local mode.

```sh
atp login                          # default: https://atp.weavejam.com
# Or use a trusted self-hosted Hub instead:
# atp login --server https://hub.example.org
atp whoami --cloud
atp use cloud                     # save this preference explicitly
atp claude --cloud
atp codex --cloud
atp status --cloud
atp stop --cloud
atp logout
```

Use `--no-browser` on login to open the displayed URL yourself. Check the origin, then type the displayed user code into the page. Never share the code. ATP polls until approval, denial or expiry. `whoami` calls `/api/me` and prints the server, user ID and allowed models, not the Hub token.

Pass `--cloud` and any proxy options **before** client arguments or `--`. If the built-in model defaults aren't offered by your Hub, use IDs from `whoami`, for example `atp claude --cloud --map opus=my-model` or `atp codex --cloud -m my-model`. Use the same proxy options with `status` and `stop` (including any `--map` and explicit `--port`).

For an OpenAI Responses client, run `atp serve --cloud` in the foreground. Use the printed loopback address plus `/v1` (normally `http://127.0.0.1:4143/v1`). `atp token --cloud` provides a **local proxy key**, not the Hub bearer; treat it as sensitive. The Hub serves `GET /v1/models` and `POST /v1/responses` (JSON or SSE). ATP sends no Copilot integration or editor headers to the Hub.

## First launch and diagnostics

In an interactive terminal, `atp claude` and `atp codex` offer Local / Cloud / Cancel when there is no ATP account, explicit selection or saved preference. A successful menu choice persists. Use `atp doctor` to inspect setup without a model request. `atp whoami --local` shows only ATP's saved account names and whether environment configuration is present. The official `copilot login` command (also available via `atp login --local`) signs in Copilot CLI, not this independent proxy. ATP requires separate authorized access. `atp logout --local --account NAME` prompts before removing an ATP account and does not sign out other tools. Stop existing local proxies separately. Piped input and CI runs never answer setup prompts.

## Security and session lifetime

- Specify an HTTPS origin only, with no credentials, path prefix, query or fragment. For local development use a literal loopback address, e.g. `http://127.0.0.1:8080` or `http://[::1]:8080`. The manual verification page must be on the same origin without a query or fragment. ATP's Hub HTTP client ignores proxy settings and does not follow redirects.
- Credentials are stored via Windows Credential Manager, macOS Keychain or Linux Secret Service. An unlocked OS store is required; there is no plaintext fallback. Headless Linux needs a working user D-Bus session and Secret Service, even with `--no-browser`.
- Cloud instances bind to `127.0.0.1` with mandatory authentication and a separate local key. They ignore local account discovery, local proxy config, upstream overrides, model environment variables and debug logging. Do not combine `--cloud` with `--github-token` or `--account`. Usage accounting remains local.
- One saved Hub login at a time. Stop cloud proxies before changing accounts, then run `atp logout` and sign in again. There is no refresh token. Expired sessions require a new login. Old proxies reject new requests after logout or a change of login; they do not switch to another Hub or fall back to GitHub. Already in-flight requests may finish.
- Logout deletes the saved Hub session and requests remote revocation. If revocation cannot be confirmed, invalidate the session at the Hub. The separate loopback key remains available for stopping old instances.
