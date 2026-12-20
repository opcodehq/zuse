//! Mends half-streamed inline markdown for display (after streamdown's
//! `remend`, ported to zuse's incremental parser).
//!
//! While a block is streaming, an unclosed `**bold`, `*em`, `` `code ``,
//! `~~strike` or `[link](partial-url` parses as literal text; the closing
//! marker's arrival makes the marker characters vanish and restyles the run,
//! so wrap points shift and the paragraph's tail visibly reflows. Appending
//! synthetic closers to the *display* parse keeps styling stable from the
//! moment content follows an opener. Only the display tree sees mended text
//! ([`crate::parser::IncrementalParser::display_tree`]); the canonical tree is
//! untouched, so a marker that genuinely never closes settles honestly — one
//! flip when the row completes — instead of jittering throughout.
//!
//! Repairs, in the spirit of remend's handler set (its katex/html/comparison
//! handlers don't apply here — zuse renders raw HTML literally and has no
//! math):
//! - emphasis parity: `**a`→`**a**`, `*a`→`*a*`, `_a`/`__a`, `~~a`, nested
//!   closers innermost-first (`**a *b` → `**a *b***`), half-streamed closers
//!   completed (`**a*` → `**a**`);
//! - inline code backtick parity (fence-shaped tails never reach here — the
//!   parser gates mending on the last block not being a code block);
//! - links/images: the URL never renders — `[text](partial` and a bare
//!   `[text` both mend to `[text](`[`PENDING_LINK_URL`]`)`, so the link text
//!   shows styled immediately and the settling URL can't collapse the line;
//! - a last line of just `-`/`--`/`=`/`==` after text gets a zero-width space
//!   so a streaming list item is never misread as a setext underline (the
//!   paragraph-flashes-to-heading flicker).
//!
//! The scanner is deliberately approximate (streamdown ships the same
//! trade-off): it prefers "stable and close to the final parse" over exact
//! CommonMark delimiter resolution, because any mid-stream misjudgment is
//! repaired by the very next append or by the settle. Known accepted quirks:
//! intraword `**` closes (`2**3` briefly bolds the `3`), and whitespace-only
//! or marker-only content after an opener leaves the opener literal for a
//! chunk until real content arrives.
//!
//! Cost: one pass over the text plus the returned allocation, and `None`
//! (zero further work) whenever nothing hangs. Callers feed it only the last
//! top-level block of the stream, so per-append work stays O(tail) — the same
//! bound as the incremental reparse itself. remend re-scans the entire
//! accumulated message every delta; feeding just the tail is what makes the
//! port fit zuse's parser.

/// Sentinel destination for a link whose URL is still streaming. The renderer
/// styles it like any link but must not register it as clickable.
pub const PENDING_LINK_URL: &str = "zuse:pending-link";

/// One unclosed emphasis-family delimiter run (`*`, `_`, or `~~`).
struct OpenDelim {
    ch: char,
    len: usize,
    /// Char index just past the run: nesting order for closers, and the
    /// content-must-follow guard.
    pos: usize,
}

