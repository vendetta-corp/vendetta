// One Sharing list, as a person, Everyone, and each project show it: Claude,
// Codex, Antigravity, Git, Voice as switches, then Skills, MCP servers, and Passwords, each
// opening a picker to search and tick (docs/dev/plans/sharing.md).
import { Check, ChevronRight, ChevronsUpDown, GitBranch, KeyRound, Mic, Orbit, Plug, ScrollText, Search, Sparkles, SquareTerminal } from "lucide-react";
import { useEffect, useState } from "react";
import { type Item, type Login, type LoginSource, type Overview, type PickerKind, type SourceEntry, type Target, basicItem, loginChoice, loginDefaultTitle, loginShown, loginTitle, ofKind, toolsPage } from "../kit/people";
import { store, useApp } from "../model/store";
import { Button, Dialog, Menu, SectionLabel, SkeletonRows, Spinner, Switch, cx, useMenu } from "./common";
import { finePointer } from "./viewport";

export const BASIC = {
  claude: { label: "Claude", icon: <Sparkles size={16} aria-hidden /> },
  codex: { label: "Codex", icon: <SquareTerminal size={16} aria-hidden /> },
  agy: { label: "Antigravity", icon: <Orbit size={16} aria-hidden /> },
  git: { label: "Git", icon: <GitBranch size={16} aria-hidden /> },
  voice: { label: "Voice", icon: <Mic size={16} aria-hidden /> },
} as const;
export type Basic = keyof typeof BASIC;
const BASIC_SUB: Record<Basic, string> = { claude: "Your login, through you", codex: "Your ChatGPT login, through you", agy: "Your Google login, through you", git: "Your git login", voice: "Transcription and reading aloud" };

export const PICKER: Record<PickerKind, { title: string; icon: React.ReactNode; noun: string }> = {
  skill: { title: "Skills", icon: <ScrollText size={16} aria-hidden />, noun: "skills" },
  mcp: { title: "MCP servers", icon: <Plug size={16} aria-hidden />, noun: "MCP servers" },
  pass: { title: "Passwords", icon: <KeyRound size={16} aria-hidden />, noun: "passwords" },
};

export function KindIcon({ kind, size = 12 }: { kind: Item["kind"]; size?: number }) {
  if (kind === "claude") return <Sparkles size={size} aria-hidden />;
  if (kind === "codex") return <SquareTerminal size={size} aria-hidden />;
  if (kind === "agy") return <Orbit size={size} aria-hidden />;
  if (kind === "git") return <GitBranch size={size} aria-hidden />;
  if (kind === "voice") return <Mic size={size} aria-hidden />;
  if (kind === "skill") return <ScrollText size={size} aria-hidden />;
  if (kind === "mcp") return <Plug size={size} aria-hidden />;
  return <KeyRound size={size} aria-hidden />;
}

/** The overview's list for a target, live, so a picker shows each tick as Vendetta took it. */
export function useItems(target: Target): Item[] | undefined {
  return useApp((s) => itemsOf(s.overview, target));
}
export function itemsOf(o: Overview | undefined, target: Target): Item[] | undefined {
  if (!o) return undefined;
  if (target === "everyone") return o.everyone?.sharing;
  if (target === "host") return o.host?.sharing;
  if (target.startsWith("person:")) return o.people.find((p) => p.name === target.slice(7))?.sharing;
  const project = target.slice(8);
  const slash = project.indexOf("/");
  if (slash < 0) return o.projects[project];
  return o.people.find((p) => p.name === project.slice(0, slash))?.project_sharing[project.slice(slash + 1)];
}

/** What an item's row says under its title: where it comes from, or why it serves nothing. */
export function itemNote(item: Item, owner?: string): string {
  if (item.state === "gone") return "You no longer have it";
  if (item.state === "unavailable") return "Not available on your side now";
  if (item.state === "own") return item.detail ?? "Theirs of the same name wins";
  if (item.restart?.length) return `Applies when ${item.restart.join(", ")} restart${item.restart.length === 1 ? "s" : ""}`;
  if (!item.here) return item.sources[0] === "everyone" ? "From Everyone" : `From ${owner ?? "their list"}`;
  return item.detail ?? "";
}

