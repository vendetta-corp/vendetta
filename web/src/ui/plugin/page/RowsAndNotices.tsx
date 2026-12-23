// Spans, rows, row actions, notices, and lists for PluginPage.
import { MoreHorizontal } from "lucide-react";
import { Fragment, memo, useContext, useState } from "react";
import { taskDue, when } from "../../../kit/overview";
import { type NodeAction, type UiNode, type UiOn, nodeActions, readOf } from "../../../kit/ui";
import { targetOf } from "../../../model/slices/ui";
import { routePath } from "../../../model/store";
import { Menu, type MenuItem, SectionLabel, cx, useMenu } from "../../common";
import { ProjectSquare } from "../AgentCard";
import { AskDialog } from "../Ask";
import { Stats } from "../Diff";
import { UiIcon } from "../icons";
import { Age, useNow } from "../motion";
import { PagePreview } from "../PagePreview";
import { type PageContext, Place, openingAs, readPreview, shownChildren, text, toneClass, usePage } from "./context";
import { Children, Node } from "./Node";
import { mediaOf } from "./SectionsAndLayout";

/** A time the app words and keeps current: a run's time, a task's due, or an age. */
function TimeSpan({ span }: { span: Record<string, unknown> }) {
  const now = useNow();
  const ms = Number(span.time);
  const zone = text(span.zone) || undefined;
  if (span.style === "age") return <Age ms={ms} className={cx("ui-time", toneClass(span.tone))} />;
  // A due time in the alarm's tone is past its deadline: it says so, as the tasks do.
  const words = span.style === "due" ? taskDue({ id: "", title: "", all_day: span.all_day === true, deadline: false, overdue: span.tone === "alarm", due_ms: ms }, zone, now) : when(ms, now, zone).split(" · ")[0];
  return <span className={cx("num", toneClass(span.tone))}>{words}</span>;
}

/** The strip's plain words are a name, which may end in an ellipsis; a time, a count, or what is said in a tone stays whole. */
const isName = (span: Record<string, unknown>) => !span.tone && span.faint !== true && span.mono !== true;

export function Span({ span, strip }: { span: Record<string, unknown>; strip: boolean }) {
  if (span.time !== undefined) return <TimeSpan span={span} />;
  return <span className={cx(span.faint === true && (strip ? "dash-strip__faint" : "ui-faint"), strip && isName(span) && "dash-strip__name", span.mono === true && "num", toneClass(span.tone))}>{text(span.text)}</span>;
}

export const spansOf = (node: UiNode): Record<string, unknown>[] => (Array.isArray(node.spans) ? node.spans.filter((s): s is Record<string, unknown> => !!s && typeof s === "object") : []);

/** An `on` as a link where it opens an app page by address. */
function hrefOf(plugin: string, on: UiOn | undefined): string | undefined {
  const target = on ? targetOf(plugin, on) : undefined;
  return target?.kind === "route" ? `#/${routePath(target.route)}` : undefined;
}

export function RowNode({ k, node }: { k: string; node: UiNode }) {
  const c = usePage();
  const place = useContext(Place);
  const media = mediaOf(c.page, node);
  return <RowView k={k} node={node} media={media} rows={place.rows} tile={place.tile} plugin={c.plugin} follow={c.follow} />;
}

/** A row with its own `actions`: the row opens what it opens; a trailing button, or a right-click, opens the menu of its actions. */
function RowWithActions({ k, node, actions, follow, children }: { k: string; node: UiNode; actions: NodeAction[]; follow: PageContext["follow"]; children: React.ReactElement }) {
  const menu = useMenu();
  const title = text(node.title) || text(node.kicker);
  const [asking, setAsking] = useState<NodeAction>();
  const items: MenuItem[] = actions.map((a) => ({ label: a.label, icon: a.icon ? <UiIcon icon={a.icon} size={15} /> : undefined, onSelect: () => (a.ask ? setAsking(a) : follow(a.on, k, a.item)) }));
  return (
    <div className="ui-row ui-row--actions" onContextMenu={menu.fromContext}>
      {children}
      <button type="button" className="icon-button ui-row__more" onClick={menu.fromButton} aria-label={title ? `Actions for ${title}` : "Actions"} aria-haspopup="menu" title="Actions">
        <MoreHorizontal size={16} />
      </button>
      {menu.at && <Menu items={items} at={menu.at} onClose={menu.close} title={title || undefined} />}
      {asking?.ask && <AskDialog ask={asking.ask} title={asking.label} onClose={() => setAsking(undefined)} onChoose={(choice, fields) => follow(choice.on!, k, asking.item, choice.index, false, fields)} />}
    </div>
  );
}

