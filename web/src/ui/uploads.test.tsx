// The owner's videos upload in pieces before their message (docs/app-protocol.md "Uploads"):
// a dropped connection resumes from what Vendetta holds, a refusal tries once more then fails
// with why, a stopped upload goes on from where it stopped, several videos go in one message.
// A video that plays from Vendetta's copy and a large file's download: e2e/uploads.spec.ts.
import { readFileSync } from "node:fs";
import { expect, test } from "vitest";
import { all, mock, openApp, screen, waitFor, within } from "../test/app";

const clip = readFileSync("mock/fixtures/clip.mp4");
type Log = { starts: { upload: string; kind: string; size: number }[]; chunks: { upload: string; offset: number }[]; cancels: string[]; held: Record<string, { received: number; complete: boolean }> };
const uploads = async (query = ""): Promise<Log> => JSON.parse(await mock(`/uploads${query ? `?${query}` : ""}`));
const library = () => document.querySelector<HTMLInputElement>("input[type=file][accept='image/*,video/*']:not([capture])")!;
const mine = () => all(".message--owner").at(-1)!;
const kept = () => all('.video-tile[data-blob^="m-"]', mine());
const progress = () => Number(within(mine()).getByRole("progressbar", { name: "Uploading" }).getAttribute("aria-valuenow"));
const video = (name = "clip.mp4") => new File([clip], name, { type: "video/mp4" });

async function attachClip(user: Awaited<ReturnType<typeof openApp>>["user"]) {
  await user.upload(library(), video());
  await waitFor(() => expect(all(".tray__item")[0]).toHaveTextContent("clip.mp4"));
  await user.click(screen.getByRole("button", { name: "Send" }));
}

/** Nothing was sent again from the start: the first piece went once. */
function inOrder(log: Log, upload: string) {
  expect(log.chunks.filter((c) => c.upload === upload && c.offset === 0)).toHaveLength(1);
  expect(log.held[upload]?.complete ?? true).toBe(true);
}

test("an upload whose connection drops resumes from what Vendetta holds", async () => {
  const { user } = await openApp("#/topic/t5", { delays: { upload_chunk: 200 }, before: () => uploads("chunk=8192") });
  await attachClip(user);
  await waitFor(() => expect(progress()).toBeGreaterThan(20), { timeout: 10_000 });
  // The next piece closes the connection unread.
  await mock("/drop?request=upload_chunk");
  await waitFor(() => expect(kept()).toHaveLength(1), { timeout: 20_000 });
  const log = await uploads();
  const id = log.starts[0].upload;
  expect(log.starts.filter((s) => s.upload === id).length).toBeGreaterThanOrEqual(2);
  inOrder(log, id);
  await waitFor(() => expect(within(mine()).getByLabelText("Delivered")).toBeInTheDocument());
}, 30_000);

test("an upload Vendetta refuses tries once more from the start, then fails with why and goes with Send again", async () => {
  const { user } = await openApp("#/topic/t5", { before: () => uploads("refuse=This video is not H.264") });
  await attachClip(user);
  const failed = () => mine().querySelector<HTMLElement>(".failed-mark");
  await waitFor(() => expect(failed()).toHaveTextContent("This video is not H.264"));
  expect((await uploads()).starts).toHaveLength(2);
  await uploads("clear");
  await user.click(failed()!);
  await waitFor(() => expect(kept()).toHaveLength(1), { timeout: 15_000 });
  expect(all(".message--owner .failed-mark")).toHaveLength(0);
}, 30_000);

test("a stopped upload waits unsent, and Send again goes on from where it stopped", async () => {
  const { user } = await openApp("#/topic/t5", { delays: { upload_chunk: 300 }, before: () => uploads("chunk=8192") });
  await attachClip(user);
  await waitFor(() => expect(progress()).toBeGreaterThan(10), { timeout: 10_000 });
  await user.click(within(mine()).getByRole("button", { name: "Stop upload" }));
  const failed = () => mine().querySelector<HTMLElement>(".failed-mark");
  await waitFor(() => expect(failed()).toHaveTextContent("Upload stopped"));
  const before = await uploads();
  const id = before.starts[0].upload;
  expect(before.held[id].received).toBeGreaterThan(0);
  await mock("/delay?request=upload_chunk&ms=0");
  await user.click(failed()!);
  await waitFor(() => expect(kept()).toHaveLength(1), { timeout: 15_000 });
  const after = await uploads();
  expect(after.starts.filter((s) => s.upload === id)).toHaveLength(2);
  inOrder(after, id);
}, 30_000);

test("seven videos go in one message, each uploaded before it, then let go", async () => {
  const { user } = await openApp("#/topic/t5");
  await user.upload(library(), Array.from({ length: 7 }, (_, i) => video(`clip${i}.mp4`)));
  await waitFor(() => expect(all(".tray__item")).toHaveLength(7));
  await user.click(screen.getByRole("button", { name: "Send" }));
  await waitFor(() => expect(kept()).toHaveLength(7), { timeout: 30_000 });
  const log = await uploads();
  expect(log.starts).toHaveLength(7);
  expect(log.starts[0]).toMatchObject({ kind: "video", size: clip.length });
  await waitFor(async () => expect((await uploads()).cancels).toHaveLength(7));
}, 40_000);