/// Repair hanging inline markers in a streaming block's source. Returns
/// `None` when the text needs no repair (the overwhelmingly common case).
pub fn close_hanging(text: &str) -> Option<String> {
    let cs: Vec<(usize, char)> = text.char_indices().collect();
    let n = cs.len();
    let at = |i: usize| cs.get(i).map(|&(_, c)| c);

    let mut delims: Vec<OpenDelim> = Vec::new();
    // Char indices of unmatched `[`.
    let mut brackets: Vec<usize> = Vec::new();
    // Open inline code span: (backtick run length, content char index).
    let mut code: Option<(usize, usize)> = None;
    // Open math span: `1` for `$...$`, `2` for `$$...$$`, `3` for `\(...\)`, `4` for `\[...\]`.
    // Shields `*` and `_` inside LaTeX (e.g. `$\sigma^*(p^k)$`, `$n_1$`) from emphasis mending.
    let mut math: Option<u8> = None;
    // Char index of the last substantive character — content that justifies
    // closing an opener (not whitespace, not a bare marker).
    let mut last_content: Option<usize> = None;
    // Char index of the `]` of a `](…` whose URL runs off the end.
    let mut pending_url: Option<usize> = None;

    let mut i = 0;
    while i < n {
        let c = cs[i].1;
        if code.is_none() && c == '\\' {
            // Check `\(` / `\[` math openers and `\)` / `\]` closers.
            if math.is_none() && at(i + 1) == Some('(') {
                math = Some(3);
                i += 2;
                continue;
            }
            if math.is_none() && at(i + 1) == Some('[') {
                math = Some(4);
                i += 2;
                continue;
            }
            if math == Some(3) && at(i + 1) == Some(')') {
                math = None;
                last_content = Some(i + 1);
                i += 2;
                continue;
            }
            if math == Some(4) && at(i + 1) == Some(']') {
                math = None;
                last_content = Some(i + 1);
                i += 2;
                continue;
            }
            // Escaped char: both literal; the escapee still counts as content.
            if i + 1 < n {
                last_content = Some(i + 1);
            }
            i += 2;
            continue;
        }
        if code.is_none() && c == '$' {
            let run = run_len(&cs, i);
            match (math, run) {
                (Some(2), r) if r >= 2 => {
                    math = None;
                    last_content = Some(i + 1);
                    i += 2;
                    continue;
                }
                (Some(1), 1) => {
                    math = None;
                    last_content = Some(i);
                    i += 1;
                    continue;
                }
                (None, 2) => {
                    math = Some(2);
                    i += 2;
                    continue;
                }
                (None, 1) if at(i + 1).is_some_and(|next| !next.is_whitespace()) => {
                    math = Some(1);
                    i += 1;
                    continue;
                }
                _ => {}
            }
        }
        if math.is_some() {
            last_content = Some(i);
            i += 1;
            continue;
        }
        if c == '`' {
            let run = run_len(&cs, i);
            match code {
                // A span closes only on a run of the opening length.
                Some((open, _)) if run == open => code = None,
                Some(_) => last_content = Some(i + run - 1),
                None => code = Some((run, i + run)),
            }
            i += run;
            continue;
        }
        if code.is_some() {
            last_content = Some(i);
            i += 1;
            continue;
        }
        match c {
            '*' | '_' | '~' => {
                let run = run_len(&cs, i);
                delim(&mut delims, &cs, c, run, i, &mut last_content);
                i += run;
            }
            '[' => {
                brackets.push(i);
                i += 1;
            }
            ']' => {
                if let Some(open) = brackets.pop() {
                    // Emphasis opened inside a completed `[…]` and never
                    // closed there stays literal — as the final parse will
                    // decide too.
                    delims.retain(|d| d.pos < open);
                    if at(i + 1) == Some('(') {
                        // Consume the URL through its balanced `)`.
                        let mut j = i + 2;
                        let mut depth = 0usize;
                        loop {
                            match at(j) {
                                Some('(') => depth += 1,
                                Some(')') if depth == 0 => break,
                                Some(')') => depth -= 1,
                                Some(_) => {}
                                None => {
                                    pending_url = Some(i);
                                    break;
                                }
                            }
                            j += 1;
                        }
                        if pending_url.is_some() {
                            break;
                        }
                        last_content = Some(j);
                        i = j + 1;
                        continue;
                    }
                }
                last_content = Some(i);
                i += 1;
            }
            c if c.is_whitespace() => i += 1,
            _ => {
                last_content = Some(i);
                i += 1;
            }
        }
    }

    // Text ends inside a link/image URL: drop the partial URL, keep the text.
    if let Some(close) = pending_url {
        let byte = cs[close].0;
        return Some(format!("{}]({PENDING_LINK_URL})", &text[..byte]));
    }

    // Collect closers innermost-first (descending open position). A `[` open
    // splits the emphasis closers naturally: delimiters opened inside the
    // link text close before the `](…)`, ones opened before it close after.
    let mut pending: Vec<(usize, String)> = Vec::new();
    if let Some((ticks, cpos)) = code
        && last_content.is_some_and(|lc| lc >= cpos)
    {
        pending.push((cpos, "`".repeat(ticks)));
    }
    for d in &delims {
        if last_content.is_some_and(|lc| lc >= d.pos) {
            pending.push((d.pos, d.ch.to_string().repeat(d.len)));
        }
    }
    if let Some(&open) = brackets.last()
        && last_content.is_some_and(|lc| lc > open)
    {
        pending.push((open, format!("]({PENDING_LINK_URL})")));
    }
    pending.sort_by_key(|b| std::cmp::Reverse(b.0));
    let closers: String = pending.into_iter().map(|(_, s)| s).collect();

    // A trailing line of only `-`/`--`/`=`/`==` under text is a setext
    // underline (or hr) to the parser but almost always a streaming list
    // item; a zero-width space breaks the reading invisibly until the next
    // characters decide. (Streamdown's setext handler, verbatim trick.)
    let setext = setext_partial(text);

    if closers.is_empty() && !setext {
        return None;
    }
    if setext {
        // Closers belong to the paragraph content above the underline line.
        let nl = text.rfind('\n');
        return Some(match (nl, closers.is_empty()) {
            (Some(nl), false) => {
                format!("{}{closers}{}\u{200B}", &text[..nl], &text[nl..])
            }
            _ => format!("{text}\u{200B}"),
        });
    }
    // Insert before trailing whitespace: a closer after a trailing space is
    // not right-flanking and would not close (remend trims the space for the
    // same reason).
    let end = text.trim_end().len();
    Some(format!("{}{closers}{}", &text[..end], &text[end..]))
}

