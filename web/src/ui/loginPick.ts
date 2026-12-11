// The Login row's state, shared by New agent and the new chat: the owner's pick for one harness, given up when the place refuses it.
import { useEffect, useMemo, useState } from "react";
import type { LaunchOptions, LaunchProvider, Login } from "../kit/launch";
import { allowedProvider, keptLogin, loginRow, modelsOn, verdict } from "../kit/placement";
import { launchableProviders } from "../kit/launch";
import type * as Wire from "../kit/wire";

/** A login's value in a picker. */
export const loginValue = (login: Login | undefined): string => (login ? `${login.provider}/${login.source}` : "");

/**
 * The Login row of `offered` at `place`, the login a start takes (the owner's pick, else the row's preselected one),
 * the models of that login, and `pick`. A pick belongs to its harness: another harness starts on its default; a pick the
 * place refuses gives way to the preselected one; `reset` (on another harness) drops the pick. `arg` is `create`'s `login`: always the one taken, when the row has one.
 */
export function useLoginPick(options: LaunchOptions | undefined, place: string, offered: LaunchProvider | undefined) {
  const [picked, setPicked] = useState<{ harness: string; login: Login }>();
  const row = useMemo(() => (offered ? loginRow(options, place, offered.provider) : undefined), [options, place, offered]);
  const mine = picked?.harness === offered?.provider ? picked?.login : undefined;
  const login = row ? keptLogin(row, mine) : undefined;
  // Another place re-grays: a refused pick is dropped, so allowing it again does not bring it back.
  useEffect(() => {
    if (mine && login && loginValue(login) !== loginValue(mine)) setPicked(undefined);
  }, [mine, login]);
  const choices = useMemo(() => offered && modelsOn(options, offered, login), [options, offered, login?.provider, login?.source]); // eslint-disable-line react-hooks/exhaustive-deps
  const pick = (value: string) => {
    const found = row?.find((l) => l.allowed && loginValue(l) === value);
    if (found && offered) setPicked({ harness: offered.provider, login: { provider: found.provider, source: found.source } });
  };
  const arg = login ? { login } : {};
  return { row, login, choices, pick, arg, reset: () => setPicked(undefined) };
}

/** Whether `place` refuses harness `provider` ("" its default), and why. */
export const harnessVerdict = (options: LaunchOptions | undefined, place: string, provider: string) => verdict(options, place, provider || options?.default_provider || "");

/**
 * Moves a harness `place` refuses to Default when allowed there, else the first allowed; and gives way to Default for a
 * suggested model the new login does not run (a typed one is kept). Returns whether the harness is refused.
 */
export function useAllowedPick({
  options,
  harnesses,
  place,
  provider,
  active,
  changeProvider,
  offered,
  choices,
  login,
  model,
  clearModel,
}: {
  options: LaunchOptions | undefined;
  harnesses: readonly Wire.Harness[];
  place: string;
  provider: string;
  active: boolean;
  changeProvider: (provider: string) => void;
  offered: LaunchProvider | undefined;
  choices: LaunchProvider | undefined;
  login: Login | undefined;
  model: string;
  clearModel: () => void;
}): boolean {
  const denied = active && !!options && harnessVerdict(options, place, provider).denied;
  useEffect(() => {
    if (!denied) return;
    const allowed = allowedProvider(options, place, provider, launchableProviders(options, harnesses));
    if (allowed !== provider) changeProvider(allowed);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [denied]);
  useEffect(() => {
    if (model && offered?.models.some((m) => m.id === model) && !choices?.models.some((m) => m.id === model)) clearModel();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [loginValue(login)]);
  return denied;
}
