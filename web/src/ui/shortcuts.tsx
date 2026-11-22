// Keyboard shortcuts: the keys every screen listens for, the chat switcher, the cheat sheet, and their Settings panel.
import { Keyboard, RotateCcw, Search } from "lucide-react";
import { useEffect, useMemo, useRef, useState, useSyncExternalStore } from "react";
import { flushSync } from "react-dom";
import * as chat from "../kit/chatState";
import { ACTIONS, type ActionId, FIXED, JUMP_FIXED, JUMP_FIXED_NAMES, type JumpFixed, MAC, type Overrides, conflicts, fromEvent, hint, jumpLabels, jumpLetter, label, match, navLetters, refusal, resolve, warning } from "../kit/keymap";
import { stateLabel, type Topic } from "../kit/models";
import { groupTitle } from "../kit/sharing";
import { arrange } from "../kit/support";
import { type SwitcherEntry, chatVisit, projectVisit, rankSwitcher } from "../kit/switcher";
import { above, foldTeams } from "../kit/teams";
import { readLocal, writeLocal } from "../model/storage";
import { store, useApp } from "../model/store";
import { mediaOpen } from "../model/viewer";
import { Button, ChatMark, Dialog, ProjectTile, ProviderIcon, SectionLabel, StateDot, Switch, cx, providerName } from "./common";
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

/** The chip itself: decorative, as the control's name already says what it does. */
export function HintChip({ keys, className, jumpFor }: { keys: string; className?: string; jumpFor?: string }) {
  return (
    <kbd className={cx("key-hint", className)} aria-hidden data-hint={keys} data-jump-for={jumpFor}>
      {keys}
    </kbd>
  );
}

/** A header control with its jump letter as a small caption beneath it, which takes no room from the counts. */
export function Hinted({ jump, children, className }: { jump: string; children: React.ReactNode; className?: string }) {
  return (
    <span className={cx("hinted", className)} data-jump-key={jump}>
      {children}
      <JumpHint jump={jump} className="key-hint--caption" />
    </span>
  );
}