/** A row draws again only when its node or where it is changes: a long list's patch redraws only what it touched. */
const RowView = memo(function RowView({ k, node, media, rows, tile, plugin, follow }: { k: string; node: UiNode; media?: UiNode; rows?: "strip" | "list" | "notices"; tile?: boolean; plugin: string; follow: PageContext["follow"] }) {
  const on = readOf(node).on;
  const spans = spansOf(node);
  const project = node.project && typeof node.project === "object" ? text((node.project as Record<string, unknown>).name) : "";
  const click = on
    ? () => {
        openingAs(plugin, on, text(node.title));
        follow(on, k);
      }
    : undefined;
  const place = { rows };
  if (place.rows === "strip") {
    return (
      <button type="button" className="dash-strip__part" onClick={click} disabled={!click} aria-label={text(node.label) || undefined}>
        {text(node.kicker) && <span className="dash-strip__label">{text(node.kicker)}</span>}
        {text(node.title) && <span className="dash-strip__item">{text(node.title)}</span>}
        {spans.map((s, i) => (
          <Span key={i} span={s} strip />
        ))}
      </button>
    );
  }
  if (place.rows === "list") {
    // A time leads in its own column, the row's tone on it; the title follows, and its project ends the line.
    // A row without one starts with its title and ends with its parts and its project.
    const timed = spans[0]?.time !== undefined;
    const [lead, ...rest] = timed ? spans : [];
    const inner = !timed ? (
      <span className="item__line when-line__whole">
        <span className="item__title">{text(node.title)}</span>
        <span className="item__end">
          {spans.map((s, i) => (
            <Span key={i} span={s} strip={false} />
          ))}
          {project && <span>{project}</span>}
        </span>
      </span>
    ) : (
      <>
        <span className={cx("when-line__at num", toneClass(node.tone))}>
          <Span span={lead} strip={false} />
        </span>
        <span className="item__line">
          <span className="item__title">
            {text(node.title)}
            {rest.map((s, i) => (
              <Fragment key={i}>
                {" "}
                <Span span={s} strip={false} />
              </Fragment>
            ))}
          </span>
          <span className="item__end">{project}</span>
        </span>
      </>
    );
    const href = hrefOf(plugin, on);
    return href || click ? (
      <a className="item when-line" href={href ?? "#"} onClick={href ? undefined : (e) => (e.preventDefault(), click!())}>
        {inner}
      </a>
    ) : (
      <div className="item when-line">{inner}</div>
    );
  }
  const icon = node.icon && typeof node.icon === "object" ? (node.icon as { symbol?: string }) : typeof node.icon === "string" ? node.icon : undefined;
  const preview = readPreview(media);
  const title = text(node.title);
  const inner = (
    <>
      {/* The app as it looks, on top of its card; its icon if it cannot be drawn. */}
      {preview && (
        <PagePreview
          node={preview}
          label={text(media?.label)}
          className="ui-row__media"
          fallback={
            icon && (
              <span className="ui-row__media-icon">
                <UiIcon icon={icon} size={28} />
              </span>
            )
          }
        />
      )}
      {icon && (
        <span className={cx("ui-row__icon", toneClass(node.tone))}>
          <UiIcon icon={icon} size={16} />
        </span>
      )}
      <span className="ui-row__body">
        <RowWords title={title} kicker={text(node.kicker)} tone={node.tone} project={project} spans={spans} tile={tile} />
        {text(node.text) && <span className="ui-row__text">{text(node.text)}</span>}
      </span>
    </>
  );
  const actions = nodeActions(node);
  const cls = cx(actions.length ? "ui-row__main" : "ui-row", preview && "ui-row--card");
  const main =
    on && "url" in on ? (
      <a className={cls} href={on.url} target="_blank" rel="noopener noreferrer">
        {inner}
      </a>
    ) : click ? (
      <button type="button" className={cls} onClick={click}>
        {inner}
      </button>
    ) : (
      <div className={cls}>{inner}</div>
    );
  return actions.length ? (
    <RowWithActions k={k} node={node} actions={actions} follow={follow}>
      {main}
    </RowWithActions>
  ) : (
    main
  );
});

/** Lines added and removed, as a plugin words them. */
const STATS = /^\+(\d+) −(\d+)$/;

/**
 * A row's words, as the chat list lays them out: its title with its time at the line's end; under it what it is of
 * and how it stands, one after another in one grey, with its lines added and removed at that line's end.
 * Without a title they are all one line. A tile's one plain fact, such as an app's version, stands by its title.
 */
