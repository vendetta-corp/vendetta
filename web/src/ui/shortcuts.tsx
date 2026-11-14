// Keyboard shortcuts: the keys every screen listens for, the chat switcher, the cheat sheet, and their Settings panel.
import { homeOf } from "../kit/ui";
import { Keyboard, RotateCcw, Search } from "lucide-react";
import { useEffect, useMemo, useRef, useState, useSyncExternalStore } from "react";
import * as chat from "../kit/chatState";
import { ACTIONS, type ActionId, FIXED, JUMP_FIXED, JUMP_FIXED_NAMES, type JumpFixed, MAC, type Overrides, conflicts, fromEvent, fuzzy, hint, jumpLabels, jumpLetter, label, match, refusal, resolve, warning } from "../kit/keymap";
import { needsAttention, stateLabel, type Topic } from "../kit/models";
import { groupTitle } from "../kit/sharing";
import { arrange } from "../kit/support";
import { above, foldTeams } from "../kit/teams";
import { store, useApp } from "../model/store";
import { mediaOpen } from "../model/viewer";
import { Button, ChatMark, Dialog, ProviderIcon, SectionLabel, StateDot, Switch, cx } from "./common";
import { PROVIDER_NAMES } from "./TopicRow";
import { isTextField, keyboardAtHand, mayFocusComposer } from "./viewport";

// MARK: Actions

/** What an action does where it is shown; false when it has nothing to do there, so the key goes on. */
type Handler = () => boolean | void;

const handlers = new Map<ActionId, Handler[]>();

/** Takes an action's keys while mounted: the newest screen to take one runs it. */
export function useShortcut(id: ActionId, handler: Handler, enabled = true) {
  const latest = useRef(handler);
  latest.current = handler;
  useEffect(() => {
    if (!enabled) return;
    const run: Handler = () => latest.current();
    handlers.set(id, [...(handlers.get(id) ?? []), run]);
    return () => {
      handlers.set(id, (handlers.get(id) ?? []).filter((h) => h !== run));
    };
  }, [id, enabled]);
}

/** Runs an action as its keys do: false when nothing on screen took it. */
export function runAction(id: ActionId): boolean {
  const list = handlers.get(id) ?? [];
  for (let i = list.length - 1; i >= 0; i--) if (list[i]() !== false) return true;
  return false;
}

let resolved: { overrides: Overrides; keys: Map<ActionId, string[]> } | undefined;

/** Each action's keys now: the owner's, else the defaults. */
export function currentKeys(): Map<ActionId, string[]> {
  if (!resolved || resolved.overrides !== store.shortcuts) resolved = { overrides: store.shortcuts, keys: resolve(store.shortcuts, MAC) };
  return resolved.keys;
}

