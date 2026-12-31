// Keyboard shortcuts: the keys every screen listens for, the list's numbered rows, the chat switcher, the cheat sheet, and their Settings panel.
import { Keyboard } from "lucide-react";
import { Fragment, useEffect, useMemo, useRef, useState, useSyncExternalStore } from "react";
import { flushSync } from "react-dom";
import * as chat from "../kit/chatState";
import { ACTIONS, type BindingId, FIXED, type Group, MAC, type NavEntry, type NavId, type Overrides, clash, conflicts, fromEvent, hint, label, match, refusal, resolve, rowIndex, rowKey, warning } from "../kit/keymap";
import { countedState } from "../kit/models";
import { chatNextWaiting } from "../kit/rust";
import { answerByDigit } from "./questionKeys";
import { above, foldTeams } from "../kit/teams";
import { homeOf, slotted } from "../kit/ui";
import { sectionsNow } from "../model/sections";
import { store, useApp } from "../model/store";
import { mediaOpen } from "../model/viewer";
import { Button, type Confirmation, ConfirmDialog, Dialog, SectionLabel, Switch, cx } from "./common";
import { Palette } from "./Palette";
import { covered, isTextField, keyboardAtHand, mayFocusComposer } from "./viewport";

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
  const home = homeOf(list);
  return slotted(list, "nav")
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

/** Whether Alt is down: keys show only while it is held. */
let altDown = false;
const altWatchers = new Set<() => void>();

function setAlt(down: boolean) {
  if (altDown === down) return;
  altDown = down;
  for (const watch of altWatchers) watch();
}

function onAltChange(changed: () => void) {
  if (altWatchers.size === 0 && typeof window !== "undefined") {
    window.addEventListener("keydown", altKey, true);
    window.addEventListener("keyup", altKey, true);
    window.addEventListener("blur", altReleased);
    document.addEventListener("visibilitychange", altReleased);
  }
  altWatchers.add(changed);
  return () => {
    altWatchers.delete(changed);
    if (altWatchers.size === 0) {
      window.removeEventListener("keydown", altKey, true);
      window.removeEventListener("keyup", altKey, true);
      window.removeEventListener("blur", altReleased);
      document.removeEventListener("visibilitychange", altReleased);
      altDown = false;
    }
  };
}

function altKey(event: KeyboardEvent) {
  // Alt's own key, or any key pressed with it, says whether it is down.
  setAlt(event.altKey);
}

function altReleased() {
  setAlt(false);
}

/** Whether the owner wants key hints and a keyboard is at hand: the composer's own hints show on this alone. */
export function useHintsAllowed(): boolean {
  const keyboard = useSyncExternalStore(onKeyboardChange, keyboardAtHand, () => false);
  return useApp((s) => s.shortcutHints) && keyboard;
}

/** Whether controls show their keys now: hints are allowed and Alt is held. */
export function useHintsShown(): boolean {
  const alt = useSyncExternalStore(onAltChange, () => altDown, () => false);
  return useHintsAllowed() && alt;
}

