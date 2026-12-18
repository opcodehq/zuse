//! Where to sign in: a host or `~/.ssh/config` alias, with an optional user and port.
use serde::{Deserialize, Serialize};

/// Holds no credentials. `user` and `port` stay unset unless the person typed them, so
/// `~/.ssh/config` decides them for an alias exactly as it does for `ssh <alias>`.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct SshTarget {
    pub host: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub port: Option<u16>,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum TargetError {
    #[error("Enter a host, an alias from ~/.ssh/config, or user@host.")]
    Empty,
    #[error("Enter a host name or address after the @.")]
    Host,
    #[error("Enter a valid user name before the @.")]
    User,
    #[error("SSH ports are 1 to 65535.")]
    Port,
    #[error("Close the IPv6 address with ].")]
    Bracket,
}

impl SshTarget {
    /// Accepts `alias`, `host`, `user@host`, `user@host:2222`, `ssh://user@host:2222/`
    /// and `user@[v6]:2222`. A bare IPv6 address without brackets has no port.
    pub fn parse(input: &str) -> Result<Self, TargetError> {
        let mut text = input.trim();
        // `get`, not slicing: the sixth byte can sit inside a multi-byte character.
        if text
            .get(..6)
            .is_some_and(|scheme| scheme.eq_ignore_ascii_case("ssh://"))
        {
            text = &text[6..];
        }
        let text = text.trim_end_matches('/');
        if text.is_empty() {
            return Err(TargetError::Empty);
        }
        let (user, rest) = match text.rsplit_once('@') {
            Some((user, rest)) => (Some(user.to_owned()), rest),
            None => (None, text),
        };
        let (host, port) = if let Some(inner) = rest.strip_prefix('[') {
            let (host, after) = inner.split_once(']').ok_or(TargetError::Bracket)?;
            let port = match after {
                "" => None,
                after => Some(parse_port(
                    after.strip_prefix(':').ok_or(TargetError::Port)?,
                )?),
            };
            (host, port)
        } else if rest.matches(':').count() == 1 {
            let (host, port) = rest.split_once(':').unwrap_or((rest, ""));
            (host, Some(parse_port(port)?))
        } else {
            (rest, None)
        };
        Self {
            host: host.trim().to_owned(),
            user,
            port,
        }
        .validated()
    }

    /// Apply the optional Username and Port fields over what was typed in the host field.
    pub fn with_overrides(mut self, user: &str, port: &str) -> Result<Self, TargetError> {
        if !user.trim().is_empty() {
            self.user = Some(user.trim().to_owned());
        }
        if !port.trim().is_empty() {
            self.port = Some(parse_port(port.trim())?);
        }
        self.validated()
    }

    /// What `ssh` connects to: `user@host`, or the host alone so the config picks the user.
    pub fn destination(&self) -> String {
        match &self.user {
            Some(user) => format!("{user}@{}", self.host),
            None => self.host.clone(),
        }
    }

    /// What people type: `user@host`, with the port only when one was given and it is not 22.
    pub fn display(&self) -> String {
        let host = if self.host.contains(':') {
            format!("[{}]", self.host)
        } else {
            self.host.clone()
        };
        let address = match &self.user {
            Some(user) => format!("{user}@{host}"),
            None => host,
        };
        match self.port {
            Some(port) if port != 22 => format!("{address}:{port}"),
            _ => address,
        }
    }

    /// One shell-safe word for paths and logs: `ssh` gets every value as its own argument, so
    /// this is only for naming, never for a command line.
    pub fn key(&self) -> String {
        format!(
            "{}\u{0}{}\u{0}{}",
            self.host,
            self.user.as_deref().unwrap_or_default(),
            self.port.map(|port| port.to_string()).unwrap_or_default()
        )
    }

