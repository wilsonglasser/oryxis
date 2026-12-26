//! Slower delivery of the output of panes nobody is looking at.
//!
//! Every message costs a rebuilt view and a redraw of every window, so a
//! program that animates in a background tab (a spinner, `top`, a build)
//! made the whole app redraw at that program's pace. The output of a pane
//! that is off screen is therefore gathered and delivered once per
//! [`SLOT`]. The slots are the same for every pane, so ten busy background
//! tabs wake the app as often as one.
//!
//! Nothing is dropped or reordered, and a pane that comes on screen gets
//! what it is owed at once.

use std::collections::HashSet;
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use iced::Task;
use iced::futures::stream::{self, Stream, StreamExt};
use tokio::sync::watch;
use uuid::Uuid;

use crate::app::{Message, Oryxis, TerminalMessage};

/// How often the output of an off-screen pane is delivered.
const SLOT: Duration = Duration::from_millis(250);

/// Gathered output is delivered early past this size, the most a pane on
/// screen delivers at once: a flood keeps its speed, and never lands on the
/// UI thread as one huge batch.
const MAX_GATHERED: usize = 64 * 1024;

/// The panes whose output may wait. Written at the end of every update,
/// read by the stream of each pane.
#[derive(Debug, Clone)]
pub(crate) struct OutputPace(watch::Sender<HashSet<Uuid>>);

impl Default for OutputPace {
    fn default() -> Self {
        Self(watch::Sender::new(HashSet::new()))
    }
}

impl OutputPace {
    fn set(&self, slow: HashSet<Uuid>) {
        self.0.send_if_modified(|current| {
            let changed = *current != slow;
            if changed {
                *current = slow;
            }
            changed
        });
    }
}

/// The slot `at` falls in, and when the next one starts.
fn slot(at: Instant) -> (u128, Instant) {
    static EPOCH: OnceLock<Instant> = OnceLock::new();
    let epoch = *EPOCH.get_or_init(|| at);
    let index = at.saturating_duration_since(epoch).as_millis() / SLOT.as_millis();
    (index, epoch + SLOT * (index as u32 + 1))
}

/// Gathers the output in `messages` while `pane` is off screen.
fn paced(
    messages: impl Stream<Item = Message> + Send + 'static,
    pane: Uuid,
    slow: watch::Receiver<HashSet<Uuid>>,
) -> impl Stream<Item = Message> + Send + 'static {
    struct State<S> {
        messages: S,
        slow: watch::Receiver<HashSet<Uuid>>,
        /// What ended a gathering, delivered right after it.
        next: Option<Message>,
        /// The slot of the last delivery.
        delivered: Option<u128>,
    }

    let state = State { messages: Box::pin(messages.fuse()), slow, next: None, delivered: None };

    stream::unfold(state, move |mut s| async move {
        if let Some(message) = s.next.take() {
            return Some((message, s));
        }
        let mut bytes = match s.messages.next().await? {
            Message::Terminal(TerminalMessage::PtyOutput(id, bytes)) if id == pane => bytes,
            other => return Some((other, s)),
        };
        let (now, next_slot) = slot(Instant::now());
        // The first output after a pause is not held: the replies a
        // program waits for (cursor position, device attributes) and the
        // marks on the tab stay prompt.
        while s.delivered == Some(now)
            && bytes.len() < MAX_GATHERED
            && s.slow.borrow_and_update().contains(&pane)
        {
            tokio::select! {
                biased;
                changed = s.slow.changed() => if changed.is_err() { break },
                () = tokio::time::sleep_until(next_slot.into()) => break,
                message = s.messages.next() => match message {
                    Some(Message::Terminal(TerminalMessage::PtyOutput(id, more))) if id == pane => {
                        bytes.extend_from_slice(&more);
                    }
                    Some(other) => {
                        s.next = Some(other);
                        break;
                    }
                    None => break,
                },
            }
        }
        s.delivered = Some(slot(Instant::now()).0);
        Some((Message::Terminal(TerminalMessage::PtyOutput(pane, bytes)), s))
    })
}

impl Oryxis {
    /// Runs the messages of a pane's session, each in the window that shows
    /// the pane's tab when it arrives (`Message::ForPane`).
    pub(crate) fn pane_session_task(
        &self,
        pane: Uuid,
        messages: impl Stream<Item = Message> + Send + 'static,
    ) -> Task<Message> {
        Task::stream(paced(messages, pane, self.output_pace.0.subscribe()))
            .map(move |message| Message::ForPane(pane, Box::new(message)))
    }

