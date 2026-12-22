# Translation contract

Normative description of the bridge, for re-implementations (e.g. the Rust
port). `test/conformance.test.ts` checks it; run it against any binary with
`BRIDGE_CMD`. Facts marked *(verified)* were checked against the live Copilot
API on 2026-12-23.

## Endpoints

| Route | Behavior |
|---|---|
| `POST /v1/messages` | Translate, call `POST {COPILOT_HOST}/responses`, translate back. Streaming if `stream: true`; otherwise the same stream folded into one message. |
| `POST /v1/messages/count_tokens` | `{input_tokens}` estimated with o200k over system, messages and non-deferred tools; images ≈1000, PDF ≈1500/page; thinking blocks and signatures excluded. |
| `GET /health` | `{ok, upstream, models}` |
| `GET /usage?days=N` | Per day, per upstream model: requests, errors, input, cached, cacheWrite, output. |

Upstream headers: `Authorization: Bearer <gh OAuth token>`,
`Copilot-Integration-Id: vscode-chat`. The `gh` token works directly, with no
exchange needed *(verified)*. Cache it for 10 min; on 401, refresh once and retry.

## Request: Anthropic → Responses

- **model**: strip `[1m]`; first family key (`opus`, `sonnet`, `haiku`) contained in
  the id selects the mapped model; otherwise pass the id through.
- **instructions**: `system` (string, or text blocks joined by blank lines)
  + web-search blocked-domain note + `EXTRA_INSTRUCTIONS`.
- **input**, in message order (`role: system` → `developer`):
  - `text` → `input_text` (user) / `output_text` (assistant); empty text dropped.
  - `image` base64 → `input_image` with data URL; url source → `image_url`.
  - `document`: base64 PDF → `input_file {filename, file_data: data URL}` *(verified)*;
    text source → `input_text` (prefixed `[document: title]`); content source flattened.
  - `thinking` whose `signature` decodes (see below) **and** whose model equals the
    current upstream model → `{type:"reasoning", id, summary:[], encrypted_content}`
    *(verified accepted)*. Otherwise dropped. `redacted_thinking` dropped.
  - `tool_use` → `{type:"function_call", call_id: id, name: alias(name), arguments: JSON}`.
  - `tool_result` → `{type:"function_call_output", call_id, output}`; `output` is a
    string unless it contains an image or PDF, then a part array
    (`input_text`/`input_image`/`input_file`) *(verified: images in tool output work)*.
    `is_error` prefixes `[tool error] `. `tool_reference` → text
    `Tool loaded and now callable: <name>`. `search_result` → text.
  - `server_tool_use`(web_search) / `web_search_tool_result` in history → assistant text.
  - Consecutive text/image parts of one message are grouped into one message item;
    any non-part item flushes the group first, preserving order.
- **tools**:
  - Client tools (have `input_schema`) → `{type:"function", name: alias, description,
    parameters: input_schema, strict:false}`.
  - `defer_loading: true` tools are included only if some `tool_reference`
    (`tool_name`) or `tool_addition` (`tool.name` / inline `tool_definition`) in the
    history names them, and no later `tool_removal` removes them.
  - `web_search_*` server tool → `{type:"web_search", filters:{allowed_domains}?,
    user_location?}` and marks the request as a **web-search request**.
  - Other server tools dropped.
- **alias(name)**: `name` if it matches `^[a-zA-Z0-9_-]{1,64}$`, else
  `name.replace(/[^a-zA-Z0-9_-]/g,"_")[0..52] + "_" + sha256(name).hex[0..8]`.
  Deterministic across turns; responses map aliases back.
- **tool_choice**: web-search request → `"required"`; `any` → `"required"`;
  `tool` → `{type:"function", name: alias}`; `none` → `"none"`; else `"auto"` if tools.
  `disable_parallel_tool_use` → `parallel_tool_calls:false`.
- **reasoning.effort**: `output_config.effort` (or `effort`): low/medium/high/xhigh
  as is, `max` → `xhigh`. Absent: thinking disabled/absent → `low`, else `medium`.
  Web-search request → `low`.
- **include**: `["reasoning.encrypted_content"]` + `"web_search_call.action.sources"`
  for web-search requests.
- **max_output_tokens**: `clamp(max_tokens, 16, MAX_OUTPUT_TOKENS)`.
- **prompt_cache_key**: `sha256(session_id from metadata.user_id JSON, else first 2000
  chars of instructions, + "|" + upstream model).hex[0..32]`.
- **text.format**: from `output_config.format` / `output_format` json_schema →
  `{type:"json_schema", name:"output", schema, strict:false}`.
