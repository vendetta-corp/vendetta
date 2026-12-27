// Which server the page is on, and choosing another: on a page at an address of its own.
import { Check, ChevronDown, Plus, Server } from "lucide-react";
import { useEffect, useState } from "react";
import { answers, apart, inPolicy } from "../model/apart";
import { type Place, here, placeHere, places } from "../model/servers";
import { store, useApp } from "../model/store";
import { Button, Dialog, Spinner, cx } from "./common";

const close = () => store.showServers(false);

/** The server's name over the chats; a tap lists the others. */
export function ServerLine() {
  // Its name comes with its first answer.
  useApp((s) => s.workerList);
  const place = placeHere();
  if (!apart || !place) return null;
  return (
    <button type="button" className="server-line" aria-haspopup="dialog" title={new URL(place.url).host} onClick={() => store.showServers(true)}>
      <Server size={13} aria-hidden />
      <span>{place.name}</span>
      <ChevronDown size={13} aria-hidden />
    </button>
  );
}

function ServerRow({ place, away }: { place: Place; away?: boolean }) {
  const current = place.key === here;
  const leaving = useApp((s) => s.leaving);
  return (
    <li>
      <button type="button" className={cx("server-row", current && "is-current")} aria-current={current || undefined} disabled={leaving} onClick={() => (current ? close() : void store.moveTo(place))}>
        <Server size={16} aria-hidden />
        <span className="server-row__words">
          <strong>{place.name}</strong>
          <span className="muted small">
            {new URL(place.url).host}
            {away && " · can't be reached"}
          </span>
        </span>
        {current && <Check size={16} aria-label="This page is on it" />}
      </button>
    </li>
  );
}

/** Every server the owner can choose, the coordinator first, each saying whether it answers now. */
export function ServersDialog() {
  const online = useApp((s) => s.isOnline);
  const leaving = useApp((s) => s.leaving);
  const [all] = useState(places);
  const [away, setAway] = useState<ReadonlySet<string>>(new Set());
  useEffect(() => {
    for (const place of all.filter((place) => inPolicy(place.url))) void answers(place.url).then((up) => up || setAway((known) => new Set(known).add(place.key)));
  }, [all]);
  return (
    <Dialog
      title="Connect to"
      onClose={close}
      footer={
        <Button icon={<Plus size={15} />} disabled={leaving} onClick={() => void store.moveTo()}>
          Pair another
        </Button>
      }
    >
      <ul className="servers">
        {all.map((place) => (
          <ServerRow key={place.key} place={place} away={place.key === here ? !online : away.has(place.key)} />
        ))}
      </ul>
      {leaving ? (
        <p className="muted small" role="status">
          <Spinner size={12} /> Keeping what you haven't sent…
        </p>
      ) : (
        <p className="muted small">Each keeps its own drafts and unsent messages in this browser. They go on when you choose it again.</p>
      )}
    </Dialog>
  );
}
