// Every chat of every computer, whatever its age, to read: History's "All chats".
import { useEffect, useState } from "react";
import { type LoggedChat, logMatches, logPlace, logTitle } from "../kit/log";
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
  const listed = useApp((s) => s.log.listed);
  const error = useApp((s) => s.log.error);
  const unreadable = useApp((s) => s.log.unreadable);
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
  const names = new Intl.ListFormat("en").format(unreadable.map(({ name }) => name ?? "an unknown computer"));
  if (!chats?.length) {
    if (unreadable.length) return <Empty title="Chats unavailable" action={again}>The chats on {names} can't be read right now.</Empty>;
    if (error) return <Empty title="Chats unavailable" action={again}>{error}</Empty>;
    if (listed) return <Empty title="No chats yet">Every chat with an agent appears here, and stays after the agent is gone.</Empty>;
    if (chats && !online) return <Empty title="No chats on this device">They show once you're connected.</Empty>;
    return <SkeletonRows count={6} label="Loading chats" />;
  }
  const found = chats.filter((chat) => logMatches(chat, query));
  return (
    <div className="list" aria-busy={!listed && online && !error}>
      {error && (
        <div className="log-list__error" role="alert">
          <span>Some chats couldn't be listed: {error}</span>
          {again}
        </div>
      )}
      {!!unreadable.length && (
        <div className="log-list__error" role="status">
          The chats on {names} can't be read right now. Newer ones may be missing here.
        </div>
      )}
      {!found.length && <Empty title="No matches">No chat's title, project or computer matches "{query}".</Empty>}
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
            <span className="row__title">{highlight(logTitle(chat), query)}</span>
            <span className="row__end">
              <span className="row__time num">{ago(chat.ts)}</span>
            </span>
          </span>
          <span className="row__bottom">
            <PlaceLine parts={logPlace(chat)} className="row__place" />
            {chat.as_of !== undefined && <span className="row__facts">as of {formatMoment(new Date(chat.as_of))}</span>}
          </span>
        </span>
      </a>
    </div>
  );
}
