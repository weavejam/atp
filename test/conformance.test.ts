/**
 * Black-box conformance tests. The bridge runs as a subprocess (BRIDGE_CMD,
 * default `bun src/main.ts`) against a scripted mock of Copilot's
 * /responses endpoint, so any implementation (e.g. the Rust port) can be
 * checked with: BRIDGE_CMD="target/release/copilot-claude-bridge" bun test
 */
import { afterAll, beforeAll, describe, expect, test } from "bun:test";
import { tmpdir } from "node:os";
import { toolAlias } from "../src/codec";

// Loopback must never go through an HTTP proxy: a proxy keeps the upstream leg
// open after the client leaves, hiding disconnects (and adding latency).
process.env.NO_PROXY = process.env.no_proxy = ["127.0.0.1", "localhost", process.env.NO_PROXY].filter(Boolean).join(",");

type Json = any;
const mock = { requests: [] as Json[], aborted: 0, calls: new Map<string, number>() };

const frame = (o: Json) => `event: ${o.type}\ndata: ${JSON.stringify(o)}\n\n`;
const completed = (extra: Json = {}) => ({ type: "response.completed", response: { model: "mock-model", status: "completed", usage: { input_tokens: 100, output_tokens: 7, input_tokens_details: { cached_tokens: 60, cache_write_tokens: 10 } }, ...extra } });
const msgItem = (id: string, text: string, annotations: Json[] = []) => [
  { type: "response.output_item.added", item: { type: "message", id } },
  { type: "response.output_text.delta", item_id: id, content_index: 0, delta: text },
  { type: "response.output_item.done", item: { type: "message", id, content: [{ type: "output_text", text, annotations }] } },
];

const UTF8_TEXT = "你好，世界 🌍 naïve — ok";
type Special = "slow" | "bytewise" | "truncated" | "hangopen";

function scenario(body: Json): Json[] | Response | Special {
  const s = JSON.stringify(body.input);
  const tag = /SCENARIO:(\w+)/.exec(s)?.[1] ?? "text";
  const n = (mock.calls.get(tag) ?? 0) + 1;
  mock.calls.set(tag, n);
  switch (tag) {
    case "reasoning":
      return [
        { type: "response.output_item.added", item: { type: "reasoning", id: "rs_1" } },
        { type: "response.output_item.done", item: { type: "reasoning", id: "rs_1", summary: [{ type: "summary_text", text: "thought about it" }], encrypted_content: "ENC_SECRET" } },
        ...msgItem("m1", "ok"), completed(),
      ];
    case "tool": {
      const alias = body.tools.find((t: Json) => t.type === "function")?.name;
      return [
        { type: "response.output_item.added", item: { type: "function_call", id: "fc_1", call_id: "call_9", name: alias, arguments: "" } },
        { type: "response.function_call_arguments.delta", item_id: "fc_1", delta: '{"city":' },
        { type: "response.function_call_arguments.delta", item_id: "fc_1", delta: '"Paris"}' },
        { type: "response.output_item.done", item: { type: "function_call", id: "fc_1", call_id: "call_9", name: alias, arguments: '{"city":"Paris"}' } },
        completed(),
      ];
    }
    case "websearch":
      return [
        { type: "response.output_item.added", item: { type: "web_search_call", id: "ws_1" } },
        { type: "response.output_item.done", item: { type: "web_search_call", id: "ws_1", status: "completed", action: { type: "search", query: "bun latest", sources: [{ type: "url", url: "https://bun.com/blog" }] } } },
        ...msgItem("m1", "Bun 1.5 is latest.", [{ type: "url_citation", url: "https://bun.com/blog", title: "Bun Blog" }]),
        completed(),
      ];
    case "incomplete":
      return [...msgItem("m1", "partial"), { type: "response.incomplete", response: { model: "mock-model", incomplete_details: { reason: "max_output_tokens" }, usage: { input_tokens: 5, output_tokens: 5 } } }];
    case "rate":
      return n === 1 ? new Response("slow down", { status: 429, headers: { "retry-after": "1" } }) : [...msgItem("m1", "after retry"), completed()];
    case "overflow":
      return Response.json({ error: { code: "context_length_exceeded", message: "This model's maximum context length is 272000 tokens. However, your messages resulted in 300123 tokens." } }, { status: 400 });
    case "slow":
    case "bytewise":
    case "truncated":
    case "hangopen":
      return tag;
    default:
      return [...msgItem("m1", "hello"), completed()];
  }
}

