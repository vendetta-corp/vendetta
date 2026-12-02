// The mock's `resources` plugin (docs/dev/plugin-ui-resources.md): its `nav` entry and its
// Resources page, from the fixtures its page builder makes (tests/fixtures/resources-*.json),
// with the figures moving every 2 s as the plugin publishes them; and what the dashboard adds
// for it to the Overview: the strip's Hosts row and a notice per warning.
//
// Off unless MOCK_RESOURCES is set (any of the variants below, or 1 for `full`), or a test
// asks: `/resources?on=1|0`, `variant=full|measuring|single` (four hosts; one host before its
// first sample; one host, open), `move=1|0` (figures moving every 2 s, on by default).

import { readFileSync } from "node:fs";
import { type J } from "./base";

type Variant = "full" | "measuring" | "single";

const fixture = (name: string): J => JSON.parse(readFileSync(new URL(`../../tests/fixtures/${name}`, import.meta.url), "utf8"));
const FULL = fixture("resources-page.json");
const MEASURING = fixture("resources-page-measuring.json");
const NAV = fixture("resources-nav.json");

const variantOf = (v: string | undefined): Variant => (v === "measuring" || v === "single" ? v : "full");
const fromEnv = () => ({ on: !!process.env.MOCK_RESOURCES, variant: variantOf(process.env.MOCK_RESOURCES), move: true });

export const resourcesWorld = { ...fromEnv(), tick: 0 };
export const resourcesHooks = { changed: () => {} };

let timer: ReturnType<typeof setInterval> | undefined;

/** Starts or stops the 2 s publishing as the world says; only while on, so other tests never run it. */
function pace() {
  const moving = resourcesWorld.on && resourcesWorld.move;
  if (moving && !timer) {
    timer = setInterval(() => {
      resourcesWorld.tick += 1;
      resourcesHooks.changed();
    }, 2000);
  } else if (!moving && timer) {
    clearInterval(timer);
    timer = undefined;
  }
}

export function resetResources() {
  Object.assign(resourcesWorld, fromEnv(), { tick: 0 });
  pace();
}
pace();

/** A steady wobble for a key at a tick, -1 to 1. */
function wobble(key: string, tick: number): number {
  let h = 0;
  for (const ch of key) h = (h * 31 + ch.charCodeAt(0)) | 0;
  return Math.sin(tick * 0.9 + (h % 997)) * 0.6 + Math.sin(tick * 2.3 + (h % 61)) * 0.4;
}

const clamp = (v: number, lo: number, hi: number) => Math.min(hi, Math.max(lo, v));

/** A node's figures moved to `tick`: percent meters and their texts, used / total, sparklines one point on, bars, table percents. */
function moved(key: string, node: J, tick: number): J {
  if (!tick) return node;
  const w = wobble(key, tick);
  if (node.kind === "meter") {
    const value = clamp(node.value + w * 0.03, 0, 1);
    const text = typeof node.text === "string" ? node.text : "";
    const used = /^([\d.]+) \/ ([\d.]+) (GiB|MiB)$/.exec(text);
    const next = /^\d+%$/.test(text) ? `${Math.round(value * 100)}%` : used ? `${((Number(used[2]) * value) || 0).toFixed(1)} / ${used[2]} ${used[3]}` : text;
    return { ...node, value: Math.round(value * 1000) / 1000, text: next };
  }
  if (node.kind === "sparkline" && Array.isArray(node.points)) {
    const points: (number | null)[] = node.points;
    if (node.style === "bars") return { ...node, points: points.map((p, i) => (p === null ? p : Math.round(clamp(p + wobble(`${key}${i}`, tick) * 18, 0, 100)))) };
    // One point on per tick: the oldest goes, a new one follows the last.
    const shifted = [...points];
    let last = shifted.at(-1) ?? 0;
    for (let t = 1; t <= tick; t++) {
      const top = node.max ?? Math.max(1, ...points.map((p) => p ?? 0));
      last = Math.round(clamp((last ?? 0) + wobble(key, t) * top * 0.06, 0, top) * 10) / 10;
      shifted.push(last);
      shifted.shift();
    }
    const text = typeof node.text === "string" && /%$/.test(node.text) ? `${Math.round(last ?? 0)}%` : typeof node.text === "string" && /B\/s$/.test(node.text) ? rate(last ?? 0) : node.text;
    return { ...node, points: shifted, text };
  }
  if (node.kind === "table" && Array.isArray(node.rows)) {
    return {
      ...node,
      rows: node.rows.map((row: J, r: number) => ({
        ...row,
        cells: row.cells.map((cell: unknown, c: number) => (typeof cell === "string" && /^\d+%$/.test(cell) ? `${Math.max(0, Math.round(Number(cell.slice(0, -1)) * (1 + wobble(`${key}${r}${c}`, tick) * 0.15)))}%` : cell)),
      })),
    };
  }
  return node;
}

