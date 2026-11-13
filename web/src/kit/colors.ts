// Colour that means something in the lists: each project's board colour, and
// each manager's own, the same on every device (COLOR-DECISIONS.md).
import { type Canvas, colorTarget } from "./canvas";
import { type ReceivedShare, groupTitle } from "./sharing";

/** FNV-1a 32-bit of the text's UTF-8 bytes. */
export function fnv1a32(text: string): number {
  let h = 0x811c9dc5;
  for (const byte of new TextEncoder().encode(text)) {
    h ^= byte;
    h = Math.imul(h, 0x01000193) >>> 0;
  }
  return h >>> 0;
}

/**
 * The board colours a manager may take: teal round to magenta. Amber, lime, rose and orange
 * would read as the states that need the owner, and green and emerald as running, so managers
 * never wear them.
 */
export const MANAGER_COLORS = [4, 5, 6, 7, 8, 9] as const;

/** The manager colour a hash picks, moved on to the next allowed one when it is the project's own colour. */
export function managerIndex(hash: number, project?: number): number {
  const slot = (hash >>> 0) % MANAGER_COLORS.length;
  const i = MANAGER_COLORS[slot];
  return project === i ? MANAGER_COLORS[(slot + 1) % MANAGER_COLORS.length] : i;
}

/**
 * A manager's colour index, from its chat id (the server assigns it once, every device gets the
 * same, and a resume keeps it), apart from its project's colour when that is known.
 */
export function managerColor(chat: string, project?: number): number {
  return managerIndex(fnv1a32(chat), project);
}

/**
 * Each project's colour, by the name the lists give it: every colour the server keeps, with a
 * frame or not, a shared project's under its name and sharer as `received` names them, and each
 * frame's.
 */
export function boardColors(canvas?: Canvas, received: readonly ReceivedShare[] = []): Map<string, number> {
  const colors = new Map<string, number>();
  for (const kept of canvas?.colors ?? []) {
    if (!kept.person) {
      colors.set(kept.project, kept.color);
      continue;
    }
    const share = received.find((r) => r.person === kept.person && r.project === kept.project);
    if (share) colors.set(groupTitle({ name: kept.project, sharedBy: share.by }), kept.color);
  }
  for (const f of canvas?.frames ?? []) colors.set(f.project, f.color);
  return colors;
}

/**
 * The board with a project's colour set as `canvas_color` keeps it, its frame and its kept colour,
 * so everything drawn in it changes before the server answers; `person` for a shared project.
 */
export function recolored(canvas: Canvas, project: string, color: number, person?: string): Canvas {
  const named = (target: { project: string; person?: string }) => target.project === project && target.person === person;
  return {
    ...canvas,
    frames: canvas.frames.map((f) => (named(colorTarget(f)) ? { ...f, color } : f)),
    colors: [...(canvas.colors ?? []).filter((c) => !named(c)), { project, color, ...(person && { person }) }],
  };
}
