// What failed on the way of an update into the app, said without a word of what the update held.

/** One step that failed. */
export interface Fault {
  step: string;
  error: unknown;
  /** The engine's report was lost with it, and so what the update asked for: older messages, a message whole. */
  lost?: boolean;
}

/** A name the server gave (a frame's or an event's `type`), if it is one: anything else could be content. */
export const kindOf = (value: unknown): string => (typeof value === "string" && /^[a-z_]{1,40}$/.test(value) ? value : "unnamed");

/** The frame's type, with the kinds of the events it brings. */
export function frameName(frame?: Record<string, unknown>): string {
  if (!frame) return "unnamed";
  const kinds = Array.isArray(frame.events) ? new Set(frame.events.map((event) => kindOf((event as { type?: unknown } | null)?.type))) : undefined;
  return kinds?.size ? `${kindOf(frame.type)} (${[...kinds].join(", ")})` : kindOf(frame.type);
}

/** The failed step and the kind of error; not its message, which may quote what was read (`Unexpected token 'H', "Hello"…`). */
export const faultName = ({ step, error }: Fault): string => `${step}: ${error instanceof Error ? error.name : typeof error}`;

/** Where in the code it failed: the stack's places alone, as its first lines repeat the message. */
export function faultPlaces({ error }: Fault): string {
  if (!(error instanceof Error) || !error.stack) return "";
  const said = `${error.name}: ${error.message}`;
  const stack = error.stack.startsWith(said) ? error.stack.slice(said.length) : error.stack;
  return stack
    .split("\n")
    .filter((line) => /^\s+at .*:\d+(:\d+)?\)?$|^[^\s@]*@\S+:\d+(:\d+)?$/.test(line))
    .slice(0, 8)
    .map((line) => `\n${line}`)
    .join("");
}