/** Bytes a second as the plugin words them: MB/s with one decimal, KB/s under 1 MB/s. */
const rate = (bytes: number) => (bytes >= 1e6 ? `${(bytes / 1e6).toFixed(1)} MB/s` : `${Math.round(bytes / 1e3)} KB/s`);

/** The page now, as the plugin publishes it. */
export function resourcesPage(page: string): { title: string; root: string; nodes: Record<string, J> } | undefined {
  if (!resourcesWorld.on || page !== "resources") return undefined;
  const base = resourcesWorld.variant === "measuring" ? MEASURING : FULL;
  const nodes: Record<string, J> = {};
  for (const [key, node] of Object.entries(base.nodes as Record<string, J>)) nodes[key] = moved(key, node, resourcesWorld.tick);
  if (resourcesWorld.variant === "single") {
    // One host: its section open, the others' nodes gone.
    for (const key of Object.keys(nodes)) if (/:(edge|mac|studio)(:|$)/.test(key)) delete nodes[key];
    nodes.hosts = { ...nodes.hosts, children: ["host:arch"] };
    nodes["host:arch"] = { ...nodes["host:arch"], collapsed: false };
    nodes.head = { ...nodes.head, subtitle: "1 host · needs attention" };
  }
  return { title: base.title, root: base.root, nodes };
}

/** The busiest host's CPU, as the plugin's `nav` entry carries it. */
export function resourcesContributions(): J[] {
  if (!resourcesWorld.on) return [];
  const cpu = resourcesPage("resources")?.nodes["g:arch:cpu"];
  const status = resourcesWorld.variant === "measuring" || !cpu ? undefined : { text: cpu.text, tone: "ask" };
  const { status: _, ...nav } = NAV;
  return [{ plugin: "resources", ...nav, ...(status ? { status } : {}) }];
}

const OPEN = { navigate: { plugin_page: { plugin: "resources", page: "resources" } } };

/** What the dashboard adds for the plugin: the strip's Hosts row and the warnings' notices, which come first. */
export function resourcesOverview(): { strip: [string, J][]; notices: [string, J][] } {
  const page = resourcesPage("resources");
  if (!page) return { strip: [], notices: [] };
  const hosts = (page.nodes.hosts?.children ?? []) as string[];
  const spans: J[] = [];
  for (const key of hosts) {
    const host = key.slice("host:".length);
    const cpu = page.nodes[`g:${host}:cpu`];
    const mem = page.nodes[`g:${host}:mem`];
    const disk = page.nodes[`g:${host}:disk`];
    if (!cpu || !mem || !disk) continue;
    const warn = [cpu, mem, disk].some((g) => g.tone === "ask");
    spans.push({ text: host }, { text: `CPU ${cpu.text} · RAM ${mem.text} · Disk ${disk.text}`, faint: !warn, ...(warn ? { tone: "ask" } : {}) });
  }
  const strip: [string, J][] = spans.length ? [["strip:resources", { kind: "row", kicker: "Hosts", label: "Hosts", spans, on: OPEN }]] : [];
  const notices: [string, J][] = ((page.nodes.notices?.children ?? []) as string[]).map((key) => {
    const [, host, kind] = key.split(":");
    const n = page.nodes[key];
    return [`notice:resources:${host}:${kind}`, { kind: "notice", kicker: n.kicker, text: n.text, tone: n.tone, on: OPEN }];
  });
  return { strip, notices };
}

/** `/resources?on=1|0&variant=full|measuring|single&move=1|0`. */
export function resourcesRoute(url: URL): boolean {
  if (url.pathname !== "/resources") return false;
  const on = url.searchParams.get("on");
  if (on !== null) resourcesWorld.on = on !== "0";
  const variant = url.searchParams.get("variant");
  if (variant !== null) resourcesWorld.variant = variantOf(variant);
  const move = url.searchParams.get("move");
  if (move !== null) resourcesWorld.move = move !== "0";
  if (url.searchParams.has("tick")) resourcesWorld.tick = Number(url.searchParams.get("tick")) || 0;
  pace();
  return true;
}
