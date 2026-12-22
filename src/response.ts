import { encodeSignature } from "./codec";

type Json = any;

export interface Usage {
  input_tokens: number;
  output_tokens: number;
  cache_read_input_tokens: number;
  cache_creation_input_tokens: number;
}

export interface StreamResult {
  usage: Usage;
  stopReason: string;
  upstreamModel: string;
  error?: string;
  /** Reasoning items handed to the client as signed thinking blocks. */
  reasoningItems?: number;
}

export const sse = (event: string, data: unknown) => `event: ${event}\ndata: ${JSON.stringify(data)}\n\n`;

/** Parses an SSE byte stream into JSON event payloads. */
export async function* readSse(body: ReadableStream<Uint8Array>): AsyncGenerator<Json> {
  const reader = body.getReader();
  const dec = new TextDecoder();
  let buf = "";
  try {
    while (true) {
      const { done, value } = await reader.read();
      if (done) break;
      buf += dec.decode(value, { stream: true }).replace(/\r\n/g, "\n");
      let k: number;
      while ((k = buf.indexOf("\n\n")) >= 0) {
        const frame = buf.slice(0, k);
        buf = buf.slice(k + 2);
        const data = frame.split("\n").filter((l) => l.startsWith("data:")).map((l) => l.slice(5).trimStart()).join("\n");
        if (!data || data === "[DONE]") continue;
        try { yield JSON.parse(data); } catch { /* ignore malformed frame */ }
      }
    }
  } finally {
    // Also on early exit (terminal event seen, client gone): close the upstream body.
    await reader.cancel().catch(() => {});
  }
}

/**
 * Translates upstream OpenAI Responses stream events into Anthropic Messages
 * SSE frames. `result` is filled in as the stream completes.
 */
