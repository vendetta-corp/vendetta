// Plugin UI's figures (docs/dev/plugin-ui.md, "Figures"): meters, sparklines, and tables.
// Labels are sans; figures mono with tabular digits, so a value that updates never moves
// what is beside it. No tone is the neutral ink; a tone only means something.
import { memo, useId } from "react";
import { type UiNode } from "../../kit/ui";
import { type Spark, barShares, meterOf, sparkOf, sparkPaths, tableOf } from "../../kit/figures";
import { cx } from "../common";

const toneOf = (tone: string | undefined) => (tone ? `is-${tone}` : undefined);

/** A meter: its title and figure on a line, a thin bar filled to its value, a caption under it; compact, the title and figure over a short bar. */
export const MeterView = memo(function MeterView({ node }: { node: UiNode }) {
  const m = meterOf(node);
  const percent = Math.round(m.value * 100);
  return (
    <div className={cx("ui-meter", m.compact && "is-compact", toneOf(m.tone))} role="meter" aria-label={m.title} aria-valuemin={0} aria-valuemax={100} aria-valuenow={percent} aria-valuetext={m.text || `${percent}%`}>
      <span className="ui-meter__line" aria-hidden>
        <span className="ui-meter__title">{m.title}</span>
        {m.text && <span className="ui-meter__figure num">{m.text}</span>}
      </span>
      <span className="ui-meter__bar" aria-hidden>
        <span className="ui-meter__fill" style={{ width: `${m.value * 100}%` }} />
      </span>
      {m.caption && !m.compact && (
        <span className="ui-meter__caption" aria-hidden>
          {m.caption}
        </span>
      )}
    </div>
  );
});

/** The box a line sparkline is drawn in, stretched to its element's width. */
const BOX_W = 240;
const BOX_H = 40;

/** A sparkline: its title, caption, and figure above a calm line with a faint fill (gaps where points are `null`), or bars. */
export const SparklineView = memo(function SparklineView({ node }: { node: UiNode }) {
  const s = sparkOf(node);
  const label = [s.title, s.text, s.caption].filter(Boolean).join(", ");
  return (
    <figure className={cx("ui-spark", s.bars && "is-bars", toneOf(s.tone))} aria-label={label || undefined} role="img">
      {(s.title || s.text || s.caption) && (
        <figcaption className="ui-spark__line" aria-hidden>
          {s.title && <span className="ui-spark__title">{s.title}</span>}
          {s.caption && <span className="ui-spark__caption">{s.caption}</span>}
          {s.text && <span className="ui-spark__figure num">{s.text}</span>}
        </figcaption>
      )}
      {s.bars ? (
        <span className="ui-spark__bars" aria-hidden>
          {barShares(s).map((share, i) => (
            <span key={i} className="ui-spark__bar">
              {share !== null && <span className="ui-spark__barfill" style={{ height: `${share * 100}%` }} />}
            </span>
          ))}
        </span>
      ) : (
        <SparkLine spark={s} />
      )}
    </figure>
  );
});

function SparkLine({ spark }: { spark: Spark }) {
  const { lines, fills } = sparkPaths(spark, BOX_W, BOX_H);
  const shade = `spark${useId().replace(/[^\w-]/g, "")}`;
  return (
    <svg className="ui-spark__svg" viewBox={`0 -1 ${BOX_W} ${BOX_H + 2}`} preserveAspectRatio="none" aria-hidden focusable="false">
      {/* The fill fades toward the bottom, so a high flat line stays calm. */}
      <defs>
        <linearGradient id={shade} gradientUnits="userSpaceOnUse" x1={0} x2={0} y1={0} y2={BOX_H}>
          <stop className="ui-spark__shade" offset="0" stopOpacity={0.18} />
          <stop className="ui-spark__shade" offset="1" stopOpacity={0.02} />
        </linearGradient>
      </defs>
      <line className="ui-spark__base" x1={0} x2={BOX_W} y1={BOX_H} y2={BOX_H} vectorEffect="non-scaling-stroke" />
      {fills.map((d, i) => (
        <path key={`f${i}`} className="ui-spark__fill" d={d} fill={`url(#${shade})`} />
      ))}
      {lines.map((d, i) => (
        <path key={`l${i}`} className="ui-spark__stroke" d={d} vectorEffect="non-scaling-stroke" />
      ))}
    </svg>
  );
}

/** A ruled table: figures in end-aligned columns, `narrow: false` columns left out when narrow, muted rows dimmed, `empty` with no rows. */
export const TableView = memo(function TableView({ node, narrow }: { node: UiNode; narrow: boolean }) {
  const t = tableOf(node, narrow);
  if (!t.columns.length) return null;
  return (
    <section className="ui-table-wrap" aria-label={t.title || undefined}>
      {t.title && <h3 className="ui-table__title">{t.title}</h3>}
      {t.rows.length ? (
        <table className="ui-table">
          <thead>
            <tr>
              {t.columns.map((c, i) => (
                <th key={i} scope="col" className={cx(c.end && "is-end", i === 0 && "is-lead")}>
                  {c.label}
                </th>
              ))}
            </tr>
          </thead>
          <tbody>
            {t.rows.map((row, r) => (
              <tr key={r} className={toneOf(row.tone)}>
                {row.cells.map((cell, i) => (
                  <td key={i} className={cx(t.columns[i].end && "is-end num", cell.mono && "is-mono num", i === 0 && "is-lead", cell.faint && "ui-faint", cell.tone && `is-${cell.tone}`)}>
                    <span className="ui-table__cell">{cell.text}</span>
                  </td>
                ))}
              </tr>
            ))}
          </tbody>
        </table>
      ) : (
        t.empty && <p className="ui-table__empty">{t.empty}</p>
      )}
    </section>
  );
});
