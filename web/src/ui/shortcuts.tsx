// Keyboard shortcuts: the keys every screen listens for, the list's numbered rows, the chat switcher, the cheat sheet, and their Settings panel.
import { Keyboard, MessageSquareText, Play, RotateCcw, Search } from "lucide-react";
import { Fragment, useEffect, useMemo, useRef, useState, useSyncExternalStore } from "react";
import { flushSync } from "react-dom";
import * as chat from "../kit/chatState";
import type { SearchHit } from "../kit/chatState";
import { ACTIONS, type BindingId, FIXED, type Group, MAC, type NavEntry, type NavId, type Overrides, clash, conflicts, fromEvent, hint, label, match, refusal, resolve, rowIndex, rowKey, warning } from "../kit/keymap";
import { stateLabel, topicPlace, type Topic } from "../kit/models";
import { chatNextWaiting } from "../kit/rust";
import { groupTitle } from "../kit/sharing";
import { type HistoryEntry, arrange, historyMatches, shownEntry, unmutedFirst } from "../kit/support";
import { type MessageResults, type SearchScope, INITIAL_SCOPE, NO_MESSAGES, SCOPES, findsMessages, findsTitles, searchMessages, searchPrompt, searchable, snippet } from "../kit/search";
import { type SwitcherEntry, chatVisit, projectVisit, rankSwitcher } from "../kit/switcher";
import { above, foldTeams, isManager } from "../kit/teams";
import { relative } from "../kit/time";
import { homeOf, slotted } from "../kit/ui";
import { store, useApp } from "../model/store";
import { mediaOpen } from "../model/viewer";
import { resumeConfirmation } from "./chatActions";
import { Button, ChatMark, type Confirmation, ConfirmDialog, Dialog, ProjectTile, ProviderIcon, SectionLabel, Segmented, StateDot, Switch, TeamTags, cx, providerName } from "./common";
import { highlight } from "./TopicRow";
import { isTextField, keyboardAtHand, mayFocusComposer } from "./viewport";

// MARK: Actions

/** What an action does where it is shown; false when it has nothing to do there, so the key goes on. */
type Handler = () => boolean | void;

const handlers = new Map<BindingId, Handler[]>();

/** Takes an action's keys while mounted: the newest screen to take one runs it. */
export function useShortcut(id: BindingId | undefined, handler: Handler, enabled = true) {
  const latest = useRef(handler);
  latest.current = handler;
  useEffect(() => {
    if (!enabled || !id) return;
    const run: Handler = () => latest.current();
    handlers.set(id, [...(handlers.get(id) ?? []), run]);
    return () => {
      handlers.set(id, (handlers.get(id) ?? []).filter((h) => h !== run));
    };
  }, [id, enabled]);
}

/** Runs an action as its keys do: false when nothing on screen took it. */
export function runAction(id: BindingId): boolean {
  const list = handlers.get(id) ?? [];
  for (let i = list.length - 1; i >= 0; i--) if (list[i]() !== false) return true;
  return false;
}

/** The plugins' screens in the sidebar now, the home page aside: Overview is its own action. */
export function navEntries(): NavEntry[] {
  const list = store.uiContributions();
  const home = homeOf(list, store.simple);
  return slotted(list, "nav", store.simple)
    .filter((c) => c !== home)
    .map((c) => ({ id: navId(c.plugin, c.id), title: c.label, ...(c.letter ? { letter: c.letter } : {}) }));
}

export function navId(plugin: string, id: string): NavId {
  return `nav:${plugin}/${id}`;
}

let resolved: { overrides: Overrides; navs: string; keys: Map<BindingId, string[]> } | undefined;

/** Each action's keys now, the plugins' screens' too: the owner's, else the defaults. */
export function currentKeys(): Map<BindingId, string[]> {
  const navs = navEntries();
  const signature = navs.map((n) => `${n.id}\u0000${n.title}\u0000${n.letter ?? ""}`).join("\u0001");
  if (resolved && resolved.overrides === store.shortcuts && resolved.navs === signature) return resolved.keys;
  // A plugin screen's letter is the worker's, the same in every client.
  const letters = Object.fromEntries(navs.flatMap((n) => (n.letter ? [[n.id, n.letter]] : [])));
  resolved = { overrides: store.shortcuts, navs: signature, keys: resolve(store.shortcuts, MAC, navs, letters) };
  return resolved.keys;
}

/** The letters that start the list's rows past the ninth, in order. */
function listPages(): string[] {
  return currentKeys().get("listPages") ?? [];
}

/** Whether the chat list is behind the open screen, as on a narrow window: what goes to it shows it. */
export function revealList() {
  if (store.route.kind !== "home" && document.querySelector(".shell.is-narrow")) store.show({ kind: "home" });
}

// MARK: Hints

const KEYBOARD_QUERY = "(hover: hover) and (pointer: fine)";

function onKeyboardChange(changed: () => void) {
  if (typeof matchMedia !== "function") return () => {};
  const query = matchMedia(KEYBOARD_QUERY);
  query.addEventListener("change", changed);
  return () => query.removeEventListener("change", changed);
}

