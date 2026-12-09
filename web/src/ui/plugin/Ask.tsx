// A plugin's `ask` (docs/dev/plugin-ui-providers.md): a question shown before a
// click acts, with its text, a note in small type, Cancel, and each choice. A
// choice runs its own `on`; one without just closes.
import { useState } from "react";
import { FIELD_MAX, MULTILINE_MAX, type UiAsk, type UiChoice, type UiField } from "../../kit/ui";
import { Button, Dialog, Switch } from "../common";

const VARIANT: Record<string, "primary" | "secondary" | "ghost" | "danger"> = { primary: "primary", secondary: "secondary", ghost: "ghost", danger: "danger", destructive: "danger" };

/** `fields`: what was typed in the ask's text fields, and each switch's "true" or "false", by id, when it has any. */
export function AskDialog({ ask, title, onChoose, onClose }: { ask: UiAsk; title: string; onChoose: (choice: UiChoice, fields?: Record<string, string>) => void; onClose: () => void }) {
  const [typed, setTyped] = useState<Record<string, string>>({});
  const switched = (f: UiField) => (typed[f.id] ?? String(f.value === true)) === "true";
  const typedIn = (f: UiField) => typed[f.id] ?? f.text ?? "";
  const fields = ask.fields ? Object.fromEntries(ask.fields.map((f) => [f.id, f.kind === "toggle" ? String(switched(f)) : f.kind === "multiline" ? typedIn(f) : typedIn(f).trim()])) : undefined;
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
                if (choice.on) onChoose(choice, fields);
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
      {ask.unknown && <p className="small muted">Update the app to answer this.</p>}
      {ask.fields?.map((f) =>
        f.kind === "toggle" ? (
          <div key={f.id} className="field field--switch">
            <span className="field__label" aria-hidden>
              {f.label}
            </span>
            <Switch checked={switched(f)} label={f.label} onChange={(on) => setTyped((t) => ({ ...t, [f.id]: String(on) }))} />
          </div>
        ) : f.kind === "multiline" ? (
          <label key={f.id} className="field">
            <span className="field__label">{f.label}</span>
            <textarea className="ask__multiline" rows={8} value={typedIn(f)} placeholder={f.placeholder} maxLength={MULTILINE_MAX} spellCheck={false} onChange={(e) => setTyped((t) => ({ ...t, [f.id]: e.target.value }))} />
          </label>
        ) : (
          <label key={f.id} className="field">
            <span className="field__label">{f.label}</span>
            <input type="text" value={typedIn(f)} placeholder={f.placeholder} maxLength={FIELD_MAX} autoComplete="off" spellCheck={false} onChange={(e) => setTyped((t) => ({ ...t, [f.id]: e.target.value }))} />
          </label>
        ),
      )}
    </Dialog>
  );
}
