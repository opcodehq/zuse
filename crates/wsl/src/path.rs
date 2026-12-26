//! Folders inside a distribution as Windows names them:
//! `\\wsl.localhost\Ubuntu\home\me\app` is `/home/me/app` in `Ubuntu`.
use crate::distro::valid_name;

/// A folder inside a distribution.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DistroPath {
    pub distro: String,
    /// Absolute, with forward slashes.
    pub path: String,
}

/// The distribution folder a Windows path names, or `None` for any other
/// path. Spaces at the end belong to the folder's name and are kept.
pub fn parse_unc(path: &str) -> Option<DistroPath> {
    let path = path.trim_start().replace('/', "\\");
    // The system folder picker may answer with the verbatim form.
    let rest = match path.get(..8) {
        Some(verbatim) if verbatim.eq_ignore_ascii_case(r"\\?\UNC\") => &path[8..],
        _ => path.strip_prefix(r"\\")?,
    };
    let (host, rest) = rest.split_once('\\')?;
    if !host.eq_ignore_ascii_case("wsl.localhost") && !host.eq_ignore_ascii_case("wsl$") {
        return None;
    }
    let (distro, rest) = rest.split_once('\\').unwrap_or((rest, ""));
    if !valid_name(distro) {
        return None;
    }
    let parts: Vec<&str> = rest.split('\\').filter(|part| !part.is_empty()).collect();
    Some(DistroPath {
        distro: distro.to_owned(),
        path: format!("/{}", parts.join("/")),
    })
}

/// How a Windows app opens `path` inside `distro`.
pub fn to_unc(distro: &str, path: &str) -> String {
    format!(r"\\wsl.localhost\{distro}{}", path.replace('/', "\\"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_names_for_distribution_folders_become_linux_paths() {
        for (path, distro, expected) in [
            (
                r"\\wsl.localhost\Ubuntu\home\me\app",
                "Ubuntu",
                "/home/me/app",
            ),
            (r"\\WSL$\Ubuntu-22.04\srv", "Ubuntu-22.04", "/srv"),
            (r"\\?\UNC\wsl.localhost\Debian\home\", "Debian", "/home"),
            ("//wsl.localhost/Debian/home/me", "Debian", "/home/me"),
            (r"\\wsl.localhost\My Distro", "My Distro", "/"),
            (
                r"\\wsl.localhost\Ubuntu\home\trailing ",
                "Ubuntu",
                "/home/trailing ",
            ),
        ] {
            let parsed = parse_unc(path).unwrap_or_else(|| panic!("{path}"));
            assert_eq!(
                (parsed.distro.as_str(), parsed.path.as_str()),
                (distro, expected)
            );
        }
    }

    #[test]
    fn other_paths_stay_on_windows() {
        for path in [
            r"C:\Users\me",
            r"\\server\share\home",
            r"\\wsl.localhost",
            r"\\wsl.localhost\..\home",
            "/home/me",
            "",
            "é\\\\",
        ] {
            assert_eq!(parse_unc(path), None, "{path}");
        }
    }

    #[test]
    fn a_linux_path_opens_from_windows() {
        let unc = to_unc("Ubuntu", "/home/me/app");
        assert_eq!(unc, r"\\wsl.localhost\Ubuntu\home\me\app");
        assert_eq!(parse_unc(&unc).unwrap().path, "/home/me/app");
    }
}
