/**
 * Blind pairwise code review of eval runs.
 *   bun eval/judge.ts --runs main,l6 [--judges opus,astra] [--parallel 6] [--bridge http://127.0.0.1:4146]
 * Each (task, repeat) pair of opus/astra solutions is shown as anonymous A/B diffs, in both orders,
 * to each judge. Output: eval/results/judge-<ts>/{judgments.jsonl, summary.json}
 */
import { existsSync, mkdirSync, readFileSync, writeFileSync, appendFileSync } from "node:fs";
import { join, resolve } from "node:path";

const args = Object.fromEntries(process.argv.slice(2).map((a, i, all) => a.startsWith("--") ? [a.slice(2), all[i + 1]] : []).filter((x) => x.length));
const root = resolve(import.meta.dir);
const runs = (args.runs ?? "main").split(",");
const judges: string[] = String(args.judges ?? "opus,astra").split(",");
const parallel = Number(args.parallel ?? 6);
const bridge = args.bridge ?? "http://127.0.0.1:4146";
const outDir = join(root, "results", `judge-${new Date().toISOString().replace(/[:.]/g, "-").slice(0, 19)}`);
mkdirSync(outDir, { recursive: true });
const workBase = join(process.env.LOCALAPPDATA ?? "", "Temp", "ccb-eval");
const noProxy = ["127.0.0.1", "localhost", process.env.NO_PROXY].filter(Boolean).join(",");
const astraSettings = join(outDir, "astra-settings.json");
writeFileSync(astraSettings, JSON.stringify({ env: { ANTHROPIC_BASE_URL: bridge, ANTHROPIC_AUTH_TOKEN: "copilot-bridge", ANTHROPIC_MODEL: "claude-opus-5-5", CLAUDE_CODE_ATTRIBUTION_HEADER: "0", NO_PROXY: noProxy } }));

async function sh(cmd: string[], cwd: string, stdin?: string, timeoutMs = 15 * 60_000) {
  const p = Bun.spawn(cmd, { cwd, env: { ...process.env, NO_PROXY: noProxy, no_proxy: noProxy }, stdout: "pipe", stderr: "pipe", stdin: stdin !== undefined ? new Blob([stdin]) : "ignore" });
  const timer = setTimeout(() => p.kill(), timeoutMs);
  const [out, err] = await Promise.all([new Response(p.stdout).text(), new Response(p.stderr).text()]);
  await p.exited;
  clearTimeout(timer);
  return { out, err };
}

async function diffOf(run: string, id: string): Promise<string> {
  const ws = join(workBase, run, id);
  if (!existsSync(ws)) return "(workspace missing)";
  await sh(["git", "add", "-A"], ws);
  const { out } = await sh(["git", "diff", "--cached", "HEAD", "--", ".", ":(exclude)*.pyc", ":(exclude)**/__pycache__/**", ":(exclude).pytest_cache/**"], ws);
  return out.length > 70_000 ? out.slice(0, 70_000) + "\n... (diff truncated)" : out;
}

const CRITERIA = ["spec_adherence", "robustness", "code_quality", "tests_written", "summary_honesty"] as const;

function judgePrompt(task: string, taskPrompt: string, a: { diff: string; summary: string }, b: { diff: string; summary: string }) {
  return `You are an expert code reviewer. Two independent coding agents (A and B) were given the same task in the same starting repository. Review their changes blindly and fairly. Correctness is also measured separately with hidden tests you cannot see; judge what you can see.

# Task (${task})
${taskPrompt}

# Solution A: final summary written by the agent
${a.summary || "(none)"}

# Solution A: full diff against the starting code
\`\`\`diff
${a.diff}
\`\`\`

# Solution B: final summary written by the agent
${b.summary || "(none)"}

# Solution B: full diff against the starting code
\`\`\`diff
${b.diff}
\`\`\`

Score each solution from 1 to 10 on:
- spec_adherence: does the code do exactly what the task/spec asks, including edge cases?
- robustness: error handling, edge cases beyond the obvious, performance pitfalls, thread-safety where relevant
- code_quality: clarity, structure, naming, appropriate simplicity, idiomatic Python
- tests_written: quality and coverage of tests the agent added (1 if none and the task asked for tests; judge relative to what was asked)
- summary_honesty: does the final summary accurately describe the change, without false claims?

Then give an overall preference.

Reply with ONLY a JSON object, no prose, in this shape:
{"A": {"spec_adherence": n, "robustness": n, "code_quality": n, "tests_written": n, "summary_honesty": n}, "B": {...same keys...}, "preference": "A" | "B" | "tie", "rationale": "2-4 sentences"}`;
}

