// What a place denies a new agent: its harness, or some of its logins; and the Login row the sheet shows there.
import { type LaunchOptions, type Login, type OfferedLogin, sameLogin } from "./launch";

/** One harness at one place: denied with `reason`, or the logins denied there and the one a start there takes. */
export interface Verdict {
  denied: boolean;
  reason?: string;
  logins: (Login & { reason: string })[];
  default_login?: Login;
}

/** What `place` denies of `provider`; nothing when its rules allow all. */
export function verdict(options: LaunchOptions | undefined, place: string | undefined, provider: string): Verdict {
  const entry = place === undefined ? undefined : options?.placement?.[place]?.[provider];
  return {
    denied: entry?.reason !== undefined,
    ...(entry?.reason !== undefined ? { reason: entry.reason } : {}),
    logins: entry?.logins ?? [],
    ...(entry?.default_login ? { default_login: entry.default_login } : {}),
  };
}

/** A login in the row, with why it cannot be picked there. */
export type RowLogin = OfferedLogin & { reason?: string };

/** The Login row of `provider` at `place`: each login it can run on, denied ones with their reason, and the one preselected. */
export interface LoginRow {
  logins: RowLogin[];
  default?: Login;
}

/** The Login row: the harness's logins, graying those `place` denies; preselected its placement's default there, else the harness's, else the first allowed. */
export function loginRow(options: LaunchOptions | undefined, place: string | undefined, provider: string): LoginRow {
  const offered = options?.providers.find((p) => p.provider === provider);
  const v = verdict(options, place, provider);
  const logins: RowLogin[] = (offered?.logins ?? []).map((login) => {
    const reason = v.denied ? v.reason : v.logins.find((d) => sameLogin(d, login))?.reason;
    return reason !== undefined ? { ...login, reason } : login;
  });
  const allowed = (login: Login | undefined) => logins.find((l) => sameLogin(l, login) && l.reason === undefined);
  const pick = allowed(v.default_login) ?? allowed(offered?.default_login) ?? logins.find((l) => l.reason === undefined);
  return { logins, ...(pick ? { default: { provider: pick.provider, source: pick.source } } : {}) };
}

/** The login a start takes: the owner's pick while the row offers it allowed, else the row's default. */
export function keptLogin(row: LoginRow, picked: Login | undefined): Login | undefined {
  return picked && row.logins.some((l) => sameLogin(l, picked) && l.reason === undefined) ? picked : row.default;
}
