// Group chats: several agents and people in one chat, as the kit decides them (crates/kit/src/group.rs). What an ask offers, who
// can join and every word about it come from there.
import { type ChatState, engineReading } from "./chatState/engine";
import * as kit from "./rust";
import type * as Wire from "./wire";

/** Who wrote a group's message (`group::Writer`). */
export interface Writer {
  name: string;
  /** Its own chat, which has its picture; none once that is gone. */
  topic: string | null;
}

/** A member (`group::MemberRow`). */
export interface MemberRow {
  no: number;
  name: string;
  /** Its own chat; none once that is gone. */
  topic: string | null;
  harness: string;
  /** What it is at for the group; empty while that is nothing. */
  words: string;
  /** Stop for it alone. */
  stops: boolean;
}

/** A person's row (`group::PersonRow`); the owner has one for the others. */
export interface PersonRow {
  no: number;
  name: string;
  /** What stands under the name; empty while that is nothing. */
  words: string;
}

/** The line under a message for one agent it asks (`group::AskLine`). */
export interface AskLine {
  /** The message, by its `inGroup.n`, and the member, as the actions name them. */
  row: number;
  member: number;
  /** The agent's name, for what a screen reader says of a press. */
  name: string;
  words: string;
  action: "letAnswer" | "resend" | null;
  /** What that press is called; both go out as `group_ask_again`. */
  title: string | null;
  /** It waits, and can be taken back alone. */
  cancels: boolean;
  /** The member's own chat, whose card shows under the line and is answered there. */
  card: string | null;
}

/** A group as its chat shows it (`group::GroupView`). */
export interface GroupView {
  members: MemberRow[];
  people: PersonRow[];
  asks: AskLine[];
  /** What it is at, over the message box; none while nothing waits or runs. */
  says: string | null;
  /** Stop for all. */
  stops: boolean;
  /** Why nothing but reading works now. */
  note: string | null;
  /** Who else reads what it asks its agents, in their own chats. */
  readBy: string | null;
  /** Nothing can be written in it. */
  closed: boolean;
  /** Who reads it here may add, rename and remove: the owner alone, while it can be reached. */
  changes: boolean;
  /** They may leave it, which the owner does not. */
  leaves: boolean;
  /** Why no agent can be added. */
  full: string | null;
  /** The same of a person. */
  fullOfPeople: string | null;
}

/** A person of the picker (`group::Invites`). */
export interface Invites {
  /** As `group_add_person` names them. */
  person: string;
  name: string;
  /** Why they can't be added. */
  why: string | null;
}

/** An agent of the picker (`group::Joins`). */
export interface Joins {
  topic: string;
  /** Why it can't join. */
  why: string | null;
}

export const GROUP_WORDS = JSON.parse(kit.groupWords()) as {
  /** What adding an agent means. */
  adding: string;
  asksNobody: string;
  /** The heading over a group's members, and the menu item that opens them. */
  agents: string;
  /** What deleting a group takes. */
  deleting: string;
  /** What asks before a person leaves a group. */
  leaving: string;
  /** What the picker of people says where there is nobody. */
  noPeople: string;
  /** The two ways to add a person: what they read. */
  fromNow: string;
  all: string;
};

/** A group's chat as it stands; none for another chat. */
export function groupView(state: ChatState, topic: string, nowMs: number): GroupView | undefined {
  const json = engineReading(state)?.groupView(topic, nowMs);
  return json ? (JSON.parse(json) as GroupView) : undefined;
}

/** Whether `text`, a reply to the message `reply` or to none, asks no one of the group. */
export const asksNobody = (state: ChatState, topic: string, text: string, reply?: string): boolean => engineReading(state)?.groupAsksNobody(topic, text, reply) ?? false;

/** Which of `titles` the `@` menu of the group `topic` leaves out, by their places: each would ask one of its agents. */
export const readAsMembers = (state: ChatState, topic: string, titles: string[]): Set<number> => new Set(engineReading(state)?.groupReadAsMembers(topic, titles));

/** The agents for `group`, or for a new one, those that can join first; `picked` are the chats picked so far. */
export function joinable(state: ChatState, group: string | undefined, picked: readonly string[], harnesses: Wire.Harness[]): Joins[] {
  const json = engineReading(state)?.groupJoins(group, JSON.stringify(picked), JSON.stringify(harnesses));
  return json ? (JSON.parse(json) as Joins[]) : [];
}

/** The people for the group `topic`, of the answer to `group_people`, those that can be added first. */
export const invites = (state: ChatState, topic: string, people: Wire.GroupInvite[]): Invites[] => JSON.parse(engineReading(state)?.groupInvites(topic, JSON.stringify({ people })) || "[]") as Invites[];

/** What adding the person called `name` means; `all` when they get to read all that was said so far. */
export const addingPerson = (state: ChatState, topic: string, name: string, all: boolean): string => engineReading(state)?.groupAddingPerson(topic, name, all) ?? "";

/** What a new group is called until the owner names it. */
export const groupTitleOf = (names: string[]): string => kit.groupTitleOf(names);
