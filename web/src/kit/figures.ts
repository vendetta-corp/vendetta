// Plugin UI's figures (docs/dev/plugin-ui.md, "Figures"): `meter`, `sparkline`, and `table`
// nodes as the renderer draws them, read defensively, and a sparkline's paths.
import type { UiNode } from "./ui";

const text = (v: unknown) => (typeof v === "string" ? v : "");
const tone = (v: unknown) => (typeof v === "string" && v ? v : undefined);

export interface Meter {
  title: string;
  /** 0 to 1. */
  value: number;
  text: string;
  caption: string;
  tone?: string;
  compact: boolean;
}

export function meterOf(node: UiNode): Meter {
  const value = Number(node.value);
  return {
    title: text(node.title),
    value: Number.isFinite(value) ? Math.min(1, Math.max(0, value)) : 0,
    text: text(node.text),
    caption: text(node.caption),
    tone: tone(node.tone),
    compact: node.style === "compact",
  };
}

/** The most points a sparkline draws. */
export const SPARK_POINTS = 240;

export interface Spark {
  title: string;
  /** Oldest first; `null` a gap. */
  points: (number | null)[];
  /** What the top of the box stands for: `max`, else the largest point; never 0. */
  max: number;
  bars: boolean;
  text: string;
  caption: string;
  tone?: string;
}

export function sparkOf(node: UiNode): Spark {
  const raw = Array.isArray(node.points) ? node.points.slice(-SPARK_POINTS) : [];
  const points = raw.map((p) => (typeof p === "number" && Number.isFinite(p) ? Math.max(0, p) : null));
  const given = Number(node.max);
  const largest = Math.max(0, ...points.map((p) => p ?? 0));
  const max = Number.isFinite(given) && given > 0 ? given : largest > 0 ? largest : 1;
  return { title: text(node.title), points, max, bars: node.style === "bars", text: text(node.text), caption: text(node.caption), tone: tone(node.tone) };
}

/**
 * A line sparkline's paths in a `width` by `height` box: one line per run of points between
 * gaps, and under each its fill down to the bottom. A run of one point is a short level stroke
 * across its own step, so a lone reading still shows.
 */
export function sparkPaths(spark: Pick<Spark, "points" | "max">, width: number, height: number): { lines: string[]; fills: string[] } {
  const n = spark.points.length;
  const lines: string[] = [];
  const fills: string[] = [];
  if (!n) return { lines, fills };
  const step = n > 1 ? width / (n - 1) : width;
  const round = (v: number) => Math.round(v * 100) / 100;
  const y = (v: number) => round(height - (Math.min(v, spark.max) / spark.max) * height);
  let run: [number, number][] = [];
  const end = () => {
    if (!run.length) return;
    let at = run;
    if (at.length === 1) {
      const [x, v] = at[0];
      const half = n > 1 ? step / 2 : width / 2;
      at = [
        [Math.max(0, x - half), v],
        [Math.min(width, x + half), v],
      ];
    }
    const line = at.map(([x, v], i) => `${i ? "L" : "M"}${round(x)} ${v}`).join(" ");
    lines.push(line);
    fills.push(`${line} L${round(at[at.length - 1][0])} ${height} L${round(at[0][0])} ${height} Z`);
    run = [];
  };
  spark.points.forEach((p, i) => {
    if (p === null) return end();
    run.push([n > 1 ? i * step : width / 2, y(p)]);
  });
  end();
  return { lines, fills };
}

/** A bars sparkline's bars: each point's share of the box's height, 0 to 1; a gap is `null`. */
export const barShares = (spark: Pick<Spark, "points" | "max">): (number | null)[] => spark.points.map((p) => (p === null ? null : Math.min(1, p / spark.max)));

export interface TableCell {
  text: string;
  tone?: string;
  mono: boolean;
  faint: boolean;
}

export interface TableColumn {
  label: string;
  end: boolean;
}

export interface Table {
  title: string;
  columns: TableColumn[];
  rows: { cells: TableCell[]; tone?: string }[];
  empty: string;
}

/** The most columns and rows a table draws. */
export const TABLE_COLUMNS = 8;
export const TABLE_ROWS = 64;

/** A table as drawn at this width: `narrow: false` columns left out when narrow, each row's cells to its columns. */
export function tableOf(node: UiNode, narrow: boolean): Table {
  const all = (Array.isArray(node.columns) ? node.columns : []).slice(0, TABLE_COLUMNS).map((c) => {
    const col = c && typeof c === "object" ? (c as Record<string, unknown>) : {};
    return { label: text(col.label), end: col.align === "end", wide: col.narrow === false };
  });
  const kept = all.map((c, i) => [c, i] as const).filter(([c]) => !(narrow && c.wide));
  const rows = (Array.isArray(node.rows) ? node.rows : []).slice(0, TABLE_ROWS).map((r) => {
    const row = r && typeof r === "object" ? (r as Record<string, unknown>) : {};
    const cells = Array.isArray(row.cells) ? row.cells : [];
    return {
      cells: kept.map(([, i]): TableCell => {
        const cell = cells[i];
        if (typeof cell === "string") return { text: cell, mono: false, faint: false };
        const span = cell && typeof cell === "object" ? (cell as Record<string, unknown>) : {};
        return { text: text(span.text), tone: tone(span.tone), mono: span.mono === true, faint: span.faint === true };
      }),
      tone: tone(row.tone),
    };
  });
  return { title: text(node.title), columns: kept.map(([c]) => ({ label: c.label, end: c.end })), rows, empty: text(node.empty) };
}
