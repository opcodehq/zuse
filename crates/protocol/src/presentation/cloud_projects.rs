//! Display grouping only. A cloud task keeps its own account and computer identity.
use crate::Space;

/// A repository as `host/owner/repo`, lowercase, from any spelling of it: a
/// remote URL (https or ssh, with or without `.git`) or an identity. `None`
/// for anything that is not a repository location (a local-only identity
/// such as `commit:<sha>` or `local:<hash>`).
pub fn repository_key(spelling: &str) -> Option<String> {
    // Case never distinguishes repositories: `HTTPS://…/Repo.GIT` is the same.
    let lower = spelling.trim().to_ascii_lowercase();
    let mut text = lower.as_str();
    let mut scheme = false;
    for prefix in ["https://", "http://", "ssh://", "git://"] {
        if let Some(rest) = text.strip_prefix(prefix) {
            text = rest;
            scheme = true;
            break;
        }
    }
    // `git@github.com:owner/repo` and `user@host/owner/repo`.
    if let Some((user, rest)) = text.split_once('@')
        && !user.contains('/')
    {
        text = rest;
    }
    // The authority ends at the first `/` of a URL, or at the `:` of the
    // scp form (`host:owner/repo`); a URL's `:port` is dropped.
    let (authority, path) = match (text.find(':'), text.find('/')) {
        (Some(colon), slash) if !scheme && slash.is_none_or(|slash| colon < slash) => {
            (&text[..colon], &text[colon + 1..])
        }
        _ => text.split_once('/')?,
    };
    let host = authority.split(':').next()?;
    let path = path.trim_end_matches('/');
    let path = path.strip_suffix(".git").unwrap_or(path);
    let parts: Vec<&str> = path.split('/').filter(|part| !part.is_empty()).collect();
    if parts.len() < 2 || !host.contains('.') {
        return None;
    }
    Some(format!("{host}/{}", parts.join("/")))
}

/// `owner/repo` for a repository spelling, in its own case.
pub fn repository_owner_and_name(spelling: &str) -> Option<String> {
    repository_key(spelling)?;
    let text = spelling.trim().trim_end_matches('/');
    let text = match text.len().checked_sub(4) {
        Some(at) if text.is_char_boundary(at) && text[at..].eq_ignore_ascii_case(".git") => {
            &text[..at]
        }
        _ => text,
    };
    let mut parts = text.rsplit(['/', ':']).filter(|part| !part.is_empty());
    let repo = parts.next()?;
    let owner = parts.next()?;
    Some(format!("{owner}/{repo}"))
}

/// One project as a list shows it: its short name and, when known, the
/// repository it is a checkout of.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProjectLabelInput {
    pub name: String,
    pub repository: Option<String>,
}

/// Labels for a list of projects: each keeps its short name unless another
/// project of a different repository has the same one; then every
/// repository-backed project of that name is labelled `owner/repo`
/// ("opcodehq/zuse" and "swarajbachu/zuse" instead of two "zuse"). Pure.
pub fn project_labels(projects: &[ProjectLabelInput]) -> Vec<String> {
    use std::collections::{HashMap, HashSet};
    let mut repositories: HashMap<String, HashSet<Option<String>>> = HashMap::new();
    for project in projects {
        repositories
            .entry(project.name.to_lowercase())
            .or_default()
            .insert(project.repository.as_deref().and_then(repository_key));
    }
    projects
        .iter()
        .map(|project| {
            let collides = repositories
                .get(&project.name.to_lowercase())
                .is_some_and(|set| set.len() > 1);
            collides
                .then(|| {
                    project
                        .repository
                        .as_deref()
                        .and_then(repository_owner_and_name)
                })
                .flatten()
                .unwrap_or_else(|| project.name.clone())
        })
        .collect()
}

/// What the Intern forms call each project: `owner/repo`, or its own name
/// without a remote. Projects of one computer that read the same also show
/// their own name in brackets, or their path when that is the same too. The
/// web and the phones follow the same rule (`form-options.ts`,
/// `RepositoryNames`).
pub fn repository_labels(spaces: &[Space]) -> Vec<String> {
    let full: Vec<String> = spaces
        .iter()
        .map(|space| {
            space
                .remote_repository
                .as_deref()
                .and_then(repository_owner_and_name)
                .unwrap_or_else(|| space.display_name().to_owned())
        })
        .collect();
    let same = |a: &str, b: &str| a.to_lowercase() == b.to_lowercase();
    spaces
        .iter()
        .zip(&full)
        .map(|(space, label)| {
            let twins: Vec<&Space> = spaces
                .iter()
                .zip(&full)
                .filter(|(other, other_label)| {
                    other.id != space.id
                        && other.device_id == space.device_id
                        && same(other_label, label)
                })
                .map(|(other, _)| other)
                .collect();
            if twins.is_empty() {
                return label.clone();
            }
            let own = space.display_name();
            let unclear = same(own, label) || twins.iter().any(|t| same(t.display_name(), own));
            format!("{label} ({})", if unclear { &space.path } else { own })
        })
        .collect()
}

