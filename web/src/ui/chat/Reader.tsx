// Message reader dialog, what a chat lacks, interrupted mark, and day labels.
import { Share, Square } from "lucide-react";
import type { Message, Topic } from "../../kit/models";
import { Dialog, Empty, Spinner, cx } from "../common";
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

/** Why a chat lacks messages from before the server started; undefined while that is being found out. */
export function lacks(topic: Topic): string | undefined {
  switch (topic.lacks) {
    case "unsaved":
      return "This chat's history isn't saved yet";
    case "away":
      return `This chat's history can't be known while ${topic.worker?.name ?? "its computer"} is away`;
    case "missing":
      return "History not found";
    case "unreadable":
      return "This chat's history can't be read";
    case "unconnected":
      return "Not connected to its agent";
  }
}

/** What a chat says while the message log has nothing of it; `below` its messages, in place of the empty chat without. */
export function HistoryLacks({ topic, below }: { topic: Topic; below: boolean }) {
  // What it has is no lack: only an empty chat says its history is gone.
  if (topic.lacks === "missing" && below) return null;
  const why = lacks(topic);
  return (
    <div className={cx("chat__history", below && "is-below")} data-testid="chat-history">
      {why ? <Empty title={why} /> : <Empty icon={<Spinner size={22} label="Loading history" />} title="Loading history" />}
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
