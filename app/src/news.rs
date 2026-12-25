//! Decides what the notification system shows: requests and messages that arrive while nobody is looking.
use crate::{platform, ui, CHANGED, FOCUSED};
use oxidesend_core::{Node, Status, Transfer};
use std::collections::{HashMap, HashSet};
use std::sync::{atomic::Ordering::Relaxed, Arc};
use std::time::Duration;

#[derive(Debug, PartialEq)]
pub struct Note {
    /// Of the transfer it is about. A new note replaces the one with the same id.
    pub id: String,
    pub title: String,
    pub body: String,
    /// Offers Accept and Decline.
    pub ask: bool,
}

#[derive(Default)]
struct News {
    seen: HashMap<String, Status>,
    shown: HashSet<String>,
}

/// Other devices choose these texts, and notification systems limit how much they take.
fn clean(text: &str) -> String {
    text.chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .take(200)
        .collect()
}

fn note(t: &Transfer) -> Option<Note> {
    let (peer, files) = (&t.peer, ui::title(t));
    let (title, body) = match (t.status, &t.text) {
        (Status::Asking, _) => (
            format!("{peer} wants to send you {}", ui::files(t.count)),
            format!("{files}, {}", ui::size(t.total)),
        ),
        (Status::Done, Some(text)) => (format!("Message from {peer}"), text.clone()),
        (Status::Done, None) => (format!("Received {} from {peer}", ui::files(t.count)), files),
        (Status::Failed, _) => (
            format!("Not received from {peer}"),
            format!("{files}. {}", t.error.as_deref().unwrap_or_default()),
        ),
        _ => return None,
    };
    Some(Note {
        id: t.id.clone(),
        title: clean(&title),
        body: clean(&body),
        ask: t.status == Status::Asking,
    })
}

impl News {
    /// Returns the ids of notes that are out of date, and the notes to show.
    fn update(&mut self, transfers: &[Transfer], focused: bool) -> (Vec<String>, Vec<Note>) {
        let (mut gone, mut new) = (vec![], vec![]);
        for t in transfers.iter().filter(|t| t.incoming) {
            let changed = self.seen.insert(t.id.clone(), t.status) != Some(t.status);
            if (focused || changed) && self.shown.remove(&t.id) {
                gone.push(t.id.clone());
            }
            // An open question still needs its note when the user leaves without answering.
            let due = !focused && (changed || t.status == Status::Asking) && !self.shown.contains(&t.id);
            if let Some(note) = note(t).filter(|_| due) {
                self.shown.insert(t.id.clone());
                new.push(note);
            }
        }
        self.seen.retain(|id, _| transfers.iter().any(|t| t.id == *id));
        self.shown.retain(|id| self.seen.contains_key(id));
        (gone, new)
    }
}

/// Runs apart from the interface, which stops drawing in the background. Needs its own thread, because the
/// notification systems block.
pub fn watch(node: Arc<Node>, runtime: tokio::runtime::Handle) {
    std::thread::spawn(move || {
        let mut news = News::default();
        #[cfg(target_os = "android")]
        let mut service = None;
        loop {
            let (gone, new) = news.update(&node.state().transfers, FOCUSED.load(Relaxed));
            // Without a notification system there is nobody to tell, and the window shows it all anyway.
            for id in gone {
                let _ = platform::hide_note(&id);
            }
            for note in new {
                let _ = platform::show_note(&note);
            }
            #[cfg(target_os = "android")]
            {
                let want = (node.settings().background, node.busy());
                if service != Some(want) && platform::set_service(want.0, want.1).is_ok() {
                    service = Some(want);
                }
            }
            runtime.block_on(CHANGED.notified());
            // Transfers report every chunk.
            std::thread::sleep(Duration::from_millis(100));
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use oxidesend_core::protocol::Info;

    #[test]
    fn notes_appear_only_while_nobody_looks() {
        let peer: Info = serde_json::from_str(
            r#"{"alias":"Phone","version":"2.1","fingerprint":"f","port":1,"protocol":"https","download":false}"#,
        )
        .unwrap();
        let mut all = vec![Transfer::new("a".into(), true, &peer, Status::Asking).describe([("x.jpg", 5)].into_iter())];
        let mut news = News::default();
        let mut step = |all: &[Transfer], focused| {
            let (gone, new) = news.update(all, focused);
            (
                gone.len(),
                new.into_iter().map(|n| (n.title, n.ask)).collect::<Vec<_>>(),
            )
        };
        let asks = ("Phone wants to send you 1 file".to_string(), true);
        assert_eq!(step(&all, true), (0, vec![]));
        assert_eq!(step(&all, false), (0, vec![asks.clone()]), "left without answering");
        assert_eq!(step(&all, false), (0, vec![]), "only once");
        assert_eq!(step(&all, true), (1, vec![]));
        assert_eq!(step(&all, false), (0, vec![asks]));
        all[0].status = Status::Active;
        assert_eq!(step(&all, false), (1, vec![]));
        all[0].status = Status::Done;
        assert_eq!(step(&all, false).1, [("Received 1 file from Phone".to_string(), false)]);
        let mut message = Transfer::new("b".into(), true, &peer, Status::Done);
        message.text = Some("hi".into());
        all.push(message);
        all.push(Transfer::new("c".into(), false, &peer, Status::Done));
        assert_eq!(step(&all, false), (0, vec![("Message from Phone".to_string(), false)]));
        assert_eq!(step(&all, true), (2, vec![]));
        assert_eq!(step(&all, false), (0, vec![]), "already seen");
    }
}