let upstream: ReturnType<typeof Bun.serve>;
let bridge: ReturnType<typeof Bun.spawn>;
let base = "";

beforeAll(async () => {
  upstream = Bun.serve({
    port: 0,
    idleTimeout: 0,
    async fetch(req) {
      // Only POST /responses is scripted; e.g. GET /models (account warm-up) is "unknown".
      if (req.method !== "POST" || !new URL(req.url).pathname.endsWith("/responses")) return new Response("not found", { status: 404 });
      const body = await req.json();
      mock.requests.push(body);
      const s = scenario(body);
      if (s instanceof Response) return s;
      const enc = new TextEncoder();
      const stream = (events: Json[], opts: { chunk?: number; holdOpenMs?: number; close?: boolean }) =>
        new Response(new ReadableStream({
          async start(c) {
            const bytes = enc.encode(events.map(frame).join(""));
            const size = opts.chunk ?? bytes.length;
            for (let i = 0; i < bytes.length; i += size) c.enqueue(bytes.slice(i, i + size));
            if (opts.holdOpenMs) await Bun.sleep(opts.holdOpenMs);
            try { c.close(); } catch {}
          },
        }), { headers: { "content-type": "text/event-stream" } });
      // Every multi-byte character split across network chunks.
      if (s === "bytewise") return stream([...msgItem("m1", UTF8_TEXT), completed()], { chunk: 1 });
      // The upstream body ends cleanly but without a terminal event.
      if (s === "truncated") return stream(msgItem("m1", "half an ans"), {});
      // Terminal event delivered, but the body stays open for a while.
      if (s === "hangopen") return stream([...msgItem("m1", "done"), completed()], { holdOpenMs: 6000 });
      if (s === "slow") {
        return new Response(new ReadableStream({
          async start(c) {
            c.enqueue(enc.encode(frame({ type: "response.created", response: {} })));
            req.signal.addEventListener("abort", () => mock.aborted++);
            // SSE comments keep bytes flowing so a dead downstream socket is noticed.
            for (let i = 0; i < 20 && !req.signal.aborted; i++) { await Bun.sleep(250); try { c.enqueue(enc.encode(": wait\n\n")); } catch { mock.aborted++; return; } }
            try { for (const e of [...msgItem("m1", "late"), completed()]) c.enqueue(enc.encode(frame(e))); c.close(); } catch {}
          },
          cancel() { mock.aborted++; },
        }), { headers: { "content-type": "text/event-stream" } });
      }
      return new Response(s.map(frame).join(""), { headers: { "content-type": "text/event-stream" } });
    },
  });
  const port = 4300 + Math.floor(Math.random() * 500);
  // process.execPath, not "bun": on Windows `bun` may be a shim whose kill leaves bun.exe running.
  const cmd = process.env.BRIDGE_CMD ? process.env.BRIDGE_CMD.split(" ") : [process.execPath, "src/main.ts"];
  bridge = Bun.spawn(cmd, {
    env: { ...process.env, PORT: String(port), COPILOT_HOST: `http://127.0.0.1:${upstream.port}`, COPILOT_TOKEN: "test-token", USAGE_LOG: `${tmpdir()}/ccb-test-usage-${port}.jsonl`, ATP_AUTH: "off", DEBUG_LOG: process.env.TEST_DEBUG_LOG ?? "", PING_MS: "500", UPSTREAM_RETRIES: "2" },
    stdout: "ignore", stderr: "inherit",
  });
  base = `http://127.0.0.1:${port}`;
  for (let i = 0; i < 100; i++) { try { if ((await fetch(`${base}/health`)).ok) return; } catch {} await Bun.sleep(100); }
  throw new Error("bridge did not start");
});
afterAll(() => { bridge?.kill(); upstream?.stop(true); });

