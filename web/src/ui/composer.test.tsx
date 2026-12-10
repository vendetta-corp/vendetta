// The composer while a turn runs: Stop and the mic with nothing typed, then Queue beside Send;
// Send sends at once, an attachment leaves no Queue; idle, Send alone. Where each button sits and the
// working line's look: e2e/composer.spec.ts.
import { expect, test } from "vitest";
import { all, mock, openApp, screen, waitFor, within } from "../test/app";

const field = () => screen.getByRole("textbox", { name: "Message" });
const buttons = () => all(".composer__row button").map((el) => el.getAttribute("aria-label") ?? el.textContent?.trim());
const send = () => within(document.querySelector<HTMLElement>(".composer__row")!).getByRole("button", { name: "Send" });
const queued = () => document.querySelector(".working__queue")?.textContent ?? "";

for (const size of [
  { name: "desktop", width: 1600, height: 1000 },
  { name: "phone", width: 390, height: 844 },
]) {
  test(`a running chat: Stop and the mic, then Queue beside Send, which queues as Ctrl+Enter does (${size.name})`, async () => {
    const { user } = await openApp("#/topic/t1", size);
    await waitFor(() => expect(document.querySelector(".working")).not.toBeNull());
    expect(buttons()).toEqual(["Attach", "Stop", "Record a voice message"]);
    expect(within(document.querySelector<HTMLElement>(".composer")!).queryByRole("button", { name: "Voice" })).toBeNull();
    await user.type(field(), "after this");
    await waitFor(() => expect(buttons()).toEqual(["Attach", "Queue for after this turn", "Send"]));
    const queue = screen.getByRole("button", { name: "Queue for after this turn" });
    expect(queue.getAttribute("title")).toMatch(/Queue for after this turn \((Ctrl|⌘)\+Enter\)/);
    // Send has no hidden menu.
    await user.pointer({ keys: "[MouseRight]", target: send() });
    expect(screen.queryAllByRole("menuitem")).toHaveLength(0);
    await user.click(queue);
    await waitFor(() => expect(field()).toHaveTextContent(/^$/));
    await waitFor(() => expect(queued()).toContain("1 queued"));
    expect(buttons()).toEqual(["Attach", "Stop", "Record a voice message"]);
    await user.type(field(), "and this");
    await user.keyboard("{Control>}{Enter}{/Control}");
    await waitFor(() => expect(queued()).toContain("2 queued"));
    if (size.name === "desktop") {
      await user.type(field(), "by its key");
      await waitFor(() => expect(document.querySelector(".composer__row .composer__hints--queue .key-hint")?.textContent).toMatch(/^(Ctrl|⌘)\+Enter$/));
    }
  });

  test(`a running chat's Send sends at once; with an attachment there is no Queue (${size.name})`, async () => {
    const { user } = await openApp("#/topic/t1", size);
    await user.type(field(), "now, please");
    await user.click(send());
    await waitFor(() => expect(all(".message--owner").at(-1)).toHaveTextContent("now, please"));
    await waitFor(() => expect(buttons()).toEqual(["Attach", "Stop", "Record a voice message"]));
    const library = document.querySelector<HTMLInputElement>("input[type=file][accept='image/*,video/*']:not([capture])")!;
    // happy-dom decodes no photo; a video attaches as one does.
    await user.upload(library, new File([new Uint8Array(4096).fill(1)], "clip.mp4", { type: "video/mp4" }));
    await waitFor(() => expect(all(".tray__item")).toHaveLength(1));
    expect(buttons()).toEqual(["Attach", "Send"]);
  });

  test(`without transcription, a running chat's empty composer has Stop alone (${size.name})`, async () => {
    await openApp("#/topic/t1", { ...size, before: () => mock("/features?transcription=false") });
    await waitFor(() => expect(buttons()).toEqual(["Attach", "Stop"]));
  });

  test(`an idle chat: the Voice chip, then Send alone, with no menu (${size.name})`, async () => {
    const { user } = await openApp("#/topic/t4", size);
    expect(within(document.querySelector<HTMLElement>(".composer")!).getByRole("button", { name: "Voice" })).toBeInTheDocument();
    expect(buttons()).toEqual(["Attach", "Record a voice message"]);
    await user.type(field(), "hello");
    await waitFor(() => expect(buttons()).toEqual(["Attach", "Send"]));
    await user.pointer({ keys: "[MouseRight]", target: send() });
    expect(screen.queryAllByRole("menuitem")).toHaveLength(0);
  });
}

test("a mouse's attach menu has no camera entry", async () => {
  const { user } = await openApp("#/topic/t4");
  await user.click(screen.getByRole("button", { name: "Attach" }));
  await waitFor(() => expect(screen.getAllByRole("menuitem").map((el) => el.textContent)).toEqual(["Photos", "File"]));
});
