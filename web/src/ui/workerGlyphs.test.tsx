// Every built-in worker icon the kit names (crates/kit names.rs) has a glyph and words here.
import { renderToStaticMarkup } from "react-dom/server";
import { expect, test } from "vitest";
import { builtInIcon, workerIconTitle, workerIcons } from "../kit/workers";
import { WorkerGlyph } from "./common";

test("every built-in worker icon draws a glyph, never itself as text, and has its words", () => {
  for (const icon of workerIcons()) {
    const drawn = renderToStaticMarkup(<WorkerGlyph icon={icon} />);
    expect(drawn, icon).toContain("<svg");
    expect(drawn, icon).not.toContain("worker-glyph__emoji");
    expect(builtInIcon(icon), icon).toBe(true);
    expect(workerIconTitle(icon), icon).not.toBe(icon);
  }
});
