// A running agent's model and effort from its Usage & Context: switched where its
// provider takes that live, queued behind a running turn, refused with the reason.
import { expect, test } from "vitest";
import { all, mock, openApp, screen, waitFor, within } from "../test/app";

/** Opens a chat's Usage & Context, and gives its Model region and the page's user. */
async function usage(topic: string, title: string) {
  const { user, store } = await openApp(`#/topic/${topic}`);
  await user.click(within(screen.getByRole("main", { name: title })).getByRole("button", { name: "More" }));
  await user.click(await screen.findByRole("menuitem", { name: "Usage & Context" }));
  const dialog = await screen.findByRole("dialog", { name: title });
  await within(dialog).findByRole("region", { name: "Model" });
  // The figures come once the agent's records are read, and the switches once the providers' choices are.
  await waitFor(() => expect(screen.getByRole("dialog", { name: title }).querySelector(".usage__model-name")).not.toBeNull());
  await waitFor(() => expect((store as unknown as { launchOptions?: unknown }).launchOptions).toBeDefined());
  return { user, model: () => within(screen.getByRole("dialog", { name: title })).getByRole("region", { name: "Model" }) };
}

const sent = async () => JSON.parse(await mock("/agent-choices"));
const toast = () => document.querySelector(".toast");

test("an idle Claude agent switches model, then a typed one, each shown at once", async () => {
  const { user, model } = await usage("master", "Master");
  const switchModel = () => within(model()).getByRole("combobox", { name: "Switch model" });
  expect(switchModel()).toHaveValue("");
  // Each model by its name; the switch takes its id.
  expect(all("option", switchModel()).map((o) => o.textContent)).toEqual(["Change…", "Opus 5.5", "Fable 5.2", "Sonnet 5.5", "Haiku 5.5", "Fable 5.2 (1M context)", "Other…"]);
  await user.selectOptions(switchModel(), "Sonnet 5.5");
  await waitFor(() => expect(toast()).toHaveTextContent(/^Now on Sonnet 5\.5$/));
  await waitFor(() => expect(model().querySelector(".usage__model-name")).toHaveTextContent(/^Sonnet 5\.5$/));
  // Any other model, typed: one word, sent on Enter.
  await user.selectOptions(switchModel(), "Other…");
  const typed = await within(model()).findByRole("textbox", { name: "Model name" });
  await user.type(typed, "two words");
  expect(within(model()).getByText("A model name is one word.")).toBeInTheDocument();
  expect(within(model()).getByRole("button", { name: "Switch" })).toBeDisabled();
  await user.clear(typed);
  await user.type(typed, "claude-haiku-4-5{Enter}");
  await waitFor(() => expect(toast()).toHaveTextContent(/^Now on claude-haiku-4-5$/));
  await waitFor(() => expect(model().querySelector(".usage__model-name")).toHaveTextContent(/^claude-haiku-4-5$/));
  expect(within(model()).queryByRole("textbox", { name: "Model name" })).toBeNull();
  expect(await sent()).toEqual([
    { topic: "master", model: "claude-sonnet-5-5" },
    { topic: "master", model: "claude-haiku-4-5" },
  ]);
});

test("a running Claude agent's effort waits for its turn", async () => {
  const { user, model } = await usage("t1", "Web client parity");
  const effort = within(model()).getByRole("combobox", { name: "Switch effort" });
  expect(effort).toHaveValue("xhigh");
  await user.selectOptions(effort, "low");
  await waitFor(() => expect(toast()).toHaveTextContent(/^Switches to low effort when this turn ends$/));
  await waitFor(() => expect(model().querySelector(".usage__effort")).toHaveTextContent(/^low effort$/));
  expect(await sent()).toEqual([{ topic: "t1", effort: "low" }]);
});

test("an agent waiting on an approval is refused, and a provider that cannot switch offers nothing", async () => {
  const { user, model } = await usage("t3", "Release notes");
  await user.selectOptions(within(model()).getByRole("combobox", { name: "Switch effort" }), "low");
  await waitFor(() => expect(toast()).toHaveTextContent(/^A provider approval requires human interaction in the agent terminal\.$/));
  await waitFor(() => expect(model().querySelector(".usage__effort")).toHaveTextContent(/^medium effort$/));
  expect(await sent()).toEqual([]);
  const codex = await usage("t2", "Fix the HUD resize");
  await waitFor(() => expect(codex.model().querySelector(".usage__model-name")).toHaveTextContent(/^GPT-5\.5 Codex$/));
  expect(within(codex.model()).queryByRole("combobox")).toBeNull();
});
