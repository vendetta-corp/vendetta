// The Notices screen: what waits for a decision stands on top with its buttons; below it,
// alerts and settled notices newest first, each naming its computer or program and opening
// what it is about on a tap. No message box.
import { Bell, BellRing, ChevronRight, Clock } from "lucide-react";
import { useEffect, useMemo, useRef, useState } from "react";
import * as chat from "../kit/chatState";
import type { NoticeItem, NoticeTarget } from "../kit/chatState";
import type { Message } from "../kit/models";
import { formatMoment, relative } from "../kit/time";
import { store, useApp } from "../model/store";
import { SecretCard } from "./SecretCard";
import { TimerCard } from "./Timer";
import { Button, Empty, cx } from "./common";
import { useNow } from "./plugin/motion";

function openTarget(target: NoticeTarget) {
  switch (target.kind) {
    case "resources":
      store.show({ kind: "plugin", plugin: "resources", page: "resources", ...(target.name ? { section: `host:${target.name}` } : {}) });
      return;
    case "project":
      if (target.name) store.show({ kind: "project", project: target.name });
      return;
    case "topic":
      if (target.name) store.show({ kind: "topic", topic: target.name });
      return;
  }
}

function NoticeIcon({ item }: { item: NoticeItem }) {
  const alarm = item.alert === "alarm";
  const icon = item.timer_ends_ms !== null ? <Clock size={16} aria-hidden /> : alarm ? <BellRing size={16} aria-hidden /> : <Bell size={16} aria-hidden />;
  return <span className={cx("notice-row__icon", alarm && "is-alarm")}>{icon}</span>;
}

function NoticeRow({ item, message, focused }: { item: NoticeItem; message?: Message; focused: boolean }) {
  const [expanded, setExpanded] = useState(focused);
  const now = useNow();
  const ref = useRef<HTMLDivElement>(null);

  useEffect(() => {
    if (focused) {
      setExpanded(true);
      ref.current?.scrollIntoView?.({ block: "center", behavior: "smooth" });
    }
  }, [focused]);

  if (item.settled_secret && message?.secret) {
    return (
      <div ref={ref} className={cx("notice-card", focused && "is-focused")} data-notice={item.id}>
        <SecretCard card={message.secret} message={message} />
      </div>
    );
  }

  if (message?.timer) {
    return (
      <div ref={ref} className={cx("notice-card", focused && "is-focused")} data-notice={item.id}>
        <TimerCard message={message} timer={message.timer} highlighted={focused} />
      </div>
    );
  }

  const time = relative(item.ts, now);
  const meta = [item.source, time].filter(Boolean).join(" · ");
  const content = (
    <>
      <NoticeIcon item={item} />
      <span className="notice-row__body">
        <span className="notice-row__text">
          {item.unread && (
            <>
              <span className="notice-row__unread" aria-hidden="true" />
              <span className="visually-hidden">Unread: </span>
            </>
          )}
          {item.text}
        </span>
        {meta && <span className="notice-row__meta">{meta}</span>}
        {expanded && !item.target && !item.unknown_target && (
          <span className="notice-row__detail num">{formatMoment(new Date(item.ts))}</span>
        )}
      </span>
      {item.target && <ChevronRight size={15} className="notice-row__chevron" aria-hidden />}
    </>
  );

  // Unknown target kind: show text without a tap.
  if (item.unknown_target) {
    return (
      <div ref={ref} className={cx("notice-row notice-row--static", focused && "is-focused")} data-notice={item.id}>
        {content}
      </div>
    );
  }

  return (
    <div ref={ref} className={cx("notice-row-wrap", focused && "is-focused")} data-notice={item.id}>
      <button
        type="button"
        className="notice-row"
        aria-expanded={!item.target ? expanded : undefined}
        onClick={() => {
          if (item.target) openTarget(item.target);
          else setExpanded((open) => !open);
        }}
      >
        {content}
      </button>
    </div>
  );
}

export function Notices({ focus }: { focus?: string }) {
  const state = useApp((s) => s.state);
  const foreground = useApp((s) => s.foreground);
  const data = useMemo(() => chat.notices(state), [state]);
  const rootMessages = state.messages[""] ?? [];
  const byId = useMemo(() => new Map(rootMessages.map((m) => [m.id, m])), [rootMessages]);
  const waitingMessages = useMemo(
    () => data.waiting.flatMap((id) => {
      const m = byId.get(id);
      return m?.secret ? [m] : [];
    }),
    [data.waiting, byId],
  );
  const hasOlder = chat.hasOlder(state, undefined);

  // Opening Notices while in the foreground marks root-chat alerts read.
  useEffect(() => {
    if (foreground && store.isViewing(undefined) && data.items.some((item) => item.unread)) {
      store.markRead(undefined);
    }
  }, [foreground, data.items]);

  // A push for an older notice loads earlier pages until it arrives or none remain.
  const askedOlderAt = useRef<number>(-1);
  useEffect(() => {
    if (!focus || byId.has(focus) || !hasOlder) return;
    if (askedOlderAt.current === rootMessages.length) return;
    askedOlderAt.current = rootMessages.length;
    store.loadOlder(undefined);
  }, [focus, byId, hasOlder, rootMessages.length]);

  const empty = waitingMessages.length === 0 && data.items.length === 0;
  const sub = waitingMessages.length > 0
    ? `${waitingMessages.length} waiting`
    : data.items.length > 0
      ? `${data.items.length}`
      : undefined;

  return (
    <main className="screen notices-screen" aria-label="Notices">
      <header className="screen__head">
        <h1>Notices</h1>
        {sub && <span className="screen__sub num">{sub}</span>}
      </header>
      <div className="screen__body">
        <div className="screen__col notices__col">
          {empty ? (
            <Empty title="No notices">Alerts from your computers and programs show here.</Empty>
          ) : (
            <>
              {waitingMessages.length > 0 && (
                <section className="notices__section" aria-label="Waiting on you">
                  <h2 className="notices__heading">Waiting on you</h2>
                  <div className="notices__cards">
                    {waitingMessages.map((message) => (
                      <div key={message.id} className={cx("notice-card", focus === message.id && "is-focused")} data-notice={message.id}>
                        <SecretCard card={message.secret!} message={message} />
                      </div>
                    ))}
                  </div>
                </section>
              )}
              {data.items.length > 0 && (
                <section className="notices__section" aria-label="Alerts">
                  {waitingMessages.length > 0 && <h2 className="notices__heading">Recent</h2>}
                  <div className="notices__list">
                    {data.items.map((item) => (
                      <NoticeRow key={item.id} item={item} message={byId.get(item.id)} focused={focus === item.id} />
                    ))}
                  </div>
                  {hasOlder && (
                    <div className="notices__earlier">
                      <Button variant="ghost" size="sm" onClick={() => store.loadOlder(undefined)}>
                        Show earlier
                      </Button>
                    </div>
                  )}
                </section>
              )}
            </>
          )}
        </div>
      </div>
    </main>
  );
}
