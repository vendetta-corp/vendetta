// Where an agent starts, and notes between the people of a shared chat.

import { obj, str } from "../../kit/models";
import { type LaunchPlace, launchPlace } from "../../kit/launch";
import { placeOf } from "../../kit/places";
import type { NotePerson } from "../../kit/wire";
import type { AppStore } from "../store";

export class SharingSlice {
  /**
   * Where an agent in `project` starts, for saying so: its sandbox, the project (an app-only person), or the host's Agents
   * window. A sandbox project is known by its chats' sandbox, or with none yet, by its record starting in one.
   */
  launchPlace(this: AppStore, project: string): LaunchPlace {
    const record = this.projectRecord(project);
    return launchPlace(this.state.admin, this.sandboxGroup(project) || (!!record && placeOf(record)?.kind === "sandbox"));
  }

  /** Whether the chats of one's own project of this name run in a sandbox, as its group says. */
  sandboxGroup(this: AppStore, project: string): boolean {
    return Object.values(this.state.groups).some((g) => g.name === project && !g.sharedBy && !!g.sandbox);
  }

  // MARK: Notes between people

  /** Who else sees a shared chat, for its @ list: none when Vendetta refused, undefined when the reply was lost, to ask again. */
  async notePeople(this: AppStore, topic: string): Promise<NotePerson[] | undefined> {
    const outcome = await this.call("notes", "people", { topic }, 20);
    if (outcome.kind === "uncertain") return undefined;
    return outcome.kind === "done" ? parseNotePeople(obj(outcome.value).people) : [];
  }

  /** Writes a note to the chat's people; true once Vendetta took it. A refusal shows as other failed requests do. */
  async addNote(this: AppStore, topic: string, text: string, mentions: string[]): Promise<boolean> {
    const outcome = await this.call("notes", "add", { topic, text, mentions });
    if (outcome.kind === "done") return true;
    this.showToast(outcome.kind === "failed" ? outcome.message : `${outcome.message} It may or may not have been sent; look before sending it again.`, true);
    return false;
  }
}

/** A `notes people` reply's people; anything malformed is left out. */
export function parseNotePeople(value: unknown): NotePerson[] {
  if (!Array.isArray(value)) return [];
  return value.flatMap((entry): NotePerson[] => {
    const name = str(obj(entry).name);
    const display = str(obj(entry).display_name);
    return name && display ? [{ name, display_name: display }] : [];
  });
}
