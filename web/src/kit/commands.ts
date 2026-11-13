// The slash commands a chat's agent takes, as Muxscope lists them for the
// composer's suggestions: what follows the `/`, what it does, and its arguments.
import { arr, bool, obj, str } from "./models";
import * as kit from "./rust";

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

/** The command name being typed: the text is `/` and a name with nothing after it yet. */
export function slashQuery(text: string): string | undefined {
  return kit.slashTyping(text);
}

export interface CommandMatch {
  command: SlashCommand;
  /** 0 the name starts with the query, 1 a part after `:`, `-`, or `_` does, 2 the name has it, 3 the description does. */
  rank: number;
  /** The span of the name that matched, `[start, end)`, to show in bold. */
  span?: [number, number];
}

/** The commands matching what follows the `/`: names starting with it, then a part of a name, then any part, then descriptions, each by name. */
export function matchCommands(commands: SlashCommand[], query: string): CommandMatch[] {
  const found = JSON.parse(kit.slashMatching(query, commands.map((c) => c.name), commands.map((c) => c.description))) as { index: number; rank: number; span?: [number, number] }[];
  return found.map(({ index, rank, span }) => ({ command: commands[index], rank, ...(span ? { span } : {}) }));
}

/** The small label a row shows for where a command comes from; none for the agent's own. */
export function sourceBadge(source: string): string | undefined {
  return kit.slashSourceLabel(source);
}
