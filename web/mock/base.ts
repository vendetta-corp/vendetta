// What every part of the mock shares: its start time, ids, and the loose frame type.

export type J = Record<string, any>;
export const now = Date.now();
export const minute = 60_000;
let nextId = 1000;
export const newId = () => String(++nextId);

/** The connected clients. */
export const sockets = new Set<any>();
