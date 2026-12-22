/**
 * Quality comparison harness: same Claude Code, same prompt, two backends.
 *   opus  = Claude Code's normal configuration with --model claude-opus-5-5
 *   astra = the same, plus --settings pointing at copilot-claude-bridge (opus -> gpt-6.3-astra)
 *
 * bun eval/run.ts [--tasks L1-bugfix,L3-expr-eval] [--arms opus,astra] [--repeats 2]
 *                 [--parallel 4] [--bridge http://127.0.0.1:4145] [--run-id name]
 * Results: eval/results/<run-id>/{<job>.json, <job>/ (code snapshot), summary.json}
 */
import { cpSync, existsSync, mkdirSync, readdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";

const args = Object.fromEntries(process.argv.slice(2).map((a, i, all) => a.startsWith("--") ? [a.slice(2), all[i + 1]] : []).filter((x) => x.length));
const root = resolve(import.meta.dir);
const taskIds = (args.tasks ?? readdirSync(join(root, "tasks")).sort().join(",")).split(",");
const arms = (args.arms ?? "opus,astra").split(",");
const repeats = Number(args.repeats ?? 2);
const parallel = Number(args.parallel ?? 4);
const bridge = args.bridge ?? "http://127.0.0.1:4145";
const runId = args["run-id"] ?? new Date().toISOString().replace(/[:.]/g, "-").slice(0, 19);
const outDir = join(root, "results", runId);
const workRoot = join(process.env.LOCALAPPDATA ? join(process.env.LOCALAPPDATA, "Temp") : tmpdir(), "ccb-eval", runId);
const CLAUDE_TIMEOUT_MS = Number(args["timeout-min"] ?? 30) * 60_000;
mkdirSync(outDir, { recursive: true });
mkdirSync(workRoot, { recursive: true });

const noProxy = ["127.0.0.1", "localhost", process.env.NO_PROXY].filter(Boolean).join(",");
const bridgeSettings = join(outDir, "astra-settings.json");
writeFileSync(bridgeSettings, JSON.stringify({
  env: {
    ANTHROPIC_BASE_URL: bridge,
    ANTHROPIC_AUTH_TOKEN: "copilot-bridge",
    ANTHROPIC_MODEL: "claude-opus-5-5[1m]",
    ANTHROPIC_DEFAULT_OPUS_MODEL: "claude-opus-5-5[1m]",
    ANTHROPIC_DEFAULT_SONNET_MODEL: "claude-sonnet-5-5[1m]",
    ANTHROPIC_DEFAULT_HAIKU_MODEL: "claude-haiku-5-5",
    ENABLE_TOOL_SEARCH: "true",
    CLAUDE_CODE_ATTRIBUTION_HEADER: "0",
    NO_PROXY: noProxy,
  },
}, null, 2));

const SUFFIX = `

Work only inside the current directory. There is no global python: run Python with \`uv run python ...\` and tests with \`uv run --with pytest python -m pytest ...\`. When you are done, reply with a brief summary of what you changed.`;

interface Job { task: string; arm: string; rep: number; id: string }
const jobs: Job[] = [];
for (let rep = 1; rep <= repeats; rep++) for (const task of taskIds) for (const arm of arms) jobs.push({ task, arm, rep, id: `${task}__${arm}__r${rep}` });

async function sh(cmd: string[], opts: { cwd: string; env?: Record<string, string>; timeoutMs: number; stdin?: string }) {
  const p = Bun.spawn(cmd, { cwd: opts.cwd, env: { ...process.env, ...opts.env }, stdout: "pipe", stderr: "pipe", stdin: opts.stdin !== undefined ? new Blob([opts.stdin]) : "ignore" });
  let timedOut = false;
  const timer = setTimeout(() => { timedOut = true; p.kill(); }, opts.timeoutMs);
  const [stdout, stderr] = await Promise.all([new Response(p.stdout).text(), new Response(p.stderr).text()]);
  const code = await p.exited;
  clearTimeout(timer);
  return { code, stdout, stderr, timedOut };
}

function parsePytest(out: string) {
  const grab = (k: string) => Number(new RegExp(`(\\d+) ${k}`).exec(out)?.[1] ?? 0);
  const passed = grab("passed"), failed = grab("failed"), errors = grab("error");
  return { passed, failed, errors, total: passed + failed + errors };
}

async function runJob(job: Job) {
  const taskDir = join(root, "tasks", job.task);
  const ws = join(workRoot, job.id);
  rmSync(ws, { recursive: true, force: true });
  cpSync(join(taskDir, "workspace"), ws, { recursive: true });
  await sh(["git", "init", "-q"], { cwd: ws, timeoutMs: 30_000 });
  await sh(["git", "add", "-A"], { cwd: ws, timeoutMs: 30_000 });
  await sh(["git", "-c", "user.name=eval", "-c", "user.email=eval@local", "commit", "-qm", "start"], { cwd: ws, timeoutMs: 30_000 });

  const prompt = readFileSync(join(taskDir, "prompt.md"), "utf8").trim() + SUFFIX;
  const cmd = ["claude", "-p", prompt, "--model", "claude-opus-5-5", "--output-format", "json", "--permission-mode", "acceptEdits",
    "--allowedTools", "Bash", "Read", "Edit", "Write", "Glob", "Grep", "--strict-mcp-config"];
  if (job.arm === "astra") cmd.push("--settings", bridgeSettings);
  const t0 = Date.now();
  const r = await sh(cmd, { cwd: ws, env: { NO_PROXY: noProxy, no_proxy: noProxy }, timeoutMs: CLAUDE_TIMEOUT_MS });
  const seconds = Math.round((Date.now() - t0) / 1000);
  let cc: any = {};
  try { cc = JSON.parse(r.stdout); } catch { cc = { parse_error: r.stdout.slice(0, 500), stderr: r.stderr.slice(0, 1000) }; }

  // Grade from outside the workspace so the agent never saw the hidden tests.
  const hidden = join(workRoot, `${job.id}__hidden`);
  rmSync(hidden, { recursive: true, force: true });
  mkdirSync(hidden);
  cpSync(join(taskDir, "hidden_test.py"), join(hidden, "hidden_test.py"));
  const t = await sh(["uv", "run", "--no-project", "--python", "3.14", "--with", "pytest", "python", "-m", "pytest", join(hidden, "hidden_test.py"), "-q", "-p", "no:cacheprovider"],
    { cwd: ws, env: { PYTHONPATH: ws, PYTHONDONTWRITEBYTECODE: "1" }, timeoutMs: 20 * 60_000 });
  const score = parsePytest(t.stdout + t.stderr);

  const snap = join(outDir, job.id);
  rmSync(snap, { recursive: true, force: true });
  cpSync(ws, snap, { recursive: true, filter: (src) => !/[\\/](\.git|__pycache__|\.venv|\.pytest_cache)([\\/]|$)/.test(src) });
  const diff = await sh(["git", "diff", "--stat", "HEAD"], { cwd: ws, timeoutMs: 30_000 });

  const result = {
    ...job, seconds, claudeExit: r.code, claudeTimedOut: r.timedOut,
    isError: cc.is_error ?? true, turns: cc.num_turns, costEstimateUsd: cc.total_cost_usd, models: Object.keys(cc.modelUsage ?? {}),
    summary: (cc.result ?? cc.parse_error ?? "").slice(0, 1500),
    hidden: { ...score, timedOut: t.timedOut, rate: score.total ? score.passed / score.total : 0 },
    diffStat: diff.stdout.trim().split("\n").at(-1),
    hiddenTail: (t.stdout + t.stderr).split("\n").filter((l) => /FAILED|ERROR|passed|failed/.test(l)).slice(-25).join("\n"),
  };
  writeFileSync(join(outDir, `${job.id}.json`), JSON.stringify(result, null, 2));
  console.log(`[${new Date().toISOString().slice(11, 19)}] ${job.id}: hidden ${score.passed}/${score.total}  ${seconds}s  turns=${cc.num_turns}${r.timedOut ? " TIMEOUT" : ""}${cc.is_error ? " ERROR" : ""}`);
  return result;
}

console.log(`run ${runId}: ${jobs.length} jobs, parallel ${parallel}, bridge ${bridge}\nresults: ${outDir}\nwork: ${workRoot}`);
const results: any[] = [];
const queue = [...jobs];
await Promise.all(Array.from({ length: Math.min(parallel, queue.length) }, async () => {
  while (queue.length) {
    const job = queue.shift()!;
    try { results.push(await runJob(job)); } catch (e) { console.log(`${job.id}: harness error ${e}`); results.push({ ...job, harnessError: String(e) }); }
  }
}));
writeFileSync(join(outDir, "summary.json"), JSON.stringify(results.sort((a, b) => a.id.localeCompare(b.id)), null, 2));
console.log("done");
