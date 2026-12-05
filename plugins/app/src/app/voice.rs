//! Chats as a voice call sees them: the Master's, and a chat's agent state.
use super::*;

impl State {
    /// The Master's chat, while there is a Master.
    pub(crate) fn voice_master(&self) -> Option<String> {
        if !self.has_master {
            return None;
        }
        let mut masters: Vec<&String> = self
            .masters
            .iter()
            .filter(|id| self.topic(id).is_some())
            .collect();
        masters.sort();
        masters.first().map(|id| (*id).clone())
    }

    /// The state of a chat's agent, or the Master's for `None`.
    pub(crate) fn voice_agent(&self, topic: Option<&str>) -> Option<TopicState> {
        let id = match topic {
            Some(id) => id.to_owned(),
            None => self.voice_master()?,
        };
        Some(self.wire_topic(self.topic(&id)?).state)
    }
}
