// A line that names a sandbox on another computer, cut to the room it has: the kit decides what gives way
// (crates/kit/src/place_fit.rs), here each letter is measured.
import { Container } from "lucide-react";
import { useLayoutEffect, useMemo, useRef, useState } from "react";
import { type PlacePart, placeFit } from "../../kit/lists";
import { cx } from "./controls";

const BETWEEN = " · ";
/** A sandbox's box and the gap after it (`.place__box`). */
const BOX = 15;

let pen: CanvasRenderingContext2D | null | undefined;
/** Each font's letters, kept once its file is here. */
const measured = new Map<string, Map<string, number>>();

/** An element's font as a canvas takes it, and its letter spacing. The `font` it computes is empty once any part of it
    has no place in the shorthand. */
function fontOf(el: Element): string {
  const { fontStyle, fontWeight, fontSize, fontFamily, letterSpacing } = getComputedStyle(el);
  return `${fontStyle} ${fontWeight} ${fontSize} ${fontFamily}|${Number.parseFloat(letterSpacing) || 0}`;
}

/** How wide each letter of `text` is in `font`, as `fontOf` names it. */
function advances(text: string, font: string, loaded: boolean): Record<string, number> {
  pen ??= document.createElement("canvas").getContext("2d");
  const known = (loaded && measured.get(font)) || new Map<string, number>();
  if (loaded) measured.set(font, known);
  const [face, spacing] = font.split("|");
  if (pen) pen.font = face;
  return Object.fromEntries(
    [...new Set(text)].map((letter) => {
      if (!known.has(letter)) known.set(letter, pen ? pen.measureText(letter).width + Number(spacing) : 0);
      return [letter, known.get(letter)!];
    }),
  );
}

function Parts({ parts }: { parts: readonly PlacePart[] }) {
  return parts.map((part, at) => (
    <span key={part.kind} className={cx("place__part", `is-${part.kind}`)}>
      {at > 0 && <span className="place__dot">{BETWEEN}</span>}
      <span className={cx(part.down && "is-down")}>
        {part.kind === "sandbox" && <Container size={12} className="place__box" aria-label="Sandbox" />}
        {part.name}
        {part.word && ` ${part.word}`}
      </span>
      {part.on && ` on ${part.on}`}
    </span>
  ));
}

/** `title`: a chat's own, over a message box that says the state too. Read aloud it is always whole. */
export function Fitted({ parts, title, className }: { parts: readonly PlacePart[]; title?: boolean; className?: string }) {
  const own = useRef<HTMLSpanElement>(null);
  const all = useRef<HTMLSpanElement>(null);
  const [room, setRoom] = useState<{ width: number; fits: boolean; font: string; loaded: boolean }>();
  useLayoutEffect(() => {
    const el = own.current;
    const whole = all.current;
    if (!el || !whole) return;
    const measure = () => {
      const { width } = el.getBoundingClientRect();
      // Letters set together are a little narrower than one by one: the line itself says whether it fits.
      const fits = whole.scrollWidth <= whole.clientWidth;
      const font = fontOf(el);
      const loaded = document.fonts?.status !== "loading";
      setRoom((was) => (was?.width === width && was.fits === fits && was.font === font && was.loaded === loaded ? was : { width, fits, font, loaded }));
    };
    measure();
    void document.fonts?.ready.then(measure);
    if (typeof ResizeObserver === "undefined") return;
    const watch = new ResizeObserver(measure);
    watch.observe(el);
    return () => watch.disconnect();
  }, [parts]);
  const drawn = useMemo(() => {
    if (!room?.width || room.fits) return parts;
    const letters = `${BETWEEN}… on ${parts.map((part) => part.text).join("")}`;
    return placeFit({ parts, room: room.width, advances: advances(letters, room.font, room.loaded), box: BOX, between: BETWEEN, title });
  }, [parts, room, title]);
  return (
    <span ref={own} className={cx("fitted", className)}>
      <span ref={all} className="fitted__whole">
        <Parts parts={parts} />
      </span>
      <span className="fitted__drawn" aria-hidden>
        <Parts parts={drawn} />
      </span>
    </span>
  );
}

/** A computer's name alone, cut in its middle. */
export function ComputerName({ name }: { name: string }) {
  const parts = useMemo<PlacePart[]>(() => [{ kind: "host", name, text: name }], [name]);
  return <Fitted parts={parts} />;
}
