// What every part of the mock shares: its start time, ids, and the loose frame type.

export type J = Record<string, any>;
export const now = Date.now();
export const minute = 60_000;
/** The server's own address, as its links name it: no client connects by it. */
export const WEB_BASE = "https://hub.example/";
let nextId = 1000;
export const newId = () => String(++nextId);

/** The connected clients. */
export const sockets = new Set<any>();