/** Whether controls show their keys now: the owner wants them, and a keyboard is at hand, never on a touch screen. */
export function useHintsShown(): boolean {
  const keyboard = useSyncExternalStore(onKeyboardChange, keyboardAtHand, () => false);
  return useApp((s) => s.shortcutHints) && keyboard;
}

/** An action's first binding as a key hint beside its control; none while hints are off or it is unbound. */
export function useHint(id: BindingId | undefined): string | undefined {
  const shown = useHintsShown();
  const first = useApp((s) => {
    void s.shortcuts;
    return id ? currentKeys().get(id)?.[0] : undefined;
  });
  return shown && first ? hint(first, MAC) : undefined;
}

/** The chip itself: decorative, as the control's name already says what it does. */
export function HintChip({ keys, className }: { keys: string; className?: string }) {
  return (
    <kbd className={cx("key-hint", className)} aria-hidden data-hint={keys}>
      {keys}
    </kbd>
  );
}

/** A header control with its key as a small caption beneath it, which takes no room from the counts. */
export function Hinted({ action, children, className }: { action: BindingId; children: React.ReactNode; className?: string }) {
  return (
    <span className={cx("hinted", className)} data-action={action}>
      {children}
      <ActionHint action={action} className="key-hint--caption" />
    </span>
  );
}

/** An action's key, as a hint chip, where hints show. */
export function ActionHint({ action, className }: { action: BindingId; className?: string }) {
  const keys = useHint(action);
  return keys ? <HintChip keys={keys} className={className} /> : null;
}

/** Chats in the list's order, members beneath their managers unless their team is folded. */
export function orderedTopics(): string[] {
  const tree = arrange(chat.tree(store.view, "", store.showExited), store.pins);
  const ids = [...(tree.master ? [tree.master.id] : []), ...tree.sections.flatMap((s) => (store.collapsedProjects.includes(s.id) ? [] : foldTeams(s.rows, store.foldedTeams).rows.map((r) => r.topic.id)))];
  return [...new Set(ids)];
}

function openTopic(): string | undefined {
  return store.route.kind === "topic" ? store.route.topic : undefined;
}

/** Where the open chat sits in the list: a member of a folded team at the nearest of its managers shown. */
function positionIn(list: string[]): number {
  const open = openTopic() ?? "";
  const at = list.indexOf(open);
  if (at >= 0) return at;
  const shown = above(store.view, open).find((id) => list.includes(id));
  return shown ? list.indexOf(shown) : -1;
}

function step(by: 1 | -1) {
  const list = orderedTopics();
  if (!list.length) return;
  const next = list[(positionIn(list) + by + list.length) % list.length];
  if (next) store.show({ kind: "topic", topic: next });
}

/** Tab's chat: the next in the list's order that needs the owner most (the kit's `waiting::next`). */
function stepWaiting(forward: boolean) {
  const state = store.state;
  const chats = orderedTopics().flatMap((id) => {
    const topic = state.topics[id];
    return topic ? [{ id, state: topic.state, unread: chat.unread(state, id), muted: !!topic.muted }] : [];
  });
  const next = chatNextWaiting(JSON.stringify(chats), openTopic(), forward);
  if (next) store.show({ kind: "topic", topic: next });
  else store.showToast("Nothing else needs you.");
}

/** The actions of the whole app; the sidebar and screens take the rest. */
function useAppShortcuts() {
  useShortcut("switcher", () => store.openKeyboard("switcher"));
  useShortcut("cheatSheet", () => store.openKeyboard("cheatSheet"));
  useShortcut("nextChat", () => step(1));
  useShortcut("previousChat", () => step(-1));
  useShortcut("nextWaiting", () => stepWaiting(true));
  useShortcut("previousWaiting", () => stepWaiting(false));
  useShortcut("settings", () => store.show({ kind: "settings" }));
  useShortcut("master", () => {
    if (!store.masterTopic) return false;
    store.show({ kind: "topic", topic: store.masterTopic });
  });
  useShortcut("markRead", () => {
    const topic = openTopic();
    if (store.route.kind !== "topic") return false;
    store.markReadAll({ chats: [topic ?? store.masterTopic ?? ""] });
  });
  // The open chat's message, as its Send button sends it; nothing with nothing to send.
  useShortcut("sendDraft", () => {
    if (store.route.kind !== "topic") return false;
    const send = document.querySelector<HTMLButtonElement>(".chat .composer button.send-button[aria-label='Send']:not(:disabled)");
    if (!send) return false;
    send.click();
  });
  useShortcut("closeChat", () => {
    // Escape closes what is open over the chat, and ends selecting agents, before it leaves it.
    if (store.route.kind !== "topic" || store.selection || escapeTaken) return false;
    store.show({ kind: "home" });
  });
}

/** Something open over the chat that its own Escape closes, as the key went down. */
let escapeTaken = false;

function overlayOpen(): boolean {
  return !!store.voiceMode || !!store.voiceCall || !!store.selection || mediaOpen() || !!store.marks.editing || !!document.querySelector("dialog[open], .menu-layer, .find, .page-pins__list");
}

/** Whether a binding holds a modifier other than Shift: only those reach a text field. */
function held(binding: string): boolean {
  return /(^|\+)(Mod|Ctrl|Alt|Meta)\+/.test(binding);
}

// MARK: Numbered rows