/// The short name of a cloud project: its repository name, not the
/// `owner/repo` path some display names carry.
pub fn cloud_project_short_name(project: &serde_json::Value) -> String {
    project["displayName"]
        .as_str()
        .filter(|name| !name.trim().is_empty())
        .or(project["repositoryIdentity"].as_str())
        .and_then(|name| name.trim_end_matches('/').rsplit('/').next())
        .filter(|name| !name.is_empty())
        .unwrap_or("Cloud project")
        .to_owned()
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CloudProjectGroup {
    pub key: String,
    pub name: String,
    pub project_id: String,
    pub local_space: Option<String>,
}

/// `project`'s sidebar group. `catalog` is every cloud project the account
/// lists (`project` among them); a name match needs it to rule out another
/// cloud repository of the same name.
pub fn cloud_project_group(
    project: &serde_json::Value,
    catalog: &[serde_json::Value],
    spaces: &[Space],
) -> Option<CloudProjectGroup> {
    let project_id = project["projectId"].as_str().filter(|id| !id.is_empty())?;
    let identity = project["repositoryIdentity"]
        .as_str()
        .filter(|id| !id.is_empty());
    // Linked by repository (the checkout's origin remote against the cloud
    // repository), never by a name two repositories can share.
    let wanted = identity.and_then(repository_key);
    let matches = |space: &&Space| {
        wanted.as_ref().is_some_and(|wanted| {
            [
                space.remote_repository.as_deref(),
                space.repository_id.as_deref(),
            ]
            .into_iter()
            .flatten()
            .any(|spelling| repository_key(spelling).as_ref() == Some(wanted))
        })
    };
    // A monorepo subfolder carries the repository's remote too; the
    // repository's root checkout is the project the cloud repository is.
    let matched = spaces
        .iter()
        .filter(matches)
        .min_by_key(|space| (in_repository_subfolder(space), space.created_at, &space.id))
        .or_else(|| unremoted_namesake(project, catalog, spaces));
    let representative = matched.map(|space| crate::view::representative_space(spaces, space));
    Some(CloudProjectGroup {
        key: matched
            .map(crate::view::project_key)
            .unwrap_or_else(|| format!("cloud-project:{project_id}")),
        name: representative
            .map(|space| space.display_name().to_owned())
            .unwrap_or_else(|| cloud_project_short_name(project)),
        project_id: project_id.to_owned(),
        local_space: representative.map(|space| space.id.clone()),
    })
}

/// Find a checkout for execution. Unlike sidebar grouping, a name match
/// or a subdirectory of the repository is not enough to run a chat.
pub fn repository_checkout<'a>(
    spaces: &'a [Space],
    device: &str,
    repository: &str,
) -> Option<&'a Space> {
    let wanted = repository_key(repository)?;
    spaces
        .iter()
        .filter(|space| {
            space.device_id == device && space.git_detected && !in_repository_subfolder(space)
        })
        .filter(|space| {
            space
                .remote_repository
                .as_deref()
                .or(space.repository_id.as_deref())
                .and_then(repository_key)
                .as_ref()
                == Some(&wanted)
        })
        .min_by_key(|space| (space.created_at, &space.id))
}

/// A space below its repository's top level: its identity carries the
/// in-repository path (`commit:<sha>:apps/web`, `host/owner/repo:apps/web`).
fn in_repository_subfolder(space: &Space) -> bool {
    space
        .repository_id
        .as_deref()
        .and_then(crate::view::repository_subfolder)
        .is_some()
}

/// The one local repository project named like the cloud project when no
/// checkout of it says which repository it is (no remote stamped yet, an
/// older engine on another device, no `origin`). A project whose remote
/// names any repository never joins by name, and neither does a name two
/// local projects or two cloud repositories share.
fn unremoted_namesake<'a>(
    project: &serde_json::Value,
    catalog: &[serde_json::Value],
    spaces: &'a [Space],
) -> Option<&'a Space> {
    let name = cloud_project_short_name(project);
    if catalog.iter().any(|other| {
        other["projectId"] != project["projectId"]
            && cloud_project_short_name(other).eq_ignore_ascii_case(&name)
    }) {
        return None;
    }
    let mut found: Option<&Space> = None;
    for space in spaces.iter().filter(|space| {
        !crate::projectless::is_projectless_cwd(Some(&space.path))
            && crate::view::representative_space(spaces, space)
                .display_name()
                .eq_ignore_ascii_case(&name)
    }) {
        // Any stamped remote is known, even one `repository_key` cannot
        // read (a dotless SSH alias such as `gitlab/team/app`).
        let remote = space.remote_repository.is_some()
            || space
                .repository_id
                .as_deref()
                .and_then(repository_key)
                .is_some();
        if remote || !space.git_detected || in_repository_subfolder(space) {
            return None;
        }
        match found {
            Some(other) if crate::view::project_key(other) != crate::view::project_key(space) => {
                return None;
            }
            Some(_) => {}
            None => found = Some(space),
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The phones hold their own copies of this rule to the same cases.
    #[test]
    fn projects_that_read_the_same_show_what_tells_them_apart() {
        let space = |id: &str, device: &str, remote: Option<&str>, path: &str| -> Space {
            serde_json::from_value(serde_json::json!({
                "id": id, "deviceId": device, "path": path, "remoteRepository": remote,
                "createdAt": "2026-01-01T00:00:00Z",
            }))
            .unwrap()
        };
        let spaces = [
            space(
                "a",
                "mac",
                Some("github.com/swarajbachu/zuse"),
                "/work/zuse",
            ),
            space("b", "mac", Some("github.com/opcodehq/zuse"), "/team/zuse"),
            space("c", "mac", None, "/work/notes"),
            space("d", "mac", Some("github.com/acme/web"), "/work/web"),
            space("e", "mac", Some("github.com/acme/web"), "/work/web-2"),
            space("f", "mac", Some("github.com/acme/api"), "/work/api"),
            space("g", "mac", Some("github.com/acme/api"), "/old/api"),
            // The computer already tells this one apart.
            space("h", "linux", Some("github.com/opcodehq/zuse"), "/home/zuse"),
        ];
        assert_eq!(
            repository_labels(&spaces),
            [
                "swarajbachu/zuse",
                "opcodehq/zuse",
                "notes",
                "acme/web (web)",
                "acme/web (web-2)",
                "acme/api (/work/api)",
                "acme/api (/old/api)",
                "opcodehq/zuse",
            ]
        );
    }
}
