// The part of the window a person can see: on a phone, the on-screen keyboard
// covers the bottom of the layout viewport without resizing it, so sheets sit
// above it through `--keyboard` and fit in `--visible-height`.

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
