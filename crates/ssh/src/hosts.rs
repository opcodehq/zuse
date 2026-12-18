//! The hosts `~/.ssh/config` names, offered as suggestions in Add computer.
//!
//! Only concrete `Host` aliases are listed: patterns (`*.example`, `!bad`) name no machine.
//! `Include` is followed, relative paths from `~/.ssh` and `*` / `?` globs included. Nothing
//! here decides how to connect: `ssh` reads the config itself, so a value this reader gets
//! wrong only changes a suggestion's subtitle, never where a connection goes.
use std::collections::HashSet;
use std::path::{Path, PathBuf};

/// One alias, with what its own block says when that is a single plain value.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SshHost {
    pub alias: String,
    pub hostname: Option<String>,
    pub user: Option<String>,
    pub port: Option<u16>,
}

const MAX_HOSTS: usize = 200;
const MAX_DEPTH: usize = 8;
const MAX_FILE_BYTES: u64 = 1024 * 1024;

/// The aliases in the signed-in user's `~/.ssh/config`, sorted. Empty when there is none.
pub fn discover() -> Vec<SshHost> {
    home_dir()
        .map(|home| discover_in(&home))
        .unwrap_or_default()
}

/// The aliases in `<home>/.ssh/config`.
pub fn discover_in(home: &Path) -> Vec<SshHost> {
    let mut reader = Reader {
        home: home.to_owned(),
        visited: HashSet::new(),
        hosts: Vec::new(),
    };
    reader.read(&home.join(".ssh").join("config"), 0);
    let mut seen = HashSet::new();
    let mut hosts: Vec<SshHost> = reader
        .hosts
        .into_iter()
        .filter(|host| seen.insert(host.alias.to_ascii_lowercase()))
        .collect();
    hosts.sort_by_key(|host| host.alias.to_ascii_lowercase());
    hosts.truncate(MAX_HOSTS);
    hosts
}

/// Suggestions whose alias or host name contains `query`, best matches first.
pub fn filter<'a>(hosts: &'a [SshHost], query: &str) -> Vec<&'a SshHost> {
    let query = query.trim().to_ascii_lowercase();
    let mut matches: Vec<(u8, &SshHost)> = hosts
        .iter()
        .filter_map(|host| {
            let alias = host.alias.to_ascii_lowercase();
            let hostname = host
                .hostname
                .as_deref()
                .unwrap_or_default()
                .to_ascii_lowercase();
            let rank = if query.is_empty() || alias.starts_with(&query) {
                0
            } else if alias.contains(&query) {
                1
            } else if hostname.contains(&query) {
                2
            } else {
                return None;
            };
            Some((rank, host))
        })
        .collect();
    matches.sort_by_key(|(rank, _)| *rank);
    matches.into_iter().map(|(_, host)| host).collect()
}

/// The home whose `.ssh/config` the system `ssh` reads. Windows' OpenSSH uses the profile
/// folder even where Git Bash or MSYS set `HOME` to somewhere else.
fn home_dir() -> Option<PathBuf> {
    let order = if cfg!(windows) {
        ["USERPROFILE", "HOME"]
    } else {
        ["HOME", "USERPROFILE"]
    };
    order
        .into_iter()
        .filter_map(std::env::var_os)
        .find(|home| !home.is_empty())
        .map(PathBuf::from)
}

struct Reader {
    home: PathBuf,
    visited: HashSet<PathBuf>,
    hosts: Vec<SshHost>,
}

