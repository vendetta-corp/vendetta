// A chat's working subagents show live above its composer, whatever its state; each opens a sheet of what it is doing.
import { expect } from "@playwright/test";
import { MOCK, open, test } from "./helpers";

const explore = {
  id: "sa-explore",
  description: "Find where the composer sends voice notes",
  status: "running",
  kind: "Explore",
  model: "claude-haiku-5-5",
  activity: "Reading the composer's send path",
  tools: [
    { name: "Grep", detail: "sendVoice in web/src", done: true },
    { name: "Read", detail: "web/src/ui/Composer.tsx" },
  ],
};
const waiting = { id: "sa-tests", description: "Run the e2e suite", status: "waiting", kind: "general-purpose", model: "claude-sonnet-5-5" };
const pending = { id: "sa-review", description: "Review the diff", status: "pending" };
const late = { id: "sa-late", description: "Check the docs", status: "running" };

async function subagents(topic: string, list: object[], age: Record<string, number> = {}) {
  const response = await fetch(`${MOCK}/subagents?topic=${topic}&subagents=${encodeURIComponent(JSON.stringify(list))}&age=${encodeURIComponent(JSON.stringify(age))}`);
  expect(response.ok).toBe(true);
}

test("an idle chat lists its working subagents, ticking, and each opens its sheet", async ({ page }) => {
  await open(page, "#/topic/t4");
  const strip = page.getByRole("region", { name: "Subagents" });
  await expect(strip).toHaveCount(0);
  await subagents("t4", [explore, waiting], { "sa-explore": 6 * 60_000 + 12_000 });
  await expect(strip.getByRole("heading")).toHaveText("2 subagents working");
  const row = strip.getByRole("button", { name: /Find where the composer sends voice notes/ });
  await expect(row.locator(".subagents__line")).toHaveText("Explore · claude-haiku-5-5 · Read(web/src/ui/Composer.tsx)");
  await expect(row.locator(".subagents__time")).toHaveText(/^6m 1\d+s$/);
  const first = await row.locator(".subagents__time").textContent();
  await expect(row.locator(".subagents__time")).not.toHaveText(first ?? "", { timeout: 3000 });
  await expect(strip.locator(".subagents__dot.is-waiting")).toHaveCount(1);
  if (process.env.SUBAGENT_SHOTS) await page.screenshot({ path: `${process.env.SUBAGENT_SHOTS}/issue25-web-strip.png` });

  await row.click();
  const sheet = page.getByRole("dialog", { name: "Find where the composer sends voice notes" });
  const facts = sheet.getByRole("definition");
  await expect(sheet.getByRole("term")).toHaveText(["Type", "Model", "Status", "Running for", "Started", "Doing now"]);
  await expect(facts.nth(0)).toHaveText("Explore");
  await expect(facts.nth(1)).toHaveText("claude-haiku-5-5");
  await expect(facts.nth(2)).toHaveText("Running");
  await expect(facts.nth(3)).toHaveText(/^6m \d+s$/);
  await expect(facts.nth(5)).toHaveText("Reading the composer's send path");
  const calls = sheet.getByRole("list", { name: "Tool calls" }).getByRole("listitem");
  await expect(calls).toHaveText(["⏺ Grep(sendVoice in web/src)", "⏺ Read(web/src/ui/Composer.tsx)"]);
  await expect(calls.first()).toHaveClass(/is-done/);
  if (process.env.SUBAGENT_SHOTS) await page.screenshot({ path: `${process.env.SUBAGENT_SHOTS}/issue25-web-sheet.png` });

  // It finishes: its sheet closes, and the strip goes with the last one.
  await subagents("t4", [waiting]);
  await expect(sheet).toHaveCount(0);
  await expect(strip.getByRole("heading")).toHaveText("1 subagent working");
  await subagents("t4", []);
  await expect(strip).toHaveCount(0);
});

test("past three, the rest open from +N more", async ({ page }) => {
  await open(page, "#/topic/t4");
  await subagents("t4", [explore, waiting, pending, late]);
  const strip = page.getByRole("region", { name: "Subagents" });
  await expect(strip.locator(".subagents__row")).toHaveCount(3);
  await strip.getByRole("button", { name: "+1 more" }).click();
  const list = page.getByRole("dialog", { name: "4 subagents working" });
  await expect(list.locator(".subagents__task")).toHaveText([explore.description, waiting.description, pending.description, late.description]);
  await list.getByRole("button", { name: /Check the docs/ }).click();
  const sheet = page.getByRole("dialog", { name: "Check the docs" });
  await expect(sheet.getByRole("term")).toHaveText(["Status"]);
  await expect(sheet.getByRole("definition")).toHaveText("Running");
});