/** An action's first binding as the keys read, for a tooltip or menu; none while it has none. */
export function useKeys(id: ActionId): string | undefined {
  return useApp((s) => {
    void s.shortcuts;
    const first = currentKeys().get(id)?.[0];
    return first ? label(first, MAC) : undefined;
  });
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
export function useHint(id: ActionId): string | undefined {
  const shown = useHintsShown();
  const first = useApp((s) => {
    void s.shortcuts;
    return currentKeys().get(id)?.[0];
  });
  return shown && first ? hint(first, MAC) : undefined;
}

/** A small, quiet chip with an action's keys, where hints show and it has any. */
export function KeyHint({ action, className }: { action: ActionId; className?: string }) {
  const keys = useHint(action);
  return keys ? <HintChip keys={keys} className={className} /> : null;
}

/**
 * The chip itself: decorative, as the control's name and tooltip already say its keys. With
 * `short`, a narrow sidebar shows that instead, as a legend beside the list reads it.
 */
export function HintChip({ keys, short, className }: { keys: string; short?: string; className?: string }) {
  return (
    <kbd className={cx("key-hint", className)} aria-hidden data-hint={keys} data-long={[...keys].length > 4 || undefined}>
      {short && short !== keys ? (
        <>
          <span className="key-hint__full">{keys}</span>
          <span className="key-hint__short">{short}</span>
        </>
      ) : (
        keys
      )}
    </kbd>
  );
}

/** A header control with its keys as a small caption beneath it, which takes no room from the counts. */
export function Hinted({ action, children, className }: { action: ActionId; children: React.ReactNode; className?: string }) {
  return (
    <span className={cx("hinted", className)}>
      {children}
      <KeyHint action={action} className="key-hint--caption" />
    </span>
  );
}

/** The keys Chat 1 to 9 share, with "#" for the digit, when they keep their pattern: the legend for the rows' short hints. */
export function useRowLegend(): string | undefined {
  const shown = useHintsShown();
  const prefix = useApp((s) => {
    void s.shortcuts;
    const keys = currentKeys();
    const first = keys.get("chat1")?.[0];
    if (!first?.endsWith("+1")) return undefined;
    for (let n = 2; n <= 9; n++) if (keys.get(`chat${n}` as ActionId)?.[0] !== `${first.slice(0, -1)}${n}`) return undefined;
    return first.slice(0, -1);
  });
  return shown && prefix ? hint(`${prefix}1`, MAC).slice(0, -1) + "#" : undefined;
}

let order: { version: number; list: string[] } | undefined;

/**
 * The hint on a chat row: the Master's own keys on the Master, else Chat 1 to 9 on the first nine,
 * as their keys count them; and its short form, the key alone, where its modifiers are the legend's.
 */
export function useRowHint(topic: string): { keys: string; short: string } | undefined {
  const shown = useHintsShown();
  const keys = useApp((s) => {
    if (!shown) return undefined;
    void s.shortcuts;
    const bound = currentKeys();
    if (s.view.topics[topic]?.master && bound.get("master")?.[0]) return bound.get("master")![0];
    if (!order || order.version !== s.version) order = { version: s.version, list: orderedTopics() };
    const at = order.list.indexOf(topic);
    return at >= 0 && at < 9 ? bound.get(`chat${at + 1}` as ActionId)?.[0] : undefined;
  });
  const legend = useRowLegend();
  if (!keys) return undefined;
  const full = hint(keys, MAC);
  const key = keys.split("+").at(-1) ?? keys;
  const sameMods = legend !== undefined && full === legend.slice(0, -1) + hint(key, MAC);
  return { keys: full, short: sameMods ? hint(key, MAC) : full };
}

/** A button's tooltip with its keys after it. */
export function withKeys(text: string, keys: string | undefined): string {
  return keys ? `${text} (${keys})` : text;
}

/** Chats in the list's order, members beneath their managers unless their team is folded. */
export function orderedTopics(): string[] {
  const tree = arrange(chat.tree(store.view, "", store.showExited), store.pins);
  const ids = [...(tree.master ? [tree.master.id] : []), ...tree.sections.flatMap((s) => (store.collapsedProjects.includes(s.title) ? [] : foldTeams(s.rows, store.foldedTeams).rows.map((r) => r.topic.id)))];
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

/** The next chat after the open one waiting on the owner: a question or approval, else one with unread messages. */
function nextNeedingYou() {
  const tree = chat.tree(store.view, "", store.showExited);
  const all = [...new Set([...(tree.master ? [tree.master] : []), ...tree.sections.flatMap((s) => s.rows.map((r) => r.topic))].map((t) => t.id))];
  const open = openTopic();
  const after = (ids: string[]) => {
    const from = open ? all.indexOf(open) : -1;
    return [...all.slice(from + 1), ...all.slice(0, from + 1)].find((id) => ids.includes(id) && id !== open);
  };
  const asking = all.filter((id) => needsAttention(store.view.topics[id]?.state));
  const unread = all.filter((id) => chat.unread(store.state, id) > 0);
  const next = after(asking) ?? after(unread);
  if (next) store.show({ kind: "topic", topic: next });
  else store.showToast("Nothing needs you");
}

/** The actions of the whole app; screens take the rest (search, the message box, a new agent). */
function useAppShortcuts() {
  useShortcut("switcher", () => store.openKeyboard("switcher"));
  useShortcut("cheatSheet", () => store.openKeyboard("cheatSheet"));
  // The home page a plugin gives (the dashboard's Overview), else home.
  useShortcut("overview", () => {
    const home = homeOf(store.uiContributions(), store.simple);
    store.show(home ? { kind: "plugin", plugin: home.plugin, page: home.on.page } : { kind: "home" });
  });
  useShortcut("master", () => {
    const master = store.masterTopic;
    if (!master) return store.showToast("No Master is running");
    store.show({ kind: "topic", topic: master });
  });
  useShortcut("talkToMaster", () => {
    if (store.voiceMode) store.endVoiceMode();
    else store.startVoiceMode(store.masterTopic);
  });
  useShortcut("settings", () => store.show({ kind: "settings" }));
  useShortcut("tasks", () => store.show({ kind: "tasks" }));
  useShortcut("schedules", () => store.show({ kind: "schedules" }));
  useShortcut("nextChat", () => step(1));
  useShortcut("previousChat", () => step(-1));
  useShortcut("nextNeedsYou", nextNeedingYou);
  for (const n of [1, 2, 3, 4, 5, 6, 7, 8, 9] as const) {
    // A fixed list of nine: the hooks keep their order.
    useShortcut(`chat${n}`, () => {
      const id = orderedTopics()[n - 1];
      if (!id) return false;
      store.show({ kind: "topic", topic: id });
    });
  }
  useShortcut("markRead", () => {
    const topic = openTopic();
    if (store.route.kind !== "topic") return false;
    store.markReadAll({ chats: [topic ?? store.masterTopic ?? ""] });
  });
  useShortcut("toggleInspector", () => {
    if (store.route.kind !== "topic") return false;
    store.toggleInspector();
  });
  useShortcut("leader", () => {
    if (jumping) return leaveJump();
    enterJump();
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
  return !!store.voiceMode || !!store.selection || mediaOpen() || !!store.marks.editing || !!document.querySelector("dialog[open], .menu-layer, .find, .page-pins__list");
}

/** Whether a binding holds a modifier other than Shift: only those reach a text field. */
function held(binding: string): boolean {
  return /(^|\+)(Mod|Ctrl|Alt|Meta)\+/.test(binding);
}

/** Listens for every action's keys, and shows the switcher and cheat sheet. */
export function KeyboardHost() {
  useAppShortcuts();
  const which = useApp((s) => s.keyboard);
  useEffect(() => {
    const onKey = (event: KeyboardEvent) => {
      if (event.defaultPrevented || event.isComposing || store.recordingShortcut) return;
      const pressed = fromEvent(event, MAC);
      if (!pressed) return;
      const target = event.target instanceof Element ? event.target : null;
      if (isTextField(target)) {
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
      if (document.querySelector("dialog[open], .menu-layer")) return;
      const id = match(currentKeys(), pressed);
      if (id && runAction(id)) event.preventDefault();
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
    };
  }, []);
  if (which === "switcher") return <Switcher onClose={() => store.openKeyboard()} />;
  if (which === "cheatSheet") return <CheatSheet onClose={() => store.openKeyboard()} />;
  return null;
}

/** Puts the caret in the open chat's message box, when this device has a keyboard and nothing else is being typed in. */
export function focusComposerSoon() {
  requestAnimationFrame(() => {
    if (mayFocusComposer()) runAction("focusComposer");
  });
}

// MARK: Jump mode

/** A thing jump mode labels: its element, and what choosing it does when that is not a click. */
interface JumpTarget {
  el: HTMLElement;
  fixed?: JumpFixed;
  /** One of the open screen's own controls, not the sidebar's. */
  screen?: boolean;
  run?: () => void;
  label?: string;
  chip?: HTMLElement;
  /** The element's own inline position, put back on leaving. */
  position?: string;
}

let jumping: { targets: JumpTarget[]; typed: string; off: () => void } | undefined;

const CLICKABLE = 'a[href], button, [role="button"], [role="tab"], [role="radio"], [role="switch"], [role="checkbox"], [role="menuitem"], summary, select';

function shown(el: HTMLElement): boolean {
  if (!el.getClientRects().length) return false;
  if ((el as HTMLButtonElement).disabled || el.getAttribute("aria-disabled") === "true") return false;
  return typeof el.checkVisibility !== "function" || el.checkVisibility({ opacityProperty: true, visibilityProperty: true });
}

/** On screen and not covered: the main screen's controls count only where they can be seen. */
function inView(el: HTMLElement): boolean {
  const r = el.getBoundingClientRect();
  if (r.width < 4 || r.height < 4 || r.bottom <= 0 || r.right <= 0 || r.top >= innerHeight || r.left >= innerWidth) return false;
  const x = Math.min(Math.max(r.left + r.width / 2, 0), innerWidth - 1);
  const y = Math.min(Math.max(r.top + r.height / 2, 0), innerHeight - 1);
  const hit = document.elementFromPoint(x, y);
  return !!hit && (el === hit || el.contains(hit));
}

/**
 * What jump mode labels, in the order labels go: the fixed screens, then the sidebar's list
 * (projects and chats, those scrolled away too), the rest of the sidebar, and the open screen's
 * controls in view.
 */
function jumpTargets(): JumpTarget[] {
  const out: JumpTarget[] = [];
  const taken = new Set<Element>();
  const add = (t: JumpTarget) => {
    if (taken.has(t.el) || !shown(t.el)) return;
    if (t.fixed && out.some((o) => o.fixed === t.fixed)) return;
    taken.add(t.el);
    out.push(t);
  };
  const one = (selector: string) => document.querySelector<HTMLElement>(selector) ?? undefined;
  for (const el of document.querySelectorAll<HTMLElement>("[data-jump]")) {
    const fixed = el.dataset.jump as JumpFixed;
    if (fixed in JUMP_FIXED && shown(el)) add({ el, fixed });
  }
  const history = [...document.querySelectorAll<HTMLElement>('.sidebar__views [role="radio"]')].find((el) => el.textContent?.trim() === "History");
  if (history) add({ el: history, fixed: "history" });
  for (const el of document.querySelectorAll<HTMLElement>('.sidebar__actions button[aria-label="New agent"], .dock__action')) add({ el, fixed: "newAgent" });
  // Settings is in the sidebar's menu: its label goes on the menu's button, and opens Settings itself.
  const more = one('.sidebar__actions button[aria-label="More"]');
  if (more) add({ el: more, fixed: "settings", run: () => store.show({ kind: "settings" }) });
  const sidebar = one(".sidebar");
  for (const el of sidebar?.querySelectorAll<HTMLElement>(".sidebar__list :is(a.row__link, button.row__link, .project__toggle, .see-all)") ?? []) add({ el });
  for (const el of sidebar?.querySelectorAll<HTMLElement>(".sidebar__nav .nav-item, .dock__item, .sidebar__views [role='radio']") ?? []) add({ el });
  for (const main of document.querySelectorAll<HTMLElement>("main")) for (const el of main.querySelectorAll<HTMLElement>(CLICKABLE)) if (!isTextField(el) && inView(el)) add({ el, screen: true });
  return out;
}

/**
 * Puts a chip with its label on each target: inside a sidebar target, so the labels on rows
 * scrolled away scroll in with them; over the open screen's controls, on a layer of its own, so
 * no container that clips its overflow cuts them.
 */
function labelTargets(targets: JumpTarget[]) {
  const labels = jumpLabels(targets);
  let layer = document.querySelector<HTMLElement>(".jump-layer");
  targets.forEach((t, i) => {
    t.label = labels[i];
    if (!t.label) return;
    const chip = document.createElement("kbd");
    chip.className = "key-hint jump-hint";
    chip.setAttribute("aria-hidden", "true");
    chip.dataset.jump = t.label;
    chip.textContent = t.label.toUpperCase();
    t.chip = chip;
    // Which label is whose, for a test to read.
    t.el.dataset.jumpLabel = t.label;
    if (t.screen) {
      if (!layer) {
        layer = document.createElement("div");
        layer.className = "jump-layer";
        layer.setAttribute("aria-hidden", "true");
        document.body.append(layer);
      }
      layer.append(chip);
      return;
    }
    if (getComputedStyle(t.el).position === "static") {
      t.position = t.el.style.position;
      t.el.style.position = "relative";
    }
    t.el.append(chip);
  });
  placeChips(targets);
}

/** Sets the open screen's chips on their controls' corners, inside the window. */
function placeChips(targets: JumpTarget[]) {
  for (const t of targets) {
    if (!t.screen || !t.chip) continue;
    const r = t.el.getBoundingClientRect();
    t.chip.style.left = `${Math.max(0, r.left - 6)}px`;
    t.chip.style.top = `${Math.max(0, r.top - 7)}px`;
  }
}

function unlabel(targets: JumpTarget[]) {
  for (const t of targets) {
    t.chip?.remove();
    delete t.el.dataset.jumpLabel;
    if (t.position !== undefined) t.el.style.position = t.position;
  }
  document.querySelector(".jump-layer")?.remove();
}

/** Shows a label on everything jump mode can reach; the next key chooses one. */
export function enterJump() {
  leaveJump();
  const targets = jumpTargets();
  labelTargets(targets);
  const onKey = (event: KeyboardEvent) => {
    if (event.isComposing) return;
    const pressed = fromEvent(event, MAC);
    // Modifiers alone wait for their key.
    if (!pressed) return;
    event.preventDefault();
    event.stopPropagation();
    if (currentKeys().get("leader")?.includes(pressed)) return leaveJump();
    const letter = jumpLetter(event);
    if (!letter || !jumping) return leaveJump();
    const typed = jumping.typed + letter;
    const left = jumping.targets.filter((t) => t.label?.startsWith(typed));
    const exact = left.find((t) => t.label === typed);
    if (exact) return choose(exact);
    if (!left.length) return leaveJump();
    jumping.typed = typed;
    for (const t of jumping.targets) {
      if (!t.chip) continue;
      const on = !!t.label?.startsWith(typed);
      t.chip.classList.toggle("is-out", !on);
      t.chip.classList.toggle("is-typed", on);
    }
  };
  const onPointer = () => leaveJump();
  // What is shown changed under the labels, a row redrawn or a reply come in: label it afresh,
  // to the same letters, unless a first letter of two is already typed.
  let frame = 0;
  const observer = new MutationObserver((records) => {
    if (!jumping || jumping.typed || frame) return;
    const ours = (n: Node) => n instanceof HTMLElement && (n.classList.contains("jump-hint") || n.classList.contains("jump-layer"));
    if (records.every((r) => ours(r.target) || [...r.addedNodes, ...r.removedNodes].every(ours))) return;
    frame = requestAnimationFrame(() => {
      frame = 0;
      if (!jumping || jumping.typed) return;
      unlabel(jumping.targets);
      jumping.targets = jumpTargets();
      labelTargets(jumping.targets);
      observer.takeRecords();
    });
  });
  observer.observe(document.body, { childList: true, subtree: true });
  const onScroll = () => jumping && placeChips(jumping.targets);
  window.addEventListener("scroll", onScroll, { capture: true, passive: true });
  window.addEventListener("resize", onScroll);
  window.addEventListener("keydown", onKey, true);
  window.addEventListener("pointerdown", onPointer, true);
  window.addEventListener("blur", onPointer);
  window.addEventListener("hashchange", onPointer);
  document.documentElement.classList.add("is-jumping");
  jumping = {
    targets,
    typed: "",
    off: () => {
      observer.disconnect();
      cancelAnimationFrame(frame);
      window.removeEventListener("scroll", onScroll, { capture: true });
      window.removeEventListener("resize", onScroll);
      window.removeEventListener("keydown", onKey, true);
      window.removeEventListener("pointerdown", onPointer, true);
      window.removeEventListener("blur", onPointer);
      window.removeEventListener("hashchange", onPointer);
    },
  };
}

/** Takes every label down. */
export function leaveJump() {
  if (!jumping) return;
  const was = jumping;
  jumping = undefined;
  was.off();
  document.documentElement.classList.remove("is-jumping");
  unlabel(was.targets);
}

/** Does what clicking the target does, once it is scrolled into view. */
function choose(target: JumpTarget) {
  leaveJump();
  target.el.scrollIntoView({ block: "nearest", inline: "nearest" });
  if (target.run) target.run();
  else {
    target.el.click();
    if (target.el.closest(".sidebar__list")) focusComposerSoon();
  }
}

// MARK: Switcher

interface Choice {
  topic: Topic;
  title: string;
  project?: string;
  score: number;
}

/** Jumps to any chat by its name, or its project's, from the keyboard. */
function Switcher({ onClose }: { onClose: () => void }) {
  const state = useApp((s) => s.state);
  const starting = useApp((s) => s.resuming);
  const history = useApp((s) => s.history);
  const simple = useApp((s) => s.simple);
  const hintsShown = useHintsShown();
  const [query, setQuery] = useState("");
  const [active, setActive] = useState(0);
  const list = useRef<HTMLDivElement>(null);
  const input = useRef<HTMLInputElement>(null);
  // After the dialog opened, which puts the focus on its first button.
  useEffect(() => input.current?.focus(), []);
  useEffect(() => {
    // Which provider each chat runs comes from the history.
    if (!store.history && !store.historyLoading) void store.refreshHistory();
  }, []);
  const all = useMemo(() => {
    void starting;
    const tree = chat.tree(store.view, "", true);
    const seen = new Set<string>();
    const out: Omit<Choice, "score">[] = [];
    for (const topic of [...(tree.master ? [tree.master] : []), ...tree.sections.flatMap((s) => s.rows.map((r) => r.topic))]) {
      if (seen.has(topic.id)) continue;
      seen.add(topic.id);
      const group = topic.group ? state.groups[topic.group] : undefined;
      out.push({ topic, title: chat.displayName(state, topic.id), project: group ? groupTitle(group) : undefined });
    }
    return out;
  }, [state, starting]);
  const providers = useMemo(() => new Map((history ?? []).map((e) => [e.topic, e.provider] as const)), [history]);
  const shown = useMemo(() => {
    const q = query.trim();
    const scored: Choice[] = [];
    all.forEach((c, i) => {
      if (!q) return scored.push({ ...c, score: -i });
      const byName = fuzzy(q, c.title);
      const byProject = c.project ? fuzzy(q, `${c.project} ${c.title}`) : undefined;
      const score = Math.max(byName ?? -Infinity, byProject === undefined ? -Infinity : byProject - 200);
      // Exited agents rank below live ones that match as well.
      if (score > -Infinity) scored.push({ ...c, score: score - (c.topic.state === "exited" ? 300 : 0) });
    });
    return scored.sort((a, b) => b.score - a.score).slice(0, 60);
  }, [all, query]);
  useEffect(() => setActive(0), [query]);
  useEffect(() => {
    list.current?.querySelector<HTMLElement>(`[data-index="${active}"]`)?.scrollIntoView({ block: "nearest" });
  }, [active]);
  const open = (id: string) => {
    onClose();
    store.show({ kind: "topic", topic: id });
    focusComposerSoon();
  };
  const optionId = (i: number) => `switcher-option-${i}`;
  return (
    <Dialog title="Jump to a chat" onClose={onClose} className="switcher">
      <span className="search">
        <Search size={15} aria-hidden />
        <input
          ref={input}
          value={query}
          onChange={(e) => setQuery(e.target.value)}
          placeholder="Chat or project"
          aria-label="Chat or project"
          role="combobox"
          aria-expanded
          aria-controls="switcher-list"
          aria-activedescendant={shown.length ? optionId(active) : undefined}
          spellCheck={false}
          onKeyDown={(e) => {
            const count = shown.length;
            if (e.key === "ArrowDown" || e.key === "ArrowUp") {
              e.preventDefault();
              if (count) setActive((active + (e.key === "ArrowDown" ? 1 : count - 1)) % count);
            } else if (e.key === "PageDown" || e.key === "PageUp") {
              e.preventDefault();
              if (count) setActive(Math.max(0, Math.min(count - 1, active + (e.key === "PageDown" ? 8 : -8))));
            } else if (e.key === "Enter" && !e.nativeEvent.isComposing) {
              e.preventDefault();
              const pick = shown[active];
              if (pick) open(pick.topic.id);
            }
          }}
        />
      </span>
      <div className="switcher__list" role="listbox" id="switcher-list" aria-label="Chats" ref={list}>
        {!shown.length && <p className="muted switcher__none">{all.length ? "No chat matches." : "No chats yet."}</p>}
        {shown.map((c, i) => {
          const provider = providers.get(c.topic.id);
          const state = c.topic.state;
          return (
            <div
              key={c.topic.id}
              id={optionId(i)}
              data-index={i}
              role="option"
              aria-selected={i === active}
              className={cx("switcher__option", i === active && "is-active", state === "exited" && "is-exited")}
              onMouseMove={() => i !== active && setActive(i)}
              onClick={() => open(c.topic.id)}
            >
              <ChatMark state={state} master={c.topic.master} avatar={c.topic.avatar} />
              <span className="switcher__text">
                <span className="switcher__title">{c.title}</span>
                <span className="switcher__where small muted">
                  {provider && !simple && <ProviderIcon provider={provider} decorative />}
                  {c.topic.master ? "Master" : c.project ?? "Other"}
                  {provider && !simple && <span className="visually-hidden">, {PROVIDER_NAMES[provider] ?? provider}</span>}
                </span>
              </span>
              <span className="switcher__state small">
                <StateDot state={state} size={7} /> {stateLabel[state]}
              </span>
            </div>
          );
        })}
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

const GROUPS = ["Go to", "Chats", "This chat", "Help"] as const;

function Binding({ keys }: { keys: string[] }) {
  if (!keys.length) return <span className="muted small">None</span>;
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

/** Chat 1 to 9 read as one row when they keep their pattern. */
function nthRow(keys: Map<ActionId, string[]>): string | undefined {
  const first = keys.get("chat1")?.[0];
  if (!first?.endsWith("+1") || keys.get("chat1")!.length !== 1) return undefined;
  const prefix = first.slice(0, -1);
  for (let n = 2; n <= 9; n++) {
    const bound = keys.get(`chat${n}` as ActionId) ?? [];
    if (bound.length !== 1 || bound[0] !== `${prefix}${n}`) return undefined;
  }
  return prefix;
}

/** What jump mode is, its leader as bound, and the letters that never move. */
function JumpHelp({ keys }: { keys: Map<ActionId, string[]> }) {
  const leader = keys.get("leader")?.[0];
  return (
    <div className="jump-help">
      <p className="small muted">
        {leader ? (
          <>
            Press <kbd className="kbd">{label(leader, MAC)}</kbd>, then the letter shown beside what you want: a screen, a project, a chat, or a button.
          </>
        ) : (
          "Give Jump mode a key to put a letter beside every screen, project, chat, and button."
        )}{" "}
        These letters stay the same; projects and chats take the rest, in list order, and the open screen's buttons take digits. Esc cancels.
      </p>
      <p className="jump-legend small">
        {JUMP_FIXED_NAMES.map(([id, name]) => (
          <span key={id}>
            <kbd className="kbd">{JUMP_FIXED[id].toUpperCase()}</kbd> {name}
          </span>
        ))}
      </p>
    </div>
  );
}

/** Every binding now, by group, with the message box's own keys. */
function CheatSheet({ onClose }: { onClose: () => void }) {
  const overrides = useApp((s) => s.shortcuts);
  const keys = useMemo(() => resolve(overrides, MAC), [overrides]);
  const nth = nthRow(keys);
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
      <JumpHelp keys={keys} />
      <div className="cheat-sheet__groups">
        {GROUPS.map((group) => (
          <section key={group} className="cheat-sheet__group" aria-label={group}>
            <h3>{group}</h3>
            <dl>
              {ACTIONS.filter((a) => a.group === group).map((a) => {
                if (nth !== undefined && /^chat[2-9]$/.test(a.id)) return null;
                if (nth !== undefined && a.id === "chat1")
                  return (
                    <div key={a.id} className="cheat-sheet__row">
                      <dt>Chat 1 to 9 in the list</dt>
                      <dd>
                        <kbd className="kbd">{label(`${nth}1`, MAC).slice(0, -1)}1…9</kbd>
                      </dd>
                    </div>
                  );
                return (
                  <div key={a.id} className="cheat-sheet__row">
                    <dt>{a.label}</dt>
                    <dd>
                      <Binding keys={keys.get(a.id) ?? []} />
                    </dd>
                  </div>
                );
              })}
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

/** Settings → Shortcuts: every action's keys, recorded anew, cleared, or reset. */
export function ShortcutsPanel() {
  const overrides = useApp((s) => s.shortcuts);
  const hintsOn = useApp((s) => s.shortcutHints);
  const keys = useMemo(() => resolve(overrides, MAC), [overrides]);
  const clashes = useMemo(() => conflicts(keys), [keys]);
  const [recording, setRecording] = useState<ActionId>();
  const [refused, setRefused] = useState<{ id: ActionId; text: string }>();
  useEffect(() => {
    if (!recording) return;
    store.setRecordingShortcut(true);
    const onKey = (event: KeyboardEvent) => {
      event.preventDefault();
      event.stopPropagation();
      if (event.key === "Escape" && !event.ctrlKey && !event.altKey && !event.metaKey && !event.shiftKey) return setRecording(undefined);
      const binding = fromEvent(event, MAC);
      if (!binding) return;
      const no = refusal(binding, MAC);
      if (no) return setRefused({ id: recording, text: no });
      store.setShortcut(recording, [binding]);
      setRefused(undefined);
      setRecording(undefined);
    };
    window.addEventListener("keydown", onKey, true);
    return () => {
      window.removeEventListener("keydown", onKey, true);
      store.setRecordingShortcut(false);
    };
  }, [recording]);
  const name = (id: ActionId) => ACTIONS.find((a) => a.id === id)?.label ?? id;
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
          <span className="small muted">Each control with keys shows them beside it, on a computer with a keyboard.</span>
        </div>
        <Switch checked={hintsOn} label="Show shortcut hints" onChange={(on) => store.setShortcutHints(on)} />
      </div>
      <p className="muted small">
        Press <kbd className="kbd">?</kbd> anywhere outside a text box to see them. Keys without Ctrl, Alt, or {MAC ? "⌘" : "the Windows key"} wait while you type in a box.
      </p>
      <JumpHelp keys={keys} />
      {GROUPS.map((group) => (
        <div key={group} className="shortcut-group" role="group" aria-label={group}>
          <h3 className="shortcut-group__title small muted">{group}</h3>
          {ACTIONS.filter((a) => a.group === group).map((a) => {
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
            return (
              <div key={a.id} className={cx("shortcut", isRecording && "is-recording")} data-action={a.id}>
                <span className="shortcut__label">{a.label}</span>
                <span className="shortcut__keys" aria-live="polite">
                  {isRecording ? <span className="shortcut__prompt small">Press the keys · Esc cancels</span> : <Binding keys={bound} />}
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
