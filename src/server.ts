import { appendFileSync } from "node:fs";
import { getToken } from "./auth";
import { config } from "./config";
import { translateRequest } from "./request";
import { collectMessage, readSse, sse, translateStream, type StreamResult } from "./response";
import { countTokens } from "./tokens";
import { recordUsage, summarizeUsage } from "./usage";

// Runtime: Bun.serve. It reports client disconnects (req.signal / stream cancel),
// and Bun's fetch honors HTTPS_PROXY/NO_PROXY for the upstream connection.
// (node:http under Bun does not report disconnects; Node 22's fetch ignores proxy env.)

const debug = (o: unknown) => {
  if (config.debugLog) appendFileSync(config.debugLog, JSON.stringify({ t: new Date().toISOString(), ...(o as object) }) + "\n");
};

export function errorResponse(status: number, message: string, headers: Record<string, string> = {}) {
  const type =
    status === 400 ? "invalid_request_error" : status === 401 ? "authentication_error" : status === 403 ? "permission_error"
    : status === 404 ? "not_found_error" : status === 413 ? "request_too_large" : status === 429 ? "rate_limit_error"
    : status === 529 ? "overloaded_error" : "api_error";
  return Response.json({ type: "error", error: { type, message } }, { status, headers });
}

/** Upstream context overflow -> Anthropic's wording, so Claude Code compacts and retries. */
export function contextOverflow(text: string): string | null {
  if (!/context_length_exceeded|maximum context length|context window|too many tokens|prompt is too long/i.test(text)) return null;
  const nums = [...text.matchAll(/(\d[\d,]{3,})/g)].map((m) => Number(m[1]!.replace(/,/g, "")));
  const [a, b] = nums.length >= 2 ? [Math.max(...nums), Math.min(...nums)] : [0, 0];
  return a && b ? `prompt is too long: ${a} tokens > ${b} maximum` : "prompt is too long";
}

const sleep = (ms: number, signal: AbortSignal) =>
  new Promise<void>((resolve, reject) => {
    if (signal.aborted) return reject(signal.reason);
    const t = setTimeout(resolve, ms);
    signal.addEventListener("abort", () => { clearTimeout(t); reject(signal.reason); }, { once: true });
  });

async function callUpstream(body: unknown, signal: AbortSignal): Promise<Response> {
  let refreshed = false;
  for (let attempt = 0; ; attempt++) {
    let res: Response | null = null;
    try {
      res = await fetch(`${config.upstream}/responses`, {
        method: "POST",
        signal,
        headers: {
          Authorization: `Bearer ${await getToken()}`,
          "Copilot-Integration-Id": config.integrationId,
          "content-type": "application/json",
          accept: "text/event-stream",
        },
        body: JSON.stringify(body),
      });
    } catch (e) {
      if (signal.aborted || attempt >= config.retries) throw e;
    }
    if (res?.ok) return res;
    if (res?.status === 401 && !refreshed && !config.staticToken) { refreshed = true; await getToken(true); continue; }
    const retryable = !res || res.status === 429 || res.status >= 500;
    if (!retryable || attempt >= config.retries) return res!;
    const ra = Number(res?.headers.get("retry-after"));
    const wait = Math.min(Number.isFinite(ra) && ra > 0 ? ra * 1000 : 1000 * 2 ** attempt, 20_000);
    debug({ kind: "retry", status: res?.status, attempt, wait });
    await res?.body?.cancel().catch(() => {});
    await sleep(wait, signal);
  }
}

const zeroUsage = () => ({ input_tokens: 0, output_tokens: 0, cache_read_input_tokens: 0, cache_creation_input_tokens: 0 });

