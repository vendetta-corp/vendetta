// Chat scroll anchoring, bottom-following, pagination, reference jumps, and search navigation.
import { useCallback, useEffect, useLayoutEffect, useRef, useState } from "react";
import * as chat from "../../kit/chatState";
import type { ChatRows } from "../../kit/chatState";
import { type ChatMode, store, useApp } from "../../model/store";
import { answersIn, glideOurselves, scrollOurselves } from "../answerGuard";
import { GROWING_TEXT, filling } from "../opening";
import type { Logged } from "./useLogged";

export const PAGE = 60;

export function useChatScroll({
  topic,
  known,
  list,
  logged,
  unreadCount,
  drawn,
  shown,
  setShown,
  counting,
  lastId,
  lastText,
  routineOpen,
  setRoutineOpen,
  routineOpenRef,
  found,
  foundRuns,
  setMatch,
  clearSearch,
}: {
  topic?: string;
  known: boolean;
  /** What the chat draws from: another object once that changed. */
  list: unknown;
  /** How a chat drawn from the message log stands. */
  logged?: Logged;
  unreadCount: number;
  drawn: ChatRows;
  shown: number;
  setShown: React.Dispatch<React.SetStateAction<number>>;
  counting: React.RefObject<{ showThinking: boolean; showToolCalls: boolean; showLiveDiffs: boolean; mode: ChatMode }>;
  lastId?: string;
  lastText?: string;
  routineOpen: ReadonlySet<string>;
  setRoutineOpen: React.Dispatch<React.SetStateAction<ReadonlySet<string>>>;
  routineOpenRef: React.RefObject<ReadonlySet<string>>;
  found: string[];
  foundRuns: Map<string, string>;
  setMatch: (i: number) => void;
  clearSearch: () => void;
}) {
  const { start, rows } = drawn;
  const [atBottom, setAtBottom] = useState(true);
  const column = useRef<HTMLDivElement>(null);
  const scroller = useRef<HTMLDivElement>(null);
  const bottom = useRef(true);
  // Until then, a size change is a row the reader opened or closed.
  const held = useRef(0);
  /** What a reference asked this chat to show, and the reply it showed, highlighted a moment. */
  const focus = useApp((s) => (topic && s.focus?.topic === topic ? s.focus : undefined));
  const focused = useRef(0);
  const [target, setTarget] = useState<string>();
  const [flash, setFlash] = useState<string>();

  useEffect(() => {
    bottom.current = true;
  }, [topic]);

  // The rest of the first page, a few screens at a time once the chat has shown.
  useEffect(() => {
    if (shown >= PAGE) return;
    const sizes = chat.drawnSizes(store.state, topic);
    if (!sizes.length) return;
    // All of it shows: a page, so what arrives next adds to it.
    if (start === 0) return setShown(PAGE);
    let timer = 0;
    // After the frame that shows what is laid out.
    const frame = requestAnimationFrame(() => {
      timer = window.setTimeout(() => setShown((n) => (n >= PAGE ? n : Math.min(PAGE, n + filling(sizes, n, GROWING_TEXT)))));
    });
    return () => {
      cancelAnimationFrame(frame);
      clearTimeout(timer);
    };
  }, [topic, shown, start, list, setShown]);

  // Where following the end last put the scroller: its scroll event can
  // arrive after the content grew again, as when pages load, and must not
  // read as the reader leaving the end.
  const followed = useRef(-1);
  /** Where the chat was scrolled to when last drawn or scrolled. */
  const stood = useRef(0);
  /** The newest request in sight to answer: how far down the chat its answers end, how much of the chat shows, and from where. */
  const asked = useRef<{ box: Element; foot: number; height: number; from: number } | undefined>(undefined);
  /** The requests that stood when the end was last followed: another one is new, and shown. A row is laid out in full only
   * once on screen, so the newest counts as shown when all its answers are. */
  const met = useRef<ReadonlySet<string>>(new Set());
  /** `reader`: they scrolled here themselves, so what stands is known however much of it shows. */
  const keep = useCallback((reader = false) => {
    const el = scroller.current;
    if (!el) return;
    const view = el.getBoundingClientRect();
    const open = answersIn(el);
    const seen = new Set<string>();
    asked.current = undefined;
    for (const { box, request } of open) {
      const { top, bottom: foot } = box.getBoundingClientRect();
      if (reader || foot < view.bottom + 1) seen.add(request);
      if (foot > view.top && top < view.bottom) asked.current = { box, foot: foot - view.top + el.scrollTop, height: el.clientHeight, from: el.scrollTop };
    }
    met.current = seen;
  }, []);
  const scrollToBottom = useCallback((smooth = false) => {
    const el = scroller.current;
    if (!el) return;
    if (smooth) glideOurselves(el, (behavior) => el.scrollTo({ top: el.scrollHeight, behavior }));
    else scrollOurselves(el, () => el.scrollTo({ top: el.scrollHeight }));
    followed.current = smooth ? -1 : el.scrollTop;
    stood.current = el.scrollTop;
    if (smooth) return void (asked.current = undefined);
    setAtBottom(true);
    keep();
  }, [keep]);
  /** Follows the end; while a request in sight waits for an answer, it stays where it is and what grows below it does not
   * scroll the chat. A new one at the end is shown. */
  const follow = useCallback(() => {
    const el = scroller.current;
    if (!el) return;
    const open = answersIn(el);
    const newest = open.at(-1);
    if (newest && !met.current.has(newest.request)) return scrollToBottom();
    if (!open.some(({ box }) => box === asked.current?.box)) keep();
    const kept = asked.current;
    if (!kept) return scrollToBottom();
    // What changed above it, or how much shows, moves it from the foot of the screen; the chat scrolls by as much.
    const foot = kept.box.getBoundingClientRect().bottom - el.getBoundingClientRect().top + el.scrollTop;
    const moved = foot - kept.foot - (el.clientHeight - kept.height);
    // From where it was kept: the browser may have scrolled for the same change already, also before a row that folds
    // is as short as it will be, and what is measured doesn't say so yet.
    const to = kept.from + moved;
    if (Math.abs(moved) >= 1 || Math.abs(el.scrollTop - to) >= 1) {
      scrollOurselves(el, () => (el.scrollTop = to));
      followed.current = stood.current = el.scrollTop;
      Object.assign(kept, { foot, height: el.clientHeight });
    }
    kept.from = el.scrollTop;
    setAtBottom(el.scrollHeight - el.scrollTop - el.clientHeight < 80);
  }, [keep, scrollToBottom]);

  // Scrolled up, the message at the top of what shows and where it is on
  // screen: as content changes it is put back there. The browser's own
  // anchoring is off, as it would fight following the end.
  const anchor = useRef<{ id: string; top: number } | undefined>(undefined);
  const mark = useCallback(() => {
    const el = scroller.current;
    anchor.current = undefined;
    if (!el || bottom.current) return;
    const top = el.getBoundingClientRect().top;
    for (const row of el.querySelectorAll<HTMLElement>("[data-message]")) {
      const rect = row.getBoundingClientRect();
      if (rect.bottom > top && rect.height > 0) {
        anchor.current = { id: row.dataset.message!, top: rect.top };
        return;
      }
    }
  }, []);
  // Where holding last put the scroller: its scroll event is not the reader's,
  // and arrives after rows laid out meanwhile, such as earlier ones sized only
  // once on screen, may have moved the message again; the place stays as held.
  const heldTo = useRef(-1);
  const hold = useCallback(() => {
    const el = scroller.current;
    const heldAnchor = anchor.current;
    if (!el || !heldAnchor) return mark();
    const row = el.querySelector<HTMLElement>(`[data-message="${CSS.escape(heldAnchor.id)}"]`);
    if (!row) return mark();
    const moved = row.getBoundingClientRect().top - heldAnchor.top;
    if (Math.abs(moved) >= 0.5) {
      scrollOurselves(el, () => (el.scrollTop += moved));
      heldTo.current = stood.current = el.scrollTop;
    }
  }, [mark]);

  // Vendetta holds older messages than this browser: once every row held shows,
  // they load as the reader reaches the top, and laid out above, leave what shows in place.
  const older = store.hasOlder(topic);
  const loadingOlder = store.loadingOlder(topic);
  /** They could not be read, and only the reader asks again. */
  const olderRefused = store.olderRefused(topic);
  const loadOlder = useCallback(() => {
    if (!store.hasOlder(topic) || store.loadingOlder(topic)) return;
    const total = chat.rowCount(store.state, topic, 0, counting.current);
    if (total > shown) return;
    setShown(total + PAGE);
    store.loadOlder(topic);
  }, [topic, shown, counting, setShown]);
  const nearTop = useCallback(() => {
    const el = scroller.current;
    if (!el) return false;
    // A chat that fits needs no scrolling to show more.
    return el.scrollHeight <= el.clientHeight + 1 || (!bottom.current && el.scrollTop < el.clientHeight / 2);
  }, []);
  // A short page that leaves the reader at the top, or a chat that still fits, asks for the next;
  // one without a row asks whatever its loading state measures.
  const bare = !rows.length;
  useEffect(() => {
    if (older && !loadingOlder && start === 0 && (bare || nearTop())) loadOlder();
  }, [older, loadingOlder, start, bare, nearTop, loadOlder]);

  // Only this browser's own send takes a scrolled-up reader to the end: owner messages
  // from elsewhere (another device, a relay, an agent's send to the Master) leave them there.
  const lastSentHere = !!lastId?.startsWith("local-");
  useLayoutEffect(() => {
    if (lastSentHere) {
      bottom.current = true;
      scrollToBottom();
    } else if (bottom.current) follow();
  }, [lastId, lastText, lastSentHere, scrollToBottom, follow, topic]);
  // A row of the message log can take a message's place, and what is unread comes apart from both.
  useEffect(() => {
    if (store.isViewing(topic)) store.markRead(topic);
  }, [lastId, topic, logged?.drawn, logged && unreadCount]);

  // The bars beneath and late content (images, code, fonts) change heights; keep the bottom in view.
  // A row the reader opens or closes grows in place, below what shows. A chat
  // opened before its agent is known shows its messages only once it is.
  const watch = useRef<ResizeObserver>(undefined);
  /** How tall the chat's rows were together when last said to have changed. */
  const tall = useRef(0);
  useEffect(() => {
    const el = scroller.current;
    if (!el) return;
    const observer = new ResizeObserver(() => {
      tall.current = column.current?.offsetHeight ?? 0;
      if (Date.now() < held.current) {
        // No scroll reports where that left the reader.
        const near = el.scrollHeight - el.scrollTop - el.clientHeight < 80;
        bottom.current = near;
        setAtBottom(near);
        if (near) keep(true);
      } else if (bottom.current) follow();
      else hold();
    });
    observer.observe(el);
    if (column.current) observer.observe(column.current);
    watch.current = observer;
    return () => observer.disconnect();
  }, [follow, keep, hold, known]);
  // Scrolled up, what arrives, grows, or leaves the window above, and the
  // pinned strip coming and going, leave what shows where it was on screen.
  // What gets shorter at the end has the browser scroll: followed here, and not said
  // to be ours, as the guard and the pages see it themselves (`shifted`) and would
  // take it for a second move at the next press.
  useLayoutEffect(() => {
    const el = scroller.current;
    if (!el) return;
    if (stood.current !== el.scrollTop && el.scrollHeight - el.scrollTop - el.clientHeight < 1 && bottom.current) {
      followed.current = el.scrollTop;
    }
    if (!bottom.current) hold();
    stood.current = el.scrollTop;
    // A row drawn anew is as tall as a guess until this frame shows it, as when Vendetta's copy of a message takes the
    // place of what was sent. Grown back to what they were, the rows would not be said to have changed: watched anew, they are.
    if (watch.current && column.current && column.current.offsetHeight !== tall.current) {
      watch.current.unobserve(column.current);
      watch.current.observe(column.current);
    }
  });
  // Opening settles over a moment; follow it while still at the bottom, but not from under a row the reader opened by
  // then, nor back from where they scrolled, whose event may be yet to come.
  useEffect(() => {
    const settle = () => {
      const there = Math.abs((scroller.current?.scrollTop ?? 0) - followed.current) < 1;
      if (bottom.current && there && Date.now() >= held.current) follow();
    };
    const timers = [100, 350, 800].map((ms) => setTimeout(settle, ms));
    return () => timers.forEach(clearTimeout);
  }, [topic, follow]);

  /** Its messages are here to look for one in. */
  const ready = !logged || !!logged.stand?.read;
  // A reference opens its reply where it is, rendering older messages as needed, or else the chat's end.
  useEffect(() => {
    if (!focus || !topic || !known || !ready || focused.current === focus.token) return;
    focused.current = focus.token;
    store.consumeFocus(focus.token);
    void (async () => {
      const id = focus.anchor ? await store.findReply(topic, focus.anchor) : undefined;
      if (!id) {
        if (focus.anchor) store.showToast("That reply isn't in this chat; showing its end", true);
        bottom.current = true;
        scrollToBottom();
        return;
      }
      const index = chat.drawnAt(store.state, topic, id);
      bottom.current = false;
      clearSearch();
      setShown((n) => Math.max(n, chat.rowCount(store.state, topic, index, counting.current) + 1));
      setTarget(id);
    })();
  }, [focus, topic, known, ready, scrollToBottom, clearSearch, setShown, counting]);
  useEffect(() => {
    if (!target) return;
    const el = scroller.current?.querySelector(`[data-message="${CSS.escape(target)}"]`);
    if (!el) {
      // Folded inside a routine run: open it, and this runs again once the message draws.
      const run = [...drawn.routine.values()].find((r) => r.messages.some((m) => m.id === target));
      if (run && !routineOpen.has(run.id)) setRoutineOpen((open) => new Set(open).add(run.id));
      return;
    }
    bottom.current = false;
    // A reply taller than the chat shows from its start.
    const tall = el.getBoundingClientRect().height > (scroller.current?.clientHeight ?? 0) * 0.8;
    if (scroller.current) scrollOurselves(scroller.current, () => el.scrollIntoView({ block: tall ? "start" : "center" }));
    // Held from here: the scroll's own event comes a frame later, and a render
    // before it would put back the row that showed at the end.
    mark();
    setTarget(undefined);
    setFlash(target);
  }, [target, rows, mark, drawn, routineOpen, setRoutineOpen]);
  useEffect(() => {
    if (!flash) return;
    const timer = setTimeout(() => setFlash(undefined), 2400);
    return () => clearTimeout(timer);
  }, [flash]);

  const scrollTo = useCallback((id: string) => {
    const el = scroller.current?.querySelector(`[data-message="${CSS.escape(id)}"]`);
    if (el && scroller.current) glideOurselves(scroller.current, (behavior) => el.scrollIntoView({ block: "center", behavior }));
  }, []);
  // A hit inside a folded run opens the run first, then scrolls once it draws.
  const afterOpen = useRef<string | undefined>(undefined);
  const jumpTo = useCallback((id: string, run?: string) => {
    if (run && !routineOpenRef.current.has(run)) {
      afterOpen.current = id;
      setRoutineOpen((open) => new Set(open).add(run));
      return;
    }
    scrollTo(id);
  }, [scrollTo, routineOpenRef, setRoutineOpen]);
  useEffect(() => {
    if (!afterOpen.current) return;
    const id = afterOpen.current;
    afterOpen.current = undefined;
    scrollTo(id);
  }, [routineOpen, scrollTo]);

  useEffect(() => {
    // A new search starts at the newest match.
    setMatch(Math.max(0, found.length - 1));
    if (found.length) jumpTo(found[found.length - 1], foundRuns.get(found[found.length - 1]));
  }, [found, foundRuns, jumpTo, setMatch]);

  /** The reader opened or closed a row: it grows where it stands. */
  const holdOnToggle = useCallback(() => {
    held.current = Date.now() + 1000;
  }, []);
  /** What they opened under `line` is about to show, however long after: once they scrolled away from it, the chat stays
   * with what they read, or goes on following. */
  const holdArriving = useCallback((line: Element) => {
    const el = scroller.current;
    if (!el) return;
    const at = line.getBoundingClientRect();
    const view = el.getBoundingClientRect();
    if (at.bottom > view.top && at.top < view.bottom) holdOnToggle();
  }, [holdOnToggle]);

  const onScroll = (e: React.UIEvent<HTMLDivElement>) => {
    const el = e.currentTarget;
    stood.current = el.scrollTop;
    if (bottom.current && Math.abs(el.scrollTop - followed.current) < 1) {
      if (el.scrollHeight - el.scrollTop - el.clientHeight >= 1) follow();
      return;
    }
    const near = el.scrollHeight - el.scrollTop - el.clientHeight < 80;
    bottom.current = near;
    if (near !== atBottom) setAtBottom(near);
    if (near) keep(true);
    if (Math.abs(el.scrollTop - heldTo.current) < 1) {
      // Holding moved it: the anchor is where it was held, not where this finds it.
      heldTo.current = -1;
      hold();
    } else mark();
    if (start === 0 && nearTop()) loadOlder();
  };

  return {
    scroller,
    column,
    atBottom,
    older,
    loadingOlder,
    olderRefused,
    flash,
    jumpTo,
    holdOnToggle,
    holdArriving,
    jumpToLatest: () => {
      bottom.current = true;
      scrollToBottom(true);
    },
    onScroll,
  };
}
