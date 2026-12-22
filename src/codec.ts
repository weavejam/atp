import { createHash } from "crypto";

const VALID_NAME = /^[a-zA-Z0-9_-]{1,64}$/;

/**
 * OpenAI function names must match ^[a-zA-Z0-9_-]{1,64}$. Longer or invalid
 * Anthropic tool names get a deterministic alias, so the same name maps the
 * same way on every turn without any server-side state.
 */
export function toolAlias(name: string): string {
  if (VALID_NAME.test(name)) return name;
  const hash = createHash("sha256").update(name).digest("hex").slice(0, 8);
  const stem = name.replace(/[^a-zA-Z0-9_-]/g, "_").slice(0, 52);
  return `${stem}_${hash}`;
}

/** Reverse lookup table for one request's tools. */
export function aliasTable(names: string[]): Map<string, string> {
  return new Map(names.map((n) => [toolAlias(n), n]));
}

/**
 * Upstream reasoning items (encrypted, opaque) are carried through Claude Code
 * inside the `signature` of a thinking block and replayed on the next turn.
 * The upstream model is recorded so reasoning is replayed only to the model
 * that produced it.
 */
const SIG_PREFIX = "cpb1.";

export interface ReasoningCarrier {
  model: string;
  id: string;
  enc: string;
}

export function encodeSignature(r: ReasoningCarrier): string {
  return SIG_PREFIX + Buffer.from(JSON.stringify(r)).toString("base64url");
}

export function decodeSignature(sig: unknown): ReasoningCarrier | null {
  if (typeof sig !== "string" || !sig.startsWith(SIG_PREFIX)) return null;
  try {
    const r = JSON.parse(Buffer.from(sig.slice(SIG_PREFIX.length), "base64url").toString());
    return typeof r?.enc === "string" && typeof r?.model === "string" ? r : null;
  } catch {
    return null;
  }
}

export function shortHash(s: string, n = 32): string {
  return createHash("sha256").update(s).digest("hex").slice(0, n);
}