impl Reader {
    fn read(&mut self, path: &Path, depth: usize) {
        let Ok(canonical) = path.canonicalize() else {
            return;
        };
        if depth > MAX_DEPTH || !self.visited.insert(canonical.clone()) {
            return;
        }
        let Ok(metadata) = std::fs::metadata(&canonical) else {
            return;
        };
        if !metadata.is_file() || metadata.len() > MAX_FILE_BYTES {
            return;
        }
        let Ok(text) = std::fs::read_to_string(&canonical) else {
            return;
        };
        // Indices into `hosts` for the aliases the current `Host` block names.
        let mut block: Vec<usize> = Vec::new();
        for line in text.lines() {
            let Some((keyword, args)) = split_line(line) else {
                continue;
            };
            match keyword.as_str() {
                "host" => {
                    block.clear();
                    for alias in &args {
                        if is_concrete(alias) {
                            block.push(self.hosts.len());
                            self.hosts.push(SshHost {
                                alias: alias.clone(),
                                ..SshHost::default()
                            });
                        }
                    }
                }
                // A `Match` block applies conditionally, so it describes no alias for sure.
                "match" => block.clear(),
                "include" => {
                    for pattern in &args {
                        for included in self.expand(pattern) {
                            self.read(&included, depth + 1);
                        }
                    }
                }
                "hostname" | "user" | "port" if args.len() == 1 => {
                    let value = &args[0];
                    for &index in &block {
                        let host = &mut self.hosts[index];
                        // Like ssh, the first value given wins.
                        match keyword.as_str() {
                            "hostname" if host.hostname.is_none() && !value.contains('%') => {
                                host.hostname = Some(value.clone());
                            }
                            "user" if host.user.is_none() && !value.contains('%') => {
                                host.user = Some(value.clone());
                            }
                            "port" if host.port.is_none() => {
                                host.port = value.parse().ok().filter(|port| *port > 0);
                            }
                            _ => {}
                        }
                    }
                }
                _ => {}
            }
        }
    }

    /// The files an `Include` names, sorted like ssh's glob. Relative paths start at `~/.ssh`.
    fn expand(&self, pattern: &str) -> Vec<PathBuf> {
        let pattern = match pattern.strip_prefix('~') {
            Some(rest) if rest.is_empty() || rest.starts_with(['/', '\\']) => {
                self.home.join(rest.trim_start_matches(['/', '\\']))
            }
            Some(_) => return Vec::new(),
            None => {
                let path = PathBuf::from(pattern);
                if path.is_absolute() {
                    path
                } else {
                    self.home.join(".ssh").join(path)
                }
            }
        };
        let Some(name) = pattern.file_name().and_then(|name| name.to_str()) else {
            return Vec::new();
        };
        if !name.contains(['*', '?']) {
            return vec![pattern];
        }
        // Globs in the directory part are rare in practice and left out.
        let Some(directory) = pattern.parent() else {
            return Vec::new();
        };
        let Ok(entries) = std::fs::read_dir(directory) else {
            return Vec::new();
        };
        let mut files: Vec<PathBuf> = entries
            .filter_map(Result::ok)
            .filter_map(|entry| {
                let file = entry.file_name().into_string().ok()?;
                let hidden = file.starts_with('.') && !name.starts_with('.');
                (!hidden && glob(name, &file)).then(|| entry.path())
            })
            .collect();
        files.sort();
        files
    }
}

/// `Keyword args…` or `Keyword=args…`, with quotes and `#` comments, lower-cased keyword.
fn split_line(line: &str) -> Option<(String, Vec<String>)> {
    let line = line.trim();
    if line.is_empty() || line.starts_with('#') {
        return None;
    }
    let split = line.find(|c: char| c.is_whitespace() || c == '=')?;
    let keyword = line[..split].to_ascii_lowercase();
    let rest = line[split..]
        .trim_start()
        .trim_start_matches('=')
        .trim_start();
    let mut args = Vec::new();
    let mut current: Option<String> = None;
    let mut quote: Option<char> = None;
    for c in rest.chars() {
        match quote {
            Some(open) if c == open => quote = None,
            Some(_) => current.get_or_insert_with(String::new).push(c),
            None if c == '"' || c == '\'' => {
                quote = Some(c);
                current.get_or_insert_with(String::new);
            }
            None if c.is_whitespace() => args.extend(current.take()),
            None if c == '#' && current.is_none() => break,
            None => current.get_or_insert_with(String::new).push(c),
        }
    }
    if quote.is_some() {
        // Unbalanced quotes: ssh rejects the line, so it names nothing.
        return None;
    }
    args.extend(current);
    Some((keyword, args))
}

fn is_concrete(alias: &str) -> bool {
    !alias.is_empty() && !alias.contains(['*', '?', '!']) && !alias.starts_with('-')
}

