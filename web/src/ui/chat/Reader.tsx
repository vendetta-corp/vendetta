// Message reader dialog, history error state, interrupted mark, and day labels.
import { RefreshCw, Share, Square } from "lucide-react";
import type { Message } from "../../kit/models";
import type * as Wire from "../../kit/wire";
import { store } from "../../model/store";
import { Button, Dialog, Empty, Spinner, cx } from "../common";
import { Markdown, StyledText } from "../Markdown";
import { canShare, shareText } from "../share";

let dayFormat: Intl.DateTimeFormat | undefined;

export function dayLabel(ts: number): string {
  const day = new Date(ts);
  // Another year's says which.
  if (day.getFullYear() !== new Date().getFullYear()) return day.toLocaleDateString(undefined, { weekday: "long", day: "numeric", month: "long", year: "numeric" });
  dayFormat ??= new Intl.DateTimeFormat(undefined, { weekday: "long", day: "numeric", month: "long" });
  return dayFormat.format(day);
}

/** A whole message, selectable, for text too long for its bubble. */
export function Reader({ message, onClose }: { message: Message; onClose: () => void }) {
  return (
    <Dialog
      title={message.format === "progress" ? "Activity" : "Message"}
      onClose={onClose}
      wide
      actions={
        canShare() && message.text ? (
          <button type="button" className="icon-button" onClick={() => shareText(message.text)} aria-label="Share" title="Share">
            <Share size={16} />
          </button>
        ) : undefined
      }
    >
      <div className="reader">
        {message.format === "markdown" || message.format === "progress" ? (
          <Markdown text={message.text} dimQuotes={message.format === "progress"} />
        ) : message.format === "styled" ? (
          <p className="plain">
            <StyledText text={message.text} bold={message.bold} />
          </p>
        ) : (
          <p className="plain">{message.text}</p>
        )}
      </div>
    </Dialog>
  );
}

/** Why a chat with nothing more to load lacks messages. */
export const LACKS: Partial<Record<Wire.TopicHistory, string>> = {
  missing: "History not found",
  unconnected: "Not connected to its agent",
};

/** A chat whose history could not be read: says so with Retry, or that it is being read, or why it has none; `below` its messages, in place of the empty chat without. */
export function HistoryUnread({ topic, state, below }: { topic: string; state: Wire.TopicHistory; below: boolean }) {
  // What it has is no lack: only an empty chat says its history is gone.
  if (state === "missing" && below) return null;
  return (
    <div className={cx("chat__history", below && "is-below")} data-testid="chat-history">
      {state === "retrying" ? (
        <Empty icon={<Spinner size={22} label="Loading history" />} title="Loading history" />
      ) : LACKS[state] ? (
        <Empty title={LACKS[state]} />
      ) : (
        <Empty
          title="Couldn't load this chat's history"
          action={
            <Button size="sm" icon={<RefreshCw size={14} />} onClick={() => store.retryHistory(topic)}>
              Retry
            </Button>
          }
        />
      )}
    </div>
  );
}

/** Where the owner cut an agent's turn short. */
export function InterruptedMark() {
  return (
    <p className="interrupted-mark" role="status">
      <Square size={10} fill="currentColor" aria-hidden /> Interrupted
    </p>
  );
}
