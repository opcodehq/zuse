//! Which distributions Windows has, and whether it has WSL at all.
use crate::{Error, Launcher};
use std::time::Duration;

/// An installed distribution.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Distro {
    pub name: String,
    pub default: bool,
    /// 1 or 2.
    pub version: u8,
}

const LIST_TIMEOUT: Duration = Duration::from_secs(8);

/// Whether WSL is installed. `wsl.exe` exists on machines without WSL too,
/// where running it offers to install it, so ask for the service instead and
/// never start the program to find out.
pub fn installed() -> bool {
    if crate::stand_in().is_some() {
        return true;
    }
    #[cfg(windows)]
    {
        ["WSLService", "LxssManager"].iter().any(|service| {
            windows_registry::LOCAL_MACHINE
                .open(format!(r"SYSTEM\CurrentControlSet\Services\{service}"))
                .is_ok()
        })
    }
    #[cfg(not(windows))]
    {
        false
    }
}

/// A distribution name that is safe in arguments and `\\wsl.localhost` paths:
/// letters, digits, `_`, `.`, `-` and inner spaces, but not `.` or `..`.
pub fn valid_name(name: &str) -> bool {
    let word = |c: char| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-');
    !matches!(name, "" | "." | "..")
        && !name.starts_with('-')
        && name.starts_with(word)
        && name.ends_with(word)
        && name.chars().all(|c| word(c) || c == ' ')
}

/// `wsl.exe` writes UTF-16 unless `WSL_UTF8` is set and understood.
pub(crate) fn decode(bytes: &[u8]) -> String {
    let wide = bytes.starts_with(&[0xff, 0xfe])
        || bytes
            .iter()
            .take(80)
            .skip(1)
            .step_by(2)
            .filter(|byte| **byte == 0)
            .count()
            * 4
            > bytes.len().min(80);
    let text = if wide {
        let units: Vec<u16> = bytes
            .as_chunks::<2>()
            .0
            .iter()
            .map(|pair| u16::from_le_bytes(*pair))
            .collect();
        String::from_utf16_lossy(&units)
    } else {
        String::from_utf8_lossy(bytes).into_owned()
    };
    text.trim_start_matches('\u{feff}').to_owned()
}

/// Rows of `wsl.exe --list --verbose`. The heading and the state column are
/// translated, so only the columns' positions are read. Docker's own
/// distributions hold no user and no projects.
fn parse_list(output: &str) -> Vec<Distro> {
    output
        .lines()
        .filter_map(|line| {
            let line = line.trim_end();
            let default = line.trim_start().starts_with('*');
            let line = line.trim_start().trim_start_matches('*').trim();
            let version = match line.rsplit(char::is_whitespace).next()? {
                "1" => 1,
                "2" => 2,
                _ => return None,
            };
            // Names may hold single spaces; columns are two or more apart.
            let name = line.split("  ").next()?.trim();
            (name.len() < line.len()
                && valid_name(name)
                && !matches!(name, "docker-desktop" | "docker-desktop-data"))
            .then(|| Distro {
                name: name.to_owned(),
                default,
                version,
            })
        })
        .collect()
}

/// The installed distributions, the default one first.
pub async fn list(launcher: &Launcher) -> Result<Vec<Distro>, Error> {
    let output = tokio::time::timeout(
        LIST_TIMEOUT,
        launcher.command(["--list", "--verbose"]).output(),
    )
    .await
    .map_err(|_| Error::Unreachable("Windows didn't list its Linux distributions in time.".into()))?
    .map_err(|error| Error::Unreachable(format!("Couldn't run wsl.exe: {error}")))?;
    let text = decode(&output.stdout);
    if !output.status.success() {
        // It fails this way when WSL is there and no distribution is.
        tracing::info!(status = %output.status, "wsl.exe listed no distributions");
        return Ok(Vec::new());
    }
    let mut distros = parse_list(&text);
    distros.sort_by_key(|distro| !distro.default);
    Ok(distros)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn utf16(text: &str) -> Vec<u8> {
        text.encode_utf16().flat_map(u16::to_le_bytes).collect()
    }

    const LIST: &str = "  NAME                   STATE           VERSION\r\n\
        * Ubuntu-22.04           Running         2\r\n\
        \x20 docker-desktop         Stopped         2\r\n\
        \x20 My Distro              Stopped         1\r\n";

    #[test]
    fn lists_read_in_either_encoding() {
        let expected = vec![
            Distro {
                name: "Ubuntu-22.04".into(),
                default: true,
                version: 2,
            },
            Distro {
                name: "My Distro".into(),
                default: false,
                version: 1,
            },
        ];
        let mut marked = vec![0xff, 0xfe];
        marked.extend(utf16(LIST));
        for bytes in [LIST.as_bytes().to_vec(), utf16(LIST), marked] {
            assert_eq!(parse_list(&decode(&bytes)), expected);
        }
    }

    #[test]
    fn a_translated_list_reads_the_same() {
        let text = "  NAME      STATUS             VERSION\n* Debian    Wird ausgeführt    2\n";
        assert_eq!(parse_list(&decode(&utf16(text)))[0].name, "Debian");
        assert_eq!(parse_list(&decode(&utf16(text))).len(), 1);
    }

    #[test]
    fn names_cannot_be_options_or_path_segments() {
        for name in ["Ubuntu", "Ubuntu-22.04", "My Distro", "a"] {
            assert!(valid_name(name), "{name}");
        }
        for name in [
            "", ".", "..", "-d", " a", "a ", "a\\b", "a/b", "a\tb", "a;b",
        ] {
            assert!(!valid_name(name), "{name:?}");
        }
    }
}
