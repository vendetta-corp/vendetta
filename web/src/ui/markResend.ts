// A marked prompt the agent dropped, sent again whole: its marks, the pictures
// that show them, drawn again from the media as sent, and its spoken clips
// while Muxscope still serves them. Nothing goes if any part is missing.
import { type DraftMark, fromWireMark, isAudioFile, markPictures, numberedDraft } from "../kit/marks";
import type { Message } from "../kit/models";
import type { PreparedPicture } from "../model/marks";
import { store } from "../model/store";
import { blobOf } from "./MarkedReply";
import { markedJpeg } from "./markDrawing";
import { markedPicture } from "./markFrames";

const resending = new Set<string>();
const GONE = "Its marked pictures or recordings are no longer available.";

function gone(): false {
  store.showToast(GONE, true);
  return false;
}

/** A clip's audio: kept in this browser, else as Muxscope serves it. */
async function clipData(id: string): Promise<globalThis.Blob | undefined> {
  if (id.startsWith("local-")) return store.marks.file(id);
  const url = await store.blobUrl(id);
  if (!url) return undefined;
  return fetch(url)
    .then((r) => (r.ok ? r.blob() : undefined))
    .catch(() => undefined);
}

export async function resendMarked(message: Message): Promise<boolean> {
  if (!message.marks?.length || !message.replyTo || resending.has(message.id)) return false;
  resending.add(message.id);
  try {
    const media = (message.marked ?? []).map(blobOf);
    const audio = media.filter(isAudioFile).map((b) => b.id);
    let marks: DraftMark[] = message.marks.map(fromWireMark);
    const pictures: PreparedPicture[] = [];
    for (const picture of markPictures(numberedDraft(marks, audio))) {
      const blob = media.find((b) => b.id === picture.blob);
      const read = blob && (await markedPicture(blob, picture.timeMs));
      if (!read || !("image" in read)) return gone();
      pictures.push({ data: await markedJpeg(read.image, marks.filter((m) => picture.numbers.includes(m.number))), numbers: picture.numbers });
    }
    // Each clip again, kept here until the new send is accepted.
    let replyVoice;
    for (const spoken of message.spoken ?? []) {
      const data = spoken.blob && (await clipData(spoken.blob.id));
      if (!data || !spoken.blob) return gone();
      const clip = await store.marks.keepClip(data, spoken.blob.duration);
      if (spoken.mark === undefined) replyVoice = clip;
      else marks = marks.map((m) => (m.number === spoken.mark ? { ...m, voice: clip } : m));
    }
    return await store.marks.post({ topic: message.topic, replyTo: message.replyTo, text: message.text, marks, marked: message.marked ?? [], ...(replyVoice ? { replyVoice } : {}) }, pictures);
  } finally {
    resending.delete(message.id);
  }
}
