// A tool call's input as labelled fields, in the order the server gives them: short values beside
// their labels, long prose as Markdown, code and paths monospaced, objects and arrays indented.
import type * as Wire from "../kit/wire";
import { cx } from "./common";
import { Markdown } from "./Markdown";

export function ToolInput({ fields }: { fields: Wire.ToolField[] }) {
  return (
    <div className="tool-input">
      {fields.map((field, index) => (
        <div
          key={index}
          className={cx("tool-field", field.short && "is-short")}
          style={{ marginInlineStart: (field.depth ?? 0) * 12 }}
        >
          {field.label && <span className="tool-field__label">{field.label}</span>}
          {!field.text ? null : field.short ? (
            field.style === "code" ? (
              <code className="tool-field__value">{field.text}</code>
            ) : (
              <span className="tool-field__value">{field.text}</span>
            )
          ) : field.style === "prose" ? (
            <div className="tool-field__prose">
              <Markdown text={field.text} />
            </div>
          ) : (
            <pre className="tool-field__code">
              <code>{field.text}</code>
            </pre>
          )}
        </div>
      ))}
    </div>
  );
}