    fn validated(self) -> Result<Self, TargetError> {
        // A leading `-` would read as an option; `ssh` also gets `--` before the destination.
        let host_ok = !self.host.is_empty()
            && self.host.len() <= 253
            && !self.host.starts_with('-')
            && self
                .host
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || ".-_:%".contains(c));
        if !host_ok {
            return Err(TargetError::Host);
        }
        if let Some(user) = &self.user {
            let user_ok = !user.is_empty()
                && user.len() <= 64
                && !user.starts_with('-')
                && user
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || "._-".contains(c));
            if !user_ok {
                return Err(TargetError::User);
            }
        }
        if self.port == Some(0) {
            return Err(TargetError::Port);
        }
        Ok(self)
    }
}

fn parse_port(text: &str) -> Result<u16, TargetError> {
    match text.parse::<u16>() {
        Ok(port) if port > 0 => Ok(port),
        _ => Err(TargetError::Port),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn target(host: &str, user: Option<&str>, port: Option<u16>) -> SshTarget {
        SshTarget {
            host: host.into(),
            user: user.map(Into::into),
            port,
        }
    }

    #[test]
    fn non_ascii_input_never_panics() {
        // Rejected or accepted, but never a panic.
        let _ = SshTarget::parse("aaaaaé");
        assert_eq!(
            SshTarget::parse("SSH://me@box").unwrap().destination(),
            "me@box"
        );
    }

    #[test]
    fn parses_what_people_type() {
        assert_eq!(SshTarget::parse("devbox"), Ok(target("devbox", None, None)));
        assert_eq!(
            SshTarget::parse(" me@studio.local "),
            Ok(target("studio.local", Some("me"), None))
        );
        assert_eq!(
            SshTarget::parse("root@10.0.0.4:2222"),
            Ok(target("10.0.0.4", Some("root"), Some(2222)))
        );
        assert_eq!(
            SshTarget::parse("SSH://me@box:2200/"),
            Ok(target("box", Some("me"), Some(2200)))
        );
        assert_eq!(
            SshTarget::parse("me@[fd00::1]:2222"),
            Ok(target("fd00::1", Some("me"), Some(2222)))
        );
        assert_eq!(
            SshTarget::parse("fd00::1"),
            Ok(target("fd00::1", None, None))
        );
    }

    #[test]
    fn refuses_what_ssh_would_misread() {
        assert_eq!(SshTarget::parse(""), Err(TargetError::Empty));
        assert_eq!(SshTarget::parse("-oProxyCommand=x"), Err(TargetError::Host));
        assert_eq!(SshTarget::parse("me@host name"), Err(TargetError::Host));
        assert_eq!(SshTarget::parse("-x@host"), Err(TargetError::User));
        assert_eq!(SshTarget::parse("me@host;rm"), Err(TargetError::Host));
        assert_eq!(SshTarget::parse("host:0"), Err(TargetError::Port));
        assert_eq!(SshTarget::parse("host:99999"), Err(TargetError::Port));
        assert_eq!(SshTarget::parse("me@[fd00::1"), Err(TargetError::Bracket));
    }

    #[test]
    fn overrides_fill_in_the_optional_fields() {
        let typed = SshTarget::parse("devbox").unwrap();
        assert_eq!(
            typed.clone().with_overrides(" root ", "2222"),
            Ok(target("devbox", Some("root"), Some(2222)))
        );
        assert_eq!(typed.clone().with_overrides("", ""), Ok(typed.clone()));
        assert_eq!(typed.with_overrides("", "ssh"), Err(TargetError::Port));
    }

    #[test]
    fn display_and_destination() {
        assert_eq!(target("box", Some("me"), Some(22)).display(), "me@box");
        assert_eq!(target("box", None, Some(2222)).display(), "box:2222");
        assert_eq!(
            target("fd00::1", Some("me"), Some(2)).display(),
            "me@[fd00::1]:2"
        );
        assert_eq!(
            target("box", Some("me"), Some(2222)).destination(),
            "me@box"
        );
        assert_eq!(target("box", None, None).destination(), "box");
    }
}
