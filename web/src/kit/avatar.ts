// A chat's picture as the owner sets it: an emoji, or an image cropped to a square.

import type { Avatar } from "./models";

/** A picture the owner set, not one Vendetta drew. */
export function handSet(avatar: Avatar | undefined): avatar is Avatar {
  return !!avatar && !("generated" in avatar && avatar.generated);
}

/** What the owner picked: an emoji, an image as base64 or a data URL, or nothing to remove it. */
export type PictureChoice = { emoji: string } | { image: string; mime?: string } | null;

/** The longest side the app sends; the server takes up to 1024. */
export const PICTURE_SIDE = 512;

/** The server takes up to 512 KiB. */
export const PICTURE_BYTES = 512 * 1024;

/** Emoji the picture dialog offers by kind, as the iOS app does; its field takes any other. */
export const EMOJI_SECTIONS: { title: string; emoji: string[] }[] = [
  {
    title: "Smileys & people",
    emoji: [
      "😀", "😄", "😎", "🤓", "🧐", "🤔", "😴", "🤯", "🥳", "😇", "🤠", "🥷", "🧙", "🧑‍💻", "👩‍🔬", "👨‍🍳",
      "🧑‍🚀", "🕵️", "💂", "🦸", "🦹", "🧛", "🧜", "🧚", "👻", "💀", "👽", "🤖", "👾", "🎃", "😺", "🙈",
    ],
  },
  {
    title: "Animals & nature",
    emoji: [
      "🦊", "🐶", "🐱", "🐭", "🐹", "🐰", "🐻", "🐼", "🐨", "🐯", "🦁", "🐮", "🐷", "🐸", "🐵", "🐔",
      "🐧", "🐦", "🦉", "🦅", "🦆", "🐝", "🐛", "🦋", "🐌", "🐞", "🐢", "🐍", "🦎", "🐙", "🦑", "🦀",
      "🐬", "🐳", "🦈", "🐊", "🦒", "🐘", "🦔", "🦥", "🌵", "🌲", "🌴", "🌱", "🍀", "🍁", "🌸", "🌻",
      "🌙", "⭐️", "☀️", "🌈", "⚡️", "🔥", "❄️", "🌊",
    ],
  },
  {
    title: "Food",
    emoji: [
      "🍎", "🍊", "🍋", "🍌", "🍉", "🍇", "🍓", "🍒", "🥑", "🌶️", "🥕", "🌽", "🍞", "🧀", "🍕", "🍔",
      "🌮", "🍣", "🍜", "🍩", "🍪", "🎂", "🍫", "🍿", "☕️", "🍵", "🍺", "🍷",
    ],
  },
  {
    title: "Activities & travel",
    emoji: [
      "⚽️", "🏀", "🏈", "🎾", "🏓", "🎳", "♟️", "🎯", "🎮", "🎲", "🧩", "🎨", "🎸", "🎹", "🎧", "🎬",
      "🏋️", "🚴", "🏄", "🧗", "🚗", "🚕", "🚌", "🏎️", "🚲", "✈️", "🚀", "🛸", "🚢", "🚂", "🏠", "🏢",
      "🏰", "🗽", "🗻", "🏝️", "⛺️", "🌍",
    ],
  },
  {
    title: "Objects & tools",
    emoji: [
      "💡", "🔦", "🕯️", "💻", "🖥️", "⌨️", "🖱️", "📱", "📷", "🎥", "📺", "📻", "⏰", "⌛️", "🔋", "🔌",
      "🛠️", "🔧", "🔨", "⚙️", "🧰", "🧲", "🔬", "🔭", "🧪", "🧬", "💊", "🩺", "📚", "📖", "📝", "✏️",
      "📌", "📎", "📦", "📫", "🗂️", "📊", "📈", "🗓️", "💰", "💳", "🛒", "🎁", "🔑", "🔒", "🧹", "🧭",
    ],
  },
  {
    title: "Symbols",
    emoji: [
      "❤️", "🧡", "💛", "💚", "💙", "💜", "🖤", "🤍", "✨", "💫", "💥", "💬", "💭", "✅", "❌", "⚠️",
      "🚫", "♻️", "🔔", "🎵", "➕", "❓", "❗️", "💯", "🔴", "🟠", "🟡", "🟢", "🔵", "🟣", "⚫️", "🏁",
    ],
  },
];

const EMOJI = /\p{Extended_Pictographic}|\p{Regional_Indicator}|[#*0-9]\uFE0F?\u20E3/u;

/** The last emoji typed or pasted, whole (skin tones, flags, and joined sequences included), or nothing. */
export function lastEmoji(text: string): string | undefined {
  const graphemes = [...new Intl.Segmenter(undefined, { granularity: "grapheme" }).segment(text)];
  for (let i = graphemes.length - 1; i >= 0; i--) if (EMOJI.test(graphemes[i].segment)) return graphemes[i].segment;
  return undefined;
}

/** Base64 without a `data:` URL's prefix, and its type from the prefix when it has one. */
export function base64Payload(data: string, mime = "image/jpeg"): { data: string; mime: string } {
  const prefix = /^data:([^;,]*)[^,]*?;base64,/.exec(data);
  return prefix ? { data: data.slice(prefix[0].length), mime: prefix[1] || mime } : { data, mime };
}

/** The `agents` `avatar` request's arguments: `{topic, emoji}`, `{topic, image, mime}`, or `{topic}` to remove it. */
export function avatarArgs(topic: string, choice: PictureChoice): Record<string, string> {
  if (!choice) return { topic };
  if ("emoji" in choice) return { topic, emoji: choice.emoji };
  const { data, mime } = base64Payload(choice.image, choice.mime);
  return { topic, image: data, mime };
}

/** The centered square of an image, and the side it is drawn at: never larger than `max`. */
export function squareCrop(width: number, height: number, max = PICTURE_SIDE): { sx: number; sy: number; side: number; size: number } {
  const side = Math.min(width, height);
  return { sx: Math.floor((width - side) / 2), sy: Math.floor((height - side) / 2), side, size: Math.max(1, Math.min(side, max)) };
}
