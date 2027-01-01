// What the new chat, the new manager and the pickers of agents draw alike: a choice that opens a menu, the
// harness and its login, a project's row, and an agent's.
import { Check, ChevronDown, Container } from "lucide-react";
import { type ReactNode, useId, useRef } from "react";
import { type LaunchProject, type RowLogin, launchTitle } from "../kit/launch";
import type { NewAgentForm, ProjectRow } from "../kit/newAgent";
import type { Topic } from "../kit/models";
import { picksPlace } from "../kit/places";
import { workerIcon } from "../kit/workers";
import type * as Wire from "../kit/wire";
import { useApp } from "../model/store";
import { ChatPicture, Menu, type MenuItem, MutedMark, PlaceLine, ProviderIcon, Segmented, TopicGlyph, WorkerGlyph, colorStyle, colored, cx, providerName, useMenu, usePlace, useProjectColor } from "./common";
import { highlight } from "./TopicRow";

/** A choice in words with its menu: quiet in a row of them, or with a field's edge under its label (`field`). */
export function MenuButton({ label, value, shown, items, icon, field, disabled, wrong, className }: { label: string; value: string; /** What the button reads, when that is more than the value. */ shown?: string; items: MenuItem[]; icon?: ReactNode; field?: boolean; disabled?: boolean; wrong?: boolean; className?: string }) {
  const menu = useMenu();
  const button = useRef<HTMLButtonElement>(null);
  return (
    <>
      <button ref={button} type="button" className={cx("pick", field && "pick--field", wrong && "is-wrong", className)} aria-label={`${label}: ${value}`} aria-haspopup="menu" aria-expanded={menu.open} disabled={disabled} onClick={menu.fromButton}>
        {icon}
        <span className="pick__value">{shown ?? value}</span>
        <ChevronDown size={12} className="pick__chevron" aria-hidden />
      </button>
      {menu.at && (
        <Menu
          at={menu.at}
          within={button.current?.closest("dialog")}
          title={label}
          items={items}
          onClose={() => {
            menu.close();
            button.current?.focus();
          }}
        />
      )}
    </>
  );
}

/** Where a menu comes once its choices are read. */
export function ReadingPick({ label, field }: { label: string; field?: boolean }) {
  return (
    <span className={cx("pick is-fixed", field && "pick--field")} role="group" aria-label={`${label}: loading`} aria-busy>
      <span className="pick__value">…</span>
    </span>
  );
}

/** The harness an agent runs, by its logo and name; one the place refuses is greyed with the reason. */
export function ProviderMenu({ form, field, disabled, onChange }: { form: NewAgentForm; field?: boolean; disabled?: boolean; onChange: (provider: string) => void }) {
  const items = form.harnesses.map(
    (h): MenuItem => ({
      label: h.name,
      icon: h.id ? <ProviderIcon provider={h.id} size={14} decorative /> : undefined,
      selected: form.provider === h.id,
      ...(h.reason ? { disabled: true, detail: h.reason } : {}),
      onSelect: () => onChange(h.id),
    }),
  );
  if (!form.runs && !form.settled) return <ReadingPick label="Harness" field={field} />;
  return <MenuButton label="Harness" value={form.runs ? providerName(form.runs) : "None here"} icon={form.runs ? <ProviderIcon provider={form.runs} size={14} decorative /> : undefined} items={items} field={field} disabled={disabled} />;
}

/** The login the harness runs on. */
export function LoginMenu({ logins, field, disabled, onPick }: { logins: readonly RowLogin[]; field?: boolean; disabled?: boolean; onPick: (login: RowLogin) => void }) {
  return (
    <MenuButton
      label="Login"
      value={logins.find((l) => l.selected)?.label ?? "None allowed here"}
      field={field}
      disabled={disabled}
      items={logins.map((l) => ({
        label: l.label,
        selected: l.selected,
        ...(l.allowed ? {} : { disabled: true, detail: l.reason ?? undefined }),
        onSelect: () => onPick(l),
      }))}
    />
  );
}

/** Regular or Headless, with one line under it saying what the chosen one means. */
export function HeadlessPick({ form, disabled, onChange }: { form: NewAgentForm; disabled?: boolean; onChange: (headless: boolean) => void }) {
  const choice = form.headless;
  if (!choice) return null;
  return (
    <div className="headless-pick" data-testid="new-agent-headless">
      <Segmented
        size="sm"
        label="Terminal"
        disabled={disabled}
        value={choice.headless ? "headless" : "regular"}
        onChange={(v) => onChange(v === "headless")}
        options={[
          { value: "regular", label: "Regular" },
          { value: "headless", label: "Headless" },
        ]}
      />
      <p className="field__help">{choice.note}</p>
    </div>
  );
}

/**
 * The computer an agent starts on, always in words, with its sandbox: a menu's button where the project offers several
 * places, else the words alone. A shared project's agent starts in its sharer's sandbox. With `field`, a dialog's field.
 * `runs` are the kinds of run, by whose mark one is drawn.
 */
