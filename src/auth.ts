import { execFile } from "node:child_process";
import { config } from "./config";

let cached = "";
let fetchedAt = 0;
const TTL_MS = 10 * 60_000;

function ghAuthToken(): Promise<string> {
  const args = ["auth", "token", ...(config.ghUser ? ["--user", config.ghUser] : [])];
  return new Promise((resolve, reject) =>
    execFile("gh", args, { windowsHide: true, timeout: 15_000 }, (err, stdout, stderr) => {
      if (err || !stdout.trim()) reject(new Error(`gh auth token failed: ${String(stderr || err).trim()}`));
      else resolve(stdout.trim());
    }),
  );
}

/** GitHub OAuth token from `gh auth token` (or COPILOT_TOKEN), cached for 10 minutes. */
export async function getToken(force = false): Promise<string> {
  if (config.staticToken) return config.staticToken;
  if (!force && cached && Date.now() - fetchedAt < TTL_MS) return cached;
  cached = await ghAuthToken();
  fetchedAt = Date.now();
  return cached;
}
