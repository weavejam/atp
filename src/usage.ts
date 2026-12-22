import { appendFileSync, existsSync, mkdirSync, readFileSync } from "fs";
import { dirname } from "path";
import { config } from "./config";
import type { Usage } from "./response";

export interface UsageRecord {
  t: string;
  clientModel: string;
  upstreamModel: string;
  usage: Usage;
  stop: string;
  ms: number;
  error?: string;
}

let ready = false;

export function recordUsage(r: UsageRecord) {
  if (!config.usageLog) return;
  try {
    if (!ready) { mkdirSync(dirname(config.usageLog), { recursive: true }); ready = true; }
    appendFileSync(config.usageLog, JSON.stringify(r) + "\n");
  } catch { /* usage logging must never break a request */ }
}

/** Per day and upstream model totals, for GET /usage. */
export function summarizeUsage(days = 7) {
  if (!config.usageLog || !existsSync(config.usageLog)) return {};
  const since = Date.now() - days * 86400_000;
  const out: Record<string, Record<string, any>> = {};
  for (const line of readFileSync(config.usageLog, "utf8").split("\n")) {
    if (!line) continue;
    let r: UsageRecord;
    try { r = JSON.parse(line); } catch { continue; }
    if (Date.parse(r.t) < since) continue;
    const day = r.t.slice(0, 10);
    const m = ((out[day] ??= {})[r.upstreamModel] ??= { requests: 0, errors: 0, input: 0, cached: 0, cacheWrite: 0, output: 0 });
    m.requests++;
    if (r.error) m.errors++;
    m.input += r.usage?.input_tokens ?? 0;
    m.cached += r.usage?.cache_read_input_tokens ?? 0;
    m.cacheWrite += r.usage?.cache_creation_input_tokens ?? 0;
    m.output += r.usage?.output_tokens ?? 0;
  }
  return out;
}
