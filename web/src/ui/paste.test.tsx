// Pasted files attach as picking them does, pasted in the field or anywhere in the chat outside
// other inputs and dialogs. A pasted screenshot that reaches the agent, and text pasted with
// images: e2e/paste.spec.ts.
import { expect, test } from "vitest";
import { all, openApp, screen, waitFor } from "../test/app";

/** Dispatches a paste at `target` carrying `files`, as a browser fills it; whether the page let it go on. */
function paste(target: Element, files: File[]) {
  const data = new DataTransfer();
  for (const file of files) data.items.add(file);
  return target.dispatchEvent(new ClipboardEvent("paste", { clipboardData: data, bubbles: true, cancelable: true }));
}
const file = (name: string, type: string, size: number) => new File([new Uint8Array(size)], name, { type });
const field = () => screen.getByRole("textbox", { name: "Message" });

test("a pasted file attaches as a document, a large one too, and one over the limit says so as picking it would", async () => {
  await openApp("#/topic/t4");
  field().focus();
  expect(paste(field(), [file("notes.pdf", "application/pdf", 1000)])).toBe(false);
  await waitFor(() => expect(all(".tray__item")[0]).toHaveTextContent("notes.pdf"));
  paste(field(), [file("big.zip", "application/zip", 21 * 1024 * 1024)]);
  await waitFor(() => expect(all(".tray__item")).toHaveLength(2));
  // Its size is all that counts: a stand-in for 256 MB and a byte more.
  const huge = file("huge.zip", "application/zip", 1);
  Object.defineProperty(huge, "size", { value: 256 * 1024 * 1024 + 1 });
  paste(field(), [huge]);
  await waitFor(() => expect(screen.getByRole("alert")).toHaveTextContent("huge.zip is over 256 MB."));
  expect(all(".tray__item")).toHaveLength(2);
});

test("a file pasted with focus in the conversation attaches; other inputs and dialogs keep their paste", async () => {
  await openApp("#/topic/t4");
  const scroll = document.querySelector(".chat__scroll")!;
  expect(paste(scroll, [file("a.pdf", "application/pdf", 10)])).toBe(false);
  await waitFor(() => expect(all(".tray__item")).toHaveLength(1));
  expect(document.activeElement).toBe(field());
  // The sidebar's search is not the chat's.
  expect(paste(document.querySelector("input[type=search]")!, [file("b.pdf", "application/pdf", 10)])).toBe(true);
  // Nor is a dialog's field, even with the chat behind it.
  const dialog = document.createElement("dialog");
  dialog.innerHTML = "<input id='in-dialog'>";
  document.body.append(dialog);
  dialog.showModal();
  expect(paste(document.body, [file("c.pdf", "application/pdf", 10)])).toBe(true);
  expect(paste(dialog.querySelector("#in-dialog")!, [file("d.pdf", "application/pdf", 10)])).toBe(true);
  dialog.remove();
  expect(all(".tray__item")).toHaveLength(1);
});
