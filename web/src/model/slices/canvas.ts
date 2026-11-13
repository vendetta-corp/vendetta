// The canvas: the board, its windows' moves and sizes, project colours, and terminal screens.

import { type CanvasMove, boardArgs, parseCanvas, sameSizes } from "../../kit/canvas";
import { recolored } from "../../kit/colors";
import { type Screen, parseScreens } from "../../kit/screen";
import { writeLocal } from "../storage";
import type { AppStore } from "../store";

export class CanvasSlice {
  /** A board shows until the returned function says it no longer does. */
  boardShown(this: AppStore): () => void {
    this.boards++;
    return () => {
      this.boards--;
    };
  }

  /** The lists' project and manager colours are the board's: they read it, read-only, at most once a minute, unless a board shows and reads it. */
  readBoardColors(this: AppStore): void {
    if (this.boards > 0 || this.link.kind !== "online" || this.canvasRead || Date.now() - this.boardColorsAt < 60_000) return;
    this.boardColorsAt = Date.now();
    void this.refreshCanvas();
  }

  /** Rereads the canvas; asked again while a read is out, it reads once more after it, and both callers wait for that. */
  refreshCanvas(this: AppStore): Promise<void> {
    if (this.canvasRead) {
      this.canvasStale = true;
      return this.canvasRead;
    }
    this.canvasRead = (async () => {
      do {
        this.canvasStale = false;
        const sizes = this.canvasSizes;
        const outcome = await this.call("agents", "canvas", canvasArgs(this), 20);
        if (outcome.kind === "done") {
          const canvas = parseCanvas(outcome.value);
          if (canvas) {
            this.canvas = canvas;
            this.canvasReadWith = sizes;
          }
          this.canvasError = canvas ? undefined : "The server sent a canvas this client cannot read";
        } else this.canvasError = outcome.message;
        this.changed();
      } while (this.canvasStale);
      this.canvasRead = undefined;
    })();
    return this.canvasRead;
  }

  /**
   * Saves where windows were dropped. They show there at once and stay
   * there until the reread that follows; a refused move puts them back.
   */
  async moveWindows(this: AppStore, moves: CanvasMove[]): Promise<boolean> {
    if (!moves.length) return true;
    const held = new Map(this.canvasMoves);
    const mine = moves.map((m) => ({ key: m.key, point: { x: m.x, y: m.y } }));
    for (const { key, point } of mine) held.set(key, point);
    this.canvasMoves = held;
    this.changed();
    const outcome = await this.call("agents", "canvas_move", { moves, ...canvasArgs(this) }, 20);
    if (outcome.kind !== "done") this.showToast(outcome.kind === "uncertain" ? `${outcome.message} The windows may have moved.` : outcome.message, true);
    await this.refreshCanvas();
    // A later drop of the same window keeps its own place.
    const left = new Map(this.canvasMoves);
    for (const { key, point } of mine) if (left.get(key) === point) left.delete(key);
    this.canvasMoves = left;
    this.changed();
    return outcome.kind === "done";
  }

  /** Shows every recent ended conversation on the canvas, or only those that started live ones. */
  setCanvasExited(this: AppStore, on: boolean) {
    this.canvasExited = on;
    writeLocal("canvasExited", on);
    this.changed();
    void this.refreshCanvas();
  }

  /** The rows Chat view windows need now; a change rereads the board, which makes room for them. */
  setCanvasSizes(this: AppStore, sizes: ReadonlyMap<string, number>) {
    if (sameSizes(this.canvasSizes, sizes)) return;
    this.canvasSizes = sizes;
    void this.refreshCanvas();
  }

  /** Gives a project, live or not, another of the 12 colors, shown at once, then rereads the board. */
  async setProjectColor(this: AppStore, project: string, color: number, person?: string): Promise<boolean> {
    if (this.canvas) {
      this.canvas = recolored(this.canvas, project, color, person);
      this.changed();
    }
    const outcome = await this.call("agents", "canvas_color", { project, color, ...(person ? { person } : {}) }, 20);
    if (outcome.kind !== "done") this.showToast(outcome.kind === "uncertain" ? `${outcome.message} The color may have changed.` : outcome.message, true);
    await this.refreshCanvas();
    return outcome.kind === "done";
  }

  /** Lays every window out again, then rereads the board. */
  async tidyCanvas(this: AppStore): Promise<boolean> {
    const outcome = await this.call("agents", "canvas_tidy", this.canvasExited ? { exited: true } : undefined, 20);
    if (outcome.kind !== "done") this.showToast(outcome.kind === "uncertain" ? `${outcome.message} The board may have been tidied.` : outcome.message, true);
    await this.refreshCanvas();
    return outcome.kind === "done";
  }

  /** These chats' terminal screens, each with the hash last read; nothing when the read failed. */
  async readScreens(this: AppStore, topics: { topic: string; hash?: string }[]): Promise<Screen[] | undefined> {
    if (!topics.length) return [];
    const outcome = await this.call("agents", "screens", { topics }, 10);
    return outcome.kind === "done" ? parseScreens(outcome.value) : undefined;
  }
}

/** How the board is drawn, as each read, move, and tidy says: its heights, and whether ended conversations show. */
function canvasArgs(store: AppStore) {
  return boardArgs(store.canvasSizes, store.canvasExited);
}
