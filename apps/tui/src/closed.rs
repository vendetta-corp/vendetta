//! What was still on its way when its box or dialog closed, as to a sandbox
//! whose link is cut: a message, a page's marks, a launch. How it ended is
//! said on the status line, and what was refused is in its box again.
use std::sync::{Arc, Mutex, mpsc};
use vendetta_kit::diffs::Draft;

/// How a sending ended: what to say, or the error and whether nothing was sent.
pub(crate) type Sent = Result<String, (String, bool)>;

/// What a box sends.
#[derive(Default)]
pub(crate) struct Boxed {
    /// Which box: an agent's process key, or a page's `marks_key`.
    pub(crate) to: String,
    pub(crate) text: String,
    pub(crate) marks: Vec<Draft>,
}

#[derive(Default)]
struct Ended {
    said: Vec<Result<String, String>>,
    unsent: Vec<Boxed>,
}

/// What ended with its box closed, the Overview's own closing included.
#[derive(Clone, Default)]
pub(crate) struct Closed(Arc<Mutex<Ended>>);

impl Closed {
    /// Runs `work`, which sends `boxed`, on a thread of its own. Its box polls
    /// the receiver; once that is dropped, how it ended is told here in `words`.
    pub(crate) fn send<T: Send + 'static>(
        &self,
        mut boxed: Boxed,
        work: impl FnOnce() -> T + Send + 'static,
        words: impl FnOnce(T) -> Sent + Send + 'static,
    ) -> mpsc::Receiver<T> {
        // Handed over or given back, never left in a channel nobody reads.
        let (sender, receiver) = mpsc::sync_channel(0);
        let closed = self.clone();
        std::thread::spawn(move || {
            let Err(mpsc::SendError(ended)) = sender.send(work()) else {
                return;
            };
            let mut sent = words(ended);
            let mut closed = closed.0.lock().unwrap();
            if let Err((error, refused)) = &mut sent {
                if *refused {
                    error.push_str(" Open its box again to send it.");
                } else {
                    // It may have arrived: not sent twice by accident.
                    boxed.text.clear();
                }
                closed.unsent.push(boxed);
            }
            closed.said.push(sent.map_err(|(error, _)| error));
        });
        receiver
    }

    /// What `to`'s box could not send, as it opens again.
    pub(crate) fn unsent(&self, to: &str) -> Boxed {
        let unsent = &mut self.0.lock().unwrap().unsent;
        let at = unsent.iter().position(|boxed| boxed.to == to);
        at.map(|at| unsent.remove(at)).unwrap_or_default()
    }

    /// How one ended, to say.
    pub(crate) fn poll(&self) -> Option<Result<String, String>> {
        self.0.lock().unwrap().said.pop()
    }

    /// [`Self::poll`], once one ended.
    #[cfg(test)]
    pub(crate) fn told(&self) -> Result<String, String> {
        for _ in 0..1000 {
            if let Some(said) = self.poll() {
                return said;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        panic!("nothing ended");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_what_was_refused_is_in_its_box_again() {
        for refused in [true, false] {
            let closed = Closed::default();
            let boxed = Boxed {
                to: "p1".into(),
                text: "hi".into(),
                ..Boxed::default()
            };
            drop(closed.send(boxed, || (), move |()| Err(("Why.".into(), refused))));
            let error = closed.told().unwrap_err();
            assert_eq!(error.contains("Open its box again"), refused, "{error}");
            assert_eq!(closed.unsent("p1").text, if refused { "hi" } else { "" });
        }
    }
}
