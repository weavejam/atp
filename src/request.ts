import { config, mapModel } from "./config";
import { decodeSignature, shortHash, toolAlias } from "./codec";

type Json = any;

export interface Translated {
  body: Json;
  upstreamModel: string;
  /** alias -> original tool name, for mapping function calls back. */
  toolNames: Map<string, string>;
  /** The request is Claude Code's web-search side query (server tool forced). */
  webSearch: boolean;
}

const EFFORTS: Record<string, string> = { low: "low", medium: "medium", high: "high", xhigh: "xhigh", max: "xhigh" };

function textOfSystem(system: unknown): string {
  if (typeof system === "string") return system;
  if (Array.isArray(system)) return system.map((b: Json) => (b?.type === "text" ? b.text : "")).filter(Boolean).join("\n\n");
  return "";
}

function imagePart(src: Json): Json | null {
  if (src?.type === "base64") return { type: "input_image", image_url: `data:${src.media_type};base64,${src.data}` };
  if (src?.type === "url") return { type: "input_image", image_url: src.url };
  return null;
}

function documentParts(b: Json): Json[] {
  const src = b.source ?? {};
  const title = b.title ? `[document: ${b.title}]\n` : "";
  if (src.type === "base64" && src.media_type === "application/pdf")
    return [{ type: "input_file", filename: (b.title ?? "document").replace(/[^\w.-]/g, "_") + ".pdf", file_data: `data:application/pdf;base64,${src.data}` }];
  if (src.type === "text") return [{ type: "input_text", text: title + src.data }];
  if (src.type === "content" && Array.isArray(src.content))
    return src.content.flatMap((c: Json) => (c.type === "text" ? [{ type: "input_text", text: c.text }] : c.type === "image" ? [imagePart(c.source)].filter(Boolean) : []));
  if (src.type === "url") return [{ type: "input_text", text: `${title}(document at ${src.url})` }];
  return [];
}

/** Tool names made available by tool_reference / tool_addition blocks anywhere in the history. */
function collectToolChanges(messages: Json[]) {
  const loaded = new Set<string>();
  const inlineDefs = new Map<string, Json>();
  const visit = (b: Json) => {
    if (!b || typeof b !== "object") return;
    if (b.type === "tool_reference" && b.tool_name) loaded.add(b.tool_name);
    if (b.type === "tool_addition") {
      if (b.tool?.type === "tool_reference" && b.tool.name) loaded.add(b.tool.name);
      if (b.tool?.type === "tool_definition" && b.tool.definition?.name) inlineDefs.set(b.tool.definition.name, b.tool.definition);
    }
    if (b.type === "tool_removal" && b.tool?.name) { loaded.delete(b.tool.name); inlineDefs.delete(b.tool.name); }
    if (Array.isArray(b.content)) b.content.forEach(visit);
  };
  for (const m of messages) if (Array.isArray(m.content)) m.content.forEach(visit);
  return { loaded, inlineDefs };
}

function toolResultOutput(b: Json): string | Json[] {
  const prefix = b.is_error ? "[tool error] " : "";
  if (typeof b.content === "string") return prefix + b.content;
  const parts: Json[] = [];
  let rich = false;
  for (const c of b.content ?? []) {
    if (c.type === "text") parts.push({ type: "input_text", text: c.text });
    else if (c.type === "image") { const p = imagePart(c.source); if (p) { parts.push(p); rich = true; } }
    else if (c.type === "document") { const d = documentParts(c); if (d.some((x) => x.type !== "input_text")) rich = true; parts.push(...d); }
    else if (c.type === "tool_reference") parts.push({ type: "input_text", text: `Tool loaded and now callable: ${c.tool_name}` });
    else if (c.type === "search_result") parts.push({ type: "input_text", text: `${c.title ?? ""} ${c.source ?? ""}\n${(c.content ?? []).map((x: Json) => x.text ?? "").join("\n")}` });
  }
  if (!rich) return prefix + parts.map((p) => p.text ?? "").join("\n");
  if (prefix) parts.unshift({ type: "input_text", text: prefix.trim() });
  return parts;
}

