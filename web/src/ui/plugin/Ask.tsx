// A plugin's `ask` (docs/dev/plans/plugin-providers.md): a question shown before a
// click acts, with its text, a note in small type, Cancel, and each choice. A
// choice runs its own `on`; one without just closes.
import { type UiAsk, type UiChoice } from "../../kit/ui";
import { Button, Dialog } from "../common";

const VARIANT: Record<string, "primary" | "secondary" | "ghost" | "danger"> = { primary: "primary", secondary: "secondary", ghost: "ghost", danger: "danger", destructive: "danger" };

export function AskDialog({ ask, title, onChoose, onClose }: { ask: UiAsk; title: string; onChoose: (choice: UiChoice) => void; onClose: () => void }) {
  return (
    <Dialog
      title={ask.title ?? title}
      onClose={onClose}
      className="dialog--confirm"
      footer={
        <>
          <Button onClick={onClose}>{ask.cancel}</Button>
          {ask.choices.map((choice) => (
            <Button
              key={choice.index}
              variant={VARIANT[choice.style ?? ""] ?? "secondary"}
              onClick={() => {
                onClose();
                if (choice.on) onChoose(choice);
              }}
            >
              {choice.label}
            </Button>
          ))}
        </>
      }
    >
      <p>{ask.text}</p>
      {ask.note && <p className="small muted">{ask.note}</p>}
    </Dialog>
  );
}
