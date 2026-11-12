// Reordering and removing pins.
import { GripVertical } from "lucide-react";
import { ChevronDown, ChevronUp, Folder, Pin, X } from "lucide-react";
import * as chat from "../kit/chatState";
import { store, useApp } from "../model/store";
import { Button, Dialog, TeamTags, cx } from "./common";
import { useReorder } from "./touch";

/** Pinned projects and chats: reorder and unpin. */
export function PinsDialog({ onClose }: { onClose: () => void }) {
  const pins = useApp((s) => s.pins);
  const state = useApp((s) => s.state);
  const move = (list: string[], index: number, step: number) => {
    const next = list.slice();
    const [item] = next.splice(index, 1);
    next.splice(index + step, 0, item);
    return next;
  };
  // A finger drags a pin by its grip to reorder, as iOS's edit mode; Move up and down stay for the rest.
  const drags = {
    projects: useReorder(pins.projects, (next) => store.setPins({ ...store.pins, projects: next })),
    chats: useReorder(pins.chats, (next) => store.setPins({ ...store.pins, chats: next })),
  };
  const block = (kind: "projects" | "chats", label: (id: string) => string, empty: string) => (
    <section className="pins">
      <h3>{kind === "projects" ? "Projects" : "Chats"}</h3>
      {pins[kind].length === 0 && <p className="muted small">{empty}</p>}
      <ol className={cx(drags[kind].dragging !== undefined && "is-reordering")}>
        {pins[kind].map((id, index) => (
          <li key={id} className={cx("pins__item", drags[kind].dragging === index && "is-lifted")} ref={drags[kind].ref(index)} style={drags[kind].style(index)}>
            <span className="reorder-grip" aria-hidden {...drags[kind].grip(index)}>
              <GripVertical size={15} />
            </span>
            {kind === "projects" ? <Folder size={15} aria-hidden /> : <Pin size={15} aria-hidden />}
            <span className="pins__who">
              <span className="pins__name">{label(id)}</span>
              {kind === "chats" && <TeamTags topic={id} />}
            </span>
            <Button variant="ghost" size="sm" label="Move up" icon={<ChevronUp size={15} />} disabled={index === 0} onClick={() => store.setPins({ ...pins, [kind]: move(pins[kind], index, -1) })} />
            <Button variant="ghost" size="sm" label="Move down" icon={<ChevronDown size={15} />} disabled={index === pins[kind].length - 1} onClick={() => store.setPins({ ...pins, [kind]: move(pins[kind], index, 1) })} />
            <Button variant="ghost" size="sm" label="Unpin" icon={<X size={15} />} onClick={() => store.setPins({ ...pins, [kind]: pins[kind].filter((x) => x !== id) })} />
          </li>
        ))}
      </ol>
    </section>
  );
  return (
    <Dialog title="Pinned" onClose={onClose}>
      {block("projects", (id) => id, "Pin a project from its menu.")}
      {block("chats", (id) => (state.topics[id] ? chat.displayName(state, id) : "A removed chat"), "Pin a chat from its menu.")}
    </Dialog>
  );
}
