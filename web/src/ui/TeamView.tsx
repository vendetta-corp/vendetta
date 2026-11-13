// A chat's place in its teams, in the inspector: every manager above it, to the
// top, and for a manager its members beneath, team by team, each opening its chat.
import { ChevronUp } from "lucide-react";
import { displayName } from "../kit/chatState";
import { type ChatState } from "../kit/chatState";
import { isManager, managersOf } from "../kit/teams";
import { store, useApp } from "../model/store";
import { ManagerTag, StateGlyph, cx } from "./common";

/** How deep the view follows teams, up or down: past it, a loop the worker never makes. */
const DEEPEST = 8;

/** Who manages `id` at each level up: its managers, and each one's above it. */
interface Up {
  id: string;
  above: Up[];
}

function upward(state: Pick<ChatState, "topics">, id: string, seen: string[] = []): Up[] {
  if (seen.length >= DEEPEST) return [];
  return managersOf(state, id)
    .filter((m) => !seen.includes(m) && m !== id)
    .map((m) => ({ id: m, above: upward(state, m, [...seen, id]) }));
}

/** Its members, each with theirs. */
interface Down {
  id: string;
  members: Down[];
}

function downward(state: Pick<ChatState, "topics">, id: string, seen: string[] = []): Down[] {
  if (seen.length >= DEEPEST) return [];
  return Object.values(state.topics)
    .filter((t) => t.id !== id && !seen.includes(t.id) && managersOf(state, t.id).includes(id))
    .sort((a, b) => a.title.localeCompare(b.title))
    .map((t) => ({ id: t.id, members: downward(state, t.id, [...seen, id]) }));
}

/** One chat in the view: its state, name, and Manager, opening it. */
function Member({ id, current = false }: { id: string; current?: boolean }) {
  const topic = useApp((s) => s.state.topics[id]);
  const name = useApp((s) => displayName(s.state, id));
  if (!topic) return null;
  const body = (
    <>
      <StateGlyph state={topic.state} size={8} />
      <span className="team-view__name">{name}</span>
      {isManager(topic) && <ManagerTag className="team-view__tag" />}
    </>
  );
  return current ? (
    <span className="team-view__row is-current" aria-current="true">
      {body}
    </span>
  ) : (
    <button type="button" className="team-view__row" onClick={() => store.show({ kind: "topic", topic: id })} title={`Open ${name}`}>
      {body}
    </button>
  );
}

function UpList({ ups }: { ups: Up[] }) {
  return (
    <ul className="team-view__list">
      {ups.map((up) => (
        <li key={up.id}>
          <Member id={up.id} />
          {up.above.length > 0 && (
            <div className="team-view__above">
              <span className="team-view__by">
                <ChevronUp size={12} aria-hidden /> managed by
              </span>
              <UpList ups={up.above} />
            </div>
          )}
        </li>
      ))}
    </ul>
  );
}

function DownList({ downs }: { downs: Down[] }) {
  return (
    <ul className="team-view__list">
      {downs.map((down) => (
        <li key={down.id}>
          <Member id={down.id} />
          {down.members.length > 0 && <DownList downs={down.members} />}
        </li>
      ))}
    </ul>
  );
}

/** The Team view: above the chat, its managers to the top; then the chat; beneath it, its members. */
export function TeamView({ topic }: { topic: string }) {
  const state = useApp((s) => s.state);
  const ups = upward(state, topic);
  const downs = downward(state, topic);
  return (
    <div className="team-view">
      <section aria-label="Managers">
        <h4 className="team-view__label">Managers</h4>
        {ups.length ? <UpList ups={ups} /> : <p className="muted small">In no team.</p>}
      </section>
      <div className={cx("team-view__self")}>
        <Member id={topic} current />
      </div>
      {(downs.length > 0 || state.topics[topic]?.manager) && (
        <section aria-label="Its team">
          <h4 className="team-view__label">Its team</h4>
          {downs.length ? <DownList downs={downs} /> : <p className="muted small">No members yet.</p>}
        </section>
      )}
    </div>
  );
}