export async function* translateStream(
  events: AsyncIterable<Json>,
  opts: { clientModel: string; upstreamModel: string; toolNames: Map<string, string>; webSearch: boolean },
  result: StreamResult,
): AsyncGenerator<string> {
  const msgId = "msg_" + crypto.randomUUID().replace(/-/g, "").slice(0, 24);
  yield sse("message_start", {
    type: "message_start",
    message: { id: msgId, type: "message", role: "assistant", model: opts.clientModel, content: [], stop_reason: null, stop_sequence: null, usage: { input_tokens: 0, output_tokens: 0 } },
  });

  const open = new Map<string, number>();
  const streamedArgs = new Set<string>();
  const streamedThinking = new Set<string>();
  let next = 0;
  let sawToolUse = false;
  let stop = "end_turn";
  let terminal = false;
  const citations: Json[] = [];
  // Search results are emitted once the answer is done, so titles can come from
  // its url_citation annotations (Copilot's action.sources carry only URLs).
  const pendingSearches: { id: string; sources: Json[] }[] = [];

  const start = (key: string, block: Json) => {
    const index = next++;
    open.set(key, index);
    return sse("content_block_start", { type: "content_block_start", index, content_block: block });
  };
  const delta = (key: string, d: Json) => sse("content_block_delta", { type: "content_block_delta", index: open.get(key), delta: d });
  function* close(prefix: string) {
    for (const [key, index] of [...open]) {
      if (key === prefix || key.startsWith(prefix + ":")) {
        open.delete(key);
        yield sse("content_block_stop", { type: "content_block_stop", index });
      }
    }
  }
  function* searchResult(toolUseId: string, sources: Json[]) {
    const titles = new Map<string, string>();
    for (const c of citations) if (c.url && c.title) titles.set(c.url, c.title);
    const seen = new Set<string>();
    const content = (sources.length ? sources : citations)
      .filter((s) => s?.url && !seen.has(s.url) && seen.add(s.url))
      .map((s) => ({ type: "web_search_result", url: s.url, title: s.title ?? titles.get(s.url) ?? s.url, encrypted_content: "", page_age: null }));
    const key = `wsr:${toolUseId}`;
    yield start(key, { type: "web_search_tool_result", tool_use_id: toolUseId, content });
    yield* close(key);
  }

  for await (const ev of events) {
    switch (ev.type) {
      case "response.output_item.added": {
        const item = ev.item ?? {};
        if (item.type === "reasoning") yield start(item.id, { type: "thinking", thinking: "", signature: "" });
        else if (item.type === "function_call") {
          sawToolUse = true;
          yield start(item.id, { type: "tool_use", id: item.call_id, name: opts.toolNames.get(item.name) ?? item.name, input: {} });
        }
        break;
      }
      case "response.reasoning_summary_text.delta":
      case "response.reasoning_text.delta":
        if (open.has(ev.item_id)) {
          streamedThinking.add(ev.item_id);
          yield delta(ev.item_id, { type: "thinking_delta", thinking: ev.delta });
        }
        break;
      case "response.output_text.delta": {
        const key = `${ev.item_id}:${ev.content_index ?? 0}`;
        if (!open.has(key)) yield start(key, { type: "text", text: "" });
        yield delta(key, { type: "text_delta", text: ev.delta });
        break;
      }
      case "response.function_call_arguments.delta":
        if (open.has(ev.item_id) && ev.delta) {
          streamedArgs.add(ev.item_id);
          yield delta(ev.item_id, { type: "input_json_delta", partial_json: ev.delta });
        }
        break;
      case "response.output_item.done": {
        const item = ev.item ?? {};
        if (item.type === "reasoning" && open.has(item.id)) {
          const summary = (item.summary ?? []).map((s: Json) => s.text ?? "").join("\n\n");
          if (summary && !streamedThinking.has(item.id)) yield delta(item.id, { type: "thinking_delta", thinking: summary });
          if (item.encrypted_content) {
            result.reasoningItems = (result.reasoningItems ?? 0) + 1;
            yield delta(item.id, { type: "signature_delta", signature: encodeSignature({ model: opts.upstreamModel, id: item.id, enc: item.encrypted_content }) });
          }
          yield* close(item.id);
        } else if (item.type === "function_call") {
          if (!streamedArgs.has(item.id) && item.arguments) yield delta(item.id, { type: "input_json_delta", partial_json: item.arguments });
          yield* close(item.id);
        } else if (item.type === "message") {
          for (const c of item.content ?? []) for (const a of c.annotations ?? []) if (a.type === "url_citation") citations.push(a);
          yield* close(item.id);
          while (pendingSearches.length) { const p = pendingSearches.shift()!; yield* searchResult(p.id, p.sources); }
        } else if (item.type === "web_search_call" && opts.webSearch) {
          const id = "srvtoolu_" + String(item.id ?? crypto.randomUUID()).replace(/[^a-zA-Z0-9]/g, "").slice(-24);
          const query = item.action?.query ?? item.action?.queries?.[0] ?? "";
          const key = `wsu:${id}`;
          yield start(key, { type: "server_tool_use", id, name: "web_search", input: {} });
          yield delta(key, { type: "input_json_delta", partial_json: JSON.stringify({ query }) });
          yield* close(key);
          pendingSearches.push({ id, sources: item.action?.sources ?? [] });
        }
        break;
      }
      case "response.completed":
      case "response.incomplete": {
        const r = ev.response ?? {};
        const u = r.usage ?? {};
        const cached = u.input_tokens_details?.cached_tokens ?? 0;
        const written = u.input_tokens_details?.cache_write_tokens ?? 0;
        result.usage = {
          input_tokens: Math.max((u.input_tokens ?? 0) - cached - written, 0),
          output_tokens: u.output_tokens ?? 0,
          cache_read_input_tokens: cached,
          cache_creation_input_tokens: written,
        };
        if (r.model) result.upstreamModel = r.model;
        if (ev.type === "response.incomplete") {
          const why = r.incomplete_details?.reason;
          stop = why === "max_output_tokens" ? "max_tokens" : why === "content_filter" ? "refusal" : "end_turn";
        }
        terminal = true;
        break;
      }
      case "response.failed":
      case "error": {
        const err = ev.response?.error ?? ev.error ?? ev;
        result.error = typeof err?.message === "string" ? err.message : JSON.stringify(err).slice(0, 500);
        yield sse("error", { type: "error", error: { type: "api_error", message: result.error } });
        return;
      }
    }
    // Stop at the terminal event: the upstream body may stay open after it.
    if (terminal) break;
  }

  // A stream that just stops is reported as interrupted, never as a normal end_turn.
  if (!terminal) {
    result.error = "upstream stream ended before the response completed";
    yield sse("error", { type: "error", error: { type: "api_error", message: result.error } });
    return;
  }
  while (pendingSearches.length) { const p = pendingSearches.shift()!; yield* searchResult(p.id, p.sources); }
  for (const [, index] of open) yield sse("content_block_stop", { type: "content_block_stop", index });
  if (sawToolUse && stop === "end_turn") stop = "tool_use";
  result.stopReason = stop;
  yield sse("message_delta", { type: "message_delta", delta: { stop_reason: stop, stop_sequence: null }, usage: result.usage });
  yield sse("message_stop", { type: "message_stop" });
}

/** Folds Anthropic SSE frames into one non-streaming Messages response. */
export async function collectMessage(frames: AsyncIterable<string>): Promise<{ status: number; body: Json }> {
  let msg: Json = null;
  const blocks: Json[] = [];
  const json: Record<number, string> = {};
  for await (const f of frames) {
    const ev = JSON.parse(f.slice(f.indexOf("data: ") + 6));
    if (ev.type === "message_start") msg = ev.message;
    else if (ev.type === "content_block_start") blocks[ev.index] = structuredClone(ev.content_block);
    else if (ev.type === "content_block_delta") {
      const b = blocks[ev.index];
      const d = ev.delta;
      if (d.type === "text_delta") b.text += d.text;
      else if (d.type === "thinking_delta") b.thinking += d.thinking;
      else if (d.type === "signature_delta") b.signature = d.signature;
      else if (d.type === "input_json_delta") json[ev.index] = (json[ev.index] ?? "") + d.partial_json;
    } else if (ev.type === "message_delta") {
      msg.stop_reason = ev.delta.stop_reason;
      msg.usage = ev.usage;
    } else if (ev.type === "error") return { status: 502, body: ev };
  }
  for (const [i, s] of Object.entries(json)) {
    try { blocks[+i].input = JSON.parse(s || "{}"); } catch { blocks[+i].input = {}; }
  }
  msg.content = blocks.filter(Boolean);
  return { status: 200, body: msg };
}