fn run_len(cs: &[(usize, char)], i: usize) -> usize {
    let c = cs[i].1;
    cs[i..].iter().take_while(|&&(_, x)| x == c).count()
}

/// Match or open one delimiter run. Closes against the innermost same-char
/// opener (partially, for half-streamed closers like `**a*`); delimiters
/// opened after a consumed opener were inside the closed span and stay
/// literal, exactly as the final parse treats them.
fn delim(
    delims: &mut Vec<OpenDelim>,
    cs: &[(usize, char)],
    c: char,
    run: usize,
    i: usize,
    last_content: &mut Option<usize>,
) {
    let end = i + run;
    // GFM strikethrough is `~~` only; longer tilde runs are literal. A run of
    // one may still be the half-streamed first tilde of a closing `~~`, so it
    // proceeds to the matcher (but never opens).
    if c == '~' && run > 2 {
        *last_content = Some(end - 1);
        return;
    }
    let prev = i.checked_sub(1).map(|p| cs[p].1);
    let next = cs.get(end).map(|&(_, c)| c);
    let word = |c: Option<char>| c.is_some_and(char::is_alphanumeric);
    // Intraword `_` never delimits (CommonMark); intraword single `*` is
    // treated the same, conservatively — `2*3` must not flash italic.
    if word(prev) && word(next) && (c == '_' || (c == '*' && run == 1)) {
        *last_content = Some(end - 1);
        return;
    }
    let can_close = prev.is_some_and(|c| !c.is_whitespace());
    let can_open = next.is_some_and(|c| !c.is_whitespace());
    let mut rest = run;
    if can_close && let Some(k) = delims.iter().rposition(|d| d.ch == c) {
        let take = rest.min(delims[k].len);
        delims[k].len -= take;
        rest -= take;
        let keep = if delims[k].len == 0 { k } else { k + 1 };
        delims.truncate(keep);
    }
    if rest > 0 {
        // A lone `~` never opens; `~` entries of len 1 exist only as the
        // remainder of a half-streamed closer.
        if can_open && (c != '~' || rest == 2) {
            delims.push(OpenDelim {
                ch: c,
                len: rest,
                pos: end,
            });
        } else {
            *last_content = Some(end - 1);
        }
    }
}

/// Last line is only 1–2 `-` or `=` (no trailing whitespace) under a
/// non-empty line — the incomplete-setext ambiguity.
fn setext_partial(text: &str) -> bool {
    let Some(nl) = text.rfind('\n') else {
        return false;
    };
    let last = &text[nl + 1..];
    let trimmed = last.trim_start();
    let underline =
        |c: char| !trimmed.is_empty() && trimmed.len() <= 2 && trimmed.chars().all(|x| x == c);
    (underline('-') || underline('='))
        && text[..nl]
            .lines()
            .last()
            .is_some_and(|l| !l.trim().is_empty())
}
