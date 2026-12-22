import { homedir } from "os";
import { join } from "path";

const env = process.env;

/** Family keyword (matched against the client's model id) -> Copilot model id. */
function modelMap(): Record<string, string> {
  if (env.MODEL_MAP) return JSON.parse(env.MODEL_MAP);
  return {
    opus: env.MAP_OPUS ?? "gpt-6.3-astra",
    sonnet: env.MAP_SONNET ?? "gpt-6.2-sol",
    haiku: env.MAP_HAIKU ?? "gpt-5.4-nano",
  };
}

export const config = {
  port: Number(env.PORT ?? 4142),
  host: env.BIND ?? "127.0.0.1",
  upstream: (env.COPILOT_HOST ?? "https://api.githubcopilot.com").replace(/\/$/, ""),
  /** gh account whose token is used; ignored when COPILOT_TOKEN is set. */
  ghUser: env.GH_USER ?? "",
  staticToken: env.COPILOT_TOKEN ?? "",
  integrationId: env.COPILOT_INTEGRATION_ID ?? "vscode-chat",
  models: modelMap(),
  /** Appended to the system prompt for every request (e.g. GPT-specific guidance). */
  extraInstructions: env.EXTRA_INSTRUCTIONS ?? "",
  maxOutputTokens: Number(env.MAX_OUTPUT_TOKENS ?? 128000),
  pingMs: Number(env.PING_MS ?? 10000),
  retries: Number(env.UPSTREAM_RETRIES ?? 3),
  usageLog: env.USAGE_LOG ?? join(homedir(), ".copilot-claude-bridge", "usage.jsonl"),
  debugLog: env.DEBUG_LOG ?? "",
};

export function mapModel(clientModel: string): string {
  const m = clientModel.toLowerCase().replace(/\[\d+m\]$/, "");
  for (const [family, target] of Object.entries(config.models)) if (m.includes(family)) return target;
  return m; // allow addressing a Copilot model id directly
}