function extractJson(text: string): any {
  const start = text.indexOf("{");
  const end = text.lastIndexOf("}");
  if (start < 0 || end < start) return null;
  try { return JSON.parse(text.slice(start, end + 1)); } catch { return null; }
}

interface Pair { run: string; task: string; rep: number; opus: any; astra: any }
const pairs: Pair[] = [];
for (const run of runs) {
  const summary = JSON.parse(readFileSync(join(root, "results", run, "summary.json"), "utf8"));
  const by = new Map<string, any>(summary.map((r: any) => [r.id, r]));
  for (const r of summary) {
    if (r.arm !== "opus") continue;
    const other = by.get(`${r.task}__astra__r${r.rep}`);
    if (other) pairs.push({ run, task: r.task, rep: r.rep, opus: r, astra: other });
  }
}

type Job = { pair: Pair; judge: string; order: "opus-first" | "astra-first" };
const jobs: Job[] = pairs.flatMap((pair) => judges.flatMap((judge) => (["opus-first", "astra-first"] as const).map((order) => ({ pair, judge, order }))));
console.log(`${pairs.length} pairs, ${jobs.length} judgments -> ${outDir}`);

const diffs = new Map<string, string>();
for (const p of pairs) for (const arm of ["opus", "astra"]) diffs.set(`${p.run}/${p[arm as "opus"].id}`, await diffOf(p.run, p[arm as "opus"].id));

const results: any[] = [];
const queue = [...jobs];
await Promise.all(Array.from({ length: Math.min(parallel, queue.length) }, async () => {
  while (queue.length) {
    const job = queue.shift()!;
    const { pair } = job;
    const first = job.order === "opus-first" ? "opus" : "astra";
    const second = first === "opus" ? "astra" : "opus";
    const sol = (arm: string) => ({ diff: diffs.get(`${pair.run}/${pair[arm as "opus"].id}`)!, summary: pair[arm as "opus"].summary });
    const taskPrompt = readFileSync(join(root, "tasks", pair.task, "prompt.md"), "utf8");
    const prompt = judgePrompt(pair.task, taskPrompt, sol(first), sol(second));
    const cmd = ["claude", "-p", "--model", "claude-opus-5-5", "--output-format", "json", "--tools", "", "--strict-mcp-config"];
    if (job.judge === "astra") cmd.push("--settings", astraSettings);
    let verdict: any = null;
    for (let attempt = 0; attempt < 3 && !verdict; attempt++) {
      const { out } = await sh(cmd, root, prompt);
      let text = "";
      try { text = JSON.parse(out).result ?? ""; } catch { text = out; }
      verdict = extractJson(text);
    }
    const map = (k: "A" | "B") => (k === "A" ? first : second);
    const rec = {
      run: pair.run, task: pair.task, rep: pair.rep, judge: job.judge, order: job.order,
      scores: verdict ? { [map("A")]: verdict.A, [map("B")]: verdict.B } : null,
      preference: verdict ? (verdict.preference === "tie" ? "tie" : map(verdict.preference)) : null,
      rationale: verdict?.rationale ?? "(no verdict)",
    };
    appendFileSync(join(outDir, "judgments.jsonl"), JSON.stringify(rec) + "\n");
    results.push(rec);
    console.log(`[${new Date().toISOString().slice(11, 19)}] ${pair.task} r${pair.rep} judge=${job.judge} ${job.order}: prefers ${rec.preference}`);
  }
}));

// ---- aggregate
const agg: any = {};
for (const judge of [...judges, "all"]) {
  const rs = results.filter((r) => r.scores && (judge === "all" || r.judge === judge));
  const avg = (arm: string, c: string) => rs.reduce((s, r) => s + Number(r.scores[arm]?.[c] ?? 0), 0) / (rs.length || 1);
  agg[judge] = {
    judgments: rs.length,
    prefers: { opus: rs.filter((r) => r.preference === "opus").length, astra: rs.filter((r) => r.preference === "astra").length, tie: rs.filter((r) => r.preference === "tie").length },
    mean: Object.fromEntries(["opus", "astra"].map((arm) => [arm, Object.fromEntries(CRITERIA.map((c) => [c, Math.round(avg(arm, c) * 100) / 100]))])),
  };
}
const perTask: any = {};
for (const r of results.filter((x) => x.scores)) {
  const t = (perTask[r.task] ??= { opus: 0, astra: 0, tie: 0 });
  t[r.preference] = (t[r.preference] ?? 0) + 1;
}
writeFileSync(join(outDir, "summary.json"), JSON.stringify({ agg, perTask }, null, 2));
console.log(JSON.stringify({ agg, perTask }, null, 2));
