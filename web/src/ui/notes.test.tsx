// Notes between people in a shared chat (docs/app-protocol.md "Notes between people"),
// against the mock's sharing world (mock/sharing.ts): Ana shares recipes with this
// person, Georgi, and with Cara; "Meal plan" is one of its chats.
import { afterAll, expect, test } from "vitest";
import { all, mock, openApp, screen, waitFor } from "../test/app";

const field = () => screen.getByRole("textbox", { name: "Message" });
const options = () => screen.getByRole("listbox", { name: "Mention" }).querySelectorAll<HTMLElement>("[role=option]");
const WARNING = "Only people see this; the agent won't.";
const note = (text: string) => all(".bubble--note").find((el) => el.textContent?.includes(text));
const shared = { before: () => mock("/sharing?on") };

afterAll(() => mock("/sharing?off"));

test("a shared chat's @ lists its people first; naming one sends a note, which shows as a card between people", async () => {
  const { user } = await openApp("#/topic/ts1", shared);
  // Ana's note from before Vendetta started names this person: headed for them, a step stronger.
  await waitFor(() => expect(note("pick up the lentils")?.querySelector(".note__heading")).toHaveTextContent(/^Ana to you$/));
  expect(note("pick up the lentils")).toHaveClass("is-for-me");
  expect(all(".bubble--owner").filter((el) => el.textContent?.includes("pick up the lentils"))).toHaveLength(0);

  await user.click(field());
  await user.keyboard("@");
  // The chat's people come first, read as people, then what @ lists elsewhere.
  // Until the people are read, an agent of Ana's is first.
  await waitFor(() => expect(options()[0].querySelector(".mention__detail")).toHaveTextContent(/^Person$/));
  expect(options()[0]).toHaveTextContent("Ana");
  expect(options()[1]).toHaveTextContent("Cara");
  expect(options()[2].querySelector(".mention__detail")?.textContent).not.toBe("Person");
  await user.keyboard("ca");
  await waitFor(() => expect(options()[0]).toHaveTextContent("Cara"));
  await user.keyboard("{Enter}");
  await waitFor(() => expect(field().textContent?.trim()).toBe("@Cara"));
  await waitFor(() => expect(screen.getByText(WARNING)).toBeInTheDocument());
  await user.keyboard(" the shopping list is on the page now");
  const send = await screen.findByRole("button", { name: "Send note" });
  expect(send).toBeEnabled();
  await user.click(send);

  await waitFor(() => expect(note("the shopping list is on the page now")?.querySelector(".note__heading")).toHaveTextContent(/^You to Cara$/));
  expect(note("the shopping list is on the page now")).not.toHaveClass("is-for-me");
  // No delivery marks, and nothing went to the agent as a prompt.
  expect(all(".message--note [aria-label]").filter((el) => /^(Sending|Sent|Delivered|Accepted)$/.test(el.getAttribute("aria-label")!))).toHaveLength(0);
  expect(all(".bubble--owner").filter((el) => el.textContent?.includes("the shopping list"))).toHaveLength(0);
  await waitFor(() => expect(field()).toHaveTextContent(/^$/));
  expect(screen.queryByText(WARNING)).toBeNull();
  expect(screen.queryByRole("button", { name: "Send note" })).toBeNull();

  // A live note from Ana arrives the same way.
  await mock(`/sharing/note?topic=ts1&text=${encodeURIComponent("@Georgi dinner is at eight.")}`);
  await waitFor(() => expect(note("dinner is at eight")?.querySelector(".note__heading")).toHaveTextContent(/^Ana to you$/));
  expect(note("dinner is at eight")).toHaveClass("is-for-me");
});

test("a note takes no attachments: the composer says so and holds Send", async () => {
  const { user } = await openApp("#/topic/ts1", shared);
  await user.click(field());
  await user.keyboard("@Ana hi");
  await waitFor(() => expect(screen.getByRole("button", { name: "Send note" })).toBeEnabled());
  await user.upload(document.querySelector<HTMLInputElement>("input[type=file]:not([accept])")!, new File(["rice"], "list.txt", { type: "text/plain" }));
  await waitFor(() => expect(screen.getByText(/Remove the attachments to send it as a note\./)).toBeInTheDocument());
  expect(screen.getByRole("button", { name: "Send note" })).toBeDisabled();
  await user.click(screen.getByRole("button", { name: "Remove list.txt" }));
  await waitFor(() => expect(screen.getByRole("button", { name: "Send note" })).toBeEnabled());
});

test("a chat no one else sees lists no people and shows no warning", async () => {
  const { user } = await openApp("#/topic/t4");
  await user.click(field());
  await user.keyboard("@");
  await waitFor(() => expect(options().length).toBeGreaterThan(0));
  expect(all(".mention__detail").filter((el) => el.textContent === "Person")).toHaveLength(0);
  await user.keyboard("{Escape}");
  await user.keyboard("Ana hi");
  await waitFor(() => expect(screen.getByRole("button", { name: "Send" })).toBeInTheDocument());
  expect(screen.queryByText(WARNING)).toBeNull();
});
