//! What people read about Zuse Relay where it is turned on and off. The web
//! app says the same in `relay-text.ts`.
use crate::phone_relay::Problem;
use serde::Deserialize;

/// `RelayAccessStatus`, as far as it is shown.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Relay {
    pub running: bool,
    pub origin: Option<String>,
    pub sessions: usize,
    /// Zuse's relay. `None` from a Zuse that doesn't know it yet.
    pub account: Option<bool>,
    pub connected: bool,
    pub idle: bool,
    /// Other apps may ask for this computer, at `apps` once that is known.
    pub apps_on: bool,
    pub apps: Option<String>,
    pub problem: Option<Problem>,
    pub paused_until: Option<i64>,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Offer {
    /// It can be turned on, or off.
    Switch,
    SignIn,
    ComingSoon,
}
const ANYWHERE: &str = "Reach it from any network without setting anything up.";

impl Relay {
    pub fn offer(&self) -> Offer {
        match self.problem {
            _ if self.account.is_none() => Offer::ComingSoon,
            Some(Problem::SignedOut) => Offer::SignIn,
            Some(Problem::Unavailable) if !self.running => Offer::ComingSoon,
            _ => Offer::Switch,
        }
    }
    /// Whether a new device could use it.
    pub fn reachable(&self) -> bool {
        self.running
            && self.origin.is_some()
            && self.problem.is_none()
            && self.paused_until.is_none()
    }
    /// `resumes` writes a time of day.
    pub fn text(&self, resumes: impl Fn(i64) -> String) -> String {
        if !self.running || self.account.is_none() {
            return match self.problem {
                Some(Problem::SignedOut) => "Sign in to Zuse to reach it from any network.",
                Some(Problem::Unreachable) => "Zuse can't be reached right now.",
                _ => ANYWHERE,
            }
            .into();
        }
        if let Some(until) = self.paused_until {
            return format!(
                "Today's traffic is used up. Works again at {}. Wi-Fi and Tailscale still work.",
                resumes(until)
            );
        }
        match self.problem {
            Some(Problem::SignedOut) => return "Sign in to Zuse to use it again.".into(),
            Some(Problem::Unavailable) => return "On · not available right now".into(),
            Some(Problem::Rejected) => return "The relay didn't accept this computer.".into(),
            Some(Problem::Outdated) => {
                return "This relay runs an older Zuse. Update it to connect.".into();
            }
            Some(Problem::Full) => return "On · the relay is busy, trying again…".into(),
            Some(Problem::Unreachable | Problem::Unknown) => return "On · reconnecting…".into(),
            None => {}
        }
        match (self.connected, self.sessions) {
            (true, 0) => "On · works from any network".into(),
            (true, 1) => "On · 1 connection from another network".into(),
            (true, n) => format!("On · {n} connections from other networks"),
            (false, _) if self.idle => "On · connect a device to use it".into(),
            (false, _) => "Connecting…".into(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn relay(status: serde_json::Value) -> Relay {
        serde_json::from_value(status).unwrap()
    }

    #[test]
    fn an_older_computer_or_service_shows_it_as_coming() {
        let older = json!({"running":false,"configured":false,"autoStart":false,"origin":null,"sockets":0,"sessions":0,"error":null});
        assert_eq!(relay(older).offer(), Offer::ComingSoon);
        let off = json!({"running":false,"account":true,"problem":"unavailable"});
        assert_eq!(relay(off).offer(), Offer::ComingSoon);
        // Turned on before the service stopped offering it: it can be turned off.
        let on = json!({"running":true,"account":true,"problem":"unavailable"});
        assert_eq!(relay(on).offer(), Offer::Switch);
        assert_eq!(
            relay(json!({"account":true,"problem":"signedOut"})).offer(),
            Offer::SignIn
        );
        assert_eq!(
            relay(json!({"account":true,"problem":"somethingNew"})).offer(),
            Offer::Switch
        );
    }

    #[test]
    fn a_used_up_day_says_when_it_works_again() {
        let paused = json!({"running":true,"account":true,"origin":"https://relay.example.com","connected":true,"pausedUntil":7});
        let relay = relay(paused);
        assert!(!relay.reachable());
        let text = relay.text(|at| format!("<{at}>"));
        assert!(text.contains("Works again at <7>"), "{text}");
    }
}
