//! Review comments pinned to lines in a diff or editable workspace file,
//! staged on the composer and folded into the next prompt as plain text.
//!
//! [`with_comments`] appends them; [`extract_badge`] reads the same block back
//! out for the transcript. There is no second data model.

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CommentSide {
    Old,
    New,
}

impl CommentSide {
    pub fn tag(self) -> &'static str {
        match self {
            Self::Old => "L",
            Self::New => "R",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CommentSource {
    Diff {
        side: CommentSide,
        old_path: Option<String>,
    },
    File,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReviewComment {
    pub id: String,
    /// The current workspace path. For an old-side diff comment on a renamed
    /// file, [`Self::cite_path`] returns the pre-rename path instead.
    pub path: String,
    pub line: u32,
    pub body: String,
    pub source: CommentSource,
}

impl ReviewComment {
    /// Create a comment anchored to one side of a diff.
    pub fn new(
        path: impl Into<String>,
        side: CommentSide,
        line: u32,
        body: impl Into<String>,
    ) -> Self {
        Self {
            id: uuid::Uuid::new_v4().to_string(),
            path: path.into(),
            line,
            body: body.into(),
            source: CommentSource::Diff {
                side,
                old_path: None,
            },
        }
    }

    /// Create a comment anchored to the current contents of an editable file.
    pub fn file(path: impl Into<String>, line: u32, body: impl Into<String>) -> Self {
        Self {
            id: uuid::Uuid::new_v4().to_string(),
            path: path.into(),
            line,
            body: body.into(),
            source: CommentSource::File,
        }
    }

    /// Tag the comment with the file's pre-rename path so an `Old`-side line
    /// cites where that line actually lives.
    pub fn renamed_from(mut self, old_path: Option<impl Into<String>>) -> Self {
        if let CommentSource::Diff {
            old_path: current, ..
        } = &mut self.source
        {
            *current = old_path.map(Into::into);
        }
        self
    }

    pub fn diff_anchor(&self) -> Option<(CommentSide, u32)> {
        match self.source {
            CommentSource::Diff { side, .. } => Some((side, self.line)),
            CommentSource::File => None,
        }
    }

    pub fn is_file(&self) -> bool {
        matches!(self.source, CommentSource::File)
    }

    pub fn side(&self) -> Option<CommentSide> {
        match self.source {
            CommentSource::Diff { side, .. } => Some(side),
            CommentSource::File => None,
        }
    }

    /// The path the line number is valid in. An `Old`-side line only exists in
    /// the pre-rename file, so citing `path` there points the agent at a line
    /// of a file that never held it.
    pub fn cite_path(&self) -> &str {
        match &self.source {
            CommentSource::Diff {
                side: CommentSide::Old,
                old_path,
            } => old_path.as_deref().unwrap_or(&self.path),
            CommentSource::Diff { .. } | CommentSource::File => &self.path,
        }
    }

    pub fn location(&self) -> String {
        format!("{}:{}", self.cite_path(), self.line)
    }
}

pub const COMMENT_ONLY_TEXT: &str = "Address the review comments below.";

pub const COMMENT_BLOCK_HEADER: &str = "Comments on the diff (each cites the file and line it belongs to; L = line number in the original file, R = in the changed file):";
pub const REVIEW_COMMENT_BLOCK_HEADER: &str =
    "Review comments (each cites the workspace file and line it belongs to):";

fn side_marker(side: CommentSide) -> String {
    format!(" ({}): ", side.tag())
}

pub fn with_comments(text: &str, comments: &[ReviewComment]) -> String {
    if comments.is_empty() {
        return text.to_string();
    }
    let bullets: Vec<String> = comments
        .iter()
        .map(|comment| {
            let body = comment.body.trim().replace('\n', "\n  ");
            let separator = comment
                .side()
                .map(side_marker)
                .unwrap_or_else(|| ": ".to_string());
            format!("- {}{separator}{body}", comment.location())
        })
        .collect();
    let body = if text.is_empty() {
        COMMENT_ONLY_TEXT
    } else {
        text
    };
    let header = if comments.iter().all(|comment| !comment.is_file()) {
        COMMENT_BLOCK_HEADER
    } else {
        REVIEW_COMMENT_BLOCK_HEADER
    };
    format!("{body}\n\n{header}\n{}", bullets.join("\n"))
}

/// [`crate::badges::Extractor`] for the comment block. Matched only as a whole
/// trailing block, so a prompt quoting the header mid-body is left alone.
pub fn extract_badge(text: &str) -> Option<(String, crate::badges::MessageBadge)> {
    let markers = [
        format!("\n\n{COMMENT_BLOCK_HEADER}\n"),
        format!("\n\n{REVIEW_COMMENT_BLOCK_HEADER}\n"),
    ];
    let (at, marker) = markers
        .iter()
        .filter_map(|marker| text.rfind(marker).map(|at| (at, marker)))
        .max_by_key(|(at, _)| *at)?;
    let block = &text[at + marker.len()..];
    if block.is_empty()
        || !block
            .lines()
            .all(|line| line.starts_with("- ") || line.starts_with("  "))
    {
        return None;
    }
    let details = parse_bullets(block);
    if details.is_empty() {
        return None;
    }
    Some((
        text[..at].to_string(),
        crate::badges::MessageBadge {
            icon: crate::icons::CHAT_ROUND_LINE,
            label: chip_label(details.len()).into(),
            details,
            markdown: None,
        },
    ))
}

/// The words and review comments [`with_comments`] folded into `text`. A
/// comment on the original side of a renamed file comes back on the path it
/// cites, the one name the message has.
pub(crate) fn extract_comments(text: &str) -> Option<(String, Vec<ReviewComment>)> {
    let (words, block) = extract_badge(text)?;
    let comments = block
        .details
        .iter()
        .map(|detail| {
            let (path, line) = detail.location.rsplit_once(':')?;
            let line = line.parse().ok()?;
            let body = detail.body.to_string();
            let side = [CommentSide::Old, CommentSide::New]
                .into_iter()
                .find(|side| detail.tag.as_ref().is_some_and(|tag| &**tag == side.tag()));
            Some(match side {
                Some(side) => ReviewComment::new(path, side, line, body),
                None => ReviewComment::file(path, line, body),
            })
        })
        .collect::<Option<_>>()?;
    let words = if words == COMMENT_ONLY_TEXT {
        String::new()
    } else {
        words
    };
    Some((words, comments))
}

fn parse_bullets(block: &str) -> Vec<crate::badges::BadgeDetail> {
    let mut details: Vec<crate::badges::BadgeDetail> = Vec::new();
    for line in block.lines() {
        let Some(bullet) = line.strip_prefix("- ") else {
            if let (Some(indented), Some(last)) = (line.strip_prefix("  "), details.last_mut()) {
                last.body = format!("{}\n{indented}", last.body).into();
            }
            continue;
        };
        // Earliest marker wins: a body may contain "(L): " itself, and matching
        // that would swallow the body into the location.
        let split = [CommentSide::Old, CommentSide::New]
            .into_iter()
            .filter_map(|side| {
                let marker = side_marker(side);
                bullet.find(&marker).map(|at| (at, marker.len(), side))
            })
            .min_by_key(|(at, _, _)| *at);
        let file_split = split_file_bullet(bullet);
        if let Some((at, location, body)) = file_split
            && split.is_none_or(|(side_at, _, _)| at < side_at)
        {
            details.push(crate::badges::BadgeDetail {
                location: location.into(),
                tag: None,
                body: body.into(),
            });
            continue;
        }
        if let Some((at, marker_len, side)) = split {
            details.push(crate::badges::BadgeDetail {
                location: bullet[..at].into(),
                tag: Some(side.tag().into()),
                body: bullet[at + marker_len..].into(),
            });
            continue;
        }
        if let Some((_, location, body)) = file_split {
            details.push(crate::badges::BadgeDetail {
                location: location.into(),
                tag: None,
                body: body.into(),
            });
        }
    }
    details
}

fn split_file_bullet(bullet: &str) -> Option<(usize, &str, &str)> {
    bullet.match_indices(": ").find_map(|(at, separator)| {
        let location = &bullet[..at];
        let (_, line) = location.rsplit_once(':')?;
        line.parse::<u32>().ok()?;
        Some((at, location, &bullet[at + separator.len()..]))
    })
}

pub fn chip_label(count: usize) -> String {
    if count == 1 {
        "1 comment".to_string()
    } else {
        format!("{count} comments")
    }
}

pub const CARD_PAD_V: f32 = 20.0;
pub const CARD_HEADER_HEIGHT: f32 = 22.0;
pub const CARD_LINE_HEIGHT: f32 = 18.0;
pub const DRAFT_CARD_HEIGHT: f32 = 116.0;
pub const COMMENT_ADDER_SIZE: f32 = 16.0;
const CARD_GAP: f32 = 6.0;
const CARD_WRAP_COLUMNS: usize = 64;
const CARD_MAX_LINES: usize = 8;

/// Wraps are guessed, not measured: the changes pane sizes bodies by arithmetic
/// to drive the fold tween, and a measured card would desync it.
pub fn card_body_lines(body: &str) -> usize {
    body.lines()
        .map(|line| line.chars().count().div_ceil(CARD_WRAP_COLUMNS).max(1))
        .sum::<usize>()
        .clamp(1, CARD_MAX_LINES)
}

pub fn card_height(body: &str) -> f32 {
    CARD_PAD_V + CARD_HEADER_HEIGHT + card_body_lines(body) as f32 * CARD_LINE_HEIGHT + CARD_GAP
}
