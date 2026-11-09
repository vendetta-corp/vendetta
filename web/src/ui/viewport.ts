// The part of the window a person can see: on a phone, the on-screen keyboard
// covers the bottom of the layout viewport without resizing it, so sheets sit
// above it through `--keyboard` and fit in `--visible-height`.
import { useEffect, useState } from "react";

/** Whether the pointer is a mouse or trackpad: there, a dialog may put the caret in its field at once. */
export function finePointer(): boolean {
  return typeof matchMedia !== "function" || !matchMedia("(pointer: coarse)").matches;
}

/** Keeps `--visible-height` and `--keyboard` on the root element in step with the visual viewport. */
export function trackVisualViewport(): void {
  const view = window.visualViewport;
  if (!view) return;
  const root = document.documentElement;
  let frame = 0;
  const update = () => {
    frame = 0;
    const covered = Math.max(0, window.innerHeight - view.height - view.offsetTop);
    root.style.setProperty("--visible-height", `${Math.round(view.height)}px`);
    root.style.setProperty("--keyboard", `${Math.round(covered)}px`);
    root.style.setProperty("--visible-top", `${Math.round(view.offsetTop)}px`);
    root.classList.toggle("has-keyboard", covered > 80);
  };
  const soon = () => {
    if (!frame) frame = requestAnimationFrame(update);
  };
  view.addEventListener("resize", soon);
  view.addEventListener("scroll", soon);
  window.addEventListener("resize", soon);
  update();
}

const PHONE = "(max-width: 640px)";

/** Whether the window is phone-sized, portrait: the layout of the iOS app on a phone. */
export function usePhone(): boolean {
  const [phone, setPhone] = useState(() => typeof matchMedia === "function" && matchMedia(PHONE).matches);
  useEffect(() => {
    if (typeof matchMedia !== "function") return;
    const query = matchMedia(PHONE);
    const change = () => setPhone(query.matches);
    query.addEventListener("change", change);
    change();
    return () => query.removeEventListener("change", change);
  }, []);
  return phone;
}