/** The list whose rows the digits open: the sidebar's, behind the open screen too. */
const ROWS = ".sidebar__list :is(a.row__link, button.row__link, a.hit)";

function listRows(): HTMLElement[] {
  return [...document.querySelectorAll<HTMLElement>(ROWS)];
}

/** Puts each row's key on it, by its place in the list, for its badge to show. */
function numberRows() {
  rowsFrame = 0;
  const pages = listPages();
  listRows().forEach((el, i) => {
    const key = rowKey(i, pages);
    // The badge shows at the end of the row's second line, so the title keeps its line's width.
    const line = el.querySelector<HTMLElement>(".row__bottom") ?? el;
    for (const [node, name] of [[el, "keyBadge"], [line, "keyLine"]] as const) {
      if (!key) delete node.dataset[name];
      else if (node.dataset[name] !== key) node.dataset[name] = key;
    }
  });
  if (page) markPage(page.letter);
}

let rowsFrame = 0;
function numberSoon() {
  if (!rowsFrame) rowsFrame = requestAnimationFrame(numberRows);
}

/** The list page typed, waiting for its digit. */
let page: { letter: string; timer: number } | undefined;

/** How long a list page's letter waits for its digit. */
export const PAGE_MS = 1500;

function markPage(letter: string | undefined) {
  if (letter) document.documentElement.dataset.listPage = letter;
  else delete document.documentElement.dataset.listPage;
  for (const el of listRows()) el.classList.toggle("is-paged", !!letter && !!el.dataset.keyBadge?.startsWith(letter));
}

function setPage(letter?: string) {
  if (page) clearTimeout(page.timer);
  page = letter ? { letter, timer: window.setTimeout(() => setPage(), PAGE_MS) } : undefined;
  markPage(letter);
}

/** Opens the row a key names, as a click does: false when the list has none. */
function openRow(key: string): boolean {
  const index = rowIndex(key, listPages());
  const el = index === undefined ? undefined : listRows()[index];
  if (!el || (el as HTMLButtonElement).disabled) return false;
  el.scrollIntoView({ block: "nearest" });
  el.click();
  return true;
}

// MARK: Host

/** Listens for every action's keys and the list's digits, and shows the switcher and cheat sheet. */
export function KeyboardHost() {
  useAppShortcuts();
  const which = useApp((s) => s.keyboard);
  const [confirm, setConfirm] = useState<Confirmation>();
  const hintsShown = useHintsShown();
  const pages = useApp((s) => {
    void s.shortcuts;
    return listPages().join("");
  });
  useEffect(() => {
    document.documentElement.classList.toggle("shows-keys", hintsShown);
  }, [hintsShown]);
  useEffect(() => {
    numberRows();
    // A row added, moved, or folded away renumbers the list.
    const observer = new MutationObserver(numberSoon);
    observer.observe(document.body, { childList: true, subtree: true });
    return () => {
      observer.disconnect();
      cancelAnimationFrame(rowsFrame);
      rowsFrame = 0;
    };
  }, [pages]);
  useEffect(() => {
    const onKey = (event: KeyboardEvent) => {
      if (event.defaultPrevented || event.isComposing || store.recordingShortcut) return;
      const pressed = fromEvent(event, MAC);
      if (!pressed) return;
      // The screen the address names, drawn now: a key pressed right after it changed acts there.
      flushSync(() => store.catchUpRoute());
      const target = event.target instanceof Element ? event.target : null;
      const typing = isTextField(target);
      if (typing) {
        // Escape leaves the message box, once its own uses of the key (a list, a reply, full screen) are done.
        if (pressed === "Escape") {
          if (target!.closest(".composer")) {
            (target as HTMLElement).blur();
            event.preventDefault();
          }
          return;
        }
        // A key that types text types it; only keys with a modifier act from a field.
        if (!held(pressed)) return;
      }
      // An open dialog or menu has the keyboard.
      if (document.querySelector("dialog[open], .menu-layer")) return setPage();
      const keys = currentKeys();
      if (!typing) {
        if (page) {
          const letter = page.letter;
          setPage();
          // A page's digit opens its row; any other key goes on as itself, but Escape, which only drops the page.
          if (/^[1-9]$/.test(pressed) || pressed === "Escape") {
            event.preventDefault();
            if (pressed !== "Escape") keyed(() => openRow(letter + pressed));
            return;
          }
        }
        if (/^[1-9]$/.test(pressed)) {
          if (keyed(() => openRow(pressed))) event.preventDefault();
          return;
        }
        if (keys.get("listPages")?.includes(pressed)) {
          event.preventDefault();
          return setPage(pressed);
        }
        // A control the keyboard moved to keeps Enter and Space.
        if ((pressed === "Enter" || pressed === "Space") && target instanceof HTMLElement && target !== document.body && target.matches(":focus-visible")) return;
      }
      const id = match(keys, pressed);
      // Alt+← moves by a word in a text box: going back waits for the box to be left.
      if (!id || (typing && id === "back")) return;
      // From a text box the caret follows where the key goes.
      if (typing) keyedAt = -Infinity;
      if ((typing ? runAction(id) : keyed(() => runAction(id)))) event.preventDefault();
    };
    // Before any other listener closes what it opened: whether Escape is theirs.
    const snap = (event: KeyboardEvent) => {
      if (event.key === "Escape") escapeTaken = overlayOpen();
    };
    window.addEventListener("keydown", snap, true);
    window.addEventListener("keydown", onKey);
    return () => {
      window.removeEventListener("keydown", snap, true);
      window.removeEventListener("keydown", onKey);
      setPage();
    };
  }, []);
  if (which === "switcher") return <Switcher onClose={() => store.openKeyboard()} onConfirm={setConfirm} />;
  if (which === "cheatSheet") return <CheatSheet onClose={() => store.openKeyboard()} />;
  // An ended conversation chosen in the switcher asks before it resumes.
  if (confirm) return <ConfirmDialog confirmation={confirm} onClose={() => setConfirm(undefined)} />;
  return null;
}