export function RowWords({ title, kicker = "", tone, project = "", spans, tile = false }: { title: string; kicker?: string; tone?: unknown; project?: string; spans: Record<string, unknown>[]; tile?: boolean }) {
  const parts = [...spans];
  const time = title && (parts.at(-1)?.time !== undefined || (tile && !kicker && parts.length === 1 && !parts[0].tone)) ? parts.pop() : undefined;
  const at = parts.findIndex((s) => STATS.test(text(s.text)));
  const stats = at >= 0 ? STATS.exec(text(parts.splice(at, 1)[0].text)) : null;
  // Its project, unless the row already says it: a project's own row, or an issue's repository.
  const named = !project || title === project || kicker.split(/[/ ]/).includes(project);
  const facts: React.ReactNode[] = [
    kicker && <span className={cx("ui-row__kicker", toneClass(tone))}>{kicker}</span>,
    !named && project,
    ...parts.map((s, i) => <Span key={i} span={s} strip={false} />),
  ].filter(Boolean);
  return (
    <>
      {title && (
        <span className="ui-row__line">
          {title === project && <ProjectSquare project={project} />}
          <span className="ui-row__title">{title}</span>
          {time && (
            <span className="ui-row__time">
              <Span span={time} strip={false} />
            </span>
          )}
        </span>
      )}
      {(facts.length > 0 || stats) && (
        <span className="ui-row__under">
          <span className="ui-row__spans">
            {facts.map((fact, i) => (
              <Fragment key={i}>
                {i > 0 && <span className="ui-row__dot"> · </span>}
                {fact}
              </Fragment>
            ))}
          </span>
          {stats && <Stats add={Number(stats[1])} del={Number(stats[2])} />}
        </span>
      )}
    </>
  );
}

export function NoticeNode({ k, node }: { k: string; node: UiNode }) {
  const c = usePage();
  const place = useContext(Place);
  // In a list of notices, a line of it; on its own, a paragraph whose text wraps.
  const alone = place.rows !== "notices";
  const on = readOf(node).on;
  const href = hrefOf(c.plugin, on);
  const project = node.project && typeof node.project === "object" ? text((node.project as Record<string, unknown>).name) : "";
  const inner = (
    <>
      <span className={cx("dash-notice__kicker", toneClass(node.tone))}>{text(node.kicker)}</span>
      <span className="dash-notice__text">{text(node.text)}</span>
      {project && <span className="dash-notice__meta">{project}</span>}
    </>
  );
  const className = cx("dash-notice", alone && "is-alone");
  const item = href ? (
    <a className={className} href={href}>
      {inner}
    </a>
  ) : on ? (
    <button type="button" className={className} onClick={() => c.follow(on, k)}>
      {inner}
    </button>
  ) : (
    <div className={className} role={alone ? "note" : undefined}>
      {inner}
    </div>
  );
  return alone ? item : <li>{item}</li>;
}

/** How many notices stand above a board before the rest wait behind a button. */
const NOTICES = 2;

/** What waits for the owner or went wrong. Above a board each takes one line, and only the first few show. */
function Notices({ node, keys, title }: { node: UiNode; keys: string[]; title: string }) {
  const c = usePage();
  const place = useContext(Place);
  const [open, setOpen] = useState(false);
  const board = !!c.vis.lanes;
  const list = (
    <ul className={cx("dash-notices", board && !open && "is-brief")} aria-label={title || "Notices"}>
      <Place.Provider value={{ ...place, rows: "notices" }}>
        {board && !open ? keys.slice(0, NOTICES).map((k) => <Node key={k} k={k} />) : <Children node={node} />}
      </Place.Provider>
    </ul>
  );
  if (!board) return list;
  return (
    <div className="dash-notices-bar">
      {list}
      {keys.length > NOTICES && (
        <button type="button" className="dash-notices__more" aria-expanded={open} onClick={() => setOpen(!open)}>
          {open ? "Show fewer" : `${keys.length - NOTICES} more`}
        </button>
      )}
    </div>
  );
}

export function ListNode({ node }: { node: UiNode }) {
  const c = usePage();
  const place = useContext(Place);
  const keys = shownChildren(c, node);
  const title = text(node.title);
  if (!keys.length && !text(node.empty)) return null;
  // Notices are a list of their own, as the screens' notices are.
  if (node.style === "notices" || (keys.length && keys.every((k) => c.page.nodes[k].kind === "notice"))) return keys.length ? <Notices node={node} keys={keys} title={title} /> : null;
  // Outside a lane, rows are full rows under the list's title.
  if (!place.lane) {
    return (
      <section className="ui-list" aria-label={title || undefined}>
        {title && <h2 className="ui-section__title">{title}</h2>}
        {keys.length ? <Children node={node} /> : text(node.empty) && <p className="ui-list__empty">{text(node.empty)}</p>}
      </section>
    );
  }
  // In a lane, what comes up: a line each, as Home's.
  return (
    <section className="dash-coming" aria-label={title || undefined}>
      {title && <SectionLabel title={title} />}
      {keys.length ? (
        <div className="rows when-lines">
          <Place.Provider value={{ rows: "list" }}>
            {keys.map((k) => (
              <Node key={k} k={k} />
            ))}
          </Place.Provider>
        </div>
      ) : (
        <p className="dash-lane__empty">{text(node.empty)}</p>
      )}
    </section>
  );
}