export function HostPick({ project, form, runs, field, onOpen }: { project: LaunchProject; form: NewAgentForm; runs?: readonly Wire.RunKind[]; field?: boolean; onOpen: () => void }) {
  const { place, host } = form;
  const icon = useApp((s) => {
    if (place?.glyph === "auto") return "auto";
    const worker = place?.host ? s.workerList.find((w) => w.name === place.host) : s.workerList.find((w) => w.id === s.pairedWorker);
    return worker ? workerIcon(worker) : place?.glyph === "laptop" ? workerIcon({ os: "macos" }) : "desktop";
  });
  // Its own kind, new or ended, or that of the run it starts on.
  const run = useApp((s) => (place?.run ? runs?.find((r) => r.kind === place.run) : place?.host ? s.workerList.find((w) => w.name === place.host)?.run : undefined));
  const shown = project.group ? (
    <>
      <Container size={13} aria-hidden />
      <span className="pick__value">{host.host}</span>
    </>
  ) : (
    <>
      <WorkerGlyph icon={place?.run ? "server" : icon} run={run} size={14} />
      <span className={cx("pick__value", host.sandbox && "pick__host")}>{host.host}</span>
      {host.sandbox && (
        <>
          <Container size={13} aria-hidden />
          <span className="pick__value">{host.sandbox}</span>
        </>
      )}
    </>
  );
  // A place picked and gone leaves the others to pick from.
  if (!place || !(picksPlace(project) || form.lost)) {
    return (
      <span className={cx("pick is-fixed", field && "pick--field")} role="group" aria-label={`Host: ${host.said}`}>
        {shown}
      </span>
    );
  }
  return (
    <button type="button" className={cx("pick", field && "pick--field", !place.starts && "is-wrong")} onClick={onOpen} aria-haspopup="dialog" aria-label={`Host: ${host.said}`}>
      {shown}
      <ChevronDown size={12} className="pick__chevron" aria-hidden />
    </button>
  );
}

/** The name of the new run the place makes, typed under it; nothing for any other place. */
export function RunName({ form, value, disabled, onChange, onEnter }: { form: NewAgentForm; value: string; disabled?: boolean; onChange: (name: string) => void; onEnter?: () => void }) {
  const why = useId();
  if (!form.run) return null;
  const { label, placeholder, problem } = form.run;
  return (
    <div className="picks__typed">
      <input
        className="mono"
        value={value}
        onChange={(e) => onChange(e.target.value)}
        onKeyDown={(e) => {
          if (e.key === "Enter" && !e.nativeEvent.isComposing) {
            e.preventDefault();
            onEnter?.();
          }
        }}
        placeholder={placeholder}
        aria-label={label}
        aria-invalid={!!problem}
        aria-describedby={problem ? why : undefined}
        disabled={disabled}
        spellCheck={false}
        autoCapitalize="off"
        autoComplete="off"
      />
      {problem && (
        <span id={why} role="alert" className="field__help is-error">
          {problem}
        </span>
      )}
    </div>
  );
}

/** A project's colour, as the one small square before its name. */
export function ProjectSquare({ project }: { project: string }) {
  const color = useProjectColor(project);
  return <span className={cx("dash-square", ...colored(color))} style={colorStyle(color)} aria-hidden />;
}

/** Where a project's agents start, and its folder there or what stands in its place; a search shows the folder it reads. */
function ProjectWhere({ row, query }: { row: ProjectRow; query: string }) {
  if (row.status && !(query.trim() && row.folder)) return <>{row.line}</>;
  if (!row.folder) return <>{row.host}</>;
  return (
    <>
      {row.host} · <span className="mono project-option__folder">{highlight(row.folder, query)}</span>
    </>
  );
}

/** A project to start in, as a row: its colour and name, then its host and folder. */
export function ProjectOption({ project, row, refused, query, live, busy, chosen, selected, active, id, disabled, children, onPoint, onPick }: {
  project: LaunchProject;
  row: ProjectRow;
  /** Why it takes no press. */
  refused: string | null;
  query: string;
  /** Its agents at work or ready now. */
  live?: number;
  busy?: boolean;
  chosen: boolean;
  /** What assistive tech hears as picked; `chosen` when absent. */
  selected?: boolean;
  active: boolean;
  id?: string;
  disabled?: boolean;
  /** At its end, in the check's place. */
  children?: ReactNode;
  onPoint?: () => void;
  onPick: () => void;
}) {
  return (
    <button
      type="button"
      role="option"
      id={id}
      aria-selected={selected ?? chosen}
      aria-busy={busy || undefined}
      tabIndex={id ? -1 : undefined}
      className={cx("item project-option", active && "is-active", chosen && "is-chosen")}
      disabled={disabled || !!refused}
      title={refused ?? undefined}
      onMouseMove={onPoint}
      onClick={onPick}
    >
      <span className="item__lead">
        <ProjectSquare project={launchTitle(project)} />
      </span>
      <span className="item__body">
        <span className="item__line">
          <span className="item__title project-option__name">{highlight(project.name, query)}</span>
          {!!live && <span className="item__end">{live === 1 ? "1 agent" : `${live} agents`}</span>}
        </span>
        <span className="item__sub">{refused ?? <ProjectWhere row={row} query={query} />}</span>
      </span>
      {children ?? (chosen && <Check size={15} className="item__check" aria-hidden />)}
    </button>
  );
}

/** An agent in a picker, as the list draws it: its state, title and where it runs. `end` stands at the title's right, `says` on a line beneath it. */
export function AgentPick({ topic, title, end, says, className }: { topic: Topic; title: ReactNode; end?: ReactNode; says?: ReactNode; className?: string }) {
  const parts = usePlace(topic);
  const recorded = useApp((s) => (topic.provider ? undefined : s.history?.find((e) => e.topic === topic.id)?.provider));
  return (
    <>
      <span className="item__lead">
        <TopicGlyph topic={topic} />
      </span>
      <span className="item__body">
        <span className="item__line item__line--agent">
          <ChatPicture avatar={topic.avatar} />
          <span className={cx("item__title", className)}>{title}</span>
          {topic.muted && <MutedMark />}
          {end && <span className="item__end">{end}</span>}
        </span>
        {says}
        <PlaceLine parts={parts} provider={topic.provider ?? recorded} className="item__sub" />
      </span>
    </>
  );
}