/**
 * When a key outside a text box last went somewhere: a chat it opens leaves the caret out of its
 * message box, so the next key goes on from there; Enter puts it in.
 */
let keyedAt = -Infinity;
const KEYED_MS = 1500;

function keyed(run: () => boolean): boolean {
  const was = keyedAt;
  keyedAt = performance.now();
  const ran = run();
  if (!ran) keyedAt = was;
  return ran;
}

/**
 * Puts the caret in the open chat's message box, when this device has a keyboard and nothing else
 * is being typed in, and the chat was not opened from the keyboard. `opened` says the owner just
 * chose a chat, the one open already too.
 */
export function focusComposerSoon(opened = false) {
  // A key pressed since the chat opened (Escape leaving the box, say) has the last word,
  // though the chat drew after it.
  if (opened) routedAt = presses;
  requestAnimationFrame(() => {
    noteRoute();
    if (performance.now() - keyedAt < KEYED_MS) return;
    if (presses === routedAt && mayFocusComposer()) runAction("focusComposer");
  });
}

/** Every key pressed so far: what a caret placed a frame later checks it was not overtaken by. */
let presses = 0;
/** How many keys were pressed when the address last changed: a chat opened then. */
let routedAt = 0;
let seenHash = typeof location !== "undefined" ? location.hash : "";

/** Notes an address changed since last looked at, before the key now pressed: its event comes later. */
function noteRoute() {
  if (location.hash === seenHash) return;
  seenHash = location.hash;
  routedAt = presses;
}

if (typeof window !== "undefined") {
  // A pointer since: the mouse chose, and a chat it opens takes the caret again.
  window.addEventListener("pointerdown", () => (keyedAt = -Infinity), true);
  window.addEventListener(
    "keydown",
    () => {
      noteRoute();
      presses++;
    },
    true,
  );
}

// MARK: Switcher

/** A chat or a project the switcher lists. */
type Choice = ({ kind: "chat"; topic: Topic } | { kind: "project"; agents: number }) & { key: string; title: string; project?: string; activity: number; exited: boolean };

/** What the switcher offers: a chat or project by name, a message found, or an ended conversation to resume. */
type Option = { kind: "choice"; key: string; choice: Choice } | { kind: "hit"; key: string; hit: SearchHit } | { kind: "resume"; key: string; entry: HistoryEntry };

/**
 * The one search of chats: jumps to any chat or project by its name, or a chat's project's, from
 * the keyboard or the chat list's search box; with nothing typed, the last visited first. Messages
 * and ended conversations are found as the chat list found them.
 */
