// Links that say which server they are about: `https://WEB/#/at/HOST/ROUTE`, as Vendetta writes them
// with a `web_address` set (crates/protocol/src/web.rs). ROUTE is one of the app's own (`view/PAGE`,
// `conversation/HASH`, `p/diff/ID`), empty for the server itself, or `pair/CODE`.

export interface ServerLink {
  /** The server's host, with its port unless that is 443. */
  host: string;
  /** Its address, to pair with. */
  url: string;
  /** What the link opens there, `#/ROUTE`. */
  hash: string;
  /** The same as a link, `#/at/HOST/ROUTE`: never with the code. */
  at: string;
  code?: string;
}

/** A server's host as links name it. */
export function hostOf(server: string): string | undefined {
  return URL.parse(server)?.host || undefined;
}

/** Whether an address's `#…` can be read: one cut within a `%…` can't. */
export function readable(hash: string): boolean {
  try {
    decodeURIComponent(hash);
    return true;
  } catch {
    return false;
  }
}

/** The server an address's `#…` names, and what it opens there; none for any other address. */
export function serverLink(hash: string): ServerLink | undefined {
  const [, name, route = ""] = /^#\/at\/([^/?#@\\\s]+)(?:\/(.*))?$/.exec(hash) ?? [];
  const host = name && hostOf(`wss://${name}`);
  if (!host || !readable(hash)) return undefined;
  const code = /^pair\/([^/]+)$/.exec(route)?.[1];
  const open = route === "pair" || route.startsWith("pair/") ? "" : route;
  // As `WebClient` writes them: a server on this computer is a plain one.
  const scheme = /^(127\.0\.0\.1|localhost)(:|$)/.test(host) ? "ws" : "wss";
  return { host, url: `${scheme}://${host}/v1`, hash: `#/${open}`, at: `#/at/${host}/${open}`, ...(code ? { code } : {}) };
}
