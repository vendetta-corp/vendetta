// Every chat of every computer, whatever its age, to read: History's "All chats".
import { useEffect, useMemo, useState } from "react";
import type { LoggedChat } from "../kit/log";
import { formatMoment } from "../kit/time";
import { ago } from "../kit/words";
import { routePath, store, useApp } from "../model/store";
import { highlight } from "./TopicRow";
import { Button, Empty, PlaceLine, SkeletonRows, cx } from "./common";
import { ProviderIcon } from "./common/theme";

/** Rows drawn at first, and by each Show more. */
const PAGE = 100;

export function LogList({ query }: { query: string }) {
  const chats = useApp((s) => s.log.chats);
  const online = useApp((s) => s.isOnline);
  const route = useApp((s) => s.route);
  const [shown, setShown] = useState(PAGE);
  useEffect(() => store.log.showList(), []);
  useEffect(() => setShown(PAGE), [query]);
  const again = (
    <Button size="sm" variant="secondary" onClick={() => store.log.refresh()}>
      Try again
    </Button>
  );
  // eslint-disable-next-line react-hooks/exhaustive-deps
  const list = useMemo(() => store.log.list(query), [chats, query, online]);
  if (!list || list.instead?.loading) return <SkeletonRows count={6} label="Loading chats" />;
  const { chats: found, instead, above } = list;
  return (
    <div className="list">
      {above && (
        <div className="log-list__error" role="alert">
          <span>{above.title}</span>
          {again}
        </div>
      )}
      {instead && (
        <Empty title={instead.title} action={instead.again && again}>
          {instead.hint}
        </Empty>
      )}
      {found.slice(0, shown).map((chat) => (
        <LogRow key={`${chat.worker}/${chat.id}`} chat={chat} query={query} current={route.kind === "log" && route.worker === chat.worker && route.chat === chat.id} />
      ))}
      {found.length > shown && (
        <button type="button" className="btn btn--secondary btn--sm earlier" onClick={() => setShown((n) => n + PAGE)}>
          Show more
        </button>
      )}
    </div>
  );
}

function LogRow({ chat, query, current }: { chat: LoggedChat; query: string; current: boolean }) {
  return (
    <div className={cx("row", "row--log", current && "is-selected")}>
      <a className="row__link" href={`#/${routePath({ kind: "log", worker: chat.worker, chat: chat.id })}`} aria-current={current ? "page" : undefined}>
        <span className="row__glyph">
          <ProviderIcon provider={chat.harness} size={16} />
        </span>
        <span className="row__body">
          <span className="row__top">
            <span className="row__title">{highlight(chat.title, query)}</span>
            <span className="row__end">
              <span className="row__time num">{ago(chat.ts)}</span>
            </span>
          </span>
          <span className="row__bottom">
            <PlaceLine parts={chat.place} className="row__place" />
            {chat.as_of !== undefined && <span className="row__facts">as of {formatMoment(new Date(chat.as_of))}</span>}
          </span>
        </span>
      </a>
    </div>
  );
}
