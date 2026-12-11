// A chat's picture: an emoji or an uploaded image shown in place of its initials, in every app.
import { ImagePlus, Trash2 } from "lucide-react";
import { useEffect, useRef, useState } from "react";
import { EMOJI_SECTIONS, PICTURE_BYTES, base64Payload, handSet, lastEmoji, squareCrop } from "../kit/avatar";
import { displayName } from "../kit/chatState";
import { store, useApp } from "../model/store";
import { Avatar, Button, Dialog, cx } from "./common";

type Decoded = { source: CanvasImageSource; width: number; height: number; close: () => void };

async function decodeImage(file: Blob): Promise<Decoded> {
  try {
    const bitmap = await createImageBitmap(file);
    return { source: bitmap, width: bitmap.width, height: bitmap.height, close: () => bitmap.close() };
  } catch {
    // Some formats, such as SVG, decode only as an image element.
    const url = URL.createObjectURL(file);
    const image = new Image();
    image.src = url;
    try {
      await image.decode();
    } catch {
      URL.revokeObjectURL(url);
      throw new Error("That file is not an image this browser can read.");
    }
    if (!image.naturalWidth || !image.naturalHeight) {
      URL.revokeObjectURL(url);
      throw new Error("That image has no size to crop.");
    }
    return { source: image, width: image.naturalWidth, height: image.naturalHeight, close: () => URL.revokeObjectURL(url) };
  }
}

/** An image's centered square, at most 512×512, as base64 JPEG without a `data:` prefix. */
export async function encodePicture(file: Blob): Promise<{ data: string; mime: string }> {
  const image = await decodeImage(file);
  try {
    const { sx, sy, side, size } = squareCrop(image.width, image.height);
    const canvas = document.createElement("canvas");
    canvas.width = size;
    canvas.height = size;
    const context = canvas.getContext("2d");
    if (!context) throw new Error("This browser cannot prepare pictures.");
    // JPEG has no transparency: transparent parts read as white, not black.
    context.fillStyle = "#fff";
    context.fillRect(0, 0, size, size);
    context.imageSmoothingQuality = "high";
    context.drawImage(image.source, sx, sy, side, side, 0, 0, size, size);
    for (const quality of [0.85, 0.7, 0.55]) {
      const encoded = base64Payload(canvas.toDataURL("image/jpeg", quality));
      if (encoded.data.length * 0.75 <= PICTURE_BYTES) return encoded;
    }
    throw new Error("This image is too large for a chat picture.");
  } finally {
    image.close();
  }
}

/** What is being saved: a picked emoji, the field's, an image, or the removal. */
type Busy = { kind: "pick"; emoji: string } | { kind: "field" | "image" | "remove" };

export function ChatPictureDialog({ topic, onClose }: { topic: string; onClose: () => void }) {
  const info = useApp((s) => s.state.topics[topic]);
  const name = useApp((s) => (s.state.topics[topic]?.master ? "Master" : displayName(s.state, topic)));
  const current = info?.avatar;
  const currentEmoji = current && "emoji" in current ? current.emoji : undefined;
  /** Any other emoji, typed or pasted. */
  const [emoji, setEmoji] = useState("");
  const [busy, setBusy] = useState<Busy | null>(null);
  const file = useRef<HTMLInputElement>(null);
  // A deleted chat has no picture to change.
  useEffect(() => {
    if (!info) onClose();
  }, [info, onClose]);
  const usable = !!emoji && emoji !== currentEmoji;

  const save = async (doing: Busy, choice: Parameters<typeof store.setAvatar>[1]) => {
    setBusy(doing);
    const ok = await store.setAvatar(topic, choice);
    setBusy(null);
    if (ok) onClose();
  };
  const upload = async (picked?: File) => {
    if (!picked) return;
    setBusy({ kind: "image" });
    let encoded: { data: string; mime: string };
    try {
      encoded = await encodePicture(picked);
    } catch (error) {
      setBusy(null);
      store.showToast(error instanceof Error ? error.message : "That image could not be read.", true);
      return;
    }
    await save({ kind: "image" }, { image: encoded.data, mime: encoded.mime });
  };
  const use = () => usable && !busy && void save({ kind: "field" }, { emoji });

  return (
    <Dialog
      title="Chat picture"
      onClose={onClose}
      className="dialog--confirm picture"
      footer={
        <>
          <Button onClick={onClose}>Cancel</Button>
          <Button variant="primary" busy={busy?.kind === "field"} disabled={!usable || !!busy} onClick={use}>
            Use emoji
          </Button>
        </>
      }
    >
      <div className="picture__preview">
        <Avatar name={name} master={info?.master} avatar={emoji ? { emoji } : current} size={96} />
        <p className="muted small">Every app shows it for {name}.</p>
      </div>
      <div className="picture__choices" role="group" aria-label="Emoji">
        {EMOJI_SECTIONS.map((section) => (
          <section key={section.title} className="picture__section" aria-label={section.title}>
            <h3 className="picture__heading">{section.title}</h3>
            <div className="picture__grid">
              {section.emoji.map((choice) => {
                const saving = busy?.kind === "pick" && busy.emoji === choice;
                return (
                  <button
                    type="button"
                    key={choice}
                    className={cx("picture__pick", choice === currentEmoji && "is-on", saving && "is-busy")}
                    aria-pressed={choice === currentEmoji}
                    aria-busy={saving || undefined}
                    disabled={!!busy}
                    // A pick is the picture at once.
                    onClick={() => void save({ kind: "pick", emoji: choice }, { emoji: choice })}
                  >
                    {choice}
                  </button>
                );
              })}
            </div>
          </section>
        ))}
      </div>
      <label className="field">
        <span className="field__label">Any other emoji</span>
        <input
          className="picture__field"
          value={emoji}
          // Only the last emoji typed or pasted stays.
          onChange={(e) => setEmoji(e.target.value ? (lastEmoji(e.target.value) ?? emoji) : "")}
          onKeyDown={(e) => e.key === "Enter" && use()}
          placeholder="Type or paste an emoji"
          disabled={!!busy}
          autoComplete="off"
          spellCheck={false}
        />
      </label>
      <div className="picture__actions">
        <Button icon={<ImagePlus size={16} />} busy={busy?.kind === "image"} disabled={!!busy} onClick={() => file.current?.click()}>
          Upload image…
        </Button>
        {handSet(current) && (
          <Button variant="ghost" icon={<Trash2 size={16} />} busy={busy?.kind === "remove"} disabled={!!busy} onClick={() => void save({ kind: "remove" }, null)}>
            Remove picture
          </Button>
        )}
        <input
          ref={file}
          type="file"
          accept="image/*"
          hidden
          onChange={(e) => {
            const picked = e.target.files?.[0];
            // The same file can be picked again.
            e.target.value = "";
            void upload(picked);
          }}
        />
      </div>
    </Dialog>
  );
}