const post = (body: Json, path = "/v1/messages") =>
  fetch(base + path, { method: "POST", headers: { "content-type": "application/json", "anthropic-version": "2023-06-01" }, body: JSON.stringify(body) }).then((r) => Object.assign(r, { json: (): Promise<Json> => Response.prototype.json.call(r) }));
const user = (text: string) => [{ role: "user", content: text }];
/** SSE events of a response. Comment-only frames (": ...") are legal SSE and ignored, as clients do. */
async function events(res: Response) {
  const text = await res.text();
  return text
    .split("\n\n")
    .map((f) => f.split("\n").filter((l) => l.startsWith("data:")).map((l) => l.slice(5).trimStart()).join("\n"))
    .filter(Boolean)
    .map((d) => JSON.parse(d));
}
const last = () => mock.requests.at(-1);

describe("request translation", () => {
  test("model mapping, [1m] marker, system -> instructions, effort", async () => {
    await (await post({ model: "claude-opus-5-5[1m]", max_tokens: 100, system: [{ type: "text", text: "SYS" }], thinking: { type: "adaptive" }, output_config: { effort: "max" }, messages: user("hi") })).json();
    expect(last().model).toBe("gpt-6.3-astra");
    expect(last().instructions).toBe("SYS");
    expect(last().reasoning).toEqual({ effort: "xhigh" });
    expect(last().store).toBe(false);
    expect(last().include).toContain("reasoning.encrypted_content");
    await (await post({ model: "claude-haiku-5-5", max_tokens: 50, messages: user("hi") })).json();
    expect(last().model).toBe("gpt-5.4-nano");
    expect(last().reasoning).toEqual({ effort: "low" });
  });

  test("tool_use / tool_result history, long tool names aliased", async () => {
    const long = "mcp__plugin_some-very-long-server-name__a_really_long_tool_name_exceeding_limits";
    await (await post({
      model: "claude-opus-5-5", max_tokens: 100,
      tools: [{ name: long, description: "d", input_schema: { type: "object", properties: {} } }],
      messages: [
        { role: "user", content: "go" },
        { role: "assistant", content: [{ type: "text", text: "calling" }, { type: "tool_use", id: "toolu_1", name: long, input: { a: 1 } }] },
        { role: "user", content: [{ type: "tool_result", tool_use_id: "toolu_1", content: "result text" }, { type: "text", text: "next" }] },
      ],
    })).json();
    const r = last();
    const alias = toolAlias(long);
    expect(alias.length).toBeLessThanOrEqual(64);
    expect(r.tools[0].name).toBe(alias);
    expect(r.input.map((i: Json) => i.type ?? i.role)).toEqual(["user", "assistant", "function_call", "function_call_output", "user"]);
    expect(r.input[2]).toMatchObject({ call_id: "toolu_1", name: alias, arguments: '{"a":1}' });
    expect(r.input[3]).toMatchObject({ call_id: "toolu_1", output: "result text" });
  });

  test("images and PDFs, including inside tool results", async () => {
    const img = { type: "image", source: { type: "base64", media_type: "image/png", data: "AAAA" } };
    await (await post({
      model: "claude-opus-5-5", max_tokens: 100,
      messages: [
        { role: "user", content: [{ type: "document", title: "spec", source: { type: "base64", media_type: "application/pdf", data: "JVBERi0=" } }, { type: "text", text: "read" }] },
        { role: "assistant", content: [{ type: "tool_use", id: "t1", name: "Read", input: {} }] },
        { role: "user", content: [{ type: "tool_result", tool_use_id: "t1", content: [{ type: "text", text: "screenshot:" }, img] }] },
      ],
    })).json();
    const r = last();
    expect(r.input[0].content[0]).toMatchObject({ type: "input_file", file_data: "data:application/pdf;base64,JVBERi0=" });
    expect(r.input[2].output).toEqual([{ type: "input_text", text: "screenshot:" }, { type: "input_image", image_url: "data:image/png;base64,AAAA" }]);
  });

  test("deferred tools load only after tool_reference", async () => {
    const tools = [
      { name: "ToolSearch", input_schema: { type: "object", properties: {} } },
      { name: "mcp__x__alpha", defer_loading: true, input_schema: { type: "object", properties: {} } },
      { name: "mcp__x__beta", defer_loading: true, input_schema: { type: "object", properties: {} } },
    ];
    await (await post({ model: "claude-opus-5-5", max_tokens: 50, tools, messages: user("find alpha") })).json();
    expect(last().tools.map((t: Json) => t.name)).toEqual(["ToolSearch"]);
    await (await post({
      model: "claude-opus-5-5", max_tokens: 50, tools,
      messages: [
        { role: "user", content: "find alpha" },
        { role: "assistant", content: [{ type: "tool_use", id: "ts1", name: "ToolSearch", input: { query: "alpha" } }] },
        { role: "user", content: [{ type: "tool_result", tool_use_id: "ts1", content: [{ type: "tool_reference", tool_name: "mcp__x__alpha" }] }] },
      ],
    })).json();
    expect(last().tools.map((t: Json) => t.name)).toEqual(["ToolSearch", "mcp__x__alpha"]);
    expect(last().input.at(-1).output).toContain("mcp__x__alpha");
  });

  test("structured output and forced tool choice", async () => {
    await (await post({ model: "claude-haiku-5-5", max_tokens: 50, output_config: { format: { type: "json_schema", schema: { type: "object" } } }, tools: [{ name: "T", input_schema: { type: "object" } }], tool_choice: { type: "tool", name: "T", disable_parallel_tool_use: true }, messages: user("x") })).json();
    expect(last().text.format).toMatchObject({ type: "json_schema", schema: { type: "object" } });
    expect(last().tool_choice).toEqual({ type: "function", name: "T" });
    expect(last().parallel_tool_calls).toBe(false);
  });
});

