// An approval's card: all of its call shows, a part of many lines saying how many it keeps folded, wherever it is answered;
// one that can't show all of its call asks before it is allowed.
import { act, fireEvent, render, screen } from "@testing-library/react";
import { expect, test } from "vitest";
import { all, mock, openApp, poll, sentFrames, waitFor, within } from "../test/app";

/** The card of an approval still open, drawn alone. */
async function card(approval: object) {
  await openApp("#/");
  const [{ ApprovalCard }, { cardOf }] = await Promise.all([import("./ApprovalCard"), import("../kit/approval")]);
  type Props = Parameters<typeof ApprovalCard>[0];
  const message = { id: "1", topic: "t3", buttons: [], approval } as unknown as Props["message"];
  const drawn = render(<ApprovalCard card={cardOf(message.approval)!} message={message} buttons={false} />);
  // Home behind it shows one too.
  return { ...drawn, ...within(drawn.container) };
}
const lines = (count: number, of = "echo") => Array.from({ length: count }, (_, i) => `${of} ${i + 1}`).join("\n");

test("a command shows up to fourteen lines whole; a longer one shows twelve and how many more", async () => {
  const short = await card({ tool: "Bash", code: lines(14) });
  expect(short.getByTestId("approval-code")).toHaveTextContent(/echo 14$/);
  expect(screen.queryByRole("button", { name: /more lines$/ })).toBeNull();
  short.unmount();

  const long = await card({ tool: "Bash", code: lines(17) });
  expect(long.getByTestId("approval-code")).toHaveTextContent(/echo 12$/);
  fireEvent.click(long.getByRole("button", { name: "Show 5 more lines" }));
  expect(long.getByTestId("approval-code")).toHaveTextContent(/echo 17$/);
  fireEvent.click(long.getByRole("button", { name: "Show less" }));
  expect(long.getByTestId("approval-code")).toHaveTextContent(/echo 12$/);
});

test("several lines are numbered, as wide as the last number of them all; one line and arguments are not", async () => {
  const code = async (approval: object, id = "approval-code") => {
    const drawn = await card(approval);
    const pre = drawn.getByTestId(id);
    const says = { numbered: pre.classList.contains("is-numbered"), digits: pre.style.getPropertyValue("--digits"), lines: all(".code-line", pre).length };
    drawn.unmount();
    return says;
  };
  expect(await code({ tool: "Bash", code: lines(3) })).toEqual({ numbered: true, digits: "1", lines: 3 });
  // Twelve of a hundred show.
  expect(await code({ tool: "Bash", code: lines(100) })).toEqual({ numbered: true, digits: "3", lines: 12 });
  expect(await code({ tool: "Bash", code: "echo 1" })).toEqual({ numbered: false, digits: "", lines: 1 });
  expect(await code({ tool: "send_mail", args: "cc: press@example.com\nsubject: Notes" }, "approval-args")).toEqual({ numbered: false, digits: "", lines: 2 });
});

test("a long edit folds the same", async () => {
  const edit = await card({ tool: "Edit", path: "notes.md", old: "", new: lines(20, "line") });
  const shown = () => edit.container.querySelectorAll(".approval-card__diff-line").length;
  const folded = shown();
  expect(folded).toBe(12);
  fireEvent.click(edit.getByRole("button", { name: /^Show \d+ more lines$/ }));
  expect(shown()).toBeGreaterThanOrEqual(20);
});