function Switcher({ onClose, onConfirm }: { onClose: () => void; onConfirm: (c: Confirmation) => void }) {
  const state = useApp((s) => s.state);
  const starting = useApp((s) => s.resuming);
  const history = useApp((s) => s.history);
  const simple = useApp((s) => s.simple);
  const sandboxes = useApp((s) => s.sandboxes[""]);
  const visits = useApp((s) => s.visits);
  const route = useApp((s) => s.route);
  const online = useApp((s) => s.isOnline);
  const historyError = useApp((s) => s.historyError);
  const hintsShown = useHintsShown();
  const [query, setQueryText] = useState(() => {
    const typed = store.switcherQuery;
    store.switcherQuery = "";
    return typed;
  });
  // Each search starts on titles; clearing it forgets a picked scope.
  const [scope, setScope] = useState<SearchScope>(INITIAL_SCOPE);
  const setQuery = (value: string) => {
    setQueryText(value);
    if (!value) setScope(INITIAL_SCOPE);
  };
  const [active, setActive] = useState(0);
  const list = useRef<HTMLDivElement>(null);
  const input = useRef<HTMLInputElement>(null);
  // After the dialog opened, which puts the focus on its first button; the caret after the text carried over.
  useEffect(() => {
    const field = input.current;
    if (!field) return;
    field.focus();
    field.setSelectionRange(field.value.length, field.value.length);
  }, []);
  useEffect(() => {
    // Which provider each chat runs comes from the history, as do ended conversations.
    if (!store.history && !store.historyLoading) void store.refreshHistory();
  }, []);
  const all = useMemo(() => {
    void starting;
    const view = store.view;
    const tree = chat.withProjects(chat.tree(view, "", true), view, sandboxes ?? []);
    const seen = new Set<string>();
    const out: Choice[] = [];
    for (const topic of [...(tree.master ? [tree.master] : []), ...tree.sections.flatMap((s) => s.rows.map((r) => r.topic))]) {
      if (seen.has(topic.id)) continue;
      seen.add(topic.id);
      const group = topic.group ? state.groups[topic.group] : undefined;
      out.push({ kind: "chat", key: `chat:${topic.id}`, topic, title: chat.displayName(state, topic.id), project: group ? groupTitle(group) : undefined, activity: chat.activity(state, topic), exited: topic.state === "exited" });
    }
    const projects = new Set<string>();
    for (const section of tree.sections) {
      if (projects.has(section.title)) continue;
      projects.add(section.title);
      const ids = new Set(section.topics.map((t) => t.id));
      const activity = Math.max(0, ...section.topics.map((t) => chat.activity(state, t)));
      out.push({ kind: "project", key: `project:${section.id}`, title: section.title, agents: ids.size, activity, exited: false });
    }
    return out;
  }, [state, starting, sandboxes]);
  const providers = useMemo(() => new Map((history ?? []).map((e) => [e.topic, e.provider] as const)), [history]);
  const searching = searchable(query);
  const titles = !searching || findsTitles(scope);
  const named = useMemo(() => {
    if (!titles) return [];
    const shownTopic = route.kind === "topic" ? route.topic : undefined;
    const shownProject = route.kind === "project" ? route.project : undefined;
    const entries: SwitcherEntry[] = all.map((c) => {
      const visit = c.kind === "chat" ? chatVisit(c.topic.id) : projectVisit(c.title);
      const current = c.kind === "chat" ? !!shownTopic && c.topic.id === shownTopic : c.title === shownProject;
      const muted = c.kind === "chat" && !!c.topic.muted;
      // A chat is found by where it runs too (#381).
      const place = c.kind === "chat" ? topicPlace(c.topic)?.full : undefined;
      return { title: c.title, project: c.project, place, activity: c.activity, exited: c.exited, muted, isProject: c.kind === "project", visited: visits[visit], current };
    });
    return rankSwitcher(entries, query, 60).map((i) => all[i]);
  }, [all, query, visits, route, titles]);
  // Messages wait for a pause in typing, and a newer query cancels them.
  const [found, setFound] = useState<MessageResults>(NO_MESSAGES);
  useEffect(() => searchMessages(() => store.view, query, scope, setFound), [query, scope]);
  const scanning = searching && findsMessages(scope);
  const hits = scanning ? found.hits : [];
  // Ended conversations without a chat, ready to resume; one whose chat is listed is found as its chat.
  const exited = useMemo(
    () =>
      searching && titles
        ? unmutedFirst((history ?? []).filter((e) => e.exited && historyMatches(e, query) && !(e.topic && state.topics[e.topic])))
            .slice(0, 20)
            .map((e) => shownEntry(e, starting, state.topics))
        : [],
    [searching, titles, history, query, state, starting],
  );
  const loadingHistory = searching && titles && !history && !historyError && online;
  const options: Option[] = useMemo(
    () => [
      ...named.map((choice) => ({ kind: "choice" as const, key: choice.key, choice })),
      ...hits.map((hit) => ({ kind: "hit" as const, key: `hit:${hit.topic ?? ""}:${hit.message.id}`, hit })),
      ...exited.map((entry) => ({ kind: "resume" as const, key: `resume:${entry.id}`, entry })),
    ],
    [named, hits, exited],
  );
  useEffect(() => setActive(0), [query, scope]);
  useEffect(() => {
    list.current?.querySelector<HTMLElement>(`[data-index="${active}"]`)?.scrollIntoView({ block: "nearest" });
  }, [active]);
  const open = (pick: Option) => {
    onClose();
    if (pick.kind === "resume") return onConfirm(resumeConfirmation(pick.entry));
    if (pick.kind === "hit") {
      store.show({ kind: "topic", topic: pick.hit.topic });
      return focusComposerSoon(true);
    }
    const choice = pick.choice;
    if (choice.kind === "project") return store.show({ kind: "project", project: choice.title });
    store.show({ kind: "topic", topic: choice.topic.id });
    focusComposerSoon(true);
  };
  const optionId = (i: number) => `switcher-option-${i}`;
  const labelled = (i: number) => (i === named.length && hits.length ? "Messages" : i === named.length + hits.length && exited.length ? "Exited" : undefined);
  const busy = (scanning && found.query !== query) || loadingHistory;
  return (
    <Dialog title="Search" onClose={onClose} className="switcher">
      <span className="search">
        <Search size={15} aria-hidden />
        <input
          ref={input}
          value={query}
          onChange={(e) => setQuery(e.target.value)}
          placeholder={searchPrompt(scope)}
          aria-label={scope === "messages" ? "Search messages" : "Chat, project, or message"}
          role="combobox"
          aria-expanded
          aria-controls="switcher-list"
          aria-activedescendant={options.length ? optionId(active) : undefined}
          spellCheck={false}
          onKeyDown={(e) => {
            const count = options.length;
            if (e.key === "ArrowDown" || e.key === "ArrowUp") {
              e.preventDefault();
              if (count) setActive((active + (e.key === "ArrowDown" ? 1 : count - 1)) % count);
            } else if (e.key === "PageDown" || e.key === "PageUp") {
              e.preventDefault();
              if (count) setActive(Math.max(0, Math.min(count - 1, active + (e.key === "PageDown" ? 8 : -8))));
            } else if (e.key === "Enter" && !e.nativeEvent.isComposing) {
              e.preventDefault();
              const pick = options[active];
              if (pick) open(pick);
            }
          }}
        />
      </span>
      {query && !simple && <Segmented
          size="sm"
          label="Search in"
          value={scope}
          onChange={(value) => {
            setScope(value);
            // The arrows and Enter go on choosing from the field.
            input.current?.focus();
          }}
          options={SCOPES}
        />}
      <div className="switcher__list" role="listbox" id="switcher-list" aria-label="Chats, projects, and messages" aria-busy={busy} ref={list}>
        {!options.length && !busy && <p className="muted switcher__none">{all.length || query ? "Nothing matches." : "No chats yet."}</p>}
        {options.map((o, i) => {
          const common = {
            id: optionId(i),
            "data-index": i,
            role: "option",
            "aria-selected": i === active,
            onMouseMove: () => i !== active && setActive(i),
            onClick: () => open(o),
          } as const;
          const heading = labelled(i);
          const row = (() => {
            if (o.kind === "hit") {
              const hit = o.hit;
              return (
                <div key={o.key} {...common} className={cx("switcher__option", "is-hit", i === active && "is-active")}>
                  <MessageSquareText size={15} aria-hidden className="switcher__glyph" />
                  <span className="switcher__text">
                    <span className="switcher__title">{hit.topic && state.topics[hit.topic]?.master ? "Master" : chat.displayName(state, hit.topic)}</span>
                    <span className="switcher__where small muted">
                      <TeamTags topic={hit.topic} className="line-tag" />
                      {highlight(snippet(hit.message.text || hit.message.transcript || "", found.query), found.query)}
                    </span>
                  </span>
                  <span className="switcher__state small num">{relative(hit.message.ts)}</span>
                </div>
              );
            }
            if (o.kind === "resume") {
              const entry = o.entry;
              return (
                <div key={o.key} {...common} className={cx("switcher__option", "is-exited", "is-resume", i === active && "is-active")}>
                  <ChatMark state="exited" />
                  <span className="switcher__text">
                    <span className="switcher__title">{entry.title}</span>
                    <span className="switcher__where small muted">
                      {!simple && <ProviderIcon provider={entry.provider} decorative />}
                      {entry.project}
                    </span>
                  </span>
                  <span className="switcher__state small">
                    <Play size={12} aria-hidden /> Resume
                  </span>
                </div>
              );
            }
            const c = o.choice;
            if (c.kind === "project") {
              return (
                <div key={o.key} {...common} className={cx("switcher__option", "is-project", i === active && "is-active")}>
                  <ProjectTile project={c.title} />
                  <span className="switcher__text">
                    <span className="switcher__title">{c.title}</span>
                    <span className="switcher__where small muted">Project</span>
                  </span>
                  <span className="switcher__state small">{c.agents === 1 ? "1 agent" : `${c.agents} agents`}</span>
                </div>
              );
            }
            const provider = providers.get(c.topic.id);
            const topicState = c.topic.state;
            return (
              <div key={o.key} {...common} className={cx("switcher__option", i === active && "is-active", topicState === "exited" && "is-exited")}>
                <ChatMark state={topicState} master={c.topic.master} avatar={c.topic.avatar} team={isManager(c.topic)} />
                <span className="switcher__text">
                  <span className="switcher__title">{c.title}</span>
                  <span className="switcher__where small muted">
                    {provider && !simple && <ProviderIcon provider={provider} decorative />}
                    {c.topic.master ? "Master" : c.project ?? "Other"}
                    {provider && !simple && <span className="visually-hidden">, {providerName(provider)}</span>}
                    <TeamTags topic={c.topic.id} className="line-tag" />
                  </span>
                </span>
                <span className="switcher__state small">
                  <StateDot state={topicState} size={7} /> {stateLabel[topicState]}
                </span>
              </div>
            );
          })();
          return heading ? (
            <Fragment key={o.key}>
              <div className="switcher__label small muted" role="presentation">
                {heading}
              </div>
              {row}
            </Fragment>
          ) : (
            row
          );
        })}
        {busy && !options.length && <p className="muted switcher__none">Searching…</p>}
      </div>
      {hintsShown && (
        <p className="switcher__help small muted">
          <HintChip keys="↑" /> <HintChip keys="↓" /> to choose, <HintChip keys="Enter" /> to open, <HintChip keys="Esc" /> to close
        </p>
      )}
    </Dialog>
  );
}

