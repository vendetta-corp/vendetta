// A worker's icon and words for it (docs/app-protocol.md, "Workers"): which icon to draw
// (crates/kit names.rs), the built-in set, and the owner's pick's check.
import * as kit from "./rust";
import type { WorkerAddress } from "./wire";

/** The icon a worker is drawn with: the owner's pick, else `apple` for macOS and `linux` for any other. */
export function workerIcon(worker: Pick<WorkerAddress, "os" | "icon"> | undefined): string {
  return kit.workerIcon(worker?.os ?? "", worker?.icon ?? null);
}

/** The built-in icons, in the order a picker lists them. */
export function workerIcons(): string[] {
  return kit.workerIcons();
}

/** Whether `icon` may be a worker's: a built-in one or one emoji. */
export function workerIconValid(icon: string): boolean {
  return kit.workerIconValid(icon);
}

/** Whether `icon` is one of the built-in set, not an emoji. */
export function builtInIcon(icon: string): boolean {
  return BUILT_IN_TITLES[icon] !== undefined;
}

const BUILT_IN_TITLES: Record<string, string> = { linux: "Linux", apple: "Apple", desktop: "Desktop", laptop: "Laptop", server: "Server", "raspberry-pi": "Raspberry Pi", cloud: "Cloud" };

/** A built-in icon's name in words; an emoji as itself. */
export function workerIconTitle(icon: string): string {
  return BUILT_IN_TITLES[icon] ?? icon;
}

/** An OS as people name it: `macos` is macOS. */
export function osName(os: string | undefined): string | undefined {
  if (!os) return undefined;
  return ({ macos: "macOS", linux: "Linux", freebsd: "FreeBSD", windows: "Windows" } as Record<string, string>)[os] ?? os.charAt(0).toUpperCase() + os.slice(1);
}
