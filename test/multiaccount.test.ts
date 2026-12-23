/**
 * Multi-account black-box tests for atp (Rust): token exchange, session stickiness, model-aware
 * routing, failover on rate limits, and the account CLI. A mock plays both GitHub (token
 * exchange, /user, /copilot_internal/user) and the Copilot API (/models, /responses).
 * Run: bun test test/multiaccount.test.ts   (needs rust/target/release/atp(.exe))
 */
import { afterAll, beforeAll, describe, expect, test } from "bun:test";
import { mkdtempSync, writeFileSync, readFileSync, existsSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

process.env.NO_PROXY = process.env.no_proxy = ["127.0.0.1", "localhost", process.env.NO_PROXY].filter(Boolean).join(",");
const ATP = join(import.meta.dir, "..", "rust", "target", "release", process.platform === "win32" ? "atp.exe" : "atp");

type Json = any;
const seen: { account: string; model: string; session: string }[] = [];
const rateLimited = new Set<string>(); // accounts whose /responses answers 429
const flags = { outage: false, retryAfter: "30" };
// gh token -> account; acct-c lacks the big model
const ACCOUNTS: Record<string, { login: string; models: string[] }> = {
  "ghu_A": { login: "alice", models: ["big-model", "small-model"] },
  "ghu_B": { login: "bob", models: ["big-model", "small-model"] },
  "ghu_C": { login: "carol", models: ["small-model"] },
  "ghu_D": { login: "dave", models: ["big-model", "small-model"] },
};

let mock: ReturnType<typeof Bun.serve>;
let base = "";
let home = "";
let server: ReturnType<typeof Bun.spawn> | null = null;
const port = 4600 + Math.floor(Math.random() * 300);

const frame = (o: Json) => `event: ${o.type}\ndata: ${JSON.stringify(o)}\n\n`;
function reply(text: string) {
  return [
    { type: "response.output_item.added", item: { type: "message", id: "m1" } },
    { type: "response.output_text.delta", item_id: "m1", content_index: 0, delta: text },
    { type: "response.output_item.done", item: { type: "message", id: "m1", content: [{ type: "output_text", text }] } },
    { type: "response.completed", response: { usage: { input_tokens: 10, output_tokens: 2 } } },
  ].map(frame).join("");
}

function env(extra: Record<string, string> = {}) {
  return { ...process.env, ATP_HOME: home, ATP_GITHUB_API: `http://127.0.0.1:${mock.port}/gh`, ATP_GITHUB_WEB: `http://127.0.0.1:${mock.port}/web`, USAGE_LOG: "", COPILOT_TOKEN: "", COPILOT_HOST: "", MODEL_MAP: JSON.stringify({ opus: "big-model", haiku: "small-model" }), PING_MS: "500", ATP_AUTH: "off", ...extra };
}

async function atp(args: string[], stdin?: string) {
  const p = Bun.spawn([ATP, ...args], { env: env(), stdout: "pipe", stderr: "pipe", stdin: stdin !== undefined ? new Blob([stdin]) : "ignore" });
  const [out, err] = [await new Response(p.stdout).text(), await new Response(p.stderr).text()];
  return { code: await p.exited, out, err };
}

beforeAll(async () => {
  mock = Bun.serve({
    port: 0,
    async fetch(req) {
      const url = new URL(req.url);
      const auth = req.headers.get("authorization") ?? "";
      const ghTok = auth.replace(/^token /, "");
      if (url.pathname === "/gh/user") return ACCOUNTS[ghTok] ? Response.json({ login: ACCOUNTS[ghTok].login }) : new Response("bad", { status: 401 });
      if (url.pathname === "/gh/copilot_internal/user") return ACCOUNTS[ghTok] ? Response.json({ copilot_plan: "enterprise", access_type_sku: "test_seat", quota_snapshots: { premium_interactions: { remaining: 1000 } } }) : new Response("bad", { status: 401 });
      if (url.pathname === "/gh/copilot_internal/v2/token") {
        if (!ACCOUNTS[ghTok]) return new Response("bad", { status: 401 });
        return Response.json({ token: `cop_${ACCOUNTS[ghTok].login}`, refresh_in: 1500, endpoints: { api: `http://127.0.0.1:${mock.port}/api` } });
      }
      const login = auth.replace(/^Bearer cop_/, "");
      const acct = Object.values(ACCOUNTS).find((a) => a.login === login);
      if (!acct) return new Response("unauthorized", { status: 401 });
      if (url.pathname === "/api/models") return Response.json({ data: acct.models.map((id) => ({ id, supported_endpoints: ["/responses"] })) });
      if (url.pathname === "/api/responses") {
        const body: Json = await req.json();
        if (req.headers.get("editor-version") === null) return new Response("missing editor headers", { status: 400 });
        if (!acct.models.includes(body.model)) return Response.json({ error: { code: "model_not_supported", message: "The requested model is not supported." } }, { status: 400 });
        if (flags.outage) return new Response("upstream overloaded", { status: 503 });
        if (JSON.stringify(body.input).includes("BAD_PARAM")) return Response.json({ error: { message: "This parameter is not supported for this request." } }, { status: 400 });
        if (rateLimited.has(login)) return new Response("rate limited", { status: 429, headers: { "retry-after": flags.retryAfter } });
        seen.push({ account: login, model: body.model, session: body.prompt_cache_key });
        return new Response(reply(`hi from ${login}`), { headers: { "content-type": "text/event-stream" } });
      }
      return new Response("not found", { status: 404 });
    },
  });
  home = mkdtempSync(join(tmpdir(), "atp-test-"));
  base = `http://127.0.0.1:${port}`;
});

afterAll(() => {
  server?.kill();
  mock?.stop(true);
});

const ask = (session: string, model = "claude-opus-5-5", text = "hi") =>
  fetch(`${base}/v1/messages`, {
    method: "POST",
    headers: { "content-type": "application/json" },
    body: JSON.stringify({ model, max_tokens: 50, metadata: { user_id: JSON.stringify({ session_id: session }) }, messages: [{ role: "user", content: text }] }),
  }).then(async (r) => ({ status: r.status, headers: r.headers, body: (await r.json()) as Json }));

describe("account CLI", () => {
  test("add from stdin verifies the token and stores it", async () => {
    const r = await atp(["account", "add", "--token-stdin", "--name", "a"], "ghu_A\n");
    expect(r.code).toBe(0);
    expect(r.out).toContain("added a (alice");
    const bad = await atp(["account", "add", "--token-stdin", "--name", "x"], "ghu_BAD");
    expect(bad.code).not.toBe(0);
    expect(readFileSync(join(home, "accounts.json"), "utf8")).not.toContain("ghu_BAD");
  });

  test("import a Copilot token pool file", async () => {
    const f = join(home, "pool.json");
    writeFileSync(f, JSON.stringify({ b: "ghu_B", c: "ghu_C", d: "ghu_D", broken: "ghu_NOPE" }));
    const r = await atp(["account", "import", f]);
    expect(r.out).toContain("imported 3, skipped 1");
    const list = await atp(["account", "list"]);
    for (const n of ["a", "b", "c", "d"]) expect(list.out).toMatch(new RegExp(`^${n}\\s`, "m"));
    expect(list.out).not.toContain("ghu_");
  });

  test("a malformed account store is never overwritten", async () => {
    const other = mkdtempSync(join(tmpdir(), "atp-bad-"));
    writeFileSync(join(other, "accounts.json"), "{ this is not json");
    const p = Bun.spawn([ATP, "account", "add", "--token-stdin", "--name", "z"], { env: { ...env(), ATP_HOME: other }, stdin: new Blob(["ghu_A"]), stdout: "pipe", stderr: "pipe" });
    const err = await new Response(p.stderr).text();
    expect(await p.exited).not.toBe(0);
    expect(err).toContain("not valid JSON");
    expect(readFileSync(join(other, "accounts.json"), "utf8")).toBe("{ this is not json");
  });

  test("an --account selection that matches nothing fails instead of using another account", async () => {
    const p = Bun.spawn([ATP, "serve", "--port", String(port + 1), "--account", "nobody"], { env: env(), stdout: "pipe", stderr: "pipe" });
    const err = await new Response(p.stderr).text();
    expect(await p.exited).not.toBe(0);
    expect(err).toContain("matches no stored account");
  });

  test("remove", async () => {
    await atp(["account", "add", "--token-stdin", "--name", "tmp"], "ghu_A");
    expect((await atp(["account", "remove", "tmp"])).out).toContain("removed tmp");
    expect((await atp(["account", "remove", "tmp"])).code).not.toBe(0);
  });
});

describe("routing", () => {
  beforeAll(async () => {
    server = Bun.spawn([ATP, "serve", "--port", String(port)], { env: env(), stdout: "ignore", stderr: Bun.file(join(home, "serve.err")) });
    for (let i = 0; i < 100; i++) {
      try {
        const a: Json = await (await fetch(`${base}/accounts`)).json();
        if (a.accounts.length === 4 && a.accounts.every((x: Json) => x.modelsKnown)) return;
      } catch {}
      await Bun.sleep(100);
    }
    throw new Error("atp did not start with 4 warmed accounts");
  });

  test("a session sticks to one account", async () => {
    seen.length = 0;
    for (let i = 0; i < 6; i++) expect((await ask("sess-sticky")).status).toBe(200);
    expect(new Set(seen.map((s) => s.account)).size).toBe(1);
  });

  test("sessions spread over the accounts that serve the model", async () => {
    seen.length = 0;
    for (let i = 0; i < 40; i++) await ask(`spread-${i}`);
    const used = new Set(seen.map((s) => s.account));
    expect(used.size).toBeGreaterThanOrEqual(3);
    expect(used.has("carol")).toBe(false); // carol lacks big-model
  });

  test("a small-model session can use the account without the big model", async () => {
    seen.length = 0;
    for (let i = 0; i < 40; i++) await ask(`small-${i}`, "claude-haiku-5-5");
    expect(new Set(seen.map((s) => s.account)).has("carol")).toBe(true);
  });

  test("rate-limited account: the session fails over and stays there after the first recovers", async () => {
    seen.length = 0;
    await ask("sess-failover");
    const first = seen[0]!.account;
    flags.retryAfter = "2";
    rateLimited.add(first);
    seen.length = 0;
    const r = await ask("sess-failover");
    expect(r.status).toBe(200);
    const second = seen[0]!.account;
    expect(second).not.toBe(first);
    let st: Json = ((await (await fetch(`${base}/accounts`)).json()) as Json).accounts.find((x: Json) => x.login === first);
    expect(st.healthy).toBe(false);
    rateLimited.delete(first);
    // Wait until the first account has really recovered, then check the session did not move back.
    for (let i = 0; i < 40 && !st.healthy; i++) {
      await Bun.sleep(100);
      st = ((await (await fetch(`${base}/accounts`)).json()) as Json).accounts.find((x: Json) => x.login === first);
    }
    expect(st.healthy).toBe(true);
    seen.length = 0;
    for (let i = 0; i < 3; i++) await ask("sess-failover");
    expect(new Set(seen.map((s) => s.account))).toEqual(new Set([second]));
    flags.retryAfter = "30";
  });

  test("a request error (unsupported parameter) does not disable the model", async () => {
    const bad = await ask("sess-badparam", "claude-opus-5-5", "BAD_PARAM");
    expect(bad.status).toBe(400);
    const ok = await ask("sess-after-badparam");
    expect(ok.status).toBe(200);
    const a: Json = await (await fetch(`${base}/accounts`)).json();
    for (const x of a.accounts.filter((x: Json) => x.login !== "carol")) expect(x.serves.opus).toBe(true);
  });

  test("an upstream outage is reported as such, not as a rate limit", async () => {
    flags.outage = true;
    const r = await ask("sess-outage");
    flags.outage = false;
    expect(r.status).toBe(503);
    expect(r.body.error.type).not.toBe("rate_limit_error");
  }, 30000);

  test("all accounts for a model limited -> 429 with retry-after", async () => {
    // Clear cooldowns left by the outage test (a success resets an account).
    for (let i = 0; i < 20; i++) await ask(`warm-${i}`);
    for (const l of ["alice", "bob", "dave"]) rateLimited.add(l);
    const r = await fetch(`${base}/v1/messages`, { method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify({ model: "claude-opus-5-5", max_tokens: 5, metadata: { user_id: JSON.stringify({ session_id: "all-limited" }) }, messages: [{ role: "user", content: "x" }] }) });
    expect(r.status).toBe(429);
    expect(Number(r.headers.get("retry-after"))).toBeGreaterThan(0);
    for (const l of ["alice", "bob", "dave"]) rateLimited.delete(l);
  });

  test("reload picks up a newly added account without a restart", async () => {
    ACCOUNTS["ghu_E"] = { login: "erin", models: ["big-model"] };
    const add = Bun.spawn([ATP, "account", "add", "--token-stdin", "--name", "e"], { env: env({ ATP_PORT: String(port) }), stdin: new Blob(["ghu_E"]), stdout: "pipe", stderr: "pipe" });
    await add.exited;
    for (let i = 0; i < 50; i++) {
      const a: Json = await (await fetch(`${base}/accounts`)).json();
      if (a.accounts.length === 5) return;
      await Bun.sleep(100);
    }
    throw new Error("account e not loaded");
  });

  test("Codex: /v1/responses passes through, sticky by prompt_cache_key", async () => {
    seen.length = 0;
    const call = () =>
      fetch(`${base}/v1/responses`, {
        method: "POST",
        headers: { "content-type": "application/json" },
        body: JSON.stringify({ model: "big-model", stream: true, prompt_cache_key: "codex-conv-1", input: [{ role: "user", content: [{ type: "input_text", text: "hi" }] }] }),
      });
    for (let i = 0; i < 4; i++) {
      const r = await call();
      expect(r.status).toBe(200);
      const text = await r.text();
      expect(text).toContain("response.output_text.delta"); // upstream events, unchanged
      expect(text).toContain("response.completed");
    }
    expect(seen.length).toBe(4);
    expect(new Set(seen.map((s) => s.account)).size).toBe(1);
    expect(seen[0]!.session).toBe("codex-conv-1"); // forwarded as is
    expect(seen.every((s) => s.account !== "carol")).toBe(true); // carol lacks big-model
  });

  test("Codex: /v1/models lists what the accounts serve", async () => {
    const m: Json = await (await fetch(`${base}/v1/models`)).json();
    expect(m.object).toBe("list");
    expect(m.data.map((d: Json) => d.id).sort()).toEqual(["big-model", "small-model"]);
  });

  test("Codex: /v1/models?client_version= answers in Codex's catalog format", async () => {
    const m: Json = await (await fetch(`${base}/v1/models?client_version=0.179.0`)).json();
    expect(m).toEqual({ models: [] });
  });

  test("status and stop", async () => {
    const st = Bun.spawn([ATP, "status"], { env: env({ ATP_PORT: String(port) }), stdout: "pipe" });
    const out = await new Response(st.stdout).text();
    expect(out).toContain("alice");
    expect(out).toContain("STICKY");
    const stop = Bun.spawn([ATP, "stop"], { env: env({ ATP_PORT: String(port) }), stdout: "pipe" });
    expect(await new Response(stop.stdout).text()).toContain("stopped");
    await server!.exited;
  });
});

describe("local key", () => {
  test("API requests need the key that `atp token` prints", async () => {
    const authPort = port + 7;
    const authEnv = { ...env(), ATP_AUTH: "" }; // auth on
    const srv = Bun.spawn([ATP, "serve", "--port", String(authPort)], { env: authEnv, stdout: "ignore", stderr: "ignore" });
    try {
      const url = `http://127.0.0.1:${authPort}`;
      for (let i = 0; i < 50; i++) {
        try { if ((await fetch(`${url}/health`)).ok) break; } catch {}
        await Bun.sleep(100);
      }
      const body = JSON.stringify({ model: "claude-haiku-5-5", max_tokens: 5, messages: [{ role: "user", content: "hi" }] });
      const anon = await fetch(`${url}/v1/messages`, { method: "POST", headers: { "content-type": "application/json" }, body });
      expect(anon.status).toBe(401);
      const tok = Bun.spawn([ATP, "token", "--no-start"], { env: authEnv, stdout: "pipe" });
      const key = (await new Response(tok.stdout).text()).trim();
      expect(key.startsWith("atp-")).toBe(true);
      const ok = await fetch(`${url}/v1/messages`, { method: "POST", headers: { "content-type": "application/json", "x-api-key": key }, body });
      expect(ok.status).toBe(200);
      const bearer = await fetch(`${url}/v1/models`, { headers: { authorization: `Bearer ${key}` } });
      expect(bearer.status).toBe(200);
      expect((await fetch(`${url}/health`)).status).toBe(200); // health stays open
    } finally {
      srv.kill();
    }
  });
});