export function translateRequest(req: Json): Translated {
  const upstreamModel = mapModel(String(req.model ?? ""));
  const messages: Json[] = req.messages ?? [];
  const { loaded, inlineDefs } = collectToolChanges(messages);

  // ---- tools
  const tools: Json[] = [];
  const toolNames = new Map<string, string>();
  let webSearch = false;
  let blockedDomains: string[] = [];
  const addFunction = (t: Json) => {
    const alias = toolAlias(t.name);
    toolNames.set(alias, t.name);
    tools.push({ type: "function", name: alias, description: t.description ?? "", parameters: t.input_schema ?? { type: "object", properties: {} }, strict: false });
  };
  for (const t of req.tools ?? []) {
    if (typeof t.type === "string" && t.type.startsWith("web_search_")) {
      webSearch = true;
      const ws: Json = { type: "web_search" };
      if (t.allowed_domains?.length) ws.filters = { allowed_domains: t.allowed_domains };
      blockedDomains = t.blocked_domains ?? [];
      if (t.user_location) ws.user_location = { ...t.user_location, type: "approximate" };
      tools.push(ws);
      continue;
    }
    if (!t.input_schema) continue; // other server tools are not available upstream
    if (t.defer_loading && !loaded.has(t.name)) continue;
    addFunction(t);
  }
  for (const [name, def] of inlineDefs) if (!toolNames.has(toolAlias(name))) addFunction(def);

  // ---- messages -> input items
  const input: Json[] = [];
  for (const msg of messages) {
    const role = msg.role === "system" ? "developer" : msg.role;
    const blocks: Json[] = typeof msg.content === "string" ? [{ type: "text", text: msg.content }] : msg.content ?? [];
    let parts: Json[] = [];
    const flush = () => {
      if (parts.length) input.push({ role, content: parts });
      parts = [];
    };
    for (const b of blocks) {
      switch (b.type) {
        case "text":
          if (b.text) parts.push({ type: role === "assistant" ? "output_text" : "input_text", text: b.text });
          break;
        case "image": {
          const p = imagePart(b.source);
          if (p && role !== "assistant") parts.push(p);
          break;
        }
        case "document":
          if (role !== "assistant") parts.push(...documentParts(b));
          break;
        case "thinking": {
          const r = decodeSignature(b.signature);
          if (r && r.model === upstreamModel) {
            flush();
            input.push({ type: "reasoning", id: r.id, summary: [], encrypted_content: r.enc });
          }
          break;
        }
        case "tool_use":
          flush();
          input.push({ type: "function_call", call_id: b.id, name: toolAlias(b.name), arguments: JSON.stringify(b.input ?? {}) });
          break;
        case "tool_result":
          flush();
          input.push({ type: "function_call_output", call_id: b.tool_use_id, output: toolResultOutput(b) });
          break;
        case "server_tool_use":
          if (b.name === "web_search") parts.push({ type: "output_text", text: `[searched the web for: ${b.input?.query ?? ""}]` });
          break;
        case "web_search_tool_result":
          if (Array.isArray(b.content)) parts.push({ type: "output_text", text: b.content.map((r: Json) => `- ${r.title}: ${r.url}`).join("\n") });
          break;
        // redacted_thinking, tool_addition/removal (already applied), unknown blocks: dropped
      }
    }
    flush();
  }

  // ---- instructions
  let instructions = textOfSystem(req.system);
  if (blockedDomains.length) instructions += `\n\nDo not use or cite results from these domains: ${blockedDomains.join(", ")}.`;
  if (config.extraInstructions) instructions += `\n\n${config.extraInstructions}`;

  // ---- reasoning effort
  const thinkingType = req.thinking?.type;
  let effort = EFFORTS[req.output_config?.effort ?? req.effort ?? ""];
  if (!effort) effort = thinkingType === "disabled" || thinkingType === undefined ? "low" : "medium";
  if (webSearch) effort = "low";

  // ---- tool choice
  const tc = req.tool_choice;
  let tool_choice: Json;
  if (webSearch) tool_choice = "required";
  else if (tc?.type === "any") tool_choice = "required";
  else if (tc?.type === "tool") tool_choice = { type: "function", name: toolAlias(tc.name) };
  else if (tc?.type === "none") tool_choice = "none";
  else if (tools.length) tool_choice = "auto";

  // ---- prompt cache key: one per Claude Code session + model
  let cacheSeed = "";
  try {
    const uid = JSON.parse(req.metadata?.user_id ?? "null");
    cacheSeed = uid?.session_id ?? "";
  } catch {
    cacheSeed = String(req.metadata?.user_id ?? "");
  }
  if (!cacheSeed) cacheSeed = instructions.slice(0, 2000);

  const body: Json = {
    model: upstreamModel,
    instructions: instructions || undefined,
    input,
    tools: tools.length ? tools : undefined,
    tool_choice,
    parallel_tool_calls: tc?.disable_parallel_tool_use ? false : undefined,
    max_output_tokens: Math.min(Math.max(Number(req.max_tokens ?? 4096), 16), config.maxOutputTokens),
    reasoning: { effort },
    include: ["reasoning.encrypted_content", ...(webSearch ? ["web_search_call.action.sources"] : [])],
    prompt_cache_key: shortHash(`${cacheSeed}|${upstreamModel}`),
    store: false,
    stream: true,
  };
  const fmt = req.output_config?.format ?? req.output_format;
  if (fmt?.type === "json_schema" && fmt.schema) body.text = { format: { type: "json_schema", name: "output", schema: fmt.schema, strict: false } };

  return { body, upstreamModel, toolNames, webSearch };
}
