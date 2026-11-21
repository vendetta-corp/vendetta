// A module's top-level statements as the e2e impact map names them (scripts/impact.ts): what a
// line belongs to, so a change can be matched against the declarations each spec ran.
import { parseAst } from "rolldown/parseAst";

type Node = { type: string; start: number; end: number; [key: string]: any };

/**
 * - `code`: a named declaration whose body only runs when called (a function, a class, a
 *   component wrapped in a call such as `memo(...)`): its specs are those that ran it.
 * - `inert`: imports, re-exports, and types, which change nothing that runs on their own.
 * - `load`: anything else, which runs as the module loads: every spec that loads it.
 */
export type Kind = "code" | "inert" | "load";
export type Statement = {
  name: string | null;
  kind: Kind;
  first: number;
  last: number;
  start: number;
  end: number;
  exported?: boolean;
  /** For a mock's route or request case: where mock/impact.ts notes that it ran. */
  hit?: number;
};

const FUNCTION = /^(ArrowFunctionExpression|FunctionExpression|ClassExpression)$/;

function classify(node: Node): { name: string | null; kind: Kind } {
  switch (node.type) {
    case "ImportDeclaration":
      // A bare `import "./x.css"` runs the module, or adds the stylesheet, for everyone.
      return { name: null, kind: node.specifiers?.length || node.importKind === "type" ? "inert" : "load" };
    case "ExportAllDeclaration":
    case "TSInterfaceDeclaration":
    case "TSTypeAliasDeclaration":
    case "TSDeclareFunction":
      return { name: null, kind: "inert" };
    case "TSModuleDeclaration":
      return { name: null, kind: node.declare ? "inert" : "load" };
    case "ExportNamedDeclaration":
      if (!node.declaration) return { name: null, kind: "inert" };
      return classify(node.declaration);
    case "ExportDefaultDeclaration": {
      const inner = classify(node.declaration);
      return { name: inner.name ?? "default", kind: inner.kind === "code" || FUNCTION.test(node.declaration.type) ? "code" : inner.kind };
    }
    case "FunctionDeclaration":
    case "ClassDeclaration":
      return { name: node.id?.name ?? null, kind: node.id ? "code" : "load" };
    case "VariableDeclaration": {
      if (node.declare) return { name: null, kind: "inert" };
      if (node.declarations.length !== 1) return { name: null, kind: "load" };
      const [one] = node.declarations;
      if (one.id.type !== "Identifier") return { name: null, kind: "load" };
      let init = one.init;
      while (init && /^(TSAsExpression|TSSatisfiesExpression|TSNonNullExpression|ParenthesizedExpression)$/.test(init.type)) init = init.expression;
      const wrapped = init?.type === "CallExpression" && init.arguments.length > 0 && init.arguments.every((arg: Node) => FUNCTION.test(arg.type));
      return { name: one.id.name, kind: init && (FUNCTION.test(init.type) || wrapped) ? "code" : "load" };
    }
    default:
      return { name: null, kind: "load" };
  }
}

/** The 1-based line of each offset. */
export function lineOf(source: string): (offset: number) => number {
  const starts = [0];
  for (let i = 0; i < source.length; i++) if (source.charCodeAt(i) === 10) starts.push(i + 1);
  return (offset) => {
    let lo = 0, hi = starts.length - 1;
    while (lo < hi) {
      const mid = (lo + hi + 1) >> 1;
      if (starts[mid] <= offset) lo = mid;
      else hi = mid - 1;
    }
    return lo + 1;
  };
}

/**
 * The module's top-level statements; a class's members as their own (`Store.load`, kind `code`);
 * and in the mock, each route (`if (url.pathname === "/reset")`: `route /reset`) and each case
 * of a request switch (`handle.case send`). A line belongs to the innermost that holds it, and
 * running a member runs what holds it.
 */
export function statements(source: string, file: string): { body: Statement[]; ast: Node } {
  const ast = parseAst(source, { lang: file.endsWith(".tsx") ? "tsx" : "ts" }, file) as unknown as Node;
  const line = lineOf(source);
  const body: Statement[] = [];
  const at = (node: Node, named: { name: string | null; kind: Kind }, extra: Partial<Statement> = {}): Statement =>
    ({ ...named, first: line(node.start), last: line(node.end - 1), start: node.start, end: node.end, ...extra });
  const mock = /(^|\/)mock\//.test(file);
  for (const node of ast.body as Node[]) {
    const named = classify(node);
    body.push(at(node, named, node.type === "ExportNamedDeclaration" ? { exported: true } : {}));
    if (mock) routes(node, named.kind === "code" ? named.name : null, body, at);
    let inner = node.type.startsWith("Export") && node.declaration ? node.declaration : node;
    if (inner.type === "VariableDeclaration" && inner.declarations.length === 1) inner = inner.declarations[0].init ?? inner;
    if (!named.name || !/^Class(Declaration|Expression)$/.test(inner.type)) continue;
    for (const member of inner.body.body as Node[]) {
      const key = member.key?.name ?? member.key?.value;
      if (key === undefined) continue;
      const fn = member.type === "MethodDefinition" || FUNCTION.test(member.value?.type ?? "");
      // A field without a function runs as the class is made: as its header does.
      if (fn) body.push(at(member, { name: `${named.name}.${member.static ? "static " : ""}${key}`, kind: "code" }));
    }
  }
  return { body, ast };
}

const isPath = (n: Node) => n?.type === "MemberExpression" && n.property?.name === "pathname";
const literal = (n: Node): string | null => (n?.type === "Literal" && typeof n.value === "string" ? n.value : null);

/** The mock's routes and request cases inside a top-level statement. */
function routes(top: Node, owner: string | null, body: Statement[], at: (node: Node, named: { name: string | null; kind: Kind }, extra?: Partial<Statement>) => Statement) {
  const walk = (node: unknown, inFunction: boolean) => {
    if (!node || typeof node !== "object") return;
    if (Array.isArray(node)) return node.forEach((n) => walk(n, inFunction));
    const n = node as Node;
    if (n.type === "IfStatement" && n.test?.type === "BinaryExpression" && n.test.operator === "===" && n.consequent?.type === "BlockStatement") {
      const path = isPath(n.test.left) ? literal(n.test.right) : isPath(n.test.right) ? literal(n.test.left) : null;
      if (path) body.push(at(n, { name: `route ${path}`, kind: "code" }, { hit: n.consequent.start + 1 }));
    }
    if (n.type === "SwitchCase" && inFunction && owner && literal(n.test) !== null && n.consequent?.length) {
      body.push(at(n, { name: `${owner}.case ${literal(n.test)}`, kind: "code" }, { hit: n.consequent[0].start }));
    }
    const fn = inFunction || /Function/.test(n.type);
    for (const key in n) if (key !== "type" && key !== "start" && key !== "end") walk(n[key], fn);
  };
  walk(top, false);
}

/** The statement a line belongs to: the innermost that holds it. */
export function holder(body: Statement[], line: number): Statement | undefined {
  let found: Statement | undefined;
  for (const s of body) if (s.first <= line && line <= s.last && (!found || s.last - s.first <= found.last - found.first)) found = s;
  return found;
}

/** A name and the names of what holds it: `Store.load` is also `Store`'s. */
export function withHolders(name: string): string[] {
  const dot = name.startsWith("route ") ? -1 : name.indexOf(".");
  return dot > 0 ? [name, name.slice(0, dot)] : [name];
}