async function handleMessages(req: Request): Promise<Response> {
  const started = Date.now();
  const payload: any = await req.json();
  const t = translateRequest(payload);
  debug({
    kind: "req", clientModel: payload.model, upstreamModel: t.upstreamModel, stream: !!payload.stream,
    items: t.body.input.length, reasoningReplayed: t.body.input.filter((i: any) => i.type === "reasoning").length,
    tools: t.body.tools?.length ?? 0, deferredOffered: (payload.tools ?? []).filter((x: any) => x.defer_loading).length,
    effort: t.body.reasoning?.effort, webSearch: t.webSearch,
  });

  // The client going away aborts the upstream request, so no more tokens are spent.
  const abort = new AbortController();
  const onClientGone = (why: string) => { if (!abort.signal.aborted) { debug({ kind: "client_abort", why }); abort.abort(new Error(why)); } };
  req.signal.addEventListener("abort", () => onClientGone("request signal"), { once: true });

  let upstream: Response;
  try {
    upstream = await callUpstream(t.body, abort.signal);
  } catch (e) {
    return errorResponse(502, `upstream unreachable: ${String(e)}`);
  }
  if (!upstream.ok) {
    const text = await upstream.text();
    debug({ kind: "http_error", status: upstream.status, text: text.slice(0, 800) });
    recordUsage({ t: new Date().toISOString(), clientModel: payload.model, upstreamModel: t.upstreamModel, usage: zeroUsage(), stop: "error", ms: Date.now() - started, error: `${upstream.status}` });
    const overflow = contextOverflow(text);
    if (overflow) return errorResponse(400, overflow);
    const ra = upstream.headers.get("retry-after");
    return errorResponse(upstream.status, text.slice(0, 2000) || upstream.statusText, ra ? { "retry-after": ra } : {});
  }

  const result: StreamResult = { usage: zeroUsage(), stopReason: "end_turn", upstreamModel: t.upstreamModel };
  const frames = translateStream(readSse(upstream.body!), { clientModel: payload.model, upstreamModel: t.upstreamModel, toolNames: t.toolNames, webSearch: t.webSearch }, result);
  let booked = false;
  const finish = () => {
    if (booked) return;
    booked = true;
    debug({ kind: "done", upstreamModel: result.upstreamModel, stop: result.stopReason, reasoningItems: result.reasoningItems ?? 0, usage: result.usage, ms: Date.now() - started, error: result.error });
    recordUsage({ t: new Date().toISOString(), clientModel: payload.model, upstreamModel: result.upstreamModel, usage: result.usage, stop: result.stopReason, ms: Date.now() - started, error: result.error ?? (abort.signal.aborted ? "client aborted" : undefined) });
  };

  if (!payload.stream) {
    try {
      const r = await collectMessage(frames);
      return Response.json(r.body, { status: r.status });
    } catch (e) {
      result.error = String(e);
      return errorResponse(502, `stream interrupted: ${String(e)}`);
    } finally {
      finish();
    }
  }

  const enc = new TextEncoder();
  let ping: ReturnType<typeof setInterval> | undefined;
  return new Response(
    new ReadableStream({
      async start(controller) {
        let last = Date.now();
        const send = (s: string) => { last = Date.now(); controller.enqueue(enc.encode(s)); };
        ping = setInterval(() => {
          if (Date.now() - last >= config.pingMs) { try { send(sse("ping", { type: "ping" })); } catch { onClientGone("ping write failed"); } }
        }, Math.max(250, config.pingMs / 2));
        try {
          for await (const f of frames) {
            if (abort.signal.aborted) break;
            send(f);
          }
        } catch (e) {
          if (!abort.signal.aborted) {
            result.error = String(e);
            try { send(sse("error", { type: "error", error: { type: "api_error", message: `stream interrupted: ${String(e)}` } })); } catch {}
          }
        } finally {
          clearInterval(ping);
          finish();
          try { controller.close(); } catch {}
        }
      },
      cancel() {
        clearInterval(ping);
        onClientGone("stream cancelled");
      },
    }),
    { headers: { "content-type": "text/event-stream", "cache-control": "no-cache", connection: "keep-alive" } },
  );
}

export function startServer() {
  return Bun.serve({
    port: config.port,
    hostname: config.host,
    idleTimeout: 0,
    async fetch(req) {
      const url = new URL(req.url);
      const path = url.pathname;
      try {
        if (req.method === "POST" && path.endsWith("/v1/messages")) return await handleMessages(req);
        if (req.method === "POST" && path.endsWith("/v1/messages/count_tokens")) return Response.json({ input_tokens: countTokens(await req.json()) });
        if (path === "/health") return Response.json({ ok: true, upstream: config.upstream, models: config.models });
        if (path === "/usage") return Response.json(summarizeUsage(Number(url.searchParams.get("days") ?? 7)));
        if (req.method === "HEAD" || path === "/") return new Response("copilot-claude-bridge");
        return errorResponse(404, `no route for ${req.method} ${path}`);
      } catch (e) {
        debug({ kind: "exception", error: String(e), stack: (e as Error)?.stack });
        return errorResponse(500, `bridge error: ${String(e)}`);
      }
    },
  });
}
