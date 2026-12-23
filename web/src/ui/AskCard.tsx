// A chat that waits on the owner, as a card wherever it is answered away from its chat: Home and command mode.
import type { ReactNode, Ref } from "react";
import * as chat from "../kit/chatState";
import type { ApprovalCard } from "../kit/approval";
import type { AgentState } from "../kit/models";
import { useApp } from "../model/store";
import { ApprovalCall, CallMaker, PartialNote } from "./ApprovalCall";
import { ChatPicture, PlaceLine, StateGlyph, usePlace } from "./common";

/** The list's row opened up: its state, its title, what it asks and where it runs, then the call it wants to make and the answers. */
export function AskCard({ ref, topic, state, says, call, href, end, children, ...rest }: {
  ref?: Ref<HTMLElement>;
  topic: string;
  state: AgentState;
  says?: string;
  call?: ApprovalCard;
  /** Makes the title a link. */
  href?: string;
  /** What stands at the title's end: a time, or a button. */
  end?: ReactNode;
  children?: ReactNode;
  "data-testid"?: string;
}) {
  const info = useApp((s) => s.state.topics[topic]);
  const title = useApp((s) => chat.displayName(s.state, topic));
  const place = usePlace(info);
  const label = state === "approval" ? `${title} needs approval` : state === "question" ? `${title} asks` : title;
  return (
    <article ref={ref} className="card ask-card" aria-label={label} data-testid={rest["data-testid"]}>
      <StateGlyph state={state} size={16} />
      <div className="ask-card__body">
        <header className="ask-card__line">
          <ChatPicture avatar={info?.avatar} />
          {href ? (
            <a className="card__title" href={href}>
              {title}
            </a>
          ) : (
            <span className="card__title">{title}</span>
          )}
          {end && <span className="card__end">{end}</span>}
        </header>
        {says && <p className="ask-card__says">{says}</p>}
        <PlaceLine parts={place} provider={info?.provider} className="ask-card__place" />
        {call && <CallMaker call={call} />}
        {call && <ApprovalCall call={call} />}
        {call && <PartialNote call={call} />}
        {children}
      </div>
    </article>
  );
}