export function SharingList({
  target,
  items,
  who,
  owner,
  caption,
  basics,
  editable,
}: {
  target: Target;
  items: Item[];
  who: string;
  /** Whose list a dimmed item comes from, on a person's project. */
  owner?: string;
  caption: string;
  basics: readonly Basic[];
  editable: boolean;
}) {
  const [picker, setPicker] = useState<PickerKind>();
  const available = useApp((s) => s.overview?.available);
  // A list that always has Claude (my own project's) shows it first, with only its source.
  const always = items.some((i) => i.kind === "claude" && i.always);
  const shownBasics = (always && !basics.includes("claude") ? ["claude" as const, ...basics] : basics).filter((b) => available?.[b === "codex" || b === "agy" ? "claude" : b] !== false);
  // Skills and servers come from the Claude proxy's report; no proxy, no rows.
  const pickers = (["skill", "mcp", "pass"] as const).filter((k) => (k === "pass" ? available?.passwords : available?.skills) !== false);
  // With the worker's MCP gateway, MCP tools are picked one by one on its page for this target.
  const gateway = useApp((s) => s.uiContributions().some((c) => c.plugin === "vendetta" && c.id === "mcp-gateway"));
  const tools = gateway ? toolsPage(target) : undefined;
  return (
    <section className="people-sharing" aria-label="Sharing">
      <SectionLabel title="Sharing" />
      <p className="q-caption">{caption}</p>
      <div className="q-group">
        {shownBasics.map((k) => (
          <BasicRow key={k} kind={k} target={target} items={items} owner={owner} disabled={!editable} />
        ))}
        {pickers.map((k) => (
          <PickerRow
            key={k}
            kind={k}
            items={items}
            title={k === "mcp" && tools ? "MCP tools" : undefined}
            onOpen={!editable ? undefined : k === "mcp" && tools ? () => store.show({ kind: "plugin", plugin: "vendetta", page: tools }) : () => setPicker(k)}
          />
        ))}
      </div>
      {picker && <PickerDialog kind={picker} target={target} who={who} owner={owner} onClose={() => setPicker(undefined)} />}
    </section>
  );
}

/**
 * Claude, Codex, Antigravity, Git, or Voice: on or off here, or on from elsewhere. Claude, while
 * there is a choice, also says where its login comes from; where it is always
 * on (my own agents and projects), only that.
 */
export function BasicRow({ kind, target, items, owner, disabled }: { kind: Basic; target: Target; items: Item[]; owner?: string; disabled?: boolean }) {
  const found = basicItem(items, kind);
  // With its source menu beside it, the row does not say the source again.
  const item = found && loginChoice(found) ? { ...found, detail: undefined } : found;
  const busy = useApp((s) => s.sharingBusy.has(`set:${target}:${kind}`));
  const b = BASIC[kind];
  const inherited = !!item && !item.here && !item.always;
  const login = loginChoice(item);
  const from = inherited ? (item.sources[0] === "everyone" ? "From Everyone" : `From ${owner ?? "their list"}`) : undefined;
  // A state line (gone, a restart to wait for) says more than where it comes from.
  const note = item && !item.always ? itemNote(item, owner) : (item?.detail ?? "");
  const sub = item && from && note === from ? [from, item.detail ?? BASIC_SUB[kind]].join(" · ") : note || BASIC_SUB[kind];
  const head = (
    <>
      <span className="q-grow__icon">{b.icon}</span>
      <span className="q-grow__main">
        <span className="q-grow__title">{b.label}</span>
        <span className={cx("q-grow__sub", item && item.state !== "ok" && "tone-ask-text")}>{sub}</span>
      </span>
    </>
  );
  if (item?.always) {
    return (
      <div className="q-grow" data-testid={`share-${kind}`}>
        {head}
        {login && <ClaudeLoginMenu target={target} login={login} disabled={disabled} />}
      </div>
    );
  }
  // Off names the item as it is kept (`claude@own`); on asks for plain Claude.
  const off = item?.what ?? kind;
  const toggle = <Switch checked={!!item} label={b.label} disabled={disabled || busy || inherited} onChange={(on) => void store.sharingSet(target, on ? kind : off, on)} />;
  if (!login) {
    return (
      <div className={cx("q-grow", inherited && "is-inherited")} data-testid={`share-${kind}`}>
        {head}
        {toggle}
      </div>
    );
  }
  // A second line under the title: "Login from" and the menu.
  return (
    <div className={cx("q-grow has-login", inherited && "is-inherited")} data-testid={`share-${kind}`}>
      <div className="q-grow__line">
        {head}
        {toggle}
      </div>
      <div className="q-grow__login">
        <span className="q-grow__sub">Login from</span>
        <ClaudeLoginMenu target={target} login={login} disabled={disabled} />
      </div>
    </div>
  );
}

/**
 * Where a target's Claude login comes from: this worker, the coordinator, or the
 * worker's default, the current one checked. Picking one asks the worker at once.
 */
