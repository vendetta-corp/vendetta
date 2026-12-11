// The Login row's state, shared by New agent and the new chat: the owner's pick for one harness, kept while the place allows it.
import { useEffect, useMemo, useState } from "react";
import { type LaunchOptions, type LaunchProvider, type Login, launchableProviders, sameLogin } from "../kit/launch";
import { keptLogin, loginRow, modelsOn, verdict } from "../kit/placement";
import type * as Wire from "../kit/wire";

/** A login's value in a picker. */
export const loginValue = (login: Login | undefined): string => (login ? `${login.provider}/${login.source}` : "");

/**
 * The Login row of `offered` at `place`, the login a start takes (the owner's pick while allowed, else the row's
 * default), the models of that login, and `pick`. A pick belongs to its harness: another harness starts on its default.
 */
export function useLoginPick(options: LaunchOptions | undefined, place: string, offered: LaunchProvider | undefined) {
  const [picked, setPicked] = useState<{ harness: string; login: Login }>();
  const row = useMemo(() => (offered ? loginRow(options, place, offered.provider) : undefined), [options, place, offered]);
  const preselected = row?.find((l) => l.selected);
  const login = row ? keptLogin(row, picked?.harness === offered?.provider ? picked?.login : undefined) : undefined;
  const choices = useMemo(() => offered && modelsOn(options, offered, login), [options, offered, login?.provider, login?.source]); // eslint-disable-line react-hooks/exhaustive-deps
  const pick = (value: string) => {
    const found = row?.find((l) => loginValue(l) === value);
    if (found && offered) setPicked({ harness: offered.provider, login: { provider: found.provider, source: found.source } });
  };
  // Sent only when picked other than the default there, which a start without one takes.
  const arg = login && !sameLogin(login, preselected) ? { login } : {};
  return { row, login, choices, pick, arg };
}

/** Whether `place` denies harness `provider` ("" its default), and why. */
export const harnessVerdict = (options: LaunchOptions | undefined, place: string, provider: string) => verdict(options, place, provider || options?.default_provider || "");

/**
 * Moves the harness picked to the default, else the first `place` allows, once the place denies it; and drops a model
 * of another login once the login changes.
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
    const allowed = ["", ...launchableProviders(options, harnesses)].find((p) => !harnessVerdict(options, place, p).denied);
    if (allowed !== undefined) changeProvider(allowed);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [denied]);
  useEffect(() => {
    if (model && offered?.models.some((m) => m.id === model) && !choices?.models.some((m) => m.id === model)) clearModel();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [loginValue(login)]);
  return denied;
}