describe("response translation", () => {
  test("non-streaming text with usage incl. cache split", async () => {
    const m: Json = await (await post({ model: "claude-opus-5-5", max_tokens: 50, messages: user("hi") })).json();
    expect(m.content).toEqual([{ type: "text", text: "hello" }]);
    expect(m.stop_reason).toBe("end_turn");
    expect(m.usage).toEqual({ input_tokens: 30, output_tokens: 7, cache_read_input_tokens: 60, cache_creation_input_tokens: 10 });
  });

  test("streaming event order", async () => {
    const ev = await events(await post({ model: "claude-opus-5-5", max_tokens: 50, stream: true, messages: user("hi") }));
    expect(ev.map((e) => e.type)).toEqual(["message_start", "content_block_start", "content_block_delta", "content_block_stop", "message_delta", "message_stop"]);
  });

  test("reasoning -> thinking block with signature, replayed next turn to same model only", async () => {
    const m: Json = await (await post({ model: "claude-opus-5-5", max_tokens: 50, thinking: { type: "adaptive" }, messages: user("SCENARIO:reasoning") })).json();
    expect(m.content[0].type).toBe("thinking");
    expect(m.content[0].thinking).toBe("thought about it");
    expect(m.content[0].signature).toStartWith("cpb1.");
    const history = [{ role: "user", content: "SCENARIO:reasoning" }, { role: "assistant", content: m.content }, { role: "user", content: "again" }];
    await (await post({ model: "claude-opus-5-5", max_tokens: 50, messages: history })).json();
    expect(last().input[1]).toEqual({ type: "reasoning", id: "rs_1", summary: [], encrypted_content: "ENC_SECRET" });
    await (await post({ model: "claude-haiku-5-5", max_tokens: 50, messages: history })).json();
    expect(last().input.some((i: Json) => i.type === "reasoning")).toBe(false);
  });

  test("function call streamed as tool_use with original name", async () => {
    const long = "mcp__weather-service-with-a-very-long-name__get_current_weather_for_city_v2";
    const ev = await events(await post({ model: "claude-opus-5-5", max_tokens: 50, stream: true, tools: [{ name: long, input_schema: { type: "object" } }], messages: user("SCENARIO:tool") }));
    const start = ev.find((e) => e.type === "content_block_start");
    expect(start.content_block).toMatchObject({ type: "tool_use", id: "call_9", name: long });
    expect(ev.filter((e) => e.delta?.type === "input_json_delta").map((e) => e.delta.partial_json).join("")).toBe('{"city":"Paris"}');
    expect(ev.find((e) => e.type === "message_delta").delta.stop_reason).toBe("tool_use");
  });

  test("web search side query -> server_tool_use + web_search_tool_result + text", async () => {
    const m: Json = await (await post({ model: "claude-opus-5-5", max_tokens: 500, tools: [{ type: "web_search_20250305", name: "web_search", max_uses: 8, allowed_domains: ["bun.com"] }], tool_choice: { type: "tool", name: "web_search" }, messages: user("SCENARIO:websearch") })).json();
    expect(last().tools).toEqual([{ type: "web_search", filters: { allowed_domains: ["bun.com"] } }]);
    expect(last().tool_choice).toBe("required");
    expect(m.content.map((b: Json) => b.type)).toEqual(["server_tool_use", "text", "web_search_tool_result"]);
    expect(m.content[0]).toMatchObject({ name: "web_search", input: { query: "bun latest" } });
    expect(m.content[2].tool_use_id).toBe(m.content[0].id);
    expect(m.content[2].content[0]).toMatchObject({ type: "web_search_result", url: "https://bun.com/blog", title: "Bun Blog" }); // title from citation
  });

  test("incomplete -> max_tokens", async () => {
    const m: Json = await (await post({ model: "claude-opus-5-5", max_tokens: 5, messages: user("SCENARIO:incomplete") })).json();
    expect(m.stop_reason).toBe("max_tokens");
  });
});