export function ClaudeLoginMenu({ target, login, disabled }: { target: Target; login: Login; disabled?: boolean }) {
  const busy = useApp((s) => s.sharingBusy.has(`login:${target}`));
  const menu = useMenu();
  const shown = loginShown(login);
  const choice = (label: string, source: LoginSource | undefined) => ({
    label,
    checked: login.here === source,
    // The chosen one asks nothing.
    onSelect: () => {
      if (login.here !== source) void store.sharingLogin(target, source);
    },
  });
  return (
    <>
      <button
        type="button"
        className="login-menu"
        data-testid="share-claude-login"
        aria-label={`Claude login: ${shown}`}
        aria-haspopup="menu"
        aria-expanded={menu.open}
        disabled={disabled || busy}
        onClick={menu.fromButton}
      >
        <span className="login-menu__label">{shown}</span>
        {busy ? <Spinner size={12} label="Changing" /> : <ChevronsUpDown size={12} aria-hidden />}
      </button>
      {menu.at && <Menu title="Claude login" items={[choice(loginTitle("own"), "own"), choice(loginTitle("coordinator"), "coordinator"), choice(loginDefaultTitle(login), undefined)]} at={menu.at} onClose={menu.close} />}
    </>
  );
}

export function PickerRow({ kind, items, onOpen, title }: { kind: PickerKind; items: Item[]; onOpen?: () => void; title?: string }) {
  const of = ofKind(items, kind);
  const here = of.filter((i) => i.here);
  const from = of.filter((i) => !i.here);
  const p = PICKER[kind];
  const names = here.slice(0, 2).map((i) => i.title).join(", ") + (here.length > 2 ? ` +${here.length - 2}` : "");
  const sub = [names, from.length ? `${from.length} from ${from.every((i) => i.sources[0] === "everyone") ? "Everyone" : "elsewhere"}` : ""].filter(Boolean).join(" · ") || (kind === "mcp" ? "None · a server acts as you" : "None");
  const Tag = onOpen ? "button" : "div";
  return (
    <Tag type={onOpen ? "button" : undefined} className="q-grow" onClick={onOpen} aria-label={`${title ?? p.title}: ${of.length || "none"}`}>
      <span className="q-grow__icon">{p.icon}</span>
      <span className="q-grow__main">
        <span className="q-grow__title">{title ?? p.title}</span>
        <span className="q-grow__sub">{sub}</span>
      </span>
      <span className="q-grow__value num">{of.length || ""}</span>
      {onOpen && <ChevronRight size={15} className="q-grow__chev" aria-hidden />}
    </Tag>
  );
}

// MARK: Pickers

