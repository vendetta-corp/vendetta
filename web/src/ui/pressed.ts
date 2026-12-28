import { useEffect, useState } from "react";
import type { Choice } from "../kit/models";

/** A press that got nothing but a toast, or was lost with the link, leaves the card as it was: it takes another after this. */
const PRESS_HOLD_MS = 8000;

/** Which of a card's `buttons` was pressed, by its data, until the card changes or the press has had its time. */
export function usePressed(buttons: Choice[][]): [string | null, (data: string) => void] {
  const [pressed, setPressed] = useState<string | null>(null);
  useEffect(() => setPressed(null), [buttons]);
  useEffect(() => {
    if (pressed === null) return;
    const timer = setTimeout(() => setPressed(null), PRESS_HOLD_MS);
    return () => clearTimeout(timer);
  }, [pressed]);
  return [pressed, setPressed];
}
