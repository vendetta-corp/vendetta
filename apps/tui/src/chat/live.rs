//! What the open chat says beside its messages when it is drawn from the message log.
use super::ChatView;
use ratatui::text::Line;
use vendetta_kit::models::Topic;

impl ChatView {
    /// What stands in place of its messages while it draws none, and the lines above them.
    pub(super) fn live_notes(
        &self,
        topic: &Topic,
        width: u16,
        now: i64,
    ) -> (Option<(String, String)>, Vec<Line<'static>>) {
        let Some((worker, chat)) = &self.model.log.live.name else {
            return (None, Vec::new());
        };
        let book = &self.model.log.book;
        let stand = book.stand(worker, chat);
        let empty = (self.drawn.as_ref()).is_none_or(|drawn| drawn.transcript.lines.is_empty());
        let as_of = stand.as_of.map(|ts| super::saved::moment(ts, now));
        let as_of = as_of.unwrap_or_default();
        let says = book.says(worker, chat, self.model.online(), empty, &as_of);
        let above = says.above.iter();
        let above = above.flat_map(|notice| self.notice(notice, width));
        let instead = match says.instead {
            _ if stand.more || topic.start.is_some() => None,
            Some(notice) if !stand.read => Some(self.instead(&notice)),
            _ => self.empty_note(topic),
        };
        (instead, above.collect())
    }
}

#[cfg(test)]
mod tests;
