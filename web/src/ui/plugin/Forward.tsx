// What a page's `{copy}` and `{navigate: {forward: {draft}}}` do: the clipboard,
// and a dialog of live chats, the chosen one opening with the draft in its composer.
import { isManager } from "../../kit/teams";
import { Search } from "lucide-react";
import { useMemo, useState } from "react";
import { forwardChoices } from "../../kit/forward";
import { store, useApp } from "../../model/store";
import { Avatar, Dialog, ProjectBar } from "../common";
import { finePointer } from "../viewport";

/** Puts text on the clipboard and says so; a browser without the clipboard API copies through a hidden field. */
export async function copyToClipboard(text: string): Promise<void> {
  try {
    await navigator.clipboard.writeText(text);
    return store.showToast("Copied");
  } catch {
    const field = document.createElement("textarea");
    field.value = text;
    field.setAttribute("readonly", "");
    field.style.position = "fixed";
    field.style.opacity = "0";
    document.body.append(field);
    field.select();
    const copied = document.execCommand("copy");
    field.remove();
    store.showToast(copied ? "Copied" : "Couldn’t copy", !copied);
  }
}

/** Opens a chat with `draft` in its composer, after any draft already there. */
export function forwardTo(topic: string, draft: string) {
  store.putDraft(draft, topic);
  store.show({ kind: "topic", topic });
}

/** The dialog of live chats to send `draft` to. */
export function ForwardDialog({ draft, onClose }: { draft: string; onClose: () => void }) {
  const state = useApp((s) => s.state);
  const [query, setQuery] = useState("");
  const choices = useMemo(() => forwardChoices(state, query), [state, query]);
  const pick = (topic: string) => {
    onClose();
    forwardTo(topic, draft);
  };
  const first = draft.split("\n")[0];
  return (
    <Dialog title="Send to agent" onClose={onClose} className="forward-dialog">
      <p className="muted small forward-dialog__draft">{first}</p>
      <span className="search">
        <Search size={15} aria-hidden />
        <input
          value={query}
          onChange={(e) => setQuery(e.target.value)}
          onKeyDown={(e) => {
            if (e.key === "Enter" && choices[0]) {
              e.preventDefault();
              pick(choices[0].topic.id);
            }
          }}
          placeholder="Find a chat"
          aria-label="Find a chat"
          autoFocus={finePointer()}
        />
      </span>
      <div className="project-picker" role="list" aria-label="Live chats">
        {!choices.length && <p className="muted">{query.trim() ? `No live chat matches “${query.trim()}”.` : "No agent is running."}</p>}
        {choices.map(({ topic, project }) => {
          const title = topic.master ? "Master" : topic.title;
          return (
            <button type="button" role="listitem" key={topic.id} className="project-option" onClick={() => pick(topic.id)}>
              <Avatar name={title} state={topic.state} master={topic.master} avatar={topic.avatar} team={isManager(topic)} size={28} />
              <span className="project-option__text">
                <span className="project-option__title">{title}</span>
                {project && (
                  <span className="muted small forward-dialog__project">
                    <ProjectBar project={project} small />
                    {project}
                  </span>
                )}
              </span>
            </button>
          );
        })}
      </div>
    </Dialog>
  );
}
