import { getEncoding } from "js-tiktoken";

let enc: ReturnType<typeof getEncoding> | null = null;
const encoder = () => (enc ??= getEncoding("o200k_base"));

const IMAGE_TOKENS = 1000;
const PDF_PAGE_TOKENS = 1500;

/** Estimates input tokens of an Anthropic count_tokens request with the GPT (o200k) tokenizer. */
export function countTokens(req: any): number {
  const texts: string[] = [];
  let extra = 0;
  const walk = (v: any) => {
    if (v == null) return;
    if (typeof v === "string") { texts.push(v); return; }
    if (Array.isArray(v)) { v.forEach(walk); return; }
    if (typeof v !== "object") return;
    if (v.type === "image") { extra += IMAGE_TOKENS; return; }
    if (v.type === "document" && v.source?.type === "base64") {
      extra += Math.max(1, Math.round((v.source.data?.length ?? 0) * 0.75 / 50_000)) * PDF_PAGE_TOKENS;
      return;
    }
    if (v.type === "thinking") return; // replayed as encrypted reasoning, billed upstream as cached/opaque
    for (const [k, x] of Object.entries(v)) if (k !== "signature" && k !== "cache_control") walk(x);
  };
  walk(req.system);
  walk(req.messages);
  for (const t of req.tools ?? []) if (!t.defer_loading) texts.push(JSON.stringify(t));
  const e = encoder();
  let n = 0;
  for (const t of texts) n += e.encode(t).length;
  return n + extra + 4 * (req.messages?.length ?? 0);
}
