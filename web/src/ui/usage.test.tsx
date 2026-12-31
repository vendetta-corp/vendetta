// The usage plugin's Usage page against the fixture snapshots: nav badge and
// status, one login card per account/provider with window meters, meter-only
// warning tone, Refresh, empty state, and absence of removed sections.
import { describe, expect, test } from "vitest";
import { all, mock, navEntry, openApp, screen, waitFor, within } from "../test/app";

const usageEl = () => screen.getByRole("main", { name: "Usage" });
const usage = () => within(usageEl());

const navItem = () => {
  const found = navEntry("Usage");
  if (!found) throw new Error("no Usage nav item");
  return found;
};

const navStatus = () => {
  const status = navItem().status;
  if (!status) throw new Error("no Usage nav status");
  return status;
};

const usageActions = async () =>
  (JSON.parse(await mock("/ui-actions")) as { plugin: string; node: string }[]).filter((a) => a.plugin === "usage");

const toast = () => {
  const found = document.querySelector<HTMLElement>(".toast");
  if (!found) throw new Error("no toast");
  return found;
};

async function openUsage(width: number, height: number, extra = "") {
  const app = await openApp("#/", { width, height });
  await mock(`/usage?on=1${extra}`);
  window.location.hash = "#/p/usage/usage";
  await waitFor(() => usage().getByRole("region", { name: "Claude · Max 20x" }));
  return app;
}

for (const size of [
  { name: "wide", width: 1600, height: 1000 },
  { name: "narrow", width: 390, height: 844 },
]) {
  describe(size.name, () => {
    const narrow = size.name === "narrow";

    test(`shows one card per subscription with window meters (${size.name})`, async () => {
      await openUsage(size.width, size.height);

      if (!narrow) {
        await waitFor(() => expect(navStatus().text.trim()).toBe("Claude 84%"));
        expect(navStatus().tone).toBe("ask");
      }

      const cards = all(".ui-grid > .ui-section.is-card", usageEl());
      expect(cards).toHaveLength(5);

      const first = usage().getByRole("region", { name: "Claude · Max 20x" });
      expect(first).not.toHaveClass("is-ask");
      expect(first).toHaveTextContent("me@example.com");
      expect(first).toHaveTextContent("Claude Code, omp");
      expect(first).toHaveTextContent("5-hour");
      expect(first).toHaveTextContent("42%");
      expect(first).toHaveTextContent("Weekly");
      expect(first).toHaveTextContent("68%");
      expect(first).toHaveTextContent("Weekly · Opus");
      expect(first).toHaveTextContent("31%");

      const second = usage().getByRole("region", { name: "Claude · Max 5x" });
      expect(second).not.toHaveClass("is-ask");
      expect(second).toHaveTextContent("Claude Code");
      expect(second).toHaveTextContent("5-hour");
      expect(second).toHaveTextContent("84%");
      const warnMeters = all(".ui-meter.is-ask", second);
      expect(warnMeters).toHaveLength(1);
      expect(warnMeters[0]).toHaveTextContent("84%");

      const agy = usage().getByRole("region", { name: "Antigravity" });
      expect(agy.querySelector(".ui-text.is-caption")).toHaveTextContent("me@example.com");
      expect(agy).toHaveTextContent("Gemini Models · 5-hour");
      expect(agy).toHaveTextContent("Claude and GPT models · Weekly");

      const codex = usage().getByRole("region", { name: "Codex · Pro" });
      expect(codex.querySelector(".ui-text.is-caption")).toBeNull();
      expect(codex).toHaveTextContent("22%");
      expect(codex).toHaveTextContent("38%");

      const omp = usage().getByRole("region", { name: "OpenAI" });
      expect(omp).toHaveTextContent("omp");
      expect(omp).toHaveTextContent("Monthly");
      expect(omp).toHaveTextContent("19%");

      expect(usageEl()).toHaveTextContent("As of 08:00");
      expect(usage().queryByRole("toolbar")).toBeNull();
      expect(usage().queryByRole("searchbox")).toBeNull();
    });

    if (!narrow) {
      test("refresh sends ui_action and patches the header, empty variant shows empty notice, and turning off removes nav", async () => {
        const { user } = await openUsage(size.width, size.height);

        await user.click(usage().getByRole("button", { name: "Refresh" }));
        await waitFor(() => expect(toast().textContent?.trim()).toBe("Refreshing"));
        await waitFor(async () => expect((await usageActions()).map((a) => a.node)).toContain("refresh"));
        await waitFor(() => expect(usageEl()).toHaveTextContent("Updated just now"));

        await mock("/usage?variant=empty");
        await waitFor(() => expect(usage().getByText("No usage recorded yet")).toBeInTheDocument());
        await waitFor(() => expect(navItem().status).toBeUndefined());

        await mock("/usage?on=0");
        await waitFor(() => expect(navEntry("Usage")).toBeUndefined());
      });
    }
  });
}
