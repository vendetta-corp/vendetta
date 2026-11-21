// bun --preload ./mock/impact.ts mock/server.ts: the mock as e2e/impact.ts records it. Each
// function in mock/*.ts notes, when it runs, its file and the top-level declaration it is in
// ("web/mock/chat.ts#handleSend"), and GET /impact answers those noted since the last ask.
// Bun has no per-test coverage, so the functions are marked as they load.
import { plugin } from "bun";
import { readFileSync } from "node:fs";
import { statements } from "../scripts/impact-ast";

const hits = new Set<string>();
(globalThis as { __impact?: (file: string) => void }).__impact = (file) => void hits.add(file);

type Node = { type: string; start: number; end: number; [key: string]: unknown };

/** The source with `__impact("file#Declaration")` at the start of every function body. */
export function instrument(source: string, file: string): string {
  const { body: units, ast } = statements(source, file);
  const inserts: [number, string][] = [];
  const walk = (node: unknown) => {
    if (!node || typeof node !== "object") return;
    if (Array.isArray(node)) return node.forEach(walk);
    const n = node as Node;
    if (/Function/.test(n.type) && n.body && typeof n.body === "object") {
      // The innermost declaration it is in: a class's method, else the top-level statement.
      const unit = units.filter((u) => u.start <= n.start && n.end <= u.end).sort((a, b) => a.end - a.start - (b.end - b.start))[0];
      const call = `__impact(${JSON.stringify(unit?.kind === "code" && unit.name ? `${file}#${unit.name}` : file)})`;
      const body = n.body as Node;
      if (body.type === "BlockStatement") inserts.push([body.start + 1, `${call};`]);
      else inserts.push([body.start, `(${call}, `], [body.end, ")"]);
    }
    for (const key in n) if (key !== "type" && key !== "start" && key !== "end") walk(n[key]);
  };
  walk(ast.body);
  for (const unit of units) if (unit.hit !== undefined) inserts.push([unit.hit, `__impact(${JSON.stringify(`${file}#${unit.name}`)});`]);
  let out = source;
  for (const [at, text] of inserts.sort((a, b) => b[0] - a[0])) out = out.slice(0, at) + text + out.slice(at);
  return out;
}

plugin({
  name: "impact",
  setup(build) {
    build.onLoad({ filter: /\/web\/mock\/[^/]+\.ts$/ }, ({ path }) => {
      const file = "web" + path.slice(path.lastIndexOf("/mock/"));
      return { contents: instrument(readFileSync(path, "utf8"), file), loader: "ts" };
    });
  },
});

const serve = Bun.serve;
Bun.serve = ((options: Parameters<typeof Bun.serve>[0] & { fetch: (...args: unknown[]) => unknown }) =>
  serve({
    ...options,
    fetch(request: Request, server: unknown) {
      if (new URL(request.url).pathname === "/impact") {
        const files = [...hits].sort();
        hits.clear();
        return new Response(JSON.stringify(files));
      }
      return options.fetch.call(this, request, server);
    },
  } as Parameters<typeof Bun.serve>[0])) as typeof Bun.serve;
