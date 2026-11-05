// What a new agent starts with: its provider's model and effort, and the project it starts in.
import type { ProjectSession } from "./support";
import type * as Wire from "./wire";

export type LaunchOptions = Wire.LaunchOptions;
export type LaunchProvider = Wire.LaunchProvider;

const strings = (value: unknown): string[] => (Array.isArray(value) ? value.filter((x): x is string => typeof x === "string" && x !== "") : []);
const optional = (value: unknown): string | undefined => (typeof value === "string" && value ? value : undefined);

/** `agents options`, keeping only well-formed providers. */
export function parseLaunchOptions(value: unknown): LaunchOptions {
  const raw = (value ?? {}) as { default_provider?: unknown; providers?: unknown };
  const providers = (Array.isArray(raw.providers) ? raw.providers : []).flatMap((entry): LaunchProvider[] => {
    const p = (entry ?? {}) as Record<string, unknown>;
    if (typeof p.provider !== "string" || !p.provider) return [];
    const team = (p.team ?? {}) as Record<string, unknown>;
    const model = optional(team.model);
    const effort = optional(team.effort);
    return [{ provider: p.provider, models: strings(p.models), efforts: strings(p.efforts), team: { ...(model ? { model } : {}), ...(effort ? { effort } : {}) } }];
  });
  return { default_provider: typeof raw.default_provider === "string" ? raw.default_provider : "", providers };
}

/** A provider's choices; the empty provider is the server's default one. */
export function providerChoices(options: LaunchOptions | undefined, provider: string): LaunchProvider | undefined {
  const name = provider || options?.default_provider;
  return options?.providers.find((p) => p.provider === name);
}

/** A model and effort chosen for a new agent; empty is the provider's own default. */
export interface Choice {
  model: string;
  effort: string;
}

/**
 * What still applies after switching providers: a suggested model the new one
 * suggests too, and an effort it takes. A typed model is the old provider's.
 */
export function keepChoice(choice: Choice, from: LaunchProvider | undefined, to: LaunchProvider | undefined): Choice {
  if (from?.provider === to?.provider) return choice;
  return {
    model: choice.model && to?.models.includes(choice.model) ? choice.model : "",
    effort: choice.effort && to?.efforts.includes(choice.effort) ? choice.effort : "",
  };
}

/** Why the server would refuse a typed model, as it checks one; nothing when it would take it. */
export function modelProblem(model: string): string | undefined {
  const name = model.trim();
  if (!name) return undefined;
  if (name.length > 256) return "A model name is at most 256 characters.";
  if (/\s/.test(name)) return "A model name is one word.";
  if (name.startsWith("-")) return "A model name cannot start with -.";
  return undefined;
}

/** The `create` arguments for a choice: only what was chosen. */
export function choiceArgs(choice: Choice): { model?: string; effort?: string } {
  const model = choice.model.trim();
  return { ...(model ? { model } : {}), ...(choice.effort ? { effort: choice.effort } : {}) };
}

/** What a manager's own agents run with, as its config says, in words; nothing when it names neither. */
export function teamDefaults(team: Wire.LaunchChoice | undefined): string | undefined {
  const parts = [team?.model, team?.effort && `${team.effort} effort`].filter(Boolean);
  return parts.length ? parts.join(", ") : undefined;
}

/** A folder as the owner reads it: the home folder as `~`. */
export function shortPath(path: string): string {
  return path.replace(/^\/(?:home|Users)\/[^/]+(?=\/|$)/, "~");
}

/**
 * The projects matching a search, best first: a name starting with it, then a
 * name containing it, then a folder containing it, each in the server's order
 * (most recently used first). Every project, in that order, without a search.
 */
export function rankProjects(projects: readonly ProjectSession[], query: string): ProjectSession[] {
  const q = query.trim().toLowerCase();
  if (!q) return [...projects];
  const tiers: ProjectSession[][] = [[], [], []];
  for (const project of projects) {
    const name = project.name.toLowerCase();
    if (name.startsWith(q)) tiers[0].push(project);
    else if (name.includes(q)) tiers[1].push(project);
    else if (project.cwd.toLowerCase().includes(q) || shortPath(project.cwd).toLowerCase().includes(q)) tiers[2].push(project);
  }
  return tiers.flat();
}
