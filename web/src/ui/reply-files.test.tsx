// A file an agent's reply links comes as a document card: a PDF opens in the browser's viewer
// from its bytes, any file downloads.
import { expect, test, vi } from "vitest";
import { mock, openApp, screen, waitFor, within } from "../test/app";

test("a reply's PDF shows as a card that opens and downloads", async () => {
  const { user } = await openApp("#/topic/t4");
  const [, documentId] = JSON.parse(await mock("/file-reply?topic=t4")) as string[];
  const message = await waitFor(() => {
    const found = document.querySelector<HTMLElement>(`[data-message="${documentId}"]`);
    if (!found) throw new Error("no document message yet");
    return found;
  });
  const card = within(message);
  expect(card.getByText("Intro-Meeting-Plan.pdf")).toBeTruthy();
  // The link's text says more than the name: it shows under the card.
  expect(message).toHaveTextContent("Meeting plan");
  expect(card.getByRole("button", { name: "Download Intro-Meeting-Plan.pdf" })).toBeTruthy();
  // Open shows the bytes typed as a PDF in a tab opened inside the press.
  const tab = { location: { href: "" }, close: vi.fn() };
  const opened = vi.spyOn(window, "open").mockReturnValue(tab as unknown as Window);
  try {
    await user.click(card.getByRole("button", { name: "Open Intro-Meeting-Plan.pdf" }));
    expect(opened).toHaveBeenCalledWith("", "_blank");
    await waitFor(() => expect(tab.location.href).toMatch(/^blob:/));
    expect(tab.close).not.toHaveBeenCalled();
  } finally {
    opened.mockRestore();
  }
  expect(screen.queryByText("Unavailable")).toBeNull();
});
