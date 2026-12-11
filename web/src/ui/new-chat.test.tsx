// The new chat screen: a big composer, its project and ephemeral at the top, chips for
// what the agent runs on, Send to start it, and To Master. Where its buttons sit, a voice
// note, and a pasted photo: e2e/new-chat.spec.ts.
import { describe, expect, test } from "vitest";
import { type Opened, all, launched, mock, newChatScreen, openApp, poll, recordId, screen, waitFor, within } from "../test/app";

const chat = () => newChatScreen();

async function newChat(user: Opened["user"], phone: boolean) {
  const scope = document.querySelector<HTMLElement>(phone ? ".dock" : ".sidebar__head")!;
  await user.click(within(scope).getByRole("button", { name: "New agent" }));
  await screen.findByRole("dialog", { name: "New chat" });
}

for (const size of [
  { name: "phone", width: 390, height: 844 },
  { name: "desktop", width: 1600, height: 1000 },
]) {
  describe(size.name, () => {
    const phone = size.name === "phone";

    test(`starts an ephemeral agent in the chosen project with the text as its first message (${size.name})`, async () => {
      const { user } = await openApp("#/", { width: size.width, height: size.height });
      await newChat(user, phone);
      const field = chat().getByRole("textbox", { name: "First message" });
      // Focused, ready to type.
      await waitFor(() => expect(field).toHaveFocus());
      // Nothing typed: the mic, as in a chat's composer, and To Master beside it, waiting for text.
      expect(chat().queryByRole("button", { name: /^Start in / })).toBeNull();
      expect(chat().getByRole("button", { name: "Record a voice message" })).toBeInTheDocument();
      expect(chat().getByRole("button", { name: "To Master" })).toBeDisabled();
      // The project dropdown: Chats, first in its list; another is picked from it.
      await waitFor(() => expect(chat().getByRole("button", { name: /^Project: / })).toHaveAccessibleName("Project: Chats"));
      await user.click(chat().getByRole("button", { name: /^Project: / }));
      await waitFor(() => expect(chat().getAllByRole("option")[0]).toHaveAccessibleName(/^Chats/));
      expect(chat().getAllByRole("option")[0]).toHaveTextContent("A new folder for each chat");
      await user.type(chat().getByRole("textbox", { name: "Find a project" }), "dot");
      await user.click(chat().getByRole("option", { name: /^dot/ }));
      await waitFor(() => expect(chat().getByRole("button", { name: /^Project: / })).toHaveAccessibleName("Project: dot"));
      // Ephemeral: tinted, and the screen says when it goes.
      const timer = chat().getByRole("button", { name: "Ephemeral" });
      expect(timer).toHaveAttribute("aria-pressed", "false");
      await user.click(timer);
      expect(timer).toHaveAttribute("aria-pressed", "true");
      expect(chat().getByRole("status")).toHaveTextContent(/^Deletes after 30 min idle$/);
      await user.click(field);
      await user.paste("Summarize the ");
      await user.keyboard("{Control>}b{/Control}");
      await user.paste("open");
      await user.keyboard("{Control>}b{/Control}");
      await user.paste(" issues");
      await waitFor(() => expect(chat().getByRole("button", { name: "To Master" })).toBeEnabled());
      // The chips show what it runs on.
      expect(within(chat().getByRole("group", { name: "Agent" })).getAllByRole("button").map((b) => b.textContent)).toEqual([expect.stringMatching(/Claude/), expect.stringMatching(/Claude · This worker/), expect.stringMatching(/Default model · default effort/), expect.stringMatching(/Agent/)]);
      await user.click(chat().getByRole("button", { name: "Start in dot" }));
      await waitFor(() => expect(screen.queryByRole("dialog", { name: "New chat" })).toBeNull());
      // happy-dom has no bold editing command: whether Ctrl+B made it bold is the browser's (e2e/rich-composer).
      await poll(launched, (l) => expect(l).toEqual([expect.objectContaining({ project_id: recordId("dot"), ephemeral: true, login: { provider: "claude", source: "own" }, prompt: expect.stringMatching(/^Summarize the (\*\*open\*\*|open) issues$/) })]));
      // Its chat opens with the timer mark.
      const main = await screen.findByRole("main", { name: /New / }, { timeout: 10_000 });
      await waitFor(() => expect(within(main.querySelector<HTMLElement>(".chat__head")!).getByRole("img", { name: "Ephemeral" })).toBeInTheDocument(), { timeout: 10_000 });
    });

    test(`To Master sends the text to the Master's chat and opens it (${size.name})`, async () => {
      // An older, exited Master chat listed first: the text goes to the current one.
      const { user } = await openApp("#/", { width: size.width, height: size.height, before: () => mock("/old-master") });
      await newChat(user, phone);
      await user.click(chat().getByRole("textbox", { name: "First message" }));
      await user.paste("Remind me what is due this week");
      await user.click(chat().getByRole("button", { name: "To Master" }));
      await waitFor(() => expect(screen.queryByRole("dialog", { name: "New chat" })).toBeNull());
      const master = await screen.findByRole("main", { name: "Master" });
      await waitFor(() => expect(all(".bubble--owner", master).at(-1)).toHaveTextContent(/^Remind me what is due this week$/));
      expect(await launched()).toEqual([]);
      await waitFor(() => expect(location.hash).toBe("#/topic/master"));
    });
  });
}

test("opened from a project, it starts there; a manager takes the text as its request; Cancel keeps the draft", async () => {
  const { user } = await openApp("#/project/homelab");
  const here = () => within(screen.getByRole("main", { name: "homelab" })).getAllByRole("button", { name: "New agent" })[0];
  await user.click(await waitFor(here));
  await waitFor(() => expect(chat().getByRole("button", { name: /^Project: / })).toHaveAccessibleName("Project: homelab"));
  await user.click(chat().getByRole("textbox", { name: "First message" }));
  await user.paste("Upgrade the cluster");
  await user.click(chat().getByRole("button", { name: "Cancel" }));
  await waitFor(() => expect(screen.queryByRole("dialog", { name: "New chat" })).toBeNull());
  await user.click(here());
  await waitFor(() => expect(chat().getByRole("textbox", { name: "First message" })).toHaveTextContent(/^Upgrade the cluster$/));
  await user.click(chat().getByRole("button", { name: "Type: Agent" }));
  await user.click(await screen.findByRole("menuitemradio", { name: /Manager/ }));
  const request = await chat().findByRole("textbox", { name: "Request" });
  // A manager's request starts a manager: To Master is for an agent's message.
  expect(chat().queryByRole("button", { name: "To Master" })).toBeNull();
  // Its model and effort, and its team's, in the existing pickers.
  await user.click(chat().getByRole("button", { name: /^Model and effort/ }));
  const picker = within(await screen.findByRole("dialog", { name: "Model and effort" }));
  expect(picker.getByRole("radiogroup", { name: "Team model" })).toBeInTheDocument();
  await user.click(picker.getByRole("button", { name: "Done" }));
  // Shift+Enter is a new line; Enter starts it, as Enter sends in a chat.
  await user.click(request);
  await user.keyboard("{Shift>}{Enter}{/Shift}");
  await user.paste("today");
  expect(await launched()).toEqual([]);
  await user.keyboard("{Enter}");
  await poll(launched, (l) => expect(l).toEqual([expect.objectContaining({ project_id: recordId("homelab"), manager: true, task: "Upgrade the cluster\ntoday" })]), 15_000);
});
