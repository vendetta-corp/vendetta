// For tests: a wire topic as the chat engine reports it.
import * as chat from "../kit/chatState";
import type { Topic } from "../kit/models";
import type * as Wire from "../kit/wire";

export function engineTopic(topic: Wire.Topic): Topic {
  const snapshot = { type: "snapshot", epoch: "e", seq: 1, groups: [], topics: [topic], messages: [], root_read: "0", queues: [], device: "d", features: { personal_hub: false, narration: false, narration_rewrite: false, voice_max_seconds: 900 } };
  return chat.apply(chat.emptyState(), snapshot)[0].topics[topic.id];
}