/** The letter jump mode gives what `jump` names, as a hint chip, where hints show. */
export function JumpHint({ jump, className }: { jump: string | undefined; className?: string }) {
  const letter = useJumpHint(jump);
  return letter ? <HintChip keys={letter} className={cx("key-hint--jump", className)} jumpFor={jump} /> : null;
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

/** The actions of the whole app; screens take the rest (search, the message box). */
function useAppShortcuts() {
  useShortcut("switcher", () => store.openKeyboard("switcher"));
  useShortcut("cheatSheet", () => store.openKeyboard("cheatSheet"));
  useShortcut("nextChat", () => step(1));
  useShortcut("previousChat", () => step(-1));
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

/**
 * Puts the caret in the open chat's message box, when this device has a keyboard and nothing else
 * is being typed in. `opened` says the owner just chose a chat, the one open already too.
 */
export function focusComposerSoon(opened = false) {
  // A key pressed since the chat opened (Escape leaving the box, say) has the last word,
  // though the chat drew after it.
  if (opened) routedAt = presses;
  requestAnimationFrame(() => {
    noteRoute();
    if (presses === routedAt && mayFocusComposer()) runAction("focusComposer");
  });
}

// MARK: Jump mode

/** A thing jump mode labels: its element, and what choosing it does when that is not a click. */
interface JumpTarget {
  el: HTMLElement;
  /** Its label is its hint chip, lit up where it sits, rather than one made for jump mode. */
  onHint?: boolean;
  fixed?: JumpFixed;
  /** A plugin nav entry's own letter, kept across lists, tabs, and screens. */
  letter?: string;
  /** One of the open screen's own controls, not the sidebar's. */
  screen?: boolean;
  run?: () => void;
  label?: string;
  chip?: HTMLElement;
  /** The element's own inline position, put back on leaving. */
  position?: string;
}

let jumping: { targets: JumpTarget[]; typed: string; onKey: (event: KeyboardEvent) => void; focus: Element | null; off: () => void } | undefined;

/** Keys jump mode took, whose release it takes too. */
const takenKeys = new Set<string>();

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

// Jump mode reads its keys first, before the message box, a menu, or the app's own keys see
// them: installed as this module loads, ahead of every listener a screen adds.
if (typeof window !== "undefined") {
  window.addEventListener(
    "keydown",
    (event) => {
      noteRoute();
      presses++;
      if (!jumping) return;
      jumping.onKey(event);
    },
    true,
  );
  window.addEventListener(
    "keyup",
    (event) => {
      if (!takenKeys.delete(event.code)) return;
      event.preventDefault();
      event.stopImmediatePropagation();
    },
    true,
  );
}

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

/** The sidebar's controls that keep a letter, by the name they are read by. */
const BY_NAME: Record<string, JumpFixed> = { Chats: "chats", History: "history", Tree: "tree", Projects: "projects", "Select agents": "selectAgents", "Stop selecting": "selectAgents" };

function accessibleName(el: HTMLElement): string {
  return (el.getAttribute("aria-label") ?? (el.textContent?.trim() || el.querySelector("[aria-label]")?.getAttribute("aria-label")) ?? "").trim();
}

/** Plugin nav entries' letters, decided once on this device and kept as more arrive. */
function keptNavLetters(navs: { id: string; title: string }[]): Record<string, string> {
  const kept = readLocal<Record<string, string>>("jumpNavLetters", {});
  const letters = navLetters(navs, kept);
  if (Object.entries(letters).some(([id, l]) => kept[id] !== l)) writeLocal("jumpNavLetters", { ...kept, ...letters });
  return letters;
}

/**
 * What jump mode labels, in the order labels go: the fixed screens, then the sidebar's list
 * (projects and chats, those scrolled away too), the rest of the sidebar, and the open screen's
 * controls in view.
 */
function jumpTargets(withScreen = true): JumpTarget[] {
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
  // The header's buttons, the tabs, and the layouts keep their letters, whatever the list holds.
  for (const el of sidebar?.querySelectorAll<HTMLElement>(".sidebar__actions button, .sidebar__views [role='radio']") ?? []) {
    const named = BY_NAME[accessibleName(el)] ?? (el.closest<HTMLElement>(".hinted[data-jump-key]")?.dataset.jumpKey as JumpFixed | undefined);
    if (named && named in JUMP_FIXED) add({ el, fixed: named });
  }
  const navs = [...(sidebar?.querySelectorAll<HTMLElement>(".sidebar__nav .nav-item[data-jump-key]:not([data-jump])") ?? [])];
  const letters = keptNavLetters(navs.map((el) => ({ id: el.dataset.jumpKey!, title: el.getAttribute("aria-label") ?? el.textContent ?? "" })));
  for (const el of navs) add({ el, letter: letters[el.dataset.jumpKey!] });
  for (const el of sidebar?.querySelectorAll<HTMLElement>(".sidebar__list :is(a.row__link, button.row__link, .project__toggle, .see-all)") ?? []) add({ el });
  for (const el of sidebar?.querySelectorAll<HTMLElement>(".sidebar__nav .nav-item, .dock__item, .sidebar__views [role='radio'], .sidebar__actions button") ?? []) add({ el });
  if (!withScreen) return out;
  for (const main of document.querySelectorAll<HTMLElement>("main")) for (const el of main.querySelectorAll<HTMLElement>(CLICKABLE)) if (!isTextField(el) && inView(el)) add({ el, screen: true });
  return out;
}

/** What a line in a list is: its chip goes at the line's end, as a nav item's hint does. */
const LINE = ".row__link, .nav-item, .dock__item, .project__toggle, .see-all";

/** The hint chip that shows a target's letter, where hints show or jump mode is on. */
function hintChipOf(t: JumpTarget): HTMLElement | null {
  const key = jumpKey(t);
  return key ? document.querySelector<HTMLElement>(`.key-hint--jump[data-jump-for="${CSS.escape(key)}"]`) : null;
}

/**
 * Labels each target where its hint chip sits: the chip itself, lit up, so a letter never moves
 * between hints and jump mode. What has no chip gets one by the same rules: at the end of a line in
 * a list, as a caption beneath a button. The open screen's go on a layer of their own, so no
 * container that clips its overflow cuts them.
 */
function labelTargets(targets: JumpTarget[]) {
  const labels = jumpLabels(targets);
  let layer = document.querySelector<HTMLElement>(".jump-layer");
  targets.forEach((t, i) => {
    t.label = labels[i];
    if (!t.label) return;
    // Which label is whose, for a test to read.
    t.el.dataset.jumpLabel = t.label;
    const hint = t.screen ? null : hintChipOf(t);
    if (hint) {
      hint.classList.add("jump-hint");
      hint.dataset.jump = t.label;
      t.chip = hint;
      t.onHint = true;
      return;
    }
    const chip = document.createElement("kbd");
    const line = !t.screen && t.el.matches(LINE);
    chip.className = cx("key-hint", "key-hint--jump", "jump-hint", "jump-hint--made", line ? "jump-hint--end" : "key-hint--caption");
    chip.setAttribute("aria-hidden", "true");
    chip.dataset.jump = t.label;
    chip.textContent = t.label.toUpperCase();
    t.chip = chip;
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

/** Sets the open screen's chips as captions beneath their controls, inside the window. */
function placeChips(targets: JumpTarget[]) {
  for (const t of targets) {
    if (!t.screen || !t.chip) continue;
    const r = t.el.getBoundingClientRect();
    t.chip.style.left = `${Math.min(Math.max(8, r.left + r.width / 2), innerWidth - 8)}px`;
    t.chip.style.top = `${Math.min(r.bottom - 3, innerHeight - 12)}px`;
  }
}

function unlabel(targets: JumpTarget[]) {
  for (const t of targets) {
    if (t.onHint && t.chip) {
      t.chip.classList.remove("jump-hint", "is-typed", "is-out");
      delete t.chip.dataset.jump;
    } else t.chip?.remove();
    delete t.el.dataset.jumpLabel;
    if (t.position !== undefined) t.el.style.position = t.position;
  }
  document.querySelector(".jump-layer")?.remove();
}

/** Whether jump mode is on: hint chips show then, hints on or off, to be its labels. */
let jumpOn = false;
const jumpListeners = new Set<() => void>();
function subscribeJump(changed: () => void) {
  jumpListeners.add(changed);
  return () => void jumpListeners.delete(changed);
}
function setJumpOn(on: boolean) {
  if (jumpOn === on) return;
  jumpOn = on;
  for (const changed of jumpListeners) changed();
}

/** Shows a label on everything jump mode can reach; the next key chooses one. */
export function enterJump() {
  leaveJump();
  // The sidebar's hint chips first, hints on or off: they are the labels.
  letters = sidebarLetters();
  flushSync(() => {
    setJumpOn(true);
    for (const changed of letterListeners) changed();
  });
  const targets = jumpTargets();
  labelTargets(targets);
  const onKey = (event: KeyboardEvent) => {
    if (event.isComposing) return;
    const pressed = fromEvent(event, MAC);
    // Modifiers alone wait for their key.
    if (!pressed) return;
    event.preventDefault();
    event.stopImmediatePropagation();
    takenKeys.add(event.code);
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
  // A click goes where it was meant to, focus and all.
  const onPointer = () => leaveJump(true);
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
  // The box lost the caret with nothing chosen while the page kept focus: a listener ahead of
  // ours (a browser extension's) took Escape and blurred it. Leave as Escape would, caret back.
  // A box drawn anew lost it too, its node gone: the new one takes it back as the labels go.
  const onFocusOut = (event: FocusEvent) => {
    if (!jumping || event.target !== jumping.focus || event.relatedTarget) return;
    requestAnimationFrame(() => {
      if (!jumping || !document.hasFocus() || !(jumping.focus as Element | null)?.isConnected) return;
      const active = document.activeElement;
      if (active && active !== document.body) return;
      leaveJump();
    });
  };
  const onScroll = () => jumping && placeChips(jumping.targets);
  window.addEventListener("scroll", onScroll, { capture: true, passive: true });
  window.addEventListener("resize", onScroll);
  window.addEventListener("pointerdown", onPointer, true);
  window.addEventListener("focusout", onFocusOut, true);
  window.addEventListener("blur", onPointer);
  window.addEventListener("hashchange", onPointer);
  document.documentElement.classList.add("is-jumping");
  jumping = {
    targets,
    typed: "",
    onKey,
    // Where the caret was: leaving without choosing puts it back, so the message box keeps it.
    focus: document.activeElement,
    off: () => {
      observer.disconnect();
      cancelAnimationFrame(frame);
      window.removeEventListener("scroll", onScroll, { capture: true });
      window.removeEventListener("resize", onScroll);
      window.removeEventListener("pointerdown", onPointer, true);
      window.removeEventListener("focusout", onFocusOut, true);
      window.removeEventListener("blur", onPointer);
      window.removeEventListener("hashchange", onPointer);
    },
  };
}

const COMPOSER = ".chat .composer__field";

/** Takes every label down; unless something was chosen, the focus stays where it was. */
export function leaveJump(chosen = false) {
  if (!jumping) return;
  const was = jumping;
  jumping = undefined;
  was.off();
  setJumpOn(false);
  document.documentElement.classList.remove("is-jumping");
  unlabel(was.targets);
  if (chosen) return;
  // The chat's message box by what it is, not its node: a reply or a new chat may draw it anew.
  const focus = was.focus instanceof HTMLElement && !was.focus.isConnected && was.focus.matches(".composer__field") ? document.querySelector<HTMLElement>(COMPOSER) : was.focus;
  if (focus instanceof HTMLElement && focus !== document.body && focus.isConnected && document.activeElement !== focus) focus.focus({ preventScroll: true });
}

/** Does what clicking the target does, once it is scrolled into view. */
function choose(target: JumpTarget) {
  leaveJump(true);
  target.el.scrollIntoView({ block: "nearest", inline: "nearest" });
  if (target.run) target.run();
  else {
    target.el.click();
    if (target.el.closest(".sidebar__list")) focusComposerSoon(true);
  }
}

// MARK: Jump letters as hints

/** What a sidebar target's hint is looked up by: its `data-jump-key` (a chat's id, the Master's too), else its fixed screen. */
function jumpKey(t: JumpTarget): string | undefined {
  return t.el.dataset.jumpKey ?? t.el.closest<HTMLElement>(".hinted[data-jump-key]")?.dataset.jumpKey ?? t.fixed;
}

/** The letters jump mode would give the sidebar now, by key: the same it puts on them when the leader is pressed. */
function sidebarLetters(): Map<string, string> {
  const targets = jumpTargets(false);
  const labels = jumpLabels(targets);
  const out = new Map<string, string>();
  targets.forEach((t, i) => {
    const key = jumpKey(t);
    if (key && labels[i] && !out.has(key)) out.set(key, labels[i]!);
  });
  return out;
}

let letters = new Map<string, string>();
const letterListeners = new Set<() => void>();
let letterObserver: MutationObserver | undefined;
let letterFrame = 0;

function refreshLetters() {
  letterFrame = 0;
  const next = sidebarLetters();
  if (next.size === letters.size && [...next].every(([k, v]) => letters.get(k) === v)) return;
  letters = next;
  for (const changed of letterListeners) changed();
}

function soon() {
  if (!letterFrame) letterFrame = requestAnimationFrame(refreshLetters);
}

/** Watches the sidebar while a hint shows a letter: a row added, moved, or folded away relabels it. */
function subscribeLetters(changed: () => void) {
  letterListeners.add(changed);
  if (!letterObserver) {
    letterObserver = new MutationObserver((records) => {
      if (records.some((r) => r.target instanceof Element && !!r.target.closest(".sidebar, .dock") && !(r.target instanceof HTMLElement && r.target.classList.contains("key-hint")))) soon();
    });
    letterObserver.observe(document.body, { childList: true, subtree: true });
    window.addEventListener("resize", soon);
    soon();
  }
  return () => {
    letterListeners.delete(changed);
    if (letterListeners.size || !letterObserver) return;
    letterObserver.disconnect();
    letterObserver = undefined;
    window.removeEventListener("resize", soon);
    cancelAnimationFrame(letterFrame);
    letterFrame = 0;
  };
}

const noSubscribe = () => () => {};

/** The letter jump mode gives what `key` names, in capitals, while hints show or jump mode is on. */
export function useJumpHint(key: string | undefined): string | undefined {
  const on = useSyncExternalStore(subscribeJump, () => jumpOn, () => false);
  const active = (useHintsShown() || on) && !!key;
  const letter = useSyncExternalStore(active ? subscribeLetters : noSubscribe, () => (active ? letters.get(key!) : undefined), () => undefined);
  return letter?.toUpperCase();
}

// MARK: Switcher

/** A chat or a project the switcher lists. */
type Choice = ({ kind: "chat"; topic: Topic } | { kind: "project"; agents: number }) & { key: string; title: string; project?: string; activity: number; exited: boolean };

/** Jumps to any chat or project by its name, or a chat's project's, from the keyboard; with nothing typed, the last visited first. */
function Switcher({ onClose }: { onClose: () => void }) {
  const state = useApp((s) => s.state);
  const starting = useApp((s) => s.resuming);
  const history = useApp((s) => s.history);
  const simple = useApp((s) => s.simple);
  const containers = useApp((s) => s.containers[""]);
  const visits = useApp((s) => s.visits);
  const route = useApp((s) => s.route);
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
    const view = store.view;
    const tree = chat.withProjects(chat.tree(view, "", true), view, containers ?? []);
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
  }, [state, starting, containers]);
  const providers = useMemo(() => new Map((history ?? []).map((e) => [e.topic, e.provider] as const)), [history]);
  const shown = useMemo(() => {
    const shownTopic = route.kind === "topic" ? route.topic : undefined;
    const shownProject = route.kind === "project" ? route.project : undefined;
    const entries: SwitcherEntry[] = all.map((c) => {
      const visit = c.kind === "chat" ? chatVisit(c.topic.id) : projectVisit(c.title);
      const current = c.kind === "chat" ? !!shownTopic && c.topic.id === shownTopic : c.title === shownProject;
      return { title: c.title, project: c.project, activity: c.activity, exited: c.exited, isProject: c.kind === "project", visited: visits[visit], current };
    });
    return rankSwitcher(entries, query, 60).map((i) => all[i]);
  }, [all, query, visits, route]);
  useEffect(() => setActive(0), [query]);
  useEffect(() => {
    list.current?.querySelector<HTMLElement>(`[data-index="${active}"]`)?.scrollIntoView({ block: "nearest" });
  }, [active]);
  const open = (pick: Choice) => {
    onClose();
    if (pick.kind === "project") return store.show({ kind: "project", project: pick.title });
    store.show({ kind: "topic", topic: pick.topic.id });
    focusComposerSoon(true);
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
              if (pick) open(pick);
            }
          }}
        />
      </span>
      <div className="switcher__list" role="listbox" id="switcher-list" aria-label="Chats and projects" ref={list}>
        {!shown.length && <p className="muted switcher__none">{all.length ? "Nothing matches." : "No chats yet."}</p>}
        {shown.map((c, i) => {
          const common = {
            id: optionId(i),
            "data-index": i,
            role: "option",
            "aria-selected": i === active,
            onMouseMove: () => i !== active && setActive(i),
            onClick: () => open(c),
          } as const;
          if (c.kind === "project") {
            return (
              <div key={c.key} {...common} className={cx("switcher__option", "is-project", i === active && "is-active")}>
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
          const state = c.topic.state;
          return (
            <div key={c.key} {...common} className={cx("switcher__option", i === active && "is-active", state === "exited" && "is-exited")}>
              <ChatMark state={state} master={c.topic.master} avatar={c.topic.avatar} />
              <span className="switcher__text">
                <span className="switcher__title">{c.title}</span>
                <span className="switcher__where small muted">
                  {provider && !simple && <ProviderIcon provider={provider} decorative />}
                  {c.topic.master ? "Master" : c.project ?? "Other"}
                  {provider && !simple && <span className="visually-hidden">, {providerName(provider)}</span>}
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

/** What jump mode is, its leader as bound, and the letters that never move. */
function JumpHelp({ keys }: { keys: Map<ActionId, string[]> }) {
  const leader = keys.get("leader")?.[0];
  return (
    <div className="jump-help">
      <p className="small muted">
        {leader ? (
          <>
            Screens, chats, and buttons have no keys of their own. Press <kbd className="kbd">{label(leader, MAC)}</kbd>, then the letter shown beside what you want; with hints on, the sidebar shows those letters all the time.
          </>
        ) : (
          "Screens, chats, and buttons have no keys of their own: give Jump mode a key to put a letter beside each."
        )}{" "}
        These letters never change; projects and chats take the rest, in list order, and the open screen's buttons take digits. Esc cancels and leaves the caret where it was.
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
          <span className="small muted">Each screen and chat in the sidebar shows its jump letter, and each control with keys shows them, on a computer with a keyboard.</span>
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