test("its other arguments show under the rest, folded by themselves", async () => {
  const args = await card({ tool: "send_mail", code: "team@example.com", args: `cc: press@example.com\nbody:\n${lines(20, "  line")}` });
  expect(args.getByTestId("approval-code").compareDocumentPosition(args.getByTestId("approval-args")) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
  expect(args.getByTestId("approval-args").textContent).toMatch(/^cc: press@example\.com\nbody:\n {2}line 1\n/);
  expect(args.getByTestId("approval-args")).toHaveTextContent(/line 10$/);
  fireEvent.click(args.getByRole("button", { name: "Show 10 more lines" }));
  expect(args.getByTestId("approval-args")).toHaveTextContent(/line 20$/);
});

test("what can't show all of its call says so, and only a second press, on a dialog, allows it", async () => {
  const app = await openApp("#/topic/t4");
  const presses = sentFrames(["press"]);
  await mock("/command-approval?topic=t4&call=partial");
  const open = await waitFor(() => screen.getByTestId("approval-card"));
  const { partial } = (await import("../kit/approval")).cardOf({ tool: "Bash", partial: true })!;
  expect(within(open).getByTestId("approval-partial")).toHaveTextContent(partial!.note);
  const allow = () => app.user.click(within(open).getByRole("button", { name: "Allow once" }));
  await allow();
  const dialog = screen.getByRole("dialog", { name: partial!.confirm });
  expect(dialog).toHaveTextContent(partial!.note);
  await app.user.click(within(dialog).getByRole("button", { name: "Cancel" }));
  expect(screen.queryByRole("dialog")).toBeNull();
  expect(presses).toHaveLength(0);
  await allow();
  await app.user.click(within(screen.getByRole("dialog")).getByRole("button", { name: "Allow once" }));
  await poll(() => presses.map((p) => String(p.data)), (data) => expect(data).toEqual([expect.stringMatching(/:allow$/)]));
  expect(screen.queryByRole("dialog")).toBeNull();
});

test("a call that can be answered here has the edge of what waits; one that can't, and one answered, has none", async () => {
  const elsewhere = await card({ tool: "Bash", code: "ls" });
  expect(elsewhere.getByTestId("approval-card")).not.toHaveClass("is-asking");
  elsewhere.unmount();
  const app = await openApp("#/topic/t4");
  await mock("/command-approval?topic=t4");
  const open = await waitFor(() => screen.getByTestId("approval-card"));
  expect(open).toHaveClass("is-asking", "tone-alarm");
  await app.user.click(within(open).getByRole("button", { name: "Deny" }));
  await waitFor(() => expect(screen.queryByTestId("approval-card")).toBeNull());
  for (const settled of await waitFor(() => screen.getAllByTestId("approval-settled"))) expect(settled).not.toHaveClass("is-asking");
});

test("Deny asks nothing first", async () => {
  const app = await openApp("#/topic/t4");
  const presses = sentFrames(["press"]);
  await mock("/command-approval?topic=t4&call=partial");
  const open = await waitFor(() => screen.getByTestId("approval-card"));
  await app.user.click(within(open).getByRole("button", { name: "Deny" }));
  expect(screen.queryByRole("dialog")).toBeNull();
  await poll(() => presses.map((p) => String(p.data)), (data) => expect(data).toEqual([expect.stringMatching(/:deny$/)]));
});

/** Checkout copy's card among `cards`, once its approval stands there. */
const checkout = (cards: string) => waitFor(() => all(cards).find((el) => el.getAttribute("aria-label")?.startsWith("Checkout copy") && within(el).queryByRole("button", { name: "Deny" }))!, {}).then((el) => {
  expect(el).toBeDefined();
  return el;
});

test("Home: a call shows whole, its changed lines too, and is allowed there", async () => {
  await openApp("#/");
  await mock("/command-approval?topic=t4&call=edit");
  await waitFor(async () => expect(within(await checkout(".ask-card")).getByTestId("approval-diff")).toBeInTheDocument());
  const edit = await checkout(".ask-card");
  expect(within(edit).getByTestId("approval-path")).toHaveTextContent("/home/me/notes/config/retries.toml");
  expect(within(edit).getByRole("button", { name: /^Show \d+ more lines$/ })).toBeInTheDocument();
  expect(within(edit).getByRole("button", { name: "Allow once" })).toBeInTheDocument();
});

test("Home: what can't show all of its call opens where it would be allowed", async () => {
  const { user } = await openApp("#/");
  await mock("/command-approval?topic=t4&call=partial");
  await waitFor(() => expect(all(".ask-card").some((el) => within(el).queryByTestId("approval-partial"))).toBe(true));
  const partial = await checkout(".ask-card");
  expect(all(".card__actions button", partial).map((b) => b.textContent)).toEqual(["Open", "Deny"]);
  await user.click(within(partial).getByRole("button", { name: "Open" }));
  await waitFor(() => expect(location.hash).toBe("#/topic/t4"));
});

test("Command mode: nor is it allowed there, by its button, its key or its words", async () => {
  const { store, user } = await openApp("#/");
  const presses = sentFrames(["press"]);
  await mock("/command-approval?topic=t4&call=partial");
  act(() => store.enterCommand());
  await waitFor(() => expect(all("[data-testid='priority-card']").some((el) => within(el).queryByTestId("approval-partial"))).toBe(true));
  const card = await checkout("[data-testid='priority-card']");
  expect(all(".card__actions button", card).map((b) => b.textContent?.trim())).toEqual(["Open", "Deny"]);
  // Another's approval waits too.
  expect(card).toHaveTextContent("Say deny with its name, or open its chat.");
  act(() => {
    store.commandLine!.speechBegan(1);
    expect(store.commandLine!.intercept("allow checkout copy", 1)).toBe(true);
  });
  expect(store.commandLine!.pending).toBeUndefined();
  await user.click(within(card).getByRole("button", { name: "Open" }));
  // Its chat stands beside it: the card closes it again, and still offers no Allow.
  await waitFor(() => expect(within(card).getByRole("button", { name: "Close" })).toBeInTheDocument());
  expect(within(card).queryByRole("button", { name: /^(Open|Allow)/ })).toBeNull();
  fireEvent.keyDown(document.body, { key: "a", code: "KeyA" });
  await user.click(within(card).getByRole("button", { name: /^Deny/ }));
  await poll(() => presses.map((p) => String(p.data)), (data) => expect(data).toEqual([expect.stringMatching(/:deny$/)]));
});

test("Overview: a card whose line doesn't say all of the request only opens its chat", async () => {
  await openApp("#/p/dashboard/overview");
  const answers = (title: string) => all(".dash-card").filter((el) => el.getAttribute("aria-label")?.startsWith(title)).flatMap((el) => all(".dash-card__answers button", el).map((b) => b.textContent));
  const chats = [["t4", "Checkout copy", "edit"], ["t5", "Product photos", "partial"], ["t9", "Pantry sync", "deploy"]];
  for (const [topic, title, call] of chats) {
    await mock(`/command-approval?topic=${topic}&call=${call}`);
    await waitFor(() => expect(answers(title)).toEqual(call === "deploy" ? ["Allow once", "Deny"] : ["Open"]));
  }
});

test("a plan shows whole and formatted, and is approved with one press", async () => {
  const app = await openApp("#/topic/t4");
  const presses = sentFrames(["press"]);
  await mock("/command-approval?topic=t4&call=plan");
  const open = await waitFor(() => screen.getByTestId("approval-card"));
  const plan = within(open).getByTestId("approval-plan");
  expect(within(plan).getByRole("heading", { name: "Move the orders to the new shop" })).toBeInTheDocument();
  expect(within(plan).getByRole("table")).toBeInTheDocument();
  expect(within(plan).getByText("The old mail templates")).toBeInTheDocument();
  expect(within(open).queryByRole("button", { name: /more/i })).toBeNull();
  await app.user.click(within(open).getByRole("button", { name: "Approve" }));
  await poll(() => presses.map((p) => String(p.data)), (data) => expect(data).toEqual([expect.stringMatching(/:approve$/)]));
  expect(presses[0]).not.toHaveProperty("value");
});

test("Reject first asks what should change, which may stay empty, and Back sends nothing", async () => {
  const app = await openApp("#/topic/t4");
  const presses = sentFrames(["press"]);
  await mock("/command-approval?topic=t4&call=plan");
  const open = await waitFor(() => screen.getByTestId("approval-card"));
  const press = (name: string) => app.user.click(within(open).getByRole("button", { name }));
  await press("Reject");
  expect(within(open).queryByRole("button", { name: "Approve" })).toBeNull();
  await press("Back");
  expect(within(open).getByRole("button", { name: "Approve" })).toBeInTheDocument();
  expect(presses).toHaveLength(0);
  await press("Reject");
  await app.user.type(within(open).getByRole("textbox", { name: /What should change/ }), " Smaller steps ");
  await press("Reject");
  await poll(() => presses.map((p) => `${p.data} ${p.value}`), (sent) => expect(sent).toEqual([expect.stringMatching(/:reject Smaller steps$/)]));
});

test("Home: a plan only opens its chat", async () => {
  await openApp("#/");
  await mock("/command-approval?topic=t4&call=plan");
  const home = await waitFor(() => {
    const card = all(".ask-card").find((el) => el.textContent?.includes("Wants you to approve its plan"));
    expect(card).toBeDefined();
    return card!;
  });
  expect(within(home).queryByRole("button", { name: /Approve|Reject|Allow|Deny/ })).toBeNull();
  expect(home).not.toHaveTextContent("Move the orders");
});

test("Always allow stands quietly after Allow and Deny, shows its rules whole, and confirms on a second press", async () => {
  const app = await openApp("#/topic/t4");
  const presses = sentFrames(["press"]);
  await mock("/command-approval?topic=t4&call=always");
  const open = await waitFor(() => screen.getByTestId("approval-card"));
  const buttons = all(".chat-card__actions button", open);
  expect(buttons.map((b) => b.textContent)).toEqual(["Allow once", "Deny", "Always allow"]);
  expect(buttons[2]).toHaveClass("btn--ghost");
  await app.user.click(buttons[2]);
  const dialog = screen.getByRole("dialog", { name: "Always allow this?" });
  expect(dialog).toHaveTextContent("Bash(cargo test) in this project, saved in .claude/settings.local.json");
  await app.user.click(within(dialog).getByRole("button", { name: "Cancel" }));
  expect(screen.queryByRole("dialog")).toBeNull();
  expect(presses).toHaveLength(0);
  await app.user.click(within(open).getByRole("button", { name: "Always allow" }));
  await app.user.click(within(screen.getByRole("dialog")).getByRole("button", { name: "Always allow" }));
  await poll(() => presses.map((p) => String(p.data)), (data) => expect(data).toEqual([expect.stringMatching(/:always$/)]));
  await waitFor(() => expect(screen.queryByTestId("approval-card")).toBeNull());
  expect(screen.queryByRole("dialog")).toBeNull();
});

test("Always allow on a partial card warns that not all of the request is shown beside its rules", async () => {
  const app = await openApp("#/topic/t4");
  const presses = sentFrames(["press"]);
  await mock("/command-approval?topic=t4&call=partial_always");
  const open = await waitFor(() => screen.getByTestId("approval-card"));
  await app.user.click(within(open).getByRole("button", { name: "Always allow" }));
  const dialog = screen.getByRole("dialog", { name: "Always allow a request you can't see all of?" });
  expect(dialog).toHaveTextContent("Not all of this request is shown here.");
  expect(dialog).toHaveTextContent("Bash(psql shop *) in this project, saved in .claude/settings.local.json");
  await app.user.click(within(dialog).getByRole("button", { name: "Always allow" }));
  await poll(() => presses.map((p) => String(p.data)), (data) => expect(data).toEqual([expect.stringMatching(/:always$/)]));
});

test("Deny with deny_words asks for optional words, and sends them as value when given or omits value when empty", async () => {
  const app = await openApp("#/topic/t4");
  const presses = sentFrames(["press"]);
  await mock("/command-approval?topic=t4&call=always");
  const open = await waitFor(() => screen.getByTestId("approval-card"));
  await app.user.click(within(open).getByRole("button", { name: "Deny" }));
  expect(within(open).queryByRole("button", { name: "Allow once" })).toBeNull();
  await app.user.click(within(open).getByRole("button", { name: "Back" }));
  expect(within(open).getByRole("button", { name: "Allow once" })).toBeInTheDocument();
  expect(presses).toHaveLength(0);
  await app.user.click(within(open).getByRole("button", { name: "Deny" }));
  await app.user.type(within(open).getByRole("textbox", { name: /Why/ }), " Run unit tests only ");
  await app.user.click(within(open).getByRole("button", { name: "Deny" }));
  await poll(() => presses.map((p) => `${p.data} ${p.value}`), (sent) => expect(sent).toEqual([expect.stringMatching(/:deny Run unit tests only$/)]));
  await waitFor(() => expect(screen.queryByTestId("approval-card")).toBeNull());

  // Empty words send no value.
  await mock("/command-approval?topic=t4&call=always");
  const second = await waitFor(() => screen.getByTestId("approval-card"));
  await app.user.click(within(second).getByRole("button", { name: "Deny" }));
  await app.user.click(within(second).getByRole("button", { name: "Deny" }));
  await poll(() => presses.slice(1).map((p) => String(p.data)), (data) => expect(data).toEqual([expect.stringMatching(/:deny$/)]));
  expect(presses[1]).not.toHaveProperty("value");
});
