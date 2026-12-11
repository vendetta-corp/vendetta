// What a place denies a new agent, and the Login row the sheet shows there: the kit's `placement::verdict`,
// `logins::row`, and `logins::models`, on `agents options` as the app holds them.
import type { LaunchOptions, LaunchProvider, Login } from "./launch";
import { loginsModels, loginsRow, placementVerdict } from "./rust";
import type * as Wire from "./wire";

/** One login of the row: its label, whether the place allows it, why not, and whether it is the one preselected. */
export interface RowLogin extends Login {
  label: string;
  allowed: boolean;
  reason?: string;
  selected: boolean;
}

/** What placement rules say of a harness on a place: denied with `reason`, and its Login row there. */
export interface Verdict {
  denied: boolean;
  reason?: string;
  logins: RowLogin[];
}

/** The options as the kit reads them, made once per options. */
const json = new WeakMap<LaunchOptions, string>();
function optionsJson(options: LaunchOptions): string {
  let text = json.get(options);
  if (text === undefined) {
    text = JSON.stringify(options);
    json.set(options, text);
  }
  return text;
}

type KitEntry = { provider: Wire.LoginProvider; source: Wire.LoginSource; label: string; allowed: boolean; reason?: string | null; selected: boolean };
const entry = (e: KitEntry): RowLogin => ({ provider: e.provider, source: e.source, label: e.label, allowed: e.allowed, ...(e.reason != null ? { reason: e.reason } : {}), selected: e.selected });

/** What `place` (its name; `host` this worker's own) denies of `provider`; nothing when the rules allow all. */
export function verdict(options: LaunchOptions | undefined, place: string, provider: string): Verdict {
  const text = options && placementVerdict(optionsJson(options), place, provider);
  if (!text) return { denied: false, logins: [] };
  const v = JSON.parse(text) as { denied: boolean; reason?: string | null; logins: KitEntry[] };
  return { denied: v.denied, ...(v.reason != null ? { reason: v.reason } : {}), logins: v.logins.map(entry) };
}

/** The Login row of `provider` at `place`: each login it can start on, denied ones with their reason, one selected. */
export function loginRow(options: LaunchOptions | undefined, place: string, provider: string): RowLogin[] {
  if (!options) return [];
  return (JSON.parse(loginsRow(optionsJson(options), place, provider) || "[]") as KitEntry[]).map(entry);
}

/** The login a start takes: the owner's pick while the row allows it, else the row's preselected one. */
export function keptLogin(row: readonly RowLogin[], picked: Login | undefined): Login | undefined {
  const kept = (picked && row.find((l) => l.allowed && l.provider === picked.provider && l.source === picked.source)) ?? row.find((l) => l.selected);
  return kept && { provider: kept.provider, source: kept.source };
}

/** `provider`'s models offered on `login`; all of them with none picked. */
export function modelsOn(options: LaunchOptions | undefined, provider: LaunchProvider, login: Login | undefined): LaunchProvider {
  if (!options || !login) return provider;
  const shown = new Set(loginsModels(optionsJson(options), provider.provider, login.provider, login.source));
  return { ...provider, models: provider.models.filter((_, i) => shown.has(i)) };
}

/** The harness a sheet keeps on `place`: `chosen` ("" the default) while allowed there, else Default when the default harness is allowed, else the first allowed of `launchable`; `chosen` when none is. */
export function allowedProvider(options: LaunchOptions | undefined, place: string, chosen: string, launchable: readonly string[]): string {
  const denied = (p: string) => verdict(options, place, p || options?.default_provider || "").denied;
  if (!denied(chosen)) return chosen;
  if (!denied("")) return "";
  return launchable.find((p) => !denied(p)) ?? chosen;
}

/**
 * What `place` refuses, one line each, as the new agent's sheet shows them under the place: each harness, "Codex can't start
 * here: Codex stays off the GPU box", then the logins of the chosen harness `provider` ("" the default), "Claude · This worker
 * can't be used here: …". `name` names a harness.
 */
export function placementNotes(options: LaunchOptions | undefined, place: string, provider: string, name: (provider: string) => string): string[] {
  if (!options) return [];
  const harnesses = options.providers.flatMap((p) => {
    const v = verdict(options, place, p.provider);
    return v.denied ? [`${name(p.provider)} can't start here: ${v.reason ?? "Not allowed here"}`] : [];
  });
  const harness = provider || options.default_provider;
  if (verdict(options, place, harness).denied) return harnesses;
  const logins = loginRow(options, place, harness).flatMap((l) => (l.allowed ? [] : [`${l.label} can't be used here: ${l.reason ?? "Not allowed here"}`]));
  return [...harnesses, ...logins];
}