describe("stream integrity", () => {
  test("UTF-8 split across network chunks arrives intact", async () => {
    const m: Json = await (await post({ model: "claude-opus-5-5", max_tokens: 50, messages: user("SCENARIO:bytewise") })).json();
    expect(m.content[0].text).toBe(UTF8_TEXT);
    const ev = await events(await post({ model: "claude-opus-5-5", max_tokens: 50, stream: true, messages: user("SCENARIO:bytewise") }));
    expect(ev.filter((e) => e.delta?.type === "text_delta").map((e) => e.delta.text).join("")).toBe(UTF8_TEXT);
  });

  test("upstream EOF before completion is an error, not end_turn", async () => {
    const res = await post({ model: "claude-opus-5-5", max_tokens: 50, messages: user("SCENARIO:truncated") });
    expect(res.status).toBe(502);
    const ev = await events(await post({ model: "claude-opus-5-5", max_tokens: 50, stream: true, messages: user("SCENARIO:truncated") }));
    expect(ev.at(-1).type).toBe("error");
    expect(ev.some((e) => e.type === "message_stop")).toBe(false);
  });

  test("completion is delivered at the terminal event even if the body stays open", async () => {
    const t0 = Date.now();
    const m: Json = await (await post({ model: "claude-opus-5-5", max_tokens: 50, messages: user("SCENARIO:hangopen") })).json();
    expect(m.content[0].text).toBe("done");
    const ev = await events(await post({ model: "claude-opus-5-5", max_tokens: 50, stream: true, messages: user("SCENARIO:hangopen") }));
    expect(ev.at(-1).type).toBe("message_stop");
    expect(Date.now() - t0).toBeLessThan(5000);
  }, 20000);

  test("large request bodies (> 2 MB) are accepted", async () => {
    const big = "x".repeat(3 * 1024 * 1024);
    const res = await post({ model: "claude-opus-5-5", max_tokens: 50, messages: user(big) });
    expect(res.status).toBe(200);
  });
});

