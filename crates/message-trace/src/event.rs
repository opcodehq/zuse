//! The events of a message's life. A closed list: a log line or a timeline
//! row names one of these and nothing else, so one search finds the same
//! moment on every hop.

use serde::{Deserialize, Serialize};

/// Who saw the event happen.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Source {
    Client,
    Server,
    Runtime,
}

impl Source {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Client => "client",
            Self::Server => "server",
            Self::Runtime => "runtime",
        }
    }
}

macro_rules! events {
    ($($variant:ident = $name:literal, $source:ident, $rests:literal, $doc:literal;)+) => {
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
        pub enum Event {
            $(#[doc = $doc] #[serde(rename = $name)] $variant,)+
        }

        impl Event {
            pub const ALL: &'static [Event] = &[$(Event::$variant,)+];

            /// The stored and logged name. Never renamed once shipped.
            pub fn as_str(self) -> &'static str {
                match self { $(Self::$variant => $name,)+ }
            }

            pub fn source(self) -> Source {
                match self { $(Self::$variant => Source::$source,)+ }
            }

            /// Whether a message may stay at this event with nobody at
            /// fault: it ended, it waits for a person, or it waits with a
            /// reason. Anything else must be followed by another event soon.
            pub fn rests(self) -> bool {
                match self { $(Self::$variant => $rests,)+ }
            }

            pub fn describe(self) -> &'static str {
                match self { $(Self::$variant => $doc,)+ }
            }
        }
    };
}

events! {
    // The app.
    SubmitSent = "submit_sent", Client, false, "The app sent the message, or sent it again.";
    UploadStarted = "upload_started", Client, false, "The app began uploading a file of the message.";
    UploadFinished = "upload_finished", Client, false, "A file of the message is stored.";
    UploadFailed = "upload_failed", Client, false, "A file of the message could not be stored.";
    // The server.
    Accepted = "accepted", Server, false, "The server stored the message and answered with a receipt.";
    Held = "held", Server, true, "The message waits; the code says for what.";
    Released = "released", Server, false, "The reason it waited ended.";
    Refused = "refused", Server, true, "The server refused the message; the code says why.";
    Cancelled = "cancelled", Server, true, "A person took the message back, stopped it or deleted its chat; the code says which.";
    WakeAsked = "wake_asked", Server, false, "The server asked for the computer to be started for this message.";
    WakeStarted = "wake_started", Server, false, "The computer is starting.";
    WakeFailed = "wake_failed", Server, false, "A start of the computer failed; another may follow.";
    WakeExhausted = "wake_exhausted", Server, true, "Every allowed start failed; the computer needs attention.";
    Delivered = "delivered", Server, false, "The computer took the message.";
    Redelivered = "redelivered", Server, false, "The computer restarted before starting the message and will get it again.";
    Interrupted = "interrupted", Server, true, "The computer was lost while the message was delivered or running.";
    Retried = "retried", Server, false, "The message goes again as a new attempt.";
    Dismissed = "dismissed", Server, true, "A person closed the failure notice.";
    FilesReleased = "files_released", Server, true, "The files held for the message were let go.";
    // The computer.
    Claimed = "claimed", Runtime, false, "The computer's runtime has the message.";
    Started = "started", Runtime, false, "The agent's turn began.";
    Acted = "acted", Runtime, false, "The turn made its first tool call or output.";
    WaitingInput = "waiting_input", Runtime, true, "The turn asks a person a question.";
    Finished = "finished", Runtime, true, "The turn ended normally.";
    Failed = "failed", Runtime, true, "The turn ended with an error; the code says which.";
    RuntimeRestarted = "runtime_restarted", Runtime, false, "The runtime came back and reported what it still holds.";
}

impl Event {
    pub fn parse(name: &str) -> Option<Self> {
        Self::ALL
            .iter()
            .copied()
            .find(|event| event.as_str() == name)
    }
}

impl std::fmt::Display for Event {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(self.as_str())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    #[test]
    fn names_are_unique_snake_case_and_round_trip() {
        let names: BTreeSet<_> = Event::ALL.iter().map(|event| event.as_str()).collect();
        assert_eq!(names.len(), Event::ALL.len());
        for event in Event::ALL {
            let name = event.as_str();
            assert!(
                name.bytes()
                    .all(|byte| byte.is_ascii_lowercase() || byte == b'_'),
                "{name}"
            );
            assert_eq!(Event::parse(name), Some(*event));
            assert_eq!(serde_json::to_value(event).unwrap(), name);
            assert_eq!(
                serde_json::from_value::<Event>(name.into()).unwrap(),
                *event
            );
        }
        assert_eq!(Event::parse("teleported"), None);
    }

    /// Shipped names are stored in rows and searched for in logs. Adding one
    /// is fine; changing or removing one breaks every older trace.
    #[test]
    fn shipped_names_never_change() {
        let shipped: Vec<String> =
            serde_json::from_str(include_str!("../fixtures/events.json")).unwrap();
        let now: Vec<_> = Event::ALL.iter().map(|event| event.as_str()).collect();
        for name in &shipped {
            assert!(
                now.contains(&name.as_str()),
                "event {name} was renamed or removed"
            );
        }
        assert_eq!(
            shipped.len(),
            now.len(),
            "add the new event to fixtures/events.json"
        );
    }

    #[test]
    fn a_message_never_rests_mid_flight() {
        for event in [
            Event::Accepted,
            Event::WakeAsked,
            Event::Delivered,
            Event::Claimed,
            Event::Started,
            Event::Retried,
        ] {
            assert!(!event.rests(), "{event}");
        }
        for event in [
            Event::Held,
            Event::Finished,
            Event::Failed,
            Event::Interrupted,
            Event::WaitingInput,
            Event::Refused,
        ] {
            assert!(event.rests(), "{event}");
        }
    }
}
