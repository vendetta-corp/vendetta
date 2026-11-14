// Mark all as read at the home header's right while anything is unread: the
// first click asks in place, so a stray one clears nothing; a second does it.
import { CheckCheck } from "lucide-react";
import { useEffect, useState } from "react";
import { store, useApp } from "../model/store";
import { Button } from "./common";
import { KeyHint, useShortcut } from "./shortcuts";

/** How long the in-place question waits for the second click. */
const ASKS_FOR_MS = 4000;

export function MarkAllRead() {
  const count = useApp((s) => s.unreadChats());
  const [asking, setAsking] = useState(false);
  // Its keys ask as a first click does; pressed again while it asks, they mark.
  useShortcut("markAllRead", () => {
    if (count === 0) return false;
    if (!asking) return setAsking(true);
    setAsking(false);
    store.markAllRead();
  });
  useEffect(() => {
    if (!asking) return;
    const timer = setTimeout(() => setAsking(false), ASKS_FOR_MS);
    return () => clearTimeout(timer);
  }, [asking]);
  useEffect(() => {
    if (count === 0) setAsking(false);
  }, [count]);
  if (count === 0) return null;
  if (!asking)
    return (
      <>
        <Button variant="ghost" label="Mark all as read" icon={<CheckCheck size={16} />} onClick={() => setAsking(true)} />
        <KeyHint action="markAllRead" className="key-hint--head" />
      </>
    );
  const text = count === 1 ? "Mark 1 chat as read" : `Mark ${count} chats as read`;
  return (
    <Button
      variant="ghost"
      size="sm"
      className="mark-all-read--asking"
      label={text}
      onClick={() => {
        setAsking(false);
        store.markAllRead();
      }}
    >
      {text}
    </Button>
  );
}