/** Search, tick, done: what of mine a target gets. What it has from elsewhere shows ticked, with where from. */
export function PickerDialog({ kind, target, who, owner, onClose }: { kind: PickerKind; target: Target; who: string; owner?: string; onClose: () => void }) {
  const [sources, setSources] = useState<SourceEntry[] | string>();
  const [query, setQuery] = useState("");
  const [found, setFound] = useState<SourceEntry[] | string>();
  const items = useItems(target) ?? [];
  const busy = useApp((s) => s.sharingBusy);
  const load = () => void store.sharingSources(kind === "pass" ? "vault" : kind, target).then(setSources);
  useEffect(load, []);
  // Every change, here or on another device, pushes a new overview: the picker reads its sources again.
  const stamp = items.map((i) => `${i.what}:${i.here}`).join(" ");
  useEffect(() => {
    if (sources !== undefined) load();
  }, [stamp]);
  // Single items are found by a search; the shared ones list without one.
  useEffect(() => {
    if (kind !== "pass" || !query.trim()) return setFound(undefined);
    const t = setTimeout(() => void store.sharingSearch(query.trim(), target).then(setFound), 200);
    return () => clearTimeout(t);
  }, [query, stamp]);
  const p = PICKER[kind];
  const title = target === "everyone" ? `${p.title} for everyone` : `${p.title} for ${who}`;
  const row = (e: SourceEntry) => {
    const item = items.find((i) => i.what === e.what);
    const here = !!item?.here;
    const ticked = here || e.on || !!item;
    const locked = ticked && !here;
    const refused = e.state === "refused" || e.state === "failed" || e.state === "locked";
    const sub = refused ? (e.reason ?? (e.state === "locked" ? "Locked: unlock it in your password manager" : "Can’t be shared")) : e.detail;
    const from = (item?.sources ?? e.sources ?? [])[0];
    const pending = busy.has(`set:${target}:${e.what}`);
    return (
      <label key={e.what} className={cx("q-grow picker-row", refused && "is-refused", locked && "is-inherited")}>
        <input type="checkbox" className="picker-row__box" checked={ticked} disabled={pending || locked || (refused && !here)} onChange={(ev) => void store.sharingSet(target, e.what, ev.target.checked)} aria-label={e.title} />
        <span className="picker-row__tick" aria-hidden>
          {ticked && <Check size={12} strokeWidth={3} />}
        </span>
        <span className="q-grow__main">
          <span className="q-grow__title">{e.title}</span>
          {sub && <span className={cx("q-grow__sub", refused && "tone-alarm-text", e.state === "own" && "tone-ask-text")}>{sub}</span>}
        </span>
        {locked && <span className="q-chip is-dim">{from === "everyone" ? "Everyone" : from === "person" ? (owner ?? "Theirs") : "Project"}</span>}
      </label>
    );
  };
  const list = typeof sources === "object" ? sources : [];
  const q = query.trim().toLowerCase();
  const matching = kind === "pass" ? list : list.filter((e) => !q || e.title.toLowerCase().includes(q) || (e.detail ?? "").toLowerCase().includes(q));
  const singles = items.filter((i) => i.kind === "item").map((i): SourceEntry => ({ what: i.what, title: i.title, detail: i.detail, state: i.state === "ok" ? "ok" : "failed", on: true, sources: i.sources }));
  // Check all / Uncheck all act on what is listed now, past the search.
  const visible = kind !== "pass" ? matching : typeof found === "object" ? found : found === undefined ? [...list, ...singles] : [];
  const pick = (e: SourceEntry) => {
    const item = items.find((i) => i.what === e.what);
    if (item && !item.here) return "fixed";
    if (item || e.on) return "on";
    return e.state === "ok" || e.state === "own" ? "off" : "fixed";
  };
  const offs = visible.filter((e) => pick(e) === "off");
  const ons = visible.filter((e) => pick(e) === "on");
  const [bulking, setBulking] = useState(false);
  const setAll = async (entries: SourceEntry[], on: boolean) => {
    setBulking(true);
    for (const e of entries) await store.sharingSet(target, e.what, on);
    setBulking(false);
  };
  const approver = target.startsWith("person:") || (target.startsWith("project:") && target.includes("/")) ? (owner ?? who) : undefined;
  const foot =
    kind === "pass"
      ? `Agents ask when they need one; ${approver ? `${approver} approves` : "you approve"} each read. Your password manager’s sign-in never leaves you.`
      : kind === "mcp"
        ? "A server runs on your side, as you. Running chats reload on their own once idle."
        : "Shared at once. Running chats pick it up when idle.";
  return (
    <Dialog
      title={title}
      onClose={onClose}
      className="picker"
      footer={
        <Button variant="primary" onClick={onClose}>
          Done
        </Button>
      }
    >
      <label className="search picker__search">
        <Search size={15} aria-hidden />
        <input type="search" value={query} onChange={(e) => setQuery(e.target.value)} placeholder={kind === "pass" ? "Search items" : `Search ${list.length ? `${list.length} ` : ""}${p.noun}`} aria-label={kind === "pass" ? "Search items" : `Search ${p.noun}`} autoFocus={finePointer()} />
      </label>
      {(offs.length > 0 || ons.length > 0) && (
        <div className="picker__bulk">
          <Button variant="ghost" size="sm" disabled={bulking || offs.length === 0} onClick={() => void setAll(offs, true)}>
            Check all
          </Button>
          <Button variant="ghost" size="sm" disabled={bulking || ons.length === 0} onClick={() => void setAll(ons, false)}>
            Uncheck all
          </Button>
        </div>
      )}
      {sources === undefined && <SkeletonRows count={4} label="Loading" />}
      {typeof sources === "string" && <p className="tone-alarm-text small">{sources}</p>}
      {kind !== "pass" && typeof sources === "object" && (
        <div className="q-group">
          {matching.map(row)}
          {matching.length === 0 && <p className="q-group__empty">{q ? `No ${p.noun} match “${query}”.` : `You have no ${p.noun} to share.`}</p>}
        </div>
      )}
      {kind === "pass" && typeof sources === "object" && (
        <>
          {found !== undefined ? (
            <>
              <SectionLabel title="Items" as="h3" />
              <div className="q-group">
                {typeof found === "string" ? <p className="q-group__empty tone-alarm-text">{found}</p> : found.map(row)}
                {typeof found === "object" && found.length === 0 && <p className="q-group__empty">No items match “{query}”.</p>}
              </div>
            </>
          ) : (
            <>
              <SectionLabel title="Whole vaults" as="h3" />
              <div className="q-group">
                {list.map(row)}
                {list.length === 0 && <p className="q-group__empty">No vaults to share.</p>}
              </div>
              <SectionLabel title="Single items" as="h3" />
              <div className="q-group">
                {singles.map(row)}
                {singles.length === 0 && <p className="q-group__empty">Search above to share one item.</p>}
              </div>
            </>
          )}
        </>
      )}
      <p className="q-caption picker__foot">{foot}</p>
    </Dialog>
  );
}
