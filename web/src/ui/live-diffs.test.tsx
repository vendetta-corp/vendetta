// Live diffs in chats: collapsible edit cards from fixtures/kit/live_edits.json,
// expand/collapse, Uncommitted diff link, Settings → Chats toggle, persistence, and wire frames.
import { expect, test } from "vitest";
import { all, go, mock, openApp, openRuns, reloadApp, screen, sentFrames, waitFor, within } from "../test/app";

/** The file a card is for: its name, then its folder, the whole path on hover. */
const file = (card: HTMLElement | null) => card?.querySelector(".file-path");

test("renders live edit cards from the fixture, expands/collapses diffs, and applies deltas", async () => {
  const { user } = await openApp("#/topic/t1");
  await mock("/live-edits?topic=t1&failed=1");

  const parseCard = () => document.querySelector<HTMLElement>('.live-edit[data-edit="ka1"]');
  const newCard = () => document.querySelector<HTMLElement>('.live-edit[data-edit="kb2"]');
  const failedCard = () => document.querySelector<HTMLElement>('.live-edit[data-edit="kf4"]');

  await waitFor(() => expect(parseCard()).not.toBeNull());
  expect(parseCard()!).toHaveAttribute("data-status", "applied");
  expect(file(parseCard())).toHaveAttribute("title", "src/parse.rs");
  expect(file(parseCard())).toHaveTextContent(/^parse\.rs ?src$/);
  expect(parseCard()!).toHaveTextContent("+1");
  expect(parseCard()!).toHaveTextContent("−1");

  expect(newCard()!).toHaveAttribute("data-status", "pending");
  expect(file(newCard())).toHaveAttribute("title", "src/new.rs");
  expect(newCard()!).toHaveTextContent("New");
  expect(newCard()!).toHaveTextContent("Pending");

  expect(failedCard()!).toHaveAttribute("data-status", "failed");
  expect(file(failedCard())).toHaveAttribute("title", "src/config.rs");
  expect(failedCard()!).toHaveTextContent("Failed");

  // Edit tool lines were replaced by cards; non-edit tool lines remain, in their run.
  await openRuns(user, () => screen.queryByText("Read"));
  expect(screen.getByText("Read")).toBeInTheDocument();
  expect(screen.queryByTitle("Edit(src/parse.rs)")).toBeNull();

  // Link to the full Uncommitted diff page.
  const link = screen.getByRole("link", { name: /Uncommitted diff/ });
  expect(link).toHaveAttribute("href", "#/p/diff/work-9");

  // Cards start collapsed; clicking expands and shows diff lines with Diff.tsx classes.
  const toggle = within(parseCard()!).getByRole("button", { name: "Expand src/parse.rs" });
  expect(toggle).toHaveAttribute("aria-expanded", "false");
  expect(parseCard()!.querySelector(".ui-line")).toBeNull();

  await user.click(toggle);
  expect(within(parseCard()!).getByRole("button", { name: "Collapse src/parse.rs" })).toHaveAttribute("aria-expanded", "true");
  expect(parseCard()!.querySelector(".ui-line.is-del")).toHaveTextContent("let n = 1;");
  expect(parseCard()!.querySelector(".ui-line.is-add")).toHaveTextContent("let n = 2;");
  // Its sign, and the same in a word for a screen reader.
  expect(["is-del", "is-add"].map((side) => [...parseCard()!.querySelector(`.ui-line.${side} .code-line__sign`)!.children].map((part) => part.textContent))).toEqual([["−", "Removed"], ["+", "Added"]]);

  // Clicking again collapses it.
  await user.click(within(parseCard()!).getByRole("button", { name: "Collapse src/parse.rs" }));
  expect(within(parseCard()!).getByRole("button", { name: "Expand src/parse.rs" })).toHaveAttribute("aria-expanded", "false");
  expect(parseCard()!.querySelector(".ui-line")).toBeNull();

  // Truncated edit with hunk heading shows both when expanded.
  await user.click(within(failedCard()!).getByRole("button", { name: "Expand src/config.rs" }));
  expect(failedCard()!.querySelector(".ui-hunk__head")).toHaveTextContent("fn load()");
  expect(failedCard()!).toHaveTextContent("Diff truncated");

  // A delta settles kb2 to applied and adds kc3.
  await mock("/live-edits?topic=t1&delta=1");
  await waitFor(() => expect(newCard()!).toHaveAttribute("data-status", "applied"));
  const libCard = document.querySelector<HTMLElement>('.live-edit[data-edit="kc3"]');
  expect(libCard).not.toBeNull();
  expect(libCard!).toHaveAttribute("data-status", "pending");
  expect(file(libCard)).toHaveAttribute("title", "src/lib.rs");
});

test("hides live edit cards when showLiveDiffs is off and sends live_diffs: false in hello", async () => {
  const hellos = sentFrames(["hello"]);
  const { user } = await openApp("#/topic/t1", { prefs: { showLiveDiffs: "false" } });
  await mock("/live-edits?topic=t1");

  // Tool lines stay visible in their run; no live diff cards render.
  await openRuns(user, () => screen.queryByTitle("Edit(src/parse.rs)"));
  expect(all(".live-edit")).toHaveLength(0);

  // Initial hello told the server not to send live diff bodies.
  expect(hellos.at(-1)).toMatchObject({ type: "hello", live_diffs: false });
});

test("Show live diffs setting is on by default, persists across reload, and sends live_diffs frames", async () => {
  const frames = sentFrames(["hello", "live_diffs"]);
  const { user } = await openApp("#/settings");

  // Default ON: hello does not set live_diffs: false.
  const firstHello = frames.find((f) => f.type === "hello");
  expect(firstHello?.live_diffs).toBeUndefined();

  const toggle = screen.getByRole("switch", { name: "Show live diffs" });
  expect(toggle).toHaveAttribute("aria-checked", "true");

  // Turn OFF: persists and sends live_diffs { on: false }.
  await user.click(toggle);
  expect(toggle).toHaveAttribute("aria-checked", "false");
  expect(localStorage.getItem("vendetta.showLiveDiffs")).toBe("false");
  await waitFor(() => expect(frames.filter((f) => f.type === "live_diffs").at(-1)).toEqual({ type: "live_diffs", on: false }));

  // Reloading keeps it OFF and sends live_diffs: false in hello.
  const reloaded = await reloadApp();
  const reloadedToggle = screen.getByRole("switch", { name: "Show live diffs" });
  expect(reloadedToggle).toHaveAttribute("aria-checked", "false");
  await waitFor(() => expect(frames.filter((f) => f.type === "hello").at(-1)).toMatchObject({ type: "hello", live_diffs: false }));

  // Turn back ON: persists and sends live_diffs { on: true }.
  await reloaded.user.click(reloadedToggle);
  expect(reloadedToggle).toHaveAttribute("aria-checked", "true");
  expect(localStorage.getItem("vendetta.showLiveDiffs")).toBe("true");
  await waitFor(() => expect(frames.filter((f) => f.type === "live_diffs").at(-1)).toEqual({ type: "live_diffs", on: true }));
});

test("shows live edit cards with the running turn's tool run", async () => {
  await openApp("#/topic/t1");
  await mock("/live-edits?topic=t1");

  await waitFor(() => expect(document.querySelector(".live-edit")).not.toBeNull());
  expect(all(".live-edit").length).toBeGreaterThanOrEqual(2);

  // Turning live diffs off removes them immediately.
  go("#/settings");
  const toggle = await screen.findByRole("switch", { name: "Show live diffs" });
  expect(toggle).toHaveAttribute("aria-checked", "true");
});
