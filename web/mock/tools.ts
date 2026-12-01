// The MCP gateway: the worker's pages as src/tools/page.rs builds them (docs/dev/plugin-ui-tools.md),
// read from the samples its builder writes (fixtures/tools/STATE.json), so the web draws exactly what
// the worker sends. Off until a state is picked. A switch flips as the worker's `toggle` would: a
// server's All locks its tools on; Add and Remove answer with the worker's notice.
//   /mcp-gateway?state=ready|empty|off   that sample, its switches as they started
//   /mcp-gateway?off                     no MCP gateway
//   /mcp-gateway-actions                 the actions taken, in order
import ready from "./fixtures/tools/ready.json";
import empty from "./fixtures/tools/empty.json";
import off from "./fixtures/tools/off.json";

type J = any;

const samples: Record<string, J> = { ready, empty, off };
let state: string | undefined;
let sample: J | undefined;
let pages: Record<string, J> = {};
export const toolsActions: J[] = [];
export const toolsHooks = { changed: () => {} };

function pick(picked?: string) {
  state = picked;
  sample = picked ? samples[picked] : undefined;
  pages = sample ? structuredClone(sample.pages) : {};
  toolsActions.length = 0;
}

pick(process.env.MOCK_TOOLS || undefined);

/** The world's reset: the sample picked stays, its switches as they started; the reset tells the devices itself. */
export const resetTools = () => pick(state);

export const toolsContributions = (): J[] => (sample?.contributions ?? []).map((contribution: J) => ({ plugin: "vendetta", ...contribution }));

export const toolsPage = (page: string): J | undefined => pages[page];

/** The switch acting on `what` flips; a server's All locks its tools on, or lets them go. */
function toggle(page: string, what: string) {
  if (!pages[page]) return;
  // A new page each time: the server compares it with the one it sent.
  const nodes = { ...pages[page].nodes };
  pages[page] = { ...pages[page], nodes };
  const entry = Object.entries(nodes).find(([, node]: [string, J]) => node.on?.args?.what === what);
  if (!entry) return;
  const [key, node] = entry as [string, J];
  const value = !node.value;
  nodes[key] = { ...node, value };
  if (what.startsWith("mcp:")) {
    const server = what.slice(4);
    const label = server.split("@")[0];
    for (const [other, tool] of Object.entries(nodes) as [string, J][]) {
      if (!tool.on?.args?.what?.startsWith(`tool:${server}/`)) continue;
      const { locked, status, ...rest } = tool;
      nodes[other] = value ? { ...rest, value: true, locked: true, status: `With all of ${label}` } : { ...rest, value: false };
    }
  }
}

export function toolsAct(page: string, action: string, args: J, context: J): J {
  toolsActions.push({ page, action, args, fields: context?.fields });
  switch (action) {
    case "toggle":
      toggle(page, args.what);
      toolsHooks.changed();
      return { ok: true };
    case "add_server":
      return { ok: true, notice: `Added ${context?.fields?.name || "it"}. Confirm its token in Settings → Secrets.` };
    case "remove_server":
      return { ok: true, notice: `Removed ${args.name}.` };
    default:
      return { ok: false, message: "No such action" };
  }
}

export function toolsRoute(url: URL): Response | undefined {
  if (url.pathname === "/mcp-gateway-actions") return Response.json(toolsActions);
  if (url.pathname !== "/mcp-gateway") return undefined;
  pick(url.searchParams.has("off") ? undefined : (url.searchParams.get("state") ?? "ready"));
  toolsHooks.changed();
  return Response.json({ ok: true });
}
