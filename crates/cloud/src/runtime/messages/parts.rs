//! What of this module can be turned off without another release:
//! `ZUSE_CLOUD_MESSAGES_OFF`, a comma-separated list, read when the server
//! starts. Off means the behaviour of the server before it; nothing stored is
//! lost or changes its meaning. Not among them: no conversation waits for a
//! person to review a message any more.

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(in crate::runtime) enum Part {
    /// History reads carry `messages`. Apps that read them fall back.
    Records,
    /// Every message wakes a sleeping computer, also one sent to run at once
    /// without asking for it, and what waits when a computer is made to sleep
    /// or could not wake after a pause. Off, only a queued one does, when it is
    /// sent.
    QueuedWakes,
    /// A message its computer can't take now waits, whoever sent it. Off, that
    /// is so for a computer that can't wake and a new Intern's conversation;
    /// while a computer updates or comes back, only for a message sent to run
    /// at once.
    Holds,
    /// A message its computer had but no agent got survives that computer's
    /// restart. Off, it is interrupted.
    Redelivery,
    /// An interrupted message runs again: by itself, and when a person asks. Off,
    /// it is sent as a new message, and its files leave the server once the
    /// agent has them.
    Retries,
    /// The server owns a conversation's settings: picks, their revision, and
    /// the computer kept up to date. Off, a message's access mode is the whole
    /// computer's again and picks go to the computer.
    Settings,
}
impl Part {
    const ALL: [(&str, Part); 6] = [
        ("records", Part::Records),
        ("queued-wakes", Part::QueuedWakes),
        ("holds", Part::Holds),
        ("redelivery", Part::Redelivery),
        ("retries", Part::Retries),
        ("settings", Part::Settings),
    ];
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(in crate::runtime) struct Parts {
    off: Vec<Part>,
}
impl Parts {
    pub(in crate::runtime) fn from_env() -> anyhow::Result<Self> {
        Self::parse(&std::env::var("ZUSE_CLOUD_MESSAGES_OFF").unwrap_or_default())
    }
    /// An unknown name is an error: a switch that silently does nothing is
    /// found out at the worst time.
    fn parse(list: &str) -> anyhow::Result<Self> {
        let off = list
            .split(',')
            .map(str::trim)
            .filter(|name| !name.is_empty())
            .map(|name| {
                Part::ALL
                    .iter()
                    .find(|(known, _)| *known == name)
                    .map(|(_, part)| *part)
                    .ok_or_else(|| anyhow::anyhow!("Unknown part in ZUSE_CLOUD_MESSAGES_OFF"))
            })
            .collect::<anyhow::Result<_>>()?;
        Ok(Self { off })
    }
    #[cfg(test)]
    pub(in crate::runtime) fn without(off: &[Part]) -> Self {
        Self { off: off.to_vec() }
    }
    pub(in crate::runtime) fn on(&self, part: Part) -> bool {
        !self.off.contains(&part)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn everything_is_on_until_named() {
        let all = Parts::parse("").unwrap();
        assert!(Part::ALL.iter().all(|(_, part)| all.on(*part)));
        let some = Parts::parse(" records, holds ,").unwrap();
        assert!(!some.on(Part::Records) && !some.on(Part::Holds));
        assert!(some.on(Part::QueuedWakes));
        assert!(Parts::parse("record").is_err());
    }
}
