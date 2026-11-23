// A running agent's model and effort from its Usage & Context: switched where its
// provider takes that live, queued behind a running turn, refused with the reason.
import { type Page, expect } from "@playwright/test";
import { MOCK, open, test } from "./helpers";

async function usage(page: Page, topic: string, title: string) {
  await open(page, `#/topic/${topic}`);
  await page.getByRole("main", { name: title }).getByRole("button", { name: "More", exact: true }).click();
  await page.getByRole("menuitem", { name: "Usage & Context" }).click();
  const dialog = page.getByRole("dialog", { name: title });
  await expect(dialog.getByRole("region", { name: "Model" })).toBeVisible();
  return dialog.getByRole("region", { name: "Model" });
}

const sent = async () => (await fetch(`${MOCK}/agent-choices`)).json();

test("an idle Claude agent switches model, then a typed one, each shown at once", async ({ page }) => {
  const model = await usage(page, "master", "Master");
  const switchModel = model.getByRole("combobox", { name: "Switch model" });
  await expect(switchModel).toHaveValue("");
  await expect(switchModel.locator("option").first()).toHaveText("Change…");
  // Each model by its name; the switch takes its id.
  await expect(switchModel.locator("option")).toHaveText(["Change…", "Opus 5.5", "Fable 5.2", "Sonnet 5.5", "Haiku 5.5", "Fable 5.2 (1M context)", "Other…"]);
  await switchModel.selectOption({ label: "Sonnet 5.5" });
  await expect(page.locator(".toast")).toHaveText("Now on Sonnet 5.5");
  await expect(model.locator(".usage__model-name")).toHaveText("Sonnet 5.5");
  if (process.env.COMPOSER_SHOTS) await page.screenshot({ path: `${process.env.COMPOSER_SHOTS}/agent-choice.png` });
  // Any other model, typed: one word, sent on Enter.
  await switchModel.selectOption({ label: "Other…" });
  const typed = model.getByRole("textbox", { name: "Model name" });
  await typed.fill("two words");
  await expect(model.getByText("A model name is one word.")).toBeVisible();
  await expect(model.getByRole("button", { name: "Switch" })).toBeDisabled();
  await typed.fill("claude-haiku-4-5");
  await typed.press("Enter");
  await expect(page.locator(".toast")).toHaveText("Now on claude-haiku-4-5");
  await expect(model.locator(".usage__model-name")).toHaveText("claude-haiku-4-5");
  await expect(typed).toHaveCount(0);
  expect(await sent()).toEqual([
    { topic: "master", model: "claude-sonnet-5-5" },
    { topic: "master", model: "claude-haiku-4-5" },
  ]);
});

test("a running Claude agent's effort waits for its turn", async ({ page }) => {
  const model = await usage(page, "t1", "Web client parity");
  const effort = model.getByRole("combobox", { name: "Switch effort" });
  await expect(effort).toHaveValue("xhigh");
  await effort.selectOption("low");
  await expect(page.locator(".toast")).toHaveText("Switches to low effort when this turn ends");
  await expect(model.locator(".usage__effort")).toHaveText("low effort");
  expect(await sent()).toEqual([{ topic: "t1", effort: "low" }]);
});

test("an agent waiting on an approval is refused, and a provider that cannot switch offers nothing", async ({ page }) => {
  const model = await usage(page, "t3", "Release notes");
  await model.getByRole("combobox", { name: "Switch effort" }).selectOption("low");
  await expect(page.locator(".toast")).toHaveText("A provider approval requires human interaction in the agent terminal.");
  await expect(model.locator(".usage__effort")).toHaveText("medium effort");
  expect(await sent()).toEqual([]);
  await page.keyboard.press("Escape");
  const codex = await usage(page, "t2", "Fix the HUD resize");
  await expect(codex.locator(".usage__model-name")).toHaveText("GPT-5.5 Codex");
  await expect(codex.getByRole("combobox")).toHaveCount(0);
});