- Always `store:false`, `stream:true`. Temperature, top_p, stop sequences, and
  `cache_control` are not forwarded (Copilot caches automatically *(verified)*).

## Reasoning signature

`"cpb1." + base64url(JSON {model, id, enc})`, where `enc` = `encrypted_content`.
Copilot never returns reasoning summaries *(verified: `summary: []`)*, so the
thinking text is empty unless summary/reasoning-text deltas appear.

## Response: Responses stream → Anthropic stream

Emit `message_start` (id `msg_…`, `model` = the client's model id, zero usage), then per upstream event:

| Upstream event | Emitted |
|---|---|
| `output_item.added` reasoning | `content_block_start` thinking `{thinking:"", signature:""}` |
| `reasoning_summary_text.delta` / `reasoning_text.delta` | `thinking_delta` |
| `output_item.done` reasoning | summary text as `thinking_delta` if not streamed; `signature_delta` (if `encrypted_content`); stop |
| `output_item.added` function_call | start `tool_use {id: call_id, name: unalias(name), input:{}}` |
| `function_call_arguments.delta` | `input_json_delta` |
| `output_item.done` function_call | full `arguments` as one `input_json_delta` if none streamed; stop |
| `output_text.delta` | start a text block per `(item_id, content_index)` on first delta; `text_delta` |
| `output_item.done` message | stop its text blocks; collect `url_citation`s; flush pending search results |
| `output_item.done` web_search_call (web-search request) | `server_tool_use {id:"srvtoolu_…", name:"web_search"}` + `input_json_delta {"query":…}` + stop; queue result |
| `completed` / `incomplete` | usage (below); incomplete `max_output_tokens` → `max_tokens`, `content_filter` → `refusal` |
| `failed` / `error` | `error` event, end of stream |

Queued search results are emitted after the answer message (or at the end of the stream) as
`web_search_tool_result {tool_use_id, content:[{type:"web_search_result", url, title,
encrypted_content:"", page_age:null}]}`. URLs come from `action.sources`, falling back to the
citations. Titles come from the source, then the citation title for that URL, then the URL.

End: stop any open blocks; `message_delta {stop_reason}` where `stop_reason` is `tool_use` if any function call
occurred and the reason would otherwise be `end_turn`; `message_stop`.

Stream integrity:
- Stop reading the upstream at the first terminal event (`completed`, `incomplete`, `failed`,
  `error`) and close the connection. The upstream body may stay open after it.
- **Only a terminal `completed`/`incomplete` produces `message_stop`.** An upstream body that
  ends without one is reported as an `error` event, or as HTTP 502 for non-streaming requests,
  and never as a normal `end_turn`.
- A data frame that is not JSON is a protocol error (an `error` event), not silently skipped.
  Non-streaming tool arguments that are not valid JSON are an error too.
- Decode UTF-8 per complete SSE frame, never per network chunk, because chunks split
  multi-byte characters.
- Accept request bodies up to at least 256 MB. Claude Code histories with images or PDFs
  exceed 2 MB.

**Usage**: `cache_read_input_tokens = input_tokens_details.cached_tokens`,
`cache_creation_input_tokens = input_tokens_details.cache_write_tokens`,
`input_tokens = input_tokens − both`, `output_tokens = output_tokens`.

## Errors and resilience

- Upstream non-2xx before streaming: retry 429/5xx/network errors up to
  `UPSTREAM_RETRIES` times, waiting `Retry-After` seconds or `1s·2^n` (max 20 s).
  Afterwards: if the body matches `context_length_exceeded | maximum context length |
  context window | too many tokens | prompt is too long`, return 400
  `invalid_request_error` `prompt is too long: <max number> tokens > <min number> maximum`
  (Claude Code compacts on this text). Otherwise return the status with an Anthropic error type
  (400 invalid_request, 401 authentication, 403 permission, 404 not_found,
  413 request_too_large, 429 rate_limit (+`retry-after`), 529 overloaded, else api_error).
- Streaming: `ping` event after `PING_MS` of silence.
- **Client disconnect must abort the upstream request** (stops token spend).
  Runtime notes *(verified on Windows)*: `Bun.serve` reports it (request signal /
  stream cancel). `node:http` under Bun does not. Node 22's fetch ignores
  `HTTPS_PROXY`. Any HTTP proxy on loopback hides disconnects entirely, so clients
  need `NO_PROXY=127.0.0.1,localhost`. Proxy env must be present at process start.
- Book every request in the usage log (aborted ones as errors).
