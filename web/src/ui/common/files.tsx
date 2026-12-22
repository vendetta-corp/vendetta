// Files, the same wherever they show: one by its path, its name, then the folder it is in; and the lines of its code.
import type { CSSProperties } from "react";
import { cx } from "./controls";

/** A file's name in ink, its folder quiet after it; short of room the folder gives way first. */
export function FilePath({ path, className }: { path: string; className?: string }) {
  const cut = path.lastIndexOf("/");
  const folder = cut > 0 ? path.slice(0, cut) : "";
  return (
    <span className={cx("file-path", className)} title={path}>
      <span className="file-path__name">{path.slice(cut + 1)}</span>
      {folder && <span className="file-path__folder">{folder}</span>}
    </span>
  );
}

/** The blanks a line starts with and how many places they take, a tab reaching the next fourth. */
function indentOf(line: string): { blanks: string; places: number } {
  const blanks = /^[ \t]*/.exec(line)![0];
  let places = 0;
  for (const blank of blanks) places += blank === "\t" ? 4 - (places % 4) : 1;
  return { blanks, places };
}

/** A line of code after its indentation, which takes at most half of the row (`.code-line`). `op`: the "+" or "-" of a
    changed one, said in a word to who can't see it. `end`: whether another follows in the same text. */
export function CodeLine({ text, op, end, className }: { text: string; op?: string; end?: boolean; className?: string }) {
  const { blanks, places } = indentOf(text);
  const past = text.includes("\t", blanks.length) ? (4 - (places % 4)) % 4 : 0;
  return (
    <span className={cx("code-line", className)} style={places ? ({ "--in": places, "--past": past || undefined } as CSSProperties) : undefined}>
      {(op === "+" || op === "-") && (
        <span className={cx("code-line__sign", op === "+" ? "is-add" : "is-del")}>
          <span aria-hidden>{op === "+" ? "+" : "−"}</span>
          <span className="visually-hidden">{op === "+" ? "Added" : "Removed"}</span>
        </span>
      )}
      {blanks && <span className="code-line__blanks">{blanks}</span>}
      {text.slice(blanks.length)}
      {end && "\n"}
    </span>
  );
}
