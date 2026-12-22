/** bun eval/report.ts main,l6 — per task x arm: hidden-test pass rate, perfect runs, time, turns. */
import { readFileSync } from "node:fs";
import { join, resolve } from "node:path";

const root = resolve(import.meta.dir);
const runs = (process.argv[2] ?? "main").split(",");
const rows: any[] = runs.flatMap((r) => JSON.parse(readFileSync(join(root, "results", r, "summary.json"), "utf8")));
const tasks = [...new Set(rows.map((r) => r.task))].sort();
const fmt = (n: number, d = 1) => n.toFixed(d);
const mean = (xs: number[]) => xs.reduce((a, b) => a + b, 0) / (xs.length || 1);

console.log("| Task | Arm | Runs | Hidden pass rate (each run) | Mean | Perfect | Mean time (s) | Mean turns |");
console.log("|---|---|---|---|---|---|---|---|");
const totals: Record<string, { rate: number[]; perfect: number; secs: number[]; turns: number[] }> = {};
for (const task of tasks) {
  for (const arm of ["opus", "astra"]) {
    const rs = rows.filter((r) => r.task === task && r.arm === arm).sort((a, b) => a.rep - b.rep);
    if (!rs.length) continue;
    const rates = rs.map((r) => r.hidden?.rate ?? 0);
    const perfect = rs.filter((r) => r.hidden?.total && r.hidden.passed === r.hidden.total).length;
    const t = (totals[arm] ??= { rate: [], perfect: 0, secs: [], turns: [] });
    t.rate.push(...rates); t.perfect += perfect; t.secs.push(...rs.map((r) => r.seconds)); t.turns.push(...rs.map((r) => r.turns ?? 0));
    const each = rs.map((r) => `${r.hidden.passed}/${r.hidden.total}${r.claudeTimedOut ? "⏱" : ""}${r.isError ? "✗" : ""}`).join(", ");
    console.log(`| ${task} | ${arm} | ${rs.length} | ${each} | ${fmt(mean(rates) * 100)}% | ${perfect}/${rs.length} | ${fmt(mean(rs.map((r) => r.seconds)), 0)} | ${fmt(mean(rs.map((r) => r.turns ?? 0)))} |`);
  }
}
console.log("\n| Arm | Runs | Mean pass rate | Perfect runs | Mean time (s) | Mean turns |\n|---|---|---|---|---|---|");
for (const [arm, t] of Object.entries(totals))
  console.log(`| ${arm} | ${t.rate.length} | ${fmt(mean(t.rate) * 100, 2)}% | ${t.perfect}/${t.rate.length} | ${fmt(mean(t.secs), 0)} | ${fmt(mean(t.turns))} |`);