// MARK: Cheat sheet

const GROUPS: readonly Group[] = ["Go to", "Chats", "Lists", "This chat", "Help"];

/** What a group lists: its actions, and in Go to the plugins' screens after Overview. */
function entriesOf(group: Group, navs: readonly NavEntry[]): { id: BindingId; label: string }[] {
  const actions = ACTIONS.filter((a) => a.group === group).map((a) => ({ id: a.id as BindingId, label: a.label }));
  if (group !== "Go to") return actions;
  return [actions[0], ...navs.map((n) => ({ id: n.id as BindingId, label: n.title })), ...actions.slice(1)];
}

function useNavs(): NavEntry[] {
  const contributions = useApp((s) => s.uiContributions());
  const simple = useApp((s) => s.simple);
  // eslint-disable-next-line react-hooks/exhaustive-deps
  return useMemo(() => navEntries(), [contributions, simple]);
}

function useKeys(): Map<BindingId, string[]> {
  const overrides = useApp((s) => s.shortcuts);
  const navs = useNavs();
  // eslint-disable-next-line react-hooks/exhaustive-deps
  return useMemo(() => currentKeys(), [overrides, navs]);
}

function Binding({ keys, id }: { keys: string[]; id?: BindingId }) {
  if (!keys.length) return <span className="muted small">None</span>;
  // The list pages are letters, each before a digit: "A1–A9".
  if (id === "listPages")
    return (
      <span className="list-pages">
        {keys.map((k) => (
          <kbd key={k} className="kbd">
            {k}
          </kbd>
        ))}
      </span>
    );
  return (
    <>
      {keys.map((k, i) => (
        <span key={k}>
          {i > 0 && <span className="muted small"> or </span>}
          <kbd className="kbd">{label(k, MAC)}</kbd>
        </span>
      ))}
    </>
  );
}