/// `*` and `?` wildcards, as ssh matches file names in `Include`.
fn glob(pattern: &str, text: &str) -> bool {
    let (pattern, text): (Vec<char>, Vec<char>) =
        (pattern.chars().collect(), text.chars().collect());
    let (mut p, mut t) = (0, 0);
    let mut star: Option<(usize, usize)> = None;
    while t < text.len() {
        if p < pattern.len() && (pattern[p] == '?' || pattern[p] == text[t]) {
            p += 1;
            t += 1;
        } else if p < pattern.len() && pattern[p] == '*' {
            star = Some((p, t));
            p += 1;
        } else if let Some((star_p, star_t)) = star {
            p = star_p + 1;
            t = star_t + 1;
            star = Some((star_p, star_t + 1));
        } else {
            return false;
        }
    }
    pattern[p..].iter().all(|c| *c == '*')
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(path: &Path, text: &str) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    #[test]
    fn lists_concrete_aliases_with_their_values() {
        let home = tempfile::tempdir().unwrap();
        write(
            &home.path().join(".ssh/config"),
            "# comment\n\
             Host devbox sandbox\n  HostName 10.0.0.4\n  User root\n  Port 2222\n  Port 9\n\
             Host *.internal !bad\n  User nobody\n\
             Host=quoted\n  HostName \"box.example.com\" # trailing\n\
             Match host other\n  User ignored\n\
             Host templated\n  HostName %h.example.com\n",
        );
        let hosts = discover_in(home.path());
        let names: Vec<&str> = hosts.iter().map(|h| h.alias.as_str()).collect();
        assert_eq!(names, ["devbox", "quoted", "sandbox", "templated"]);
        assert_eq!(
            hosts[0],
            SshHost {
                alias: "devbox".into(),
                hostname: Some("10.0.0.4".into()),
                user: Some("root".into()),
                port: Some(2222),
            }
        );
        assert_eq!(hosts[1].hostname.as_deref(), Some("box.example.com"));
        assert_eq!(hosts[3].hostname, None);
    }

    #[test]
    fn follows_includes_once() {
        let home = tempfile::tempdir().unwrap();
        let ssh = home.path().join(".ssh");
        write(
            &ssh.join("config"),
            "Include sandboxes/*.conf ~/.ssh/config\nHost main\n",
        );
        write(
            &ssh.join("sandboxes/a.conf"),
            "Host sbx-a\n  HostName a.local\n",
        );
        write(
            &ssh.join("sandboxes/b.conf"),
            "Host sbx-b\nInclude ../config\n",
        );
        write(&ssh.join("sandboxes/.hidden.conf"), "Host hidden\n");
        write(&ssh.join("sandboxes/notes.txt"), "Host notes\n");
        let names: Vec<String> = discover_in(home.path())
            .into_iter()
            .map(|h| h.alias)
            .collect();
        assert_eq!(names, ["main", "sbx-a", "sbx-b"]);
    }

    #[test]
    fn a_missing_config_lists_nothing() {
        let home = tempfile::tempdir().unwrap();
        assert!(discover_in(home.path()).is_empty());
    }

    #[test]
    fn filter_ranks_prefix_matches_first() {
        let hosts = vec![
            SshHost {
                alias: "work-devbox".into(),
                ..SshHost::default()
            },
            SshHost {
                alias: "devbox".into(),
                ..SshHost::default()
            },
            SshHost {
                alias: "pi".into(),
                hostname: Some("devices.lan".into()),
                ..SshHost::default()
            },
        ];
        let found: Vec<&str> = filter(&hosts, "dev")
            .iter()
            .map(|h| h.alias.as_str())
            .collect();
        assert_eq!(found, ["devbox", "work-devbox", "pi"]);
        assert_eq!(filter(&hosts, "").len(), 3);
        assert!(filter(&hosts, "zzz").is_empty());
    }

    #[test]
    fn glob_matches_like_ssh() {
        assert!(glob("*.conf", "a.conf"));
        assert!(glob("box-?", "box-1"));
        assert!(!glob("box-?", "box-12"));
        assert!(glob("*", "anything"));
        assert!(!glob("*.conf", "a.txt"));
    }
}
