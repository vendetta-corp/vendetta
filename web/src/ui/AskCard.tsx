// A chat that waits on the owner, as a card wherever it is answered away from its chat: Home, a group it is in and command mode.
import type { ReactNode, Ref } from "react";
import * as chat from "../kit/chatState";
import type { ApprovalCard } from "../kit/approval";
import type { AgentState } from "../kit/models";
import { questionCard } from "../kit/question";
import { ago } from "../kit/words";
import type { PriorityCard } from "../model/priority";
import { store, useApp } from "../model/store";
import { useAnswerGuard } from "./answerGuard";
import { ApprovalCall, CallMaker, PartialNote } from "./ApprovalCall";
import { useStrip } from "./chat/strip";
import { Button, ChatPicture, PlaceLine, StateGlyph, usePlace, useShown } from "./common";
import { useMinute } from "./minute";
import { useCardWords } from "./rowWords";

const hrefOfTopic = (topic: string) => `#/topic/${encodeURIComponent(topic)}`;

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

const OpenChat = ({ topic }: { topic: string }) => (
  <div className="card__actions">
    <Button size="sm" onClick={() => store.show({ kind: "topic", topic })}>
      Open
    </Button>
  </div>
);

/** A question with its options, or a call with every button its dialog has where all of it shows. */
export function Asking({ card }: { card: PriorityCard }) {
  useMinute();
  const [held, answers] = useAnswerGuard(card.message);
  const approval = card.kind === "approval";
  const message = () => chat.find(store.state, card.topic, card.message);
  // Not all of its call shows: Open stands where allowing it would.
  const opens = approval && !card.allow;
  const buttons = opens ? (card.deny ? [card.deny] : []) : approval ? (message()?.buttons.flat() ?? []) : card.options;
  const asked = approval ? undefined : message();
  // What the agent recommends is filled, as Allow is.
  const first = approval ? card.allow?.data : asked && questionCard(asked)?.options.find((option) => option.recommended)?.button.data;
  return (
    <AskCard topic={card.topic} state={approval ? "approval" : "question"} href={hrefOfTopic(card.topic)} says={card.text} call={card.call} end={<span className="num">{ago(card.ts)}</span>}>
      {buttons.length === 0 ? (
        <OpenChat topic={card.topic} />
      ) : (
        <div ref={answers} className="card__actions">
          {opens && (
            <Button size="sm" onClick={() => store.show({ kind: "topic", topic: card.topic })}>
              Open
            </Button>
          )}
          {buttons.map((button) => (
            <Button
              key={button.data}
              size="sm"
              variant={button.data === first ? "primary" : "secondary"}
              held={held}
              onClick={() => {
                const m = message();
                if (m) store.press(button, m);
              }}
            >
              {button.text}
            </Button>
          ))}
        </div>
      )}
    </AskCard>
  );
}

/** One that waits with nothing to press here: out of usage, out of reach, or a dialog only its chat or terminal answers. */
export function Waiting({ topic }: { topic: string }) {
  const info = useApp((s) => s.state.topics[topic]);
  const since = useApp((s) => chat.activity(s.state, s.state.topics[topic]));
  const { state } = useShown(info);
  const words = useCardWords(info, state);
  // Out of reach, it says why, as its chat does.
  const strip = useStrip(topic);
  useMinute();
  if (!info) return null;
  return (
    <AskCard topic={topic} state={state} href={hrefOfTopic(topic)} says={(state === "unknown" ? strip?.text : words.ask) ?? undefined} end={since ? <span className="num">{ago(since)}</span> : undefined}>
      {state !== "limited" && <OpenChat topic={topic} />}
    </AskCard>
  );
}
