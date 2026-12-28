// Attachment preparation, limits, object URLs, and the attachment tray.
import { FileText, Film, X } from "lucide-react";
import { useEffect, useState } from "react";
import { type Outgoing, store } from "../../model/store";
import { INLINE_FULL } from "../../model/store/types";
import { during } from "../../model/unfinished";
import { MAX_MESSAGE_UPLOADS, MAX_UPLOAD, overInline, uploads, videoMime } from "../../model/upload";

const MAX_PHOTO = 8 * 1024 * 1024;
export const MAX_ATTACHMENTS = 10;

/** Photos go as JPEG at most 2560 px on the long side, like the iOS app sends them. */
async function preparePhoto(file: File): Promise<Outgoing> {
  const bitmap = await createImageBitmap(file);
  const scale = Math.min(1, 2560 / Math.max(bitmap.width, bitmap.height));
  if (scale === 1 && ["image/jpeg", "image/png", "image/webp"].includes(file.type) && file.size <= MAX_PHOTO) {
    bitmap.close();
    return { kind: "photo", mime: file.type, data: file, fileName: file.name };
  }
  const canvas = document.createElement("canvas");
  canvas.width = Math.round(bitmap.width * scale);
  canvas.height = Math.round(bitmap.height * scale);
  canvas.getContext("2d")!.drawImage(bitmap, 0, 0, canvas.width, canvas.height);
  bitmap.close();
  for (const quality of [0.85, 0.7, 0.55]) {
    const blob = await new Promise<Blob | null>((resolve) => canvas.toBlob(resolve, "image/jpeg", quality));
    if (blob && blob.size <= MAX_PHOTO) return { kind: "photo", mime: "image/jpeg", data: blob, fileName: file.name.replace(/\.\w+$/, "") + ".jpg" };
  }
  throw new Error("This photo is too large to send.");
}

/**
 * Files as they attach: photos made fit to send, MP4 and MOV videos to upload
 * as video, anything else as a file, uploaded first when large. What can't go says why.
 */
export const prepareFiles = (files: File[], have: number): Promise<Outgoing[]> => during("A file is still being made ready to send. Wait a moment.", prepare(files, have));

async function prepare(files: File[], have: number): Promise<Outgoing[]> {
  const out: Outgoing[] = [];
  for (const file of files.slice(0, Math.max(0, MAX_ATTACHMENTS - have))) {
    try {
      const video = videoMime(file);
      if (file.type.startsWith("image/") && file.type !== "image/svg+xml" && file.type !== "image/gif") out.push(await preparePhoto(file));
      else if (file.size > MAX_UPLOAD) store.showToast(`${file.name} is over 256 MB.`, true);
      else if (video) out.push({ kind: "video", mime: video, data: file, fileName: file.name });
      else {
        // Only MP4 and MOV play as video; another kind goes as a file.
        if (file.type.startsWith("video/")) store.showToast(`${file.name} goes as a file: only MP4 and MOV videos play in the chat.`);
        out.push({ kind: "document", mime: file.type || "application/octet-stream", data: file, fileName: file.name });
      }
    } catch (error) {
      store.showToast(error instanceof Error ? error.message : "That file could not be attached.", true);
    }
  }
  if (files.length > MAX_ATTACHMENTS - have) store.showToast("Up to ten attachments at once.", true);
  return out;
}

/** Attachments added to those already there: ten at most, their videos and files over 20 MB 1 GB together, the rest 32 MB. */
export function attachAll(current: Outgoing[], added: Outgoing[]): Outgoing[] {
  let bytes = current.filter(uploads).reduce((sum, a) => sum + a.data.size, 0);
  const inline = [...current];
  const kept = added.filter((a) => {
    if (!uploads(a)) return !overInline([...inline, a]) && inline.push(a) > 0;
    if (bytes + a.data.size > MAX_MESSAGE_UPLOADS) return false;
    bytes += a.data.size;
    return true;
  });
  const over = added.find((a) => !kept.includes(a));
  if (over) store.showToast(uploads(over) ? "A message's videos and files over 20 MB take 1 GB together at most." : INLINE_FULL, true);
  // Picks made ready together may each have had room alone.
  if (current.length + kept.length > MAX_ATTACHMENTS) store.showToast("Up to ten attachments at once.", true);
  return [...current, ...kept].slice(0, MAX_ATTACHMENTS);
}

/** Object URLs for the attachments' photos, by place; "" for the rest. */
export function usePhotoUrls(attachments: Outgoing[]): string[] {
  const [urls, setUrls] = useState<string[]>([]);
  useEffect(() => {
    const made = attachments.map((a) => (a.kind === "photo" ? URL.createObjectURL(a.data) : ""));
    setUrls(made);
    return () => made.forEach((u) => u && URL.revokeObjectURL(u));
  }, [attachments]);
  return urls;
}

/** The attachments about to go; with `onEdit`, a photo opens to be drawn on, cropped, or turned. */
export function AttachmentTray({ attachments, onRemove, onEdit }: { attachments: Outgoing[]; onRemove: (index: number) => void; onEdit?: (index: number) => void }) {
  const urls = usePhotoUrls(attachments);
  return (
    <div className="tray" aria-label="Attachments">
      {attachments.map((a, i) => (
        <div className="tray__item" key={i}>
          {a.kind === "photo" && urls[i] && onEdit ? (
            <button type="button" className="tray__edit" onClick={() => onEdit(i)} aria-label={`Edit ${a.fileName ?? "photo"}`} title="Draw on, crop, or turn">
              <img src={urls[i]} alt="" />
            </button>
          ) : a.kind === "photo" && urls[i] ? (
            <img src={urls[i]} alt="" />
          ) : (
            <span className="tray__file">
              {a.kind === "video" ? <Film size={20} aria-hidden /> : <FileText size={20} aria-hidden />}
              <span>{a.fileName ?? "File"}</span>
            </span>
          )}
          <button type="button" className="tray__remove" onClick={() => onRemove(i)} aria-label={`Remove ${a.fileName ?? "attachment"}`}>
            <X size={12} />
          </button>
        </div>
      ))}
    </div>
  );
}