describe("resilience", () => {
  test("429 is retried honoring retry-after", async () => {
    const t0 = Date.now();
    const m: Json = await (await post({ model: "claude-opus-5-5", max_tokens: 50, messages: user("SCENARIO:rate") })).json();
    expect(m.content[0].text).toBe("after retry");
    expect(Date.now() - t0).toBeGreaterThanOrEqual(900);
  });

  test("context overflow maps to Anthropic 'prompt is too long'", async () => {
    const res = await post({ model: "claude-opus-5-5", max_tokens: 50, messages: user("SCENARIO:overflow") });
    expect(res.status).toBe(400);
    const e: Json = await res.json();
    expect(e.error.type).toBe("invalid_request_error");
    expect(e.error.message).toBe("prompt is too long: 300123 tokens > 272000 maximum");
  });

  test("keepalive pings during long upstream silence", async () => {
    const res = await post({ model: "claude-opus-5-5", max_tokens: 50, stream: true, messages: user("SCENARIO:slow") });
    const ev = await events(res);
    expect(ev.filter((e) => e.type === "ping").length).toBeGreaterThanOrEqual(3);
    expect(ev.at(-1).type).toBe("message_stop");
  }, 15000);

  test("client disconnect aborts the upstream request", async () => {
    // Checked on both sides: the mock sees its stream cancelled, and the bridge
    // books the request as aborted (/usage) well before the mock's ~5 s natural end.
    const errors = async () => {
      const u: Json = await (await fetch(`${base}/usage`)).json();
      return Object.values(u).flatMap((d: Json) => Object.values(d)).reduce((n: number, m: Json) => n + m.errors, 0);
    };
    const [errorsBefore, abortedBefore] = [await errors(), mock.aborted];
    const t0 = Date.now();
    const ctl = new AbortController();
    const res = await fetch(base + "/v1/messages", { method: "POST", signal: ctl.signal, headers: { "content-type": "application/json" }, body: JSON.stringify({ model: "claude-opus-5-5", max_tokens: 50, stream: true, messages: user("SCENARIO:slow") }) });
    await res.body!.getReader().read();
    ctl.abort();
    let errorsAfter = errorsBefore;
    for (let i = 0; i < 30 && (errorsAfter === errorsBefore || mock.aborted === abortedBefore); i++) { await Bun.sleep(100); errorsAfter = await errors(); }
    expect(errorsAfter).toBe(errorsBefore + 1);
    expect(mock.aborted).toBeGreaterThan(abortedBefore);
    expect(Date.now() - t0).toBeLessThan(4000);
  }, 15000);

  test("count_tokens uses a real tokenizer and skips deferred tools", async () => {
    const small: Json = await (await post({ model: "claude-opus-5-5", messages: user("hello world") }, "/v1/messages/count_tokens")).json();
    const withTools: Json = await (await post({ model: "claude-opus-5-5", messages: user("hello world"), tools: [{ name: "A", description: "x".repeat(400), input_schema: {} }, { name: "B", defer_loading: true, description: "y".repeat(4000), input_schema: {} }] }, "/v1/messages/count_tokens")).json();
    expect(small.input_tokens).toBeGreaterThan(0);
    expect(withTools.input_tokens - small.input_tokens).toBeGreaterThan(40);
    expect(withTools.input_tokens - small.input_tokens).toBeLessThan(400);
  });
});
