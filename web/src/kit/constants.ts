// Words and limits both apps show as they are, from the kit (crates/kit/src/constants.rs).
import * as kit from "./rust";

export const KIT = JSON.parse(kit.kitConstants()) as {
  changedMessage: string;
  trustNote: string;
  shareSummary: string;
  onlyContainers: string;
  noReply: string;
  updateNote: string;
  voiceSeconds: number;
  chats: string;
};

/** The built-in project: the Master and every chat started without a project. Lists show it right below the Master. */
export const CHATS = KIT.chats;
