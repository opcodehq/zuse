/// Capture consumes the rest of the command line as a single path.
pub fn capture_path(line: &str) -> Option<&str> {
    let (command, path) = line.trim().split_once(char::is_whitespace)?;
    (command == "capture").then(|| path.trim())
}
