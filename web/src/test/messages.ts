// For tests: wire messages as the chat engine reports them, with what the kit works out of each.
import * as chat from "../kit/chatState";
import type { Message } from "../kit/models";
import type * as Wire from "../kit/wire";

const features = { personal_hub: false, narration: false, narration_rewrite: false, voice_max_seconds: 900 };

/** A state holding `messages`, each in its own topic's chat (created idle), so the engine answers about them. */
export function engineState(messages: Wire.Message[]): chat.ChatState {
  const ids = [...new Set(messages.flatMap((m) => (m.topic ? [m.topic] : [])))];
  const topics: Wire.Topic[] = ids.map((id) => ({ id, title: id, state: "idle", master: false, manager: false, read: "0", created_ms: 0, muted: false, kept: false, ephemeral: false, reload_pending: false }));
  return chat.apply(chat.emptyState(), { type: "snapshot", epoch: "e", seq: 1, device: "d", features, groups: [], topics, messages, root_read: "0", queues: [] })[0];
}

/** One wire message as the engine holds it. */
export function engineMessage(message: Wire.Message): Message {
  const found = chat.find(engineState([message]), message.topic, message.id);
  if (!found) throw new Error(`the engine kept no message ${message.id}`);
  return found;
}

/** What a chat of `messages` draws, every row of them, as a running chat unless `options` says otherwise. */
export function engineRows(messages: Wire.Message[], options: Partial<chat.RowsOptions> = {}, topic = messages[0]?.topic): chat.ChatRows {
  return chat.rows(engineState(messages), topic, { rows: 1000, showThinking: true, showToolCalls: true, foldResponses: false, running: true, ...options });
}