/** An action's first binding as the keyboard names it, shown whether or not Alt is held; none on a touch screen or unbound. */
export function useActionKey(id: BindingId | undefined): string | undefined {
  const keyboard = useSyncExternalStore(onKeyboardChange, keyboardAtHand, () => false);
  const first = useApp((s) => {
    void s.shortcuts;
    return id ? currentKeys().get(id)?.[0] : undefined;
  });
  return keyboard && first ? hint(first, MAC) : undefined;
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

/** The chats the list or History shows, top to bottom: what is folded away or past a project's limit is not among them. */
let listed: readonly string[] = [];

/** Says which chats the list shows now. */
export function listsChats(ids: readonly string[]) {
  listed = [...new Set(ids)];
}

/**
 * Every chat in the list's order, for finding what waits: by state whatever section is folded, then those its
 * sections leave out; by project members beneath their managers unless their team or project is folded.
 */
function orderedTopics(): string[] {
  const tree = chat.tree(store.view, "", true, { once: true });
  const byState = store.listBy === "state";
  const bands = byState ? sectionsNow("state", store.view).sections.sections.flatMap((s) => s.rows.map((r) => r.topic)) : [];
  const ids = [...(tree.master ? [tree.master.id] : []), ...bands, ...tree.sections.flatMap((s) => (!byState && store.projectFolded(s.id) ? [] : foldTeams(s.rows, byState ? [] : store.foldedTeams).rows.map((r) => r.topic.id)))];
  return [...new Set(ids)];
}

function openTopic(): string | undefined {
  return store.route.kind === "topic" ? store.route.topic : undefined;
}

/** Where the open chat sits in the list: a member of a folded team at the nearest of its managers shown. */
function positionIn(list: readonly string[]): number {
  const open = openTopic() ?? "";
  const at = list.indexOf(open);
  if (at >= 0) return at;
  const shown = above(store.view, open).find((id) => list.includes(id));
  return shown ? list.indexOf(shown) : -1;
}

/**
 * The order the next and previous keys walk, from the first press on: opening a chat reads it, which moves it
 * down the list, and its neighbours would be skipped or come twice. It ends as another chat is opened.
 */
let walk: { at: string; order: readonly string[] } | undefined;

function step(by: 1 | -1) {
  const shown = listed.filter((id) => store.state.topics[id]);
  const open = openTopic();
  const order = walk && walk.at === open ? walk.order.filter((id) => id === open || shown.includes(id)) : shown;
  const at = positionIn(order);
  const beside = at < 0 ? undefined : order[at + by];
  // Past either end, or from a chat the list does not show, on from the other end of the list as it is now.
  const next = beside ?? (by > 0 ? shown[0] : shown.at(-1));
  if (!next) return;
  walk = { at: next, order: beside ? order : shown };
  store.show({ kind: "topic", topic: next });
}

/** Tab's chat: the next in the list's order that needs the owner most (the kit's `waiting::next`). */
export function stepWaiting(forward: boolean) {
  const state = store.state;
  const chats = orderedTopics().flatMap((id) => {
    const topic = state.topics[id];
    return topic ? [{ id, state: countedState(topic), unread: chat.unread(state, id), muted: !!topic.muted }] : [];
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
  return !!store.voiceMode || !!store.voiceCall || !!store.selection || mediaOpen() || !!store.marks.editing || !!document.querySelector("dialog[open], .menu-layer, .about, .find, .page-pins__list");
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

/**
 * Where a row's key badge shows: at the end of a two-line row's second line, so the title keeps its
 * line's width; at the end of a one-line chat row, after its team control.
 */
function lineOf(el: HTMLElement): HTMLElement {
  return el.querySelector<HTMLElement>(".row__bottom") ?? el.closest<HTMLElement>(".row--chat") ?? el;
}

/** Puts each row's key on it, by its place in the list, for its badge to show. */
function numberRows() {
  rowsFrame = 0;
  const pages = listPages();
  listRows().forEach((el, i) => {
    const key = rowKey(i, pages);
    const line = lineOf(el);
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
  for (const el of listRows()) {
    const paged = !!letter && !!el.dataset.keyBadge?.startsWith(letter);
    el.classList.toggle("is-paged", paged);
    // A chat row's badge is the row's own, outside its link.
    if (lineOf(el) !== el && !el.contains(lineOf(el))) lineOf(el).classList.toggle("is-paged", paged);
  }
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
        // An empty message box gives its digits to the question waiting beneath the chat.
        if (/^[1-9]$/.test(pressed) && !target!.textContent?.trim() && target!.closest(".composer") && !covered() && answerByDigit(pressed, event.repeat)) {
          event.preventDefault();
          return;
        }
        // A key that types text types it; only keys with a modifier act from a field.
        if (!held(pressed)) return;
      }
      if (covered()) return setPage();
      const keys = currentKeys();
      // Ctrl+1…9: the list's numbered chats, unless the owner bound that key.
      const jump = /^Mod\+([1-9])$/.exec(pressed);
      if (jump && !match(keys, pressed)) {
        if (keyed(() => openRow(jump[1]))) event.preventDefault();
        return;
      }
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
          if (answerByDigit(pressed, event.repeat) || keyed(() => openRow(pressed))) event.preventDefault();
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
    // Before any other listener closes what it opened: whether Escape is theirs. Held down it is one press still: it
    // closes a photo, and not what stands behind it too.
    const snap = (event: KeyboardEvent) => {
      if (event.key !== "Escape") return;
      if (!event.repeat) escapeTaken = overlayOpen();
      else {
        event.preventDefault();
        event.stopImmediatePropagation();
      }
    };
    window.addEventListener("keydown", snap, true);
    window.addEventListener("keydown", onKey);
    return () => {
      window.removeEventListener("keydown", snap, true);
      window.removeEventListener("keydown", onKey);
      setPage();
    };
  }, []);
  if (which === "switcher") return <Palette onClose={() => store.openKeyboard()} onConfirm={setConfirm} />;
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
  // eslint-disable-next-line react-hooks/exhaustive-deps
  return useMemo(() => navEntries(), [contributions]);
}

function useKeys(): Map<BindingId, string[]> {
  const overrides = useApp((s) => s.shortcuts);
  const navs = useNavs();
  // eslint-disable-next-line react-hooks/exhaustive-deps
  return useMemo(() => currentKeys(), [overrides, navs]);
}

/** A combination, a cap for each of its keys. */
export function Caps({ keys, className }: { keys: string; className?: string }) {
  return (
    <span className={cx("caps", className)}>
      {keys.split(" ").map((key, i) => (
        <Fragment key={i}>
          {i > 0 && " "}
          <kbd className="kbd">{key}</kbd>
        </Fragment>
      ))}
    </span>
  );
}

function Binding({ keys, id }: { keys: string[]; id?: BindingId }) {
  if (!keys.length) return <span className="muted">None</span>;
  // The list pages are letters, each before a digit: "A1–A9".
  if (id === "listPages") return <Caps keys={keys.join(" ")} />;
  return (
    <>
      {keys.map((k, i) => (
        <Fragment key={k}>
          {i > 0 && <span className="muted"> or </span>}
          <Caps keys={label(k, MAC)} />
        </Fragment>
      ))}
    </>
  );
}

/** The keys of a list's first nine rows, which are fixed. */
const firstNine = (
  <>
    <Caps keys="1" />–<Caps keys="9" />
  </>
);

/** How the list's rows are numbered, with the pages as bound, and where plain keys act. */
function ListHelp({ pages }: { pages: string[] }) {
  const [first, second] = pages;
  return (
    <div className="list-help">
      <p>
        <Caps keys="1" />–<Caps keys="9" /> open a list's first nine rows
        {first && (
          <>
            , <Caps keys={first} /> and a digit the next nine ({first}1–{first}9){second && <>, <Caps keys={second} /> and a digit the nine after</>}
          </>
        )}
        .
      </p>
      <p>
        A key without Ctrl, Alt, or {MAC ? "⌘" : "the Windows key"} acts while no text box has the caret; <Caps keys="Esc" /> leaves the message box.
      </p>
    </div>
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
                  <dd>{firstNine}</dd>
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
    <section className="shortcuts-panel" aria-label="Shortcuts">
      <SectionLabel title="Shortcuts">
        {Object.keys(overrides).length > 0 && (
          <Button size="sm" variant="ghost" onClick={() => store.resetShortcuts()}>
            Reset all
          </Button>
        )}
      </SectionLabel>
      <p className="settings__scope">Only this browser.</p>
      <div className="rows">
        <div className="item setting">
          <div className="item__body">
            <span className="item__title">Show shortcut hints</span>
            <span className="item__sub is-prose">
              Hold Alt to see the keys of rows and controls. <Caps keys="?" /> lists them all.
            </span>
          </div>
          <div className="item__control">
            <Switch checked={hintsOn} label="Show shortcut hints" onChange={(on) => store.setShortcutHints(on)} />
          </div>
        </div>
      </div>
      <ListHelp pages={keys.get("listPages") ?? []} />
      {GROUPS.map((group) => (
        <div key={group} className="shortcut-group" role="group" aria-label={group}>
          <h3 className="shortcut-group__title">{group}</h3>
          {group === "Lists" && (
            <div className="shortcut">
              <span className="shortcut__label">The first nine rows</span>
              <span className="shortcut__keys">{firstNine}</span>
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
                <span className="shortcut__keys" aria-live="polite">
                  {isRecording ? <span className="shortcut__prompt">{prompt}</span> : <Binding keys={bound} id={a.id} />}
                </span>
                {notes.map((n) => (
                  <p key={n.text} className={cx("shortcut__note", n.alarm ? "tone-alarm-text" : "muted")} role={n.alarm ? "alert" : undefined}>
                    {n.text}
                  </p>
                ))}
              </div>
            );
          })}
        </div>
      ))}
      <div className="shortcut-group" role="group" aria-label="Message box">
        <h3 className="shortcut-group__title">Message box</h3>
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
