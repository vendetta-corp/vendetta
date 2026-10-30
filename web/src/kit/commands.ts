// The slash commands a chat's agent takes, as Muxscope lists them for the
// composer's suggestions: what follows the `/`, what it does, and its arguments.
import { arr, bool, obj, str } from "./models";

export interface SlashCommand {
  /** Exactly what follows the `/` when typed: `compact`, `marketing-skills:copywriting`. */
  name: string;
  /** May be empty. */
  description: string;
  /** The arguments it takes, as the provider writes them: `<optional instructions>`. */
  hint?: string;
  /** `builtin`, `user`, `project`, `plugin`, `skill`, `mcp`, `extension`, `prompt`, or `muxscope`. */
  source: string;
}

export interface CommandList {
  /** The running agent listed them itself, rather than Muxscope's table and files. */
  live: boolean;
  commands: SlashCommand[];
}

/** How long a chat's list is reused before it is asked for again. */
export const COMMANDS_TTL = 10 * 60_000;

function parseCommand(value: unknown): SlashCommand | undefined {
  const c = obj(value);
  const name = str(c.name)?.trim().replace(/^\//, "");
  // A name with a space in it could never be typed as one.
  if (!name || /\s/.test(name)) return undefined;
  return {
    name,
    description: str(c.description)?.trim() ?? "",
    hint: str(c.hint)?.trim() || undefined,
    source: str(c.source)?.trim().toLowerCase() || "builtin",
  };
}

/** The `commands` reply; anything that is not an object is not one. Each name once, the first kept. */
export function parseCommands(value: unknown): CommandList | undefined {
  if (!value || typeof value !== "object" || Array.isArray(value)) return undefined;
  const v = obj(value);
  const seen = new Set<string>();
  const commands: SlashCommand[] = [];
  for (const item of arr(v.commands)) {
    const command = parseCommand(item);
    if (!command || seen.has(command.name)) continue;
    seen.add(command.name);
    commands.push(command);
  }
  return { live: bool(v.live) === true, commands };
}

/** The command name being typed: the text after a leading `/` while it has no whitespace. */
export function slashQuery(text: string): string | undefined {
  const match = /^\/(\S*)$/.exec(text);
  return match ? match[1] : undefined;
}

export interface CommandMatch {
  command: SlashCommand;
  /** 0 the name starts with the query, 1 a part after `:`, `-`, or `_` does, 2 the name has it, 3 the description does. */
  rank: number;
  /** The span of the name that matched, `[start, end)`, to show in bold. */
  span?: [number, number];
}

const byName = (a: SlashCommand, b: SlashCommand) => {
  const x = a.name.toLowerCase();
  const y = b.name.toLowerCase();
  return x < y ? -1 : x > y ? 1 : a.name < b.name ? -1 : a.name > b.name ? 1 : 0;
};

/** Where in the name the query matches, and how well; undefined when it does not. */
function rankOf(command: SlashCommand, query: string): Omit<CommandMatch, "command"> | undefined {
  const lower = command.name.toLowerCase();
  // Bold only where the lowercased name lines up with the name itself.
  const at = (start: number): [number, number] | undefined => (lower.length === command.name.length ? [start, start + query.length] : undefined);
  if (lower.startsWith(query)) return { rank: 0, span: at(0) };
  for (let i = 1; i < lower.length; i++) {
    if (":-_".includes(lower[i - 1]) && lower.startsWith(query, i)) return { rank: 1, span: at(i) };
  }
  const inside = lower.indexOf(query);
  if (inside >= 0) return { rank: 2, span: at(inside) };
  if (command.description.toLowerCase().includes(query)) return { rank: 3 };
  return undefined;
}

/** The commands matching what follows the `/`, best first and by name within a rank; all of them, by name, for nothing typed yet. */
export function matchCommands(commands: SlashCommand[], query: string): CommandMatch[] {
  const q = query.toLowerCase();
  if (!q) return [...commands].sort(byName).map((command) => ({ command, rank: 0 }));
  return commands
    .flatMap((command) => {
      const found = rankOf(command, q);
      return found ? [{ command, ...found }] : [];
    })
    .sort((a, b) => a.rank - b.rank || byName(a.command, b.command));
}

/** The small label a row shows for where a command comes from; none for the agent's own. */
export function sourceBadge(source: string): string | undefined {
  if (!source || source === "builtin") return undefined;
  return source === "muxscope" ? "Muxscope" : source;
}