    /// Settles which panes may wait for their output: the ones no window
    /// shows, unless something reads the output as it comes (a file
    /// transfer talks to the other end through it, and so does a login
    /// script).
    pub(crate) fn settle_output_pace(&self) {
        // Mid-way through an update of an extra window the fields hold that
        // window's values; the update that contains it settles this.
        if self.window_ctx.is_some() {
            return;
        }
        let here = self.active_tab.and_then(|i| self.tabs.get(i)).map(|t| t._id);
        let slow = self
            .tabs
            .iter()
            .filter(|t| {
                Some(t._id) != here && self.extra_windows.values().all(|w| w.active != Some(t._id))
            })
            .flat_map(|t| t.pane_grid.panes.values())
            .filter(|p| p.term().is_some_and(|t| t.zmodem.is_none() && t.login_script.is_none()))
            .map(|p| p.id)
            .collect();
        self.output_pace.set(slow);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn output(pane: Uuid, text: &str) -> Message {
        Message::Terminal(TerminalMessage::PtyOutput(pane, text.into()))
    }

    fn text(message: Option<Message>) -> String {
        match message {
            Some(Message::Terminal(TerminalMessage::PtyOutput(_, bytes))) => {
                String::from_utf8(bytes).unwrap()
            }
            other => panic!("not output: {other:?}"),
        }
    }

    struct Rig {
        pane: Uuid,
        pace: OutputPace,
        tx: tokio::sync::mpsc::UnboundedSender<Message>,
        rx: std::pin::Pin<Box<dyn Stream<Item = Message> + Send>>,
    }

    /// A pane that has just delivered `first`, off screen or not.
    async fn rig(off_screen: bool) -> Rig {
        let pane = Uuid::new_v4();
        let pace = OutputPace::default();
        if off_screen {
            pace.set(HashSet::from([pane]));
        }
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        let messages = tokio_stream::wrappers::UnboundedReceiverStream::new(rx);
        let mut rx: std::pin::Pin<Box<dyn Stream<Item = Message> + Send>> =
            Box::pin(paced(messages, pane, pace.0.subscribe()));
        // Start right after a slot opens, so the test below fits in it.
        tokio::time::sleep_until(slot(Instant::now()).1.into()).await;
        tx.send(output(pane, "first")).unwrap();
        assert_eq!(text(rx.next().await), "first");
        Rig { pane, pace, tx, rx }
    }

    #[tokio::test]
    async fn an_off_screen_pane_delivers_once_per_slot() {
        let mut r = rig(true).await;
        for part in ["a", "b", "c"] {
            r.tx.send(output(r.pane, part)).unwrap();
        }
        let (_, next_slot) = slot(Instant::now());
        assert_eq!(text(r.rx.next().await), "abc");
        assert!(Instant::now() >= next_slot);
    }

    #[tokio::test]
    async fn a_pane_on_screen_is_never_held() {
        let mut r = rig(false).await;
        for part in ["a", "b"] {
            r.tx.send(output(r.pane, part)).unwrap();
        }
        assert_eq!(text(r.rx.next().await), "a");
        assert_eq!(text(r.rx.next().await), "b");
    }

    #[tokio::test]
    async fn coming_on_screen_delivers_what_was_held() {
        let mut r = rig(true).await;
        let (_, next_slot) = slot(Instant::now());
        r.tx.send(output(r.pane, "a")).unwrap();
        let pace = r.pace.clone();
        let (held, ()) = tokio::join!(r.rx.next(), async {
            tokio::time::sleep(Duration::from_millis(20)).await;
            pace.set(HashSet::new());
        });
        assert_eq!(text(held), "a");
        assert!(Instant::now() < next_slot);
    }

    #[tokio::test]
    async fn other_messages_and_the_end_keep_their_order() {
        let mut r = rig(true).await;
        r.tx.send(output(r.pane, "a")).unwrap();
        r.tx.send(Message::NoOp).unwrap();
        r.tx.send(output(r.pane, "b")).unwrap();
        drop(r.tx);
        assert_eq!(text(r.rx.next().await), "a");
        assert!(matches!(r.rx.next().await, Some(Message::NoOp)));
        assert_eq!(text(r.rx.next().await), "b");
        assert!(r.rx.next().await.is_none());
    }

    #[tokio::test]
    async fn a_flood_is_not_held() {
        let mut r = rig(true).await;
        let (_, next_slot) = slot(Instant::now());
        for _ in 0..5 {
            r.tx.send(Message::Terminal(TerminalMessage::PtyOutput(r.pane, vec![b'x'; 16 * 1024])))
                .unwrap();
        }
        assert_eq!(text(r.rx.next().await).len(), MAX_GATHERED);
        assert!(Instant::now() < next_slot);
    }
}