/** How the list's rows are numbered, with the pages as bound. */
function ListHelp({ pages }: { pages: string[] }) {
  const [first, second] = pages;
  return (
    <p className="small muted list-help">
      Every list numbers its rows the same way: <kbd className="kbd">1</kbd>–<kbd className="kbd">9</kbd> open the first nine
      {first ? (
        <>
          , then <kbd className="kbd">{first}</kbd> and a digit the next nine ({first}1–{first}9)
          {second ? (
            <>
              , <kbd className="kbd">{second}</kbd> and a digit the nine after
            </>
          ) : null}
          , and so on
        </>
      ) : null}
      . Keys without Ctrl, Alt, or {MAC ? "⌘" : "the Windows key"} act whenever no text box has the caret; <kbd className="kbd">Esc</kbd> leaves the message box.
    </p>
  );
}

/** Every binding now, by group, with the message box's own keys. */
function CheatSheet({ onClose }: { onClose: () => void }) {
  const keys = useKeys();
  const navs = useNavs();
  return (
    <Dialog
      title="Keyboard shortcuts"
      onClose={onClose}
      wide
      className="cheat-sheet"
      footer={
        <Button
          size="sm"
          icon={<Keyboard size={14} />}
          onClick={() => {
            onClose();
            store.show({ kind: "settings", section: "shortcuts" });
          }}
        >
          Change shortcuts
        </Button>
      }
    >
      <ListHelp pages={keys.get("listPages") ?? []} />
      <div className="cheat-sheet__groups">
        {GROUPS.map((group) => (
          <section key={group} className="cheat-sheet__group" aria-label={group}>
            <h3>{group}</h3>
            <dl>
              {group === "Lists" && (
                <div className="cheat-sheet__row">
                  <dt>The first nine rows</dt>
                  <dd>
                    <kbd className="kbd">1</kbd>–<kbd className="kbd">9</kbd>
                  </dd>
                </div>
              )}
              {entriesOf(group, navs).map((a) => (
                <div key={a.id} className="cheat-sheet__row">
                  <dt>{a.label}</dt>
                  <dd>
                    <Binding keys={keys.get(a.id) ?? []} id={a.id} />
                  </dd>
                </div>
              ))}
            </dl>
          </section>
        ))}
        <section className="cheat-sheet__group" aria-label="Message box">
          <h3>Message box</h3>
          <dl>
            {FIXED.map((f) => (
              <div key={f.label} className="cheat-sheet__row">
                <dt>{f.label}</dt>
                <dd>
                  <Binding keys={f.keys} />
                </dd>
              </div>
            ))}
          </dl>
        </section>
      </div>
    </Dialog>
  );
}

// MARK: Settings

