// The part of a page's first script (pages.ts) that says when the page's own code may move the chat around it.

/** How long after the owner's press on a page its script may scroll what the page is shown in. */
export const PAGE_SCROLL_WINDOW = 1_000;
/** How long a smooth scroll the page called for may go on. */
const SMOOTH_FOR = 1_500;

/**
 * A browser scrolls every box around an element brought into view or focused, the chat around the
 * page's frame too. A page may do that only right after the owner's own press on it (a click, a tap
 * that is no scroll, a key). At any other time its script says `moves` as it calls what can scroll,
 * and the host puts the chat back (`ui/pageStays.ts`); inside the page all goes as the browser does
 * it. It says `held` while the owner turns the wheel over the page and `swiped` while they swipe it,
 * which the host cannot see, `pressed` at a press, from which what the page called before
 * counts no more, and `opens` as that press scrolls: another page in the chat may be calling
 * meanwhile. A frame the page writes itself (`srcdoc`) runs this too, and speaks
 * through the page: also of a press in it, as the page's own.
 *
 * `tell` takes the words, `target` is `pageTarget`. The function runs as text, in the page: it uses nothing from here.
 */
function pageScroll(tell: (word: string) => void, WINDOW: number, SMOOTH: number, target: typeof pageTarget) {
  const native = { now: Date.now, apply: Reflect.apply };
  let press = 0;
  let held = 0;
  /** When the page last called what can scroll, and the word that said so. */
  let called = 0;
  let said = "moves";
  const calls = (word: string) => {
    called = native.now();
    said = word;
    tell(word);
  };
  const pressed = () => {
    press = native.now();
    called = 0;
    tell("pressed");
  };
  /** A link followed, a field reached or a key that scrolls does it without a call. */
  const opens = () => {
    pressed();
    calls("opens");
  };
  addEventListener("click", (e) => void (e.isTrusted && opens()), true);
  const scrolls = ({ key, target: at }: KeyboardEvent) =>
    /^(Tab|Enter|Home|End|Page.*|Arrow.*)$/.test(key) || (key === " " && !(at as Element).closest("input,textarea,[contenteditable]"));
  addEventListener("keydown", (e) => void (e.isTrusted && (scrolls(e) ? opens : pressed)()), true);
  for (const kind of ["pointerdown", "pointerup"])
    // A finger that comes down may be about to scroll.
    addEventListener(kind, (e) => void (e.isTrusted && (kind !== "pointerdown" || (e as PointerEvent).pointerType === "mouse") && pressed()), true);
  for (const kind of ["wheel", "touchmove"])
    addEventListener(
      kind,
      (e) => {
        if (!e.isTrusted || native.now() - held < 50) return;
        held = native.now();
        tell(kind === "wheel" ? "held" : "swiped");
      },
      { capture: true, passive: true },
    );
  const moves = () => calls(native.now() - press <= WINDOW ? "opens" : "moves");
  const says = (on: object | undefined, names: string[]) => {
    const has = on as Record<string, unknown> | undefined;
    for (const name of names) {
      const call = has?.[name];
      if (!has || typeof call !== "function") continue;
      has[name] = {
        [name](this: unknown, ...args: unknown[]) {
          if (name !== "focus" || !(args[0] as FocusOptions | undefined)?.preventScroll) moves();
          return native.apply(call, this, args);
        },
      }[name];
    }
  };
  const w = window as unknown as Record<string, { prototype: object } | undefined>;
  says(Element.prototype, ["scrollIntoView", "scrollIntoViewIfNeeded"]);
  for (const kind of ["HTMLElement", "SVGElement", "MathMLElement"]) says(w[kind]?.prototype, ["focus"]);
  says(HTMLElement.prototype, ["showPopover", "togglePopover"]);
  says(w.HTMLDialogElement?.prototype, ["show", "showModal"]);
  for (const kind of ["Form", "Input", "Select", "TextArea", "Button", "Output", "FieldSet", "Object"]) says(w[`HTML${kind}Element`]?.prototype, ["reportValidity"]);
  says(w.ElementInternals?.prototype, ["reportValidity"]);
  says(HTMLFormElement.prototype, ["requestSubmit"]);
  says(window, ["find"]);
  // A click the page makes opens, focuses or follows what a press would.
  addEventListener("click", (e) => void (e.isTrusted || moves()), true);
  addEventListener("hashchange", () => void (target(location.hash) && moves()));
  // A smooth one goes on after its call, the chat with it.
  addEventListener("scroll", () => void (native.now() - called < SMOOTH && tell(said)), { capture: true, passive: true });

  const MARK = "/*vendetta-scroll*/";
  const nested = `<script>${MARK}(${pageScroll})(function(word){parent.postMessage({vendettaScroll:word},"*")},${WINDOW},${SMOOTH},${target})${["<", "/script>"].join("")}`;
  const frames = (root: ParentNode) => {
    for (const frame of root.querySelectorAll<HTMLIFrameElement>("iframe[srcdoc]")) if (!frame.srcdoc.includes(MARK)) frame.srcdoc = frame.srcdoc.replace(/^\s*(<!doctype[^>]*>)?/i, (start) => start + nested);
  };
  new MutationObserver(() => frames(document)).observe(document, { subtree: true, childList: true, attributes: true, attributeFilter: ["srcdoc"] });
  addEventListener(
    "message",
    (e) => {
      const word = (e.data as { vendettaScroll?: unknown } | null)?.vendettaScroll;
      if (word !== "held" && word !== "swiped" && word !== "moves" && word !== "pressed" && word !== "opens") return;
      e.stopImmediatePropagation();
      if (word === "moves") moves();
      else if (word === "pressed") pressed();
      else if (word === "opens") calls("opens");
      else tell(word);
    },
    true,
  );
}

/** What a `#…` names, as a browser finds it: an ID, a link's name, else the page itself for its top. Runs as text too. */
function pageTarget(hash: string): Element | null {
  const written = hash.slice(1);
  let id = written;
  try {
    id = decodeURIComponent(written);
  } catch {
    // As it is written, then.
  }
  const named = () => [...document.querySelectorAll<HTMLAnchorElement>("a[name]")].find((a) => a.name === id) ?? null;
  return document.getElementById(written) ?? document.getElementById(id) ?? named() ?? (/^(top)?$/i.test(id) ? document.documentElement : null);
}

/** Runs in the first script, which has `port`. Leaves it `pageTarget` as `target`. */
export const PAGE_SCROLL = `var target=${pageTarget};(${pageScroll})(function(word){port.postMessage({method:word})},${PAGE_SCROLL_WINDOW},${SMOOTH_FOR},target);`;
