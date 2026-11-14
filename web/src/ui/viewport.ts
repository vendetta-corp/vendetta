// The part of the window a person can see: on a phone, the on-screen keyboard
// covers the bottom of the layout viewport without resizing it, so sheets sit
// above it through `--keyboard` and fit in `--visible-height`.
import { useEffect, useState } from "react";

/** Whether the pointer is a mouse or trackpad: there, a dialog may put the caret in its field at once. */
export function finePointer(): boolean {
  return typeof matchMedia !== "function" || !matchMedia("(pointer: coarse)").matches;
}

/** Whether this device likely has a keyboard at hand: a mouse or trackpad that hovers, not a touch screen. */
export function keyboardAtHand(): boolean {
  return typeof matchMedia === "function" && matchMedia("(hover: hover) and (pointer: fine)").matches;
}

/** Whether an element takes typing: a text input, a text area, a select, or editable text. */
export function isTextField(el: Element | null): boolean {
  if (!(el instanceof HTMLElement)) return false;
  if (el.isContentEditable || el instanceof HTMLTextAreaElement || el instanceof HTMLSelectElement) return true;
  return el instanceof HTMLInputElement && !["button", "checkbox", "radio", "range", "color", "file", "submit", "reset", "image"].includes(el.type);
}

/**
 * Whether opening a chat may put the caret in its message box: only with a keyboard at hand,
 * never on a touch screen, and never while the owner is typing somewhere else or a dialog or
 * menu is open. The chat list's search and another chat's message box are left behind.
 */
export function mayFocusComposer(): boolean {
  if (!keyboardAtHand()) return false;
  if (document.querySelector("dialog[open], .menu-layer")) return false;
  const active = document.activeElement;
  if (!isTextField(active)) return true;
  return !!active?.closest(".sidebar__search, .composer");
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