/** Settings → Shortcuts: every action's keys, recorded anew, cleared, or reset; a key another action has is refused. */
export function ShortcutsPanel() {
  const overrides = useApp((s) => s.shortcuts);
  const hintsOn = useApp((s) => s.shortcutHints);
  const keys = useKeys();
  const navs = useNavs();
  const clashes = useMemo(() => conflicts(keys), [keys]);
  const [recording, setRecording] = useState<BindingId>();
  /** The list pages typed so far, while they are being recorded. */
  const [typed, setTypedState] = useState<string[]>([]);
  const typedNow = useRef<string[]>([]);
  const setTyped = (next: string[]) => {
    typedNow.current = next;
    setTypedState(next);
  };
  const [refused, setRefused] = useState<{ id: BindingId; text: string }>();
  const name = (id: BindingId) => {
    const action = ACTIONS.find((a) => a.id === id);
    return action ? action.label : (navs.find((n) => n.id === id)?.title ?? id);
  };
  const latest = useRef({ keys, name });
  latest.current = { keys, name };
  useEffect(() => {
    if (!recording) return;
    store.setRecordingShortcut(true);
    setTyped([]);
    const pages = recording === "listPages";
    const onKey = (event: KeyboardEvent) => {
      event.preventDefault();
      event.stopPropagation();
      const plain = !event.ctrlKey && !event.altKey && !event.metaKey && !event.shiftKey;
      if (event.key === "Escape" && plain) {
        setRefused(undefined);
        return setRecording(undefined);
      }
      const binding = fromEvent(event, MAC);
      if (!binding) return;
      if (pages && binding === "Enter") {
        if (typedNow.current.length) store.setShortcut("listPages", typedNow.current);
        setRefused(undefined);
        return setRecording(undefined);
      }
      if (pages && binding === "Backspace") return setTyped(typedNow.current.slice(0, -1));
      const { keys: now, name: named } = latest.current;
      const no = refusal(binding, MAC) ?? clash(now, recording, binding, MAC, named);
      if (no) return setRefused({ id: recording, text: no });
      setRefused(undefined);
      if (pages) return setTyped(typedNow.current.includes(binding) ? typedNow.current : [...typedNow.current, binding]);
      store.setShortcut(recording, [binding]);
      setRecording(undefined);
    };
    window.addEventListener("keydown", onKey, true);
    return () => {
      window.removeEventListener("keydown", onKey, true);
      store.setRecordingShortcut(false);
    };
  }, [recording]);
  return (
    <section className="panel shortcuts-panel" aria-label="Shortcuts">
      <SectionLabel title="Shortcuts">
        <Button size="sm" variant="ghost" icon={<RotateCcw size={14} />} disabled={!Object.keys(overrides).length} onClick={() => store.resetShortcuts()}>
          Reset all
        </Button>
      </SectionLabel>
      <div className="setting">
        <Keyboard size={18} aria-hidden />
        <div className="setting__text">
          <strong>Show shortcut hints</strong>
          <span className="small muted">Each screen in the sidebar and each row of the list shows its key, and each control with keys shows them, on a computer with a keyboard.</span>
        </div>
        <Switch checked={hintsOn} label="Show shortcut hints" onChange={(on) => store.setShortcutHints(on)} />
      </div>
      <p className="muted small">
        Press <kbd className="kbd">?</kbd> anywhere outside a text box to see them. Keys stay with this browser.
      </p>
      <ListHelp pages={keys.get("listPages") ?? []} />
      {GROUPS.map((group) => (
        <div key={group} className="shortcut-group" role="group" aria-label={group}>
          <h3 className="shortcut-group__title small muted">{group}</h3>
          {group === "Lists" && (
            <div className="shortcut">
              <span className="shortcut__label">The first nine rows</span>
              <span className="shortcut__keys">
                <kbd className="kbd">1</kbd>–<kbd className="kbd">9</kbd>
              </span>
            </div>
          )}
          {entriesOf(group, navs).map((a) => {
            const bound = keys.get(a.id) ?? [];
            const notes = [
              ...bound.flatMap((k) => {
                const others = (clashes.get(k) ?? []).filter((id) => id !== a.id);
                const words = warning(k, MAC);
                return [
                  ...(others.length ? [{ text: `${label(k, MAC)} is also ${others.map(name).join(", ")}: only the one listed first runs.`, alarm: true }] : []),
                  ...(words ? [{ text: `${label(k, MAC)}: ${words}`, alarm: false }] : []),
                ];
              }),
              ...(refused?.id === a.id ? [{ text: refused.text, alarm: true }] : []),
            ];
            const isRecording = recording === a.id;
            const prompt = a.id === "listPages" ? (typed.length ? `${typed.join(" ")} · Enter saves · Esc cancels` : "Type the letters in order · Enter saves · Esc cancels") : "Press the keys · Esc cancels";
            return (
              <div key={a.id} className={cx("shortcut", isRecording && "is-recording")} data-action={a.id}>
                <span className="shortcut__label">{a.label}</span>
                <span className="shortcut__keys" aria-live="polite">
                  {isRecording ? <span className="shortcut__prompt small">{prompt}</span> : <Binding keys={bound} id={a.id} />}
                </span>
                <span className="shortcut__actions">
                  <Button size="sm" variant="ghost" label={isRecording ? `Cancel changing ${a.label}` : `Change ${a.label}`} pressed={isRecording} onClick={() => setRecording(isRecording ? undefined : a.id)}>
                    {isRecording ? "Cancel" : "Change"}
                  </Button>
                  {bound.length > 0 && !isRecording && (
                    <Button size="sm" variant="ghost" label={`Clear ${a.label}`} onClick={() => store.setShortcut(a.id, [])}>
                      Clear
                    </Button>
                  )}
                  {overrides[a.id] && !isRecording && (
                    <Button size="sm" variant="ghost" label={`Reset ${a.label}`} onClick={() => store.setShortcut(a.id, undefined)}>
                      Reset
                    </Button>
                  )}
                </span>
                {notes.map((n) => (
                  <p key={n.text} className={cx("shortcut__note small", n.alarm ? "tone-alarm-text" : "muted")} role={n.alarm ? "alert" : undefined}>
                    {n.text}
                  </p>
                ))}
              </div>
            );
          })}
        </div>
      ))}
      <div className="shortcut-group" role="group" aria-label="Message box">
        <h3 className="shortcut-group__title small muted">Message box</h3>
        {FIXED.map((f) => (
          <div key={f.label} className="shortcut">
            <span className="shortcut__label">{f.label}</span>
            <span className="shortcut__keys">
              <Binding keys={f.keys} />
            </span>
          </div>
        ))}
      </div>
    </section>
  );
}
