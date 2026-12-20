//! Pure-Rust LaTeX math parser, AST, and inline Unicode/styled-run formatter.
//!
//! Shared between the markdown crate (which keeps UI-free) and any frontend
//! that wants either:
//! - rich inline runs ([`format_inline`]) for single-line / wrapped text
//!   engines like GPUI `StyledText`, or
//! - a structured 2D [`MathNode`] AST ([`parse_latex`]) for full mathematical
//!   typesetting of display math blocks (stacked fractions, radicals, big
//!   operators with limits, matrices, aligned equations).

/// Visual font style for a math atom.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum MathStyle {
    /// Upright roman (digits, operators, named functions, `\mathrm`, `\text`).
    #[default]
    Normal,
    /// Math italic (default for Latin variables).
    Italic,
    /// Upright bold (`\mathbf`, `\textbf`).
    Bold,
    /// Bold italic (`\boldsymbol`, `\bm`).
    BoldItalic,
    /// Monospace (`\mathtt`).
    Mono,
}

/// Accent / decoration over or under a math sub-expression.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AccentKind {
    Hat,
    Bar,
    Overline,
    Underline,
    Tilde,
    Vec,
    Dot,
    Ddot,
}

/// Horizontal spacing width.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SpaceKind {
    /// `\,` thin space
    Thin,
    /// `\:` / `\;` medium space
    Medium,
    /// `\quad`
    Quad,
    /// `\qquad`
    QQuad,
}

/// Column alignment policy for matrix / array / aligned environments.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MatrixAlign {
    /// Centered columns (`pmatrix`, `bmatrix`, `matrix`, `gathered`).
    Center,
    /// Left-aligned columns (`cases`).
    Left,
    /// Right-left alternating pairs (`aligned`, `align`, `align*`, `split`).
    Aligned,
}

/// A parsed LaTeX math node.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MathNode {
    /// Text atom (variable, number, Greek letter, symbol, operator, or `\text`).
    Text {
        text: String,
        style: MathStyle,
        /// Binary/relational operator that takes thin padding around it.
        is_operator: bool,
    },
    /// Horizontal sequence of nodes.
    Row(Vec<MathNode>),
    /// Fraction (`\frac`, `\dfrac`, `\tfrac`) or binomial (`\binom`, `bar: false`).
    Frac {
        num: Box<MathNode>,
        den: Box<MathNode>,
        bar: bool,
    },
    /// Radical `\sqrt[index]{body}`.
    Sqrt {
        index: Option<Box<MathNode>>,
        body: Box<MathNode>,
    },
    /// Scripted base: `base^{sup}_{sub}`.
    /// When `limits` is true (e.g. `\sum`, `\prod`, `\lim`), display renderers
    /// stack `sub`/`sup` below and above `base`.
    Scripts {
        base: Box<MathNode>,
        sub: Option<Box<MathNode>>,
        sup: Option<Box<MathNode>>,
        limits: bool,
    },
    /// Stretchy delimited group (`\left( ... \right)`).
    Delimited {
        left: String,
        right: String,
        body: Box<MathNode>,
    },
    /// Accented expression (`\hat{x}`, `\overline{AB}`, `\vec{v}`).
    Accent {
        kind: AccentKind,
        body: Box<MathNode>,
    },
    /// Multi-row / multi-column matrix, cases, or aligned equations.
    Matrix {
        left: String,
        right: String,
        rows: Vec<Vec<MathNode>>,
        align: MatrixAlign,
    },
    /// Explicit horizontal space.
    Space(SpaceKind),
}

/// One styled text span produced by [`format_inline`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InlineMathSpan {
    pub text: String,
    pub style: MathStyle,
}

/// Parse a LaTeX math expression into a [`MathNode`] AST.
///
/// Infallible: unknown commands or malformed syntax degrade gracefully to
/// readable text rather than failing the whole expression.
pub fn parse_latex(input: &str) -> MathNode {
    let mut parser = LatexParser::new(input);
    let nodes = parser.parse_sequence(StopAt::End);
    collapse_row(nodes)
}

/// Format a LaTeX math expression as styled inline spans suitable for a
/// flowing text renderer (`StyledText` / `TextRun`).
pub fn format_inline(latex: &str) -> Vec<InlineMathSpan> {
    let ast = parse_latex(latex);
    let mut out = Vec::new();
    emit_inline(&ast, &mut out);
    merge_inline_spans(out)
}

/// Plain-text Unicode rendering of a LaTeX math expression (for search,
/// plain-text copy, or surfaces without per-span italic control).
pub fn format_plain(latex: &str) -> String {
    format_inline(latex).into_iter().map(|s| s.text).collect()
}

// ---------------------------------------------------------------------------
// Recursive-descent LaTeX parser
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum StopAt {
    End,
    CloseBrace,
    RightDelim,
    EndEnv,
}

struct LatexParser<'a> {
    src: &'a str,
    pos: usize,
}

impl<'a> LatexParser<'a> {
    fn new(src: &'a str) -> Self {
        Self { src, pos: 0 }
    }

    fn rest(&self) -> &'a str {
        &self.src[self.pos..]
    }

    fn peek(&self) -> Option<char> {
        self.rest().chars().next()
    }

    fn bump(&mut self) -> Option<char> {
        let ch = self.peek()?;
        self.pos += ch.len_utf8();
        Some(ch)
    }

    fn skip_whitespace(&mut self) {
        while let Some(ch) = self.peek() {
            if ch.is_whitespace() {
                self.pos += ch.len_utf8();
            } else if ch == '%' {
                // LaTeX comment to end of line.
                while let Some(c) = self.bump() {
                    if c == '\n' {
                        break;
                    }
                }
            } else {
                break;
            }
        }
    }

    fn starts_with(&self, s: &str) -> bool {
        self.rest().starts_with(s)
    }

    fn consume_str(&mut self, s: &str) -> bool {
        if self.starts_with(s) {
            self.pos += s.len();
            true
        } else {
            false
        }
    }

    /// Read a control sequence name after the leading `\`.
    fn read_command_name(&mut self) -> &'a str {
        let start = self.pos;
        match self.peek() {
            Some(ch) if ch.is_ascii_alphabetic() => {
                while let Some(c) = self.peek() {
                    if c.is_ascii_alphabetic() {
                        self.pos += 1;
                    } else {
                        break;
                    }
                }
                // Trailing `*` on commands like `\operatorname*` is handled by callers if needed.
                &self.src[start..self.pos]
            }
            Some(ch) => {
                self.pos += ch.len_utf8();
                &self.src[start..self.pos]
            }
            None => "",
        }
    }

    fn parse_sequence(&mut self, stop: StopAt) -> Vec<MathNode> {
        let mut items = Vec::new();
        loop {
            self.skip_whitespace();
            let Some(ch) = self.peek() else {
                break;
            };
            match stop {
                StopAt::CloseBrace if ch == '}' => {
                    self.bump();
                    break;
                }
                StopAt::RightDelim
                    if self.starts_with(r"\right") && !is_alpha_after(self.rest(), 6) =>
                {
                    break;
                }
                StopAt::EndEnv => {
                    if ch == '&' || self.starts_with(r"\\") {
                        break;
                    }
                    if self.starts_with(r"\end") && !is_alpha_after(self.rest(), 4) {
                        break;
                    }
                }
                _ => {}
            }
            // Infix `\over` / `\choose` inside a brace group or top-level.
            if self.starts_with(r"\over") && !is_alpha_after(self.rest(), 5) {
                self.pos += 5;
                let den = self.parse_sequence(stop);
                let num = collapse_row(items);
                return vec![MathNode::Frac {
                    num: Box::new(num),
                    den: Box::new(collapse_row(den)),
                    bar: true,
                }];
            }
            if self.starts_with(r"\choose") && !is_alpha_after(self.rest(), 7) {
                self.pos += 7;
                let den = self.parse_sequence(stop);
                let num = collapse_row(items);
                return vec![MathNode::Frac {
                    num: Box::new(num),
                    den: Box::new(collapse_row(den)),
                    bar: false,
                }];
            }
            if let Some(node) = self.parse_atom_with_scripts() {
                items.push(node);
            }
        }
        items
    }

    fn parse_atom_with_scripts(&mut self) -> Option<MathNode> {
        let mut base = self.parse_atom()?;
        let mut sub: Option<MathNode> = None;
        let mut sup: Option<MathNode> = None;
        let mut limits_override: Option<bool> = None;

        loop {
            self.skip_whitespace();
            if self.starts_with(r"\limits") && !is_alpha_after(self.rest(), 7) {
                self.pos += 7;
                limits_override = Some(true);
                continue;
            }
            if self.starts_with(r"\nolimits") && !is_alpha_after(self.rest(), 9) {
                self.pos += 9;
                limits_override = Some(false);
                continue;
            }
            match self.peek() {
                Some('^') => {
                    self.bump();
                    let arg = self.parse_required_arg();
                    sup = Some(match sup {
                        Some(prev) => MathNode::Row(vec![prev, arg]),
                        None => arg,
                    });
                }
                Some('_') => {
                    self.bump();
                    let arg = self.parse_required_arg();
                    sub = Some(match sub {
                        Some(prev) => MathNode::Row(vec![prev, arg]),
                        None => arg,
                    });
                }
                Some('\'') => {
                    let mut primes = String::new();
                    while self.peek() == Some('\'') {
                        self.bump();
                        primes.push('′');
                    }
                    let prime_node = MathNode::Text {
                        text: primes,
                        style: MathStyle::Normal,
                        is_operator: false,
                    };
                    // Attach primes directly as a superscript or append to base.
                    if sup.is_none() && sub.is_none() {
                        base = MathNode::Row(vec![base, prime_node]);
                    } else {
                        sup = Some(match sup {
                            Some(prev) => MathNode::Row(vec![prev, prime_node]),
                            None => prime_node,
                        });
                    }
                }
                _ => break,
            }
        }

        if sub.is_some() || sup.is_some() {
            let default_limits = is_big_operator(&base);
            Some(MathNode::Scripts {
                base: Box::new(base),
                sub: sub.map(Box::new),
                sup: sup.map(Box::new),
                limits: limits_override.unwrap_or(default_limits),
            })
        } else {
            Some(base)
        }
    }

    fn parse_required_arg(&mut self) -> MathNode {
        self.skip_whitespace();
        if self.peek() == Some('{') {
            self.bump();
            collapse_row(self.parse_sequence(StopAt::CloseBrace))
        } else {
            self.parse_atom().unwrap_or_else(empty_node)
        }
    }

    fn parse_optional_bracket_arg(&mut self) -> Option<MathNode> {
        self.skip_whitespace();
        if self.peek() != Some('[') {
            return None;
        }
        self.bump();
        let start = self.pos;
        let mut depth = 1usize;
        while let Some(ch) = self.bump() {
            match ch {
                '[' => depth += 1,
                ']' => {
                    depth -= 1;
                    if depth == 0 {
                        let inner = &self.src[start..self.pos - 1];
                        return Some(parse_latex(inner));
                    }
                }
                '\\' => {
                    let _ = self.bump();
                }
                _ => {}
            }
        }
        Some(parse_latex(&self.src[start..self.pos]))
    }

    fn parse_raw_braced(&mut self) -> String {
        self.skip_whitespace();
        if self.peek() != Some('{') {
            return self.bump().map(|c| c.to_string()).unwrap_or_default();
        }
        self.bump();
        let start = self.pos;
        let mut depth = 1usize;
        while let Some(ch) = self.bump() {
            match ch {
                '{' => depth += 1,
                '}' => {
                    depth -= 1;
                    if depth == 0 {
                        return self.src[start..self.pos - 1].to_string();
                    }
                }
                '\\' => {
                    let _ = self.bump();
                }
                _ => {}
            }
        }
        self.src[start..self.pos].to_string()
    }

    fn parse_delimiter(&mut self) -> String {
        self.skip_whitespace();
        match self.peek() {
            Some('.') => {
                self.bump();
                String::new()
            }
            Some('\\') => {
                self.bump();
                let cmd = self.read_command_name();
                match cmd {
                    "{" => "{".into(),
                    "}" => "}".into(),
                    "|" | "Vert" | "lVert" | "rVert" => "‖".into(),
                    "vert" | "lvert" | "rvert" => "|".into(),
                    "lfloor" => "⌊".into(),
                    "rfloor" => "⌋".into(),
                    "lceil" => "⌈".into(),
                    "rceil" => "⌉".into(),
                    "langle" => "⟨".into(),
                    "rangle" => "⟩".into(),
                    "backslash" => "\\".into(),
                    other => other.into(),
                }
            }
            Some(ch) => {
                self.bump();
                ch.to_string()
            }
            None => String::new(),
        }
    }

    fn parse_atom(&mut self) -> Option<MathNode> {
        self.skip_whitespace();
        let ch = self.peek()?;
        match ch {
            '{' => {
                self.bump();
                Some(collapse_row(self.parse_sequence(StopAt::CloseBrace)))
            }
            '}' => {
                // Unmatched closing brace — consume so we never loop forever.
                self.bump();
                None
            }
            '\\' => {
                self.bump();
                let cmd = self.read_command_name();
                self.parse_command(cmd)
            }
            '0'..='9' => {
                let start = self.pos;
                while let Some(c) = self.peek() {
                    if c.is_ascii_digit() || c == '.' {
                        self.pos += 1;
                    } else {
                        break;
                    }
                }
                Some(MathNode::Text {
                    text: self.src[start..self.pos].to_string(),
                    style: MathStyle::Normal,
                    is_operator: false,
                })
            }
            'a'..='z' | 'A'..='Z' => {
                self.bump();
                Some(MathNode::Text {
                    text: ch.to_string(),
                    style: MathStyle::Italic,
                    is_operator: false,
                })
            }
            '-' => {
                self.bump();
                Some(MathNode::Text {
                    text: "−".into(),
                    style: MathStyle::Normal,
                    is_operator: true,
                })
            }
            '+' | '=' | '<' | '>' => {
                self.bump();
                Some(MathNode::Text {
                    text: ch.to_string(),
                    style: MathStyle::Normal,
                    is_operator: true,
                })
            }
            '*' => {
                self.bump();
                Some(MathNode::Text {
                    text: "∗".into(),
                    style: MathStyle::Normal,
                    is_operator: false,
                })
            }
            '~' => {
                self.bump();
                Some(MathNode::Space(SpaceKind::Thin))
            }
            '^' | '_' => {
                // Orphan script with empty base.
                Some(empty_node())
            }
            _ => {
                self.bump();
                Some(MathNode::Text {
                    text: ch.to_string(),
                    style: MathStyle::Normal,
                    is_operator: false,
                })
            }
        }
    }

    fn parse_command(&mut self, cmd: &str) -> Option<MathNode> {
        match cmd {
            // Fractions & binomials
            "frac" | "dfrac" | "tfrac" | "cfrac" => {
                let num = self.parse_required_arg();
                let den = self.parse_required_arg();
                Some(MathNode::Frac {
                    num: Box::new(num),
                    den: Box::new(den),
                    bar: true,
                })
            }
            "binom" | "dbinom" | "tbinom" => {
                let num = self.parse_required_arg();
                let den = self.parse_required_arg();
                Some(MathNode::Delimited {
                    left: "(".into(),
                    right: ")".into(),
                    body: Box::new(MathNode::Frac {
                        num: Box::new(num),
                        den: Box::new(den),
                        bar: false,
                    }),
                })
            }
            // Roots
            "sqrt" => {
                let index = self.parse_optional_bracket_arg().map(Box::new);
                let body = self.parse_required_arg();
                Some(MathNode::Sqrt {
                    index,
                    body: Box::new(body),
                })
            }
            // Stretchy delimiters
            "left" => {
                let left = self.parse_delimiter();
                let body = collapse_row(self.parse_sequence(StopAt::RightDelim));
                let right = if self.consume_str(r"\right") {
                    self.parse_delimiter()
                } else {
                    String::new()
                };
                Some(MathNode::Delimited {
                    left,
                    right,
                    body: Box::new(body),
                })
            }
            "big" | "Big" | "bigg" | "Bigg" | "bigl" | "bigr" | "Bigl" | "Bigr" | "biggl"
            | "biggr" | "Biggl" | "Biggr" | "bigm" | "Bigm" | "biggm" | "Biggm" => {
                let delim = self.parse_delimiter();
                Some(MathNode::Text {
                    text: delim,
                    style: MathStyle::Normal,
                    is_operator: false,
                })
            }
            // Environments
            "begin" => {
                let env = self.parse_raw_braced();
                Some(self.parse_environment(&env))
            }
            // Text & font styles
            "text" | "textrm" | "mbox" | "hbox" => {
                let raw = self.parse_raw_braced();
                Some(MathNode::Text {
                    text: unescape_text(&raw),
                    style: MathStyle::Normal,
                    is_operator: false,
                })
            }
            "textbf" => {
                let raw = self.parse_raw_braced();
                Some(MathNode::Text {
                    text: unescape_text(&raw),
                    style: MathStyle::Bold,
                    is_operator: false,
                })
            }
            "textit" | "emph" => {
                let raw = self.parse_raw_braced();
                Some(MathNode::Text {
                    text: unescape_text(&raw),
                    style: MathStyle::Italic,
                    is_operator: false,
                })
            }
            "mathrm" | "operatorname" => {
                let _ = self.consume_str("*");
                let arg = self.parse_required_arg();
                Some(restyle(arg, MathStyle::Normal))
            }
            "mathbf" | "bf" => {
                let arg = self.parse_required_arg();
                Some(restyle(arg, MathStyle::Bold))
            }
            "boldsymbol" | "bm" => {
                let arg = self.parse_required_arg();
                Some(restyle(arg, MathStyle::BoldItalic))
            }
            "mathit" => {
                let arg = self.parse_required_arg();
                Some(restyle(arg, MathStyle::Italic))
            }
            "mathtt" | "texttt" => {
                let raw = self.parse_raw_braced();
                Some(MathNode::Text {
                    text: unescape_text(&raw),
                    style: MathStyle::Mono,
                    is_operator: false,
                })
            }
            "mathsf" => {
                let arg = self.parse_required_arg();
                Some(restyle(arg, MathStyle::Normal))
            }
            "mathbb" => {
                let raw = self.parse_raw_braced();
                Some(MathNode::Text {
                    text: map_blackboard(&raw),
                    style: MathStyle::Normal,
                    is_operator: false,
                })
            }
            "mathcal" | "mathscr" => {
                let raw = self.parse_raw_braced();
                Some(MathNode::Text {
                    text: map_calligraphic(&raw),
                    style: MathStyle::Normal,
                    is_operator: false,
                })
            }
            "mathfrak" => {
                let raw = self.parse_raw_braced();
                Some(MathNode::Text {
                    text: map_fraktur(&raw),
                    style: MathStyle::Normal,
                    is_operator: false,
                })
            }
            // Accents
            "hat" | "widehat" => Some(MathNode::Accent {
                kind: AccentKind::Hat,
                body: Box::new(self.parse_required_arg()),
            }),
            "bar" => Some(MathNode::Accent {
                kind: AccentKind::Bar,
                body: Box::new(self.parse_required_arg()),
            }),
            "overline" => Some(MathNode::Accent {
                kind: AccentKind::Overline,
                body: Box::new(self.parse_required_arg()),
            }),
            "underline" => Some(MathNode::Accent {
                kind: AccentKind::Underline,
                body: Box::new(self.parse_required_arg()),
            }),
            "tilde" | "widetilde" => Some(MathNode::Accent {
                kind: AccentKind::Tilde,
                body: Box::new(self.parse_required_arg()),
            }),
            "vec" | "overrightarrow" => Some(MathNode::Accent {
                kind: AccentKind::Vec,
                body: Box::new(self.parse_required_arg()),
            }),
            "dot" => Some(MathNode::Accent {
                kind: AccentKind::Dot,
                body: Box::new(self.parse_required_arg()),
            }),
            "ddot" => Some(MathNode::Accent {
                kind: AccentKind::Ddot,
                body: Box::new(self.parse_required_arg()),
            }),
            // Modular arithmetic
            "pmod" => {
                let arg = self.parse_required_arg();
                Some(MathNode::Row(vec![
                    MathNode::Space(SpaceKind::Medium),
                    MathNode::Text {
                        text: "(mod ".into(),
                        style: MathStyle::Normal,
                        is_operator: false,
                    },
                    arg,
                    MathNode::Text {
                        text: ")".into(),
                        style: MathStyle::Normal,
                        is_operator: false,
                    },
                ]))
            }
            "bmod" | "mod" => Some(MathNode::Text {
                text: "mod".into(),
                style: MathStyle::Normal,
                is_operator: true,
            }),
            // Spacing & layout directives
            "," | "thinspace" => Some(MathNode::Space(SpaceKind::Thin)),
            ":" | ";" | " " | "enspace" => Some(MathNode::Space(SpaceKind::Medium)),
            "quad" => Some(MathNode::Space(SpaceKind::Quad)),
            "qquad" => Some(MathNode::Space(SpaceKind::QQuad)),
            "!" | "displaystyle" | "textstyle" | "scriptstyle" | "scriptscriptstyle"
            | "nonumber" | "notag" | "limits" | "nolimits" | "middle" => None,
            "color" | "textcolor" => {
                let _color = self.parse_raw_braced();
                if cmd == "textcolor" {
                    Some(self.parse_required_arg())
                } else {
                    None
                }
            }
            "boxed" | "phantom" | "mathrel" | "mathbin" | "mathord" | "mathop" => {
                Some(self.parse_required_arg())
            }
            "overset" => {
                let _over = self.parse_required_arg();
                let base = self.parse_required_arg();
                Some(base)
            }
            "underset" => {
                let under = self.parse_required_arg();
                let base = self.parse_required_arg();
                Some(MathNode::Scripts {
                    base: Box::new(base),
                    sub: Some(Box::new(under)),
                    sup: None,
                    limits: true,
                })
            }
            "tag" | "label" => {
                let _ = self.parse_raw_braced();
                None
            }
            // Escaped literal characters
            "{" | "}" | "%" | "$" | "&" | "#" | "_" => Some(MathNode::Text {
                text: cmd.to_string(),
                style: MathStyle::Normal,
                is_operator: false,
            }),
            "|" => Some(MathNode::Text {
                text: "‖".into(),
                style: MathStyle::Normal,
                is_operator: false,
            }),
            "\\" => Some(MathNode::Space(SpaceKind::Quad)),
            // Named symbols, Greek letters, operators, functions
            _ => {
                if let Some((sym, style, is_op)) = lookup_command(cmd) {
                    Some(MathNode::Text {
                        text: sym.to_string(),
                        style,
                        is_operator: is_op,
                    })
                } else if cmd.is_empty() {
                    None
                } else {
                    // Graceful fallback: show unknown command name cleanly without crashing.
                    Some(MathNode::Text {
                        text: format!("\\{cmd}"),
                        style: MathStyle::Normal,
                        is_operator: false,
                    })
                }
            }
        }
    }

    fn parse_environment(&mut self, env: &str) -> MathNode {
        // Consume column spec for `\begin{array}{cc}`.
        if env == "array" {
            let _ = self.parse_raw_braced();
        }
        let (left, right, align) = match env {
            "pmatrix" => ("(".into(), ")".into(), MatrixAlign::Center),
            "bmatrix" => ("[".into(), "]".into(), MatrixAlign::Center),
            "Bmatrix" => ("{".into(), "}".into(), MatrixAlign::Center),
            "vmatrix" => ("|".into(), "|".into(), MatrixAlign::Center),
            "Vmatrix" => ("‖".into(), "‖".into(), MatrixAlign::Center),
            "cases" | "dcases" | "rcases" => ("{".into(), String::new(), MatrixAlign::Left),
            "aligned" | "align" | "align*" | "split" | "eqnarray" | "eqnarray*" | "flalign"
            | "flalign*" => (String::new(), String::new(), MatrixAlign::Aligned),
            _ => (String::new(), String::new(), MatrixAlign::Center),
        };

        let mut rows: Vec<Vec<MathNode>> = Vec::new();
        let mut current_row: Vec<MathNode> = Vec::new();

        loop {
            let cell = collapse_row(self.parse_sequence(StopAt::EndEnv));
            current_row.push(cell);
            self.skip_whitespace();
            if self.peek() == Some('&') {
                self.bump();
                continue;
            }
            if self.consume_str(r"\\") {
                // Optional spacing argument like `\\[4pt]`.
                let _ = self.parse_optional_bracket_arg();
                rows.push(std::mem::take(&mut current_row));
                continue;
            }
            if self.consume_str(r"\end") {
                let _ = self.parse_raw_braced();
                break;
            }
            break;
        }

        if !current_row.is_empty()
            && !(current_row.len() == 1 && is_empty_node(&current_row[0]) && !rows.is_empty())
        {
            rows.push(current_row);
        }

        MathNode::Matrix {
            left,
            right,
            rows,
            align,
        }
    }
}

fn is_alpha_after(s: &str, offset: usize) -> bool {
    s.as_bytes()
        .get(offset)
        .is_some_and(|b| b.is_ascii_alphabetic())
}

fn empty_node() -> MathNode {
    MathNode::Text {
        text: String::new(),
        style: MathStyle::Normal,
        is_operator: false,
    }
}

fn is_empty_node(node: &MathNode) -> bool {
    match node {
        MathNode::Text { text, .. } => text.is_empty(),
        MathNode::Row(items) => items.is_empty(),
        _ => false,
    }
}

fn collapse_row(mut items: Vec<MathNode>) -> MathNode {
    match items.len() {
        0 => empty_node(),
        1 => items.pop().unwrap(),
        _ => MathNode::Row(items),
    }
}

fn restyle(node: MathNode, target: MathStyle) -> MathNode {
    match node {
        MathNode::Text {
            text, is_operator, ..
        } => MathNode::Text {
            text,
            style: target,
            is_operator,
        },
        MathNode::Row(items) => {
            MathNode::Row(items.into_iter().map(|n| restyle(n, target)).collect())
        }
        other => other,
    }
}

fn is_big_operator(node: &MathNode) -> bool {
    let MathNode::Text { text, .. } = node else {
        return false;
    };
    matches!(
        text.as_str(),
        "∑" | "∏"
            | "∐"
            | "∫"
            | "∬"
            | "∭"
            | "∮"
            | "⋃"
            | "⋂"
            | "⨁"
            | "⨂"
            | "⋁"
            | "⋀"
            | "lim"
            | "lim sup"
            | "lim inf"
            | "sup"
            | "inf"
            | "max"
            | "min"
    )
}

fn unescape_text(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut chars = raw.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\\' {
            if let Some(next) = chars.next() {
                out.push(next);
            }
        } else {
            out.push(c);
        }
    }
    out
}

// ---------------------------------------------------------------------------
// Command / symbol table
// ---------------------------------------------------------------------------

/// Returns `(unicode_text, style, is_operator)` for a LaTeX command name.
fn lookup_command(cmd: &str) -> Option<(&'static str, MathStyle, bool)> {
    use MathStyle::{Italic, Normal};
    Some(match cmd {
        // Lowercase Greek (conventionally italic in math)
        "alpha" => ("α", Italic, false),
        "beta" => ("β", Italic, false),
        "gamma" => ("γ", Italic, false),
        "delta" => ("δ", Italic, false),
        "epsilon" => ("ϵ", Italic, false),
        "varepsilon" => ("ε", Italic, false),
        "zeta" => ("ζ", Italic, false),
        "eta" => ("η", Italic, false),
        "theta" => ("θ", Italic, false),
        "vartheta" => ("ϑ", Italic, false),
        "iota" => ("ι", Italic, false),
        "kappa" => ("κ", Italic, false),
        "lambda" => ("λ", Italic, false),
        "mu" => ("μ", Italic, false),
        "nu" => ("ν", Italic, false),
        "xi" => ("ξ", Italic, false),
        "pi" => ("π", Italic, false),
        "varpi" => ("ϖ", Italic, false),
        "rho" => ("ρ", Italic, false),
        "varrho" => ("ϱ", Italic, false),
        "sigma" => ("σ", Italic, false),
        "varsigma" => ("ς", Italic, false),
        "tau" => ("τ", Italic, false),
        "upsilon" => ("υ", Italic, false),
        "phi" => ("ϕ", Italic, false),
        "varphi" => ("φ", Italic, false),
        "chi" => ("χ", Italic, false),
        "psi" => ("ψ", Italic, false),
        "omega" => ("ω", Italic, false),

        // Uppercase Greek (upright)
        "Gamma" => ("Γ", Normal, false),
        "Delta" => ("Δ", Normal, false),
        "Theta" => ("Θ", Normal, false),
        "Lambda" => ("Λ", Normal, false),
        "Xi" => ("Ξ", Normal, false),
        "Pi" => ("Π", Normal, false),
        "Sigma" => ("Σ", Normal, false),
        "Upsilon" => ("Υ", Normal, false),
        "Phi" => ("Φ", Normal, false),
        "Psi" => ("Ψ", Normal, false),
        "Omega" => ("Ω", Normal, false),

        // Binary operators
        "cdot" => ("·", Normal, true),
        "times" => ("×", Normal, true),
        "div" => ("÷", Normal, true),
        "pm" => ("±", Normal, true),
        "mp" => ("∓", Normal, true),
        "ast" => ("∗", Normal, true),
        "star" => ("⋆", Normal, true),
        "circ" => ("∘", Normal, true),
        "bullet" => ("•", Normal, true),
        "oplus" => ("⊕", Normal, true),
        "ominus" => ("⊖", Normal, true),
        "otimes" => ("⊗", Normal, true),
        "oslash" => ("⊘", Normal, true),
        "odot" => ("⊙", Normal, true),
        "setminus" | "smallsetminus" => ("∖", Normal, true),
        "cup" => ("∪", Normal, true),
        "cap" => ("∩", Normal, true),
        "uplus" => ("⊎", Normal, true),
        "sqcap" => ("⊓", Normal, true),
        "sqcup" => ("⊔", Normal, true),
        "land" | "wedge" => ("∧", Normal, true),
        "lor" | "vee" => ("∨", Normal, true),
        "wr" => ("≀", Normal, true),
        "triangleleft" => ("◁", Normal, true),
        "triangleright" => ("▷", Normal, true),

        // Relations
        "le" | "leq" => ("≤", Normal, true),
        "ge" | "geq" => ("≥", Normal, true),
        "leqslant" => ("⩽", Normal, true),
        "geqslant" => ("⩾", Normal, true),
        "ne" | "neq" => ("≠", Normal, true),
        "approx" => ("≈", Normal, true),
        "equiv" => ("≡", Normal, true),
        "sim" => ("∼", Normal, true),
        "simeq" => ("≃", Normal, true),
        "cong" => ("≅", Normal, true),
        "propto" => ("∝", Normal, true),
        "ll" => ("≪", Normal, true),
        "gg" => ("≫", Normal, true),
        "prec" => ("≺", Normal, true),
        "succ" => ("≻", Normal, true),
        "preceq" => ("≼", Normal, true),
        "succeq" => ("≽", Normal, true),
        "in" => ("∈", Normal, true),
        "notin" => ("∉", Normal, true),
        "ni" => ("∋", Normal, true),
        "subset" => ("⊂", Normal, true),
        "supset" => ("⊃", Normal, true),
        "subseteq" => ("⊆", Normal, true),
        "supseteq" => ("⊇", Normal, true),
        "subsetneq" => ("⊊", Normal, true),
        "supsetneq" => ("⊋", Normal, true),
        "nsubseteq" => ("⊈", Normal, true),
        "mid" | "vert" => ("∣", Normal, true),
        "nmid" => ("∤", Normal, true),
        "parallel" => ("∥", Normal, true),
        "perp" => ("⊥", Normal, true),
        "models" => ("⊨", Normal, true),
        "vdash" => ("⊢", Normal, true),
        "dashv" => ("⊣", Normal, true),
        "asymp" => ("≍", Normal, true),
        "doteq" => ("≐", Normal, true),
        "coloneqq" => ("≔", Normal, true),
        "eqqcolon" => ("≕", Normal, true),

        // Arrows
        "to" | "rightarrow" => ("→", Normal, true),
        "gets" | "leftarrow" => ("←", Normal, true),
        "leftrightarrow" => ("↔", Normal, true),
        "Rightarrow" => ("⇒", Normal, true),
        "Leftarrow" => ("⇐", Normal, true),
        "Leftrightarrow" | "iff" => ("⇔", Normal, true),
        "implies" => ("⟹", Normal, true),
        "impliedby" => ("⟸", Normal, true),
        "longrightarrow" => ("⟶", Normal, true),
        "longleftarrow" => ("⟵", Normal, true),
        "longleftrightarrow" => ("⟷", Normal, true),
        "mapsto" => ("↦", Normal, true),
        "longmapsto" => ("⟼", Normal, true),
        "hookrightarrow" => ("↪", Normal, true),
        "hookleftarrow" => ("↩", Normal, true),
        "uparrow" => ("↑", Normal, true),
        "downarrow" => ("↓", Normal, true),
        "updownarrow" => ("↕", Normal, true),
        "Uparrow" => ("⇑", Normal, true),
        "Downarrow" => ("⇓", Normal, true),
        "nearrow" => ("↗", Normal, true),
        "searrow" => ("↘", Normal, true),
        "swarrow" => ("↙", Normal, true),
        "nwarrow" => ("↖", Normal, true),

        // Big operators
        "sum" => ("∑", Normal, false),
        "prod" => ("∏", Normal, false),
        "coprod" => ("∐", Normal, false),
        "int" => ("∫", Normal, false),
        "iint" => ("∬", Normal, false),
        "iiint" => ("∭", Normal, false),
        "oint" => ("∮", Normal, false),
        "bigcup" => ("⋃", Normal, false),
        "bigcap" => ("⋂", Normal, false),
        "bigoplus" => ("⨁", Normal, false),
        "bigotimes" => ("⨂", Normal, false),
        "bigvee" => ("⋁", Normal, false),
        "bigwedge" => ("⋀", Normal, false),

        // Logic, sets, calculus, misc symbols
        "forall" => ("∀", Normal, false),
        "exists" => ("∃", Normal, false),
        "nexists" => ("∄", Normal, false),
        "lnot" | "neg" => ("¬", Normal, false),
        "top" => ("⊤", Normal, false),
        "bot" => ("⊥", Normal, false),
        "therefore" => ("∴", Normal, true),
        "because" => ("∵", Normal, true),
        "infty" => ("∞", Normal, false),
        "partial" => ("∂", Normal, false),
        "nabla" => ("∇", Normal, false),
        "emptyset" | "varnothing" => ("∅", Normal, false),
        "hbar" => ("ℏ", Italic, false),
        "ell" => ("ℓ", Italic, false),
        "Re" => ("ℜ", Normal, false),
        "Im" => ("ℑ", Normal, false),
        "wp" => ("℘", Normal, false),
        "aleph" => ("ℵ", Normal, false),
        "prime" => ("′", Normal, false),
        "degree" => ("°", Normal, false),
        "angle" => ("∠", Normal, false),
        "triangle" => ("△", Normal, false),
        "square" | "Box" => ("□", Normal, false),
        "blacksquare" => ("■", Normal, false),
        "diamond" => ("◇", Normal, false),
        "dagger" => ("†", Normal, false),
        "ddagger" => ("‡", Normal, false),
        "checkmark" => ("✓", Normal, false),
        "dots" | "ldots" => ("…", Normal, false),
        "cdots" => ("⋯", Normal, false),
        "vdots" => ("⋮", Normal, false),
        "ddots" => ("⋱", Normal, false),
        "colon" => (":", Normal, false),
        "backslash" => ("\\", Normal, false),

        // Delimiters
        "lfloor" => ("⌊", Normal, false),
        "rfloor" => ("⌋", Normal, false),
        "lceil" => ("⌈", Normal, false),
        "rceil" => ("⌉", Normal, false),
        "langle" => ("⟨", Normal, false),
        "rangle" => ("⟩", Normal, false),
        "Vert" | "lVert" | "rVert" => ("‖", Normal, false),
        "lvert" | "rvert" => ("|", Normal, false),

        // Standard upright functions
        "sin" => ("sin", Normal, false),
        "cos" => ("cos", Normal, false),
        "tan" => ("tan", Normal, false),
        "cot" => ("cot", Normal, false),
        "sec" => ("sec", Normal, false),
        "csc" => ("csc", Normal, false),
        "arcsin" => ("arcsin", Normal, false),
        "arccos" => ("arccos", Normal, false),
        "arctan" => ("arctan", Normal, false),
        "sinh" => ("sinh", Normal, false),
        "cosh" => ("cosh", Normal, false),
        "tanh" => ("tanh", Normal, false),
        "coth" => ("coth", Normal, false),
        "log" => ("log", Normal, false),
        "ln" => ("ln", Normal, false),
        "lg" => ("lg", Normal, false),
        "exp" => ("exp", Normal, false),
        "lim" => ("lim", Normal, false),
        "limsup" => ("lim sup", Normal, false),
        "liminf" => ("lim inf", Normal, false),
        "sup" => ("sup", Normal, false),
        "inf" => ("inf", Normal, false),
        "max" => ("max", Normal, false),
        "min" => ("min", Normal, false),
        "arg" => ("arg", Normal, false),
        "det" => ("det", Normal, false),
        "dim" => ("dim", Normal, false),
        "ker" => ("ker", Normal, false),
        "hom" => ("hom", Normal, false),
        "deg" => ("deg", Normal, false),
        "gcd" => ("gcd", Normal, false),
        "lcm" => ("lcm", Normal, false),
        "Pr" => ("Pr", Normal, false),

        _ => return None,
    })
}

fn map_blackboard(s: &str) -> String {
    s.chars()
        .map(|c| match c {
            'C' => 'ℂ',
            'H' => 'ℍ',
            'N' => 'ℕ',
            'P' => 'ℙ',
            'Q' => 'ℚ',
            'R' => 'ℝ',
            'Z' => 'ℤ',
            'A'..='Z' => char::from_u32(0x1D538 + (c as u32 - 'A' as u32)).unwrap_or(c),
            '0'..='9' => char::from_u32(0x1D7D8 + (c as u32 - '0' as u32)).unwrap_or(c),
            _ => c,
        })
        .collect()
}

fn map_calligraphic(s: &str) -> String {
    s.chars()
        .map(|c| match c {
            'B' => 'ℬ',
            'E' => 'ℰ',
            'F' => 'ℱ',
            'H' => 'ℋ',
            'I' => 'ℐ',
            'L' => 'ℒ',
            'M' => 'ℳ',
            'R' => 'ℛ',
            'A'..='Z' => char::from_u32(0x1D49C + (c as u32 - 'A' as u32)).unwrap_or(c),
            _ => c,
        })
        .collect()
}

fn map_fraktur(s: &str) -> String {
    s.chars()
        .map(|c| match c {
            'C' => 'ℭ',
            'H' => 'ℌ',
            'I' => 'ℑ',
            'R' => 'ℜ',
            'Z' => 'ℨ',
            'A'..='Z' => char::from_u32(0x1D504 + (c as u32 - 'A' as u32)).unwrap_or(c),
            'a'..='z' => char::from_u32(0x1D51E + (c as u32 - 'a' as u32)).unwrap_or(c),
            _ => c,
        })
        .collect()
}

// ---------------------------------------------------------------------------
// Inline Unicode + styled-run formatter
// ---------------------------------------------------------------------------

fn push_span(out: &mut Vec<InlineMathSpan>, text: impl Into<String>, style: MathStyle) {
    let text = text.into();
    if !text.is_empty() {
        out.push(InlineMathSpan { text, style });
    }
}

fn emit_inline(node: &MathNode, out: &mut Vec<InlineMathSpan>) {
    match node {
        MathNode::Text {
            text,
            style,
            is_operator,
        } => {
            if text.is_empty() {
                return;
            }
            if *is_operator {
                let prev_needs_space = out
                    .last()
                    .and_then(|s| s.text.chars().next_back())
                    .is_some_and(|c| {
                        !c.is_whitespace() && !matches!(c, '(' | '[' | '{' | ',' | ';')
                    });
                if prev_needs_space {
                    push_span(out, " ", MathStyle::Normal);
                }
                push_span(out, text.as_str(), *style);
                push_span(out, " ", MathStyle::Normal);
            } else {
                // Insert a subtle space after `,` or `;` when followed by another atom
                // (handled when pushing the comma itself? No: check if previous ended with `,` or `;`
                // and this isn't a closing delimiter or digit-continuation like `198,585`).
                if matches!(text.as_str(), "," | ";") {
                    push_span(out, text.as_str(), *style);
                } else {
                    if let Some(last) = out.last()
                        && let Some(prev_ch) = last.text.chars().next_back()
                        && matches!(prev_ch, ',' | ';')
                    {
                        // Keep `198,585` tight (digit before comma, digit after comma).
                        let char_before_comma = last.text.chars().rev().nth(1).or_else(|| {
                            out.len()
                                .checked_sub(2)
                                .and_then(|ix| out[ix].text.chars().next_back())
                        });
                        let digit_before_comma =
                            prev_ch == ',' && char_before_comma.is_some_and(|c| c.is_ascii_digit());
                        let starts_digit = text.chars().next().is_some_and(|c| c.is_ascii_digit());
                        if !(digit_before_comma && starts_digit) {
                            push_span(out, " ", MathStyle::Normal);
                        }
                    }
                    push_span(out, text.as_str(), *style);
                }
            }
        }
        MathNode::Row(items) => {
            for (ix, item) in items.iter().enumerate() {
                // Trim leading space before a closing delimiter or comma.
                if let MathNode::Text { text, .. } = item
                    && matches!(text.as_str(), ")" | "]" | "}" | "," | ";" | ".")
                {
                    trim_trailing_space(out);
                }
                // Named functions (`log`, `sin`, `gcd`, ...) take a space before/after
                // adjacent alphanumerics (`n log n`, `sin x`), staying tight before `(`.
                if ix > 0 && needs_function_space(&items[ix - 1], item) {
                    push_span(out, " ", MathStyle::Normal);
                }
                emit_inline(item, out);
            }
        }
        MathNode::Frac { num, den, bar } => {
            if !*bar {
                push_span(out, "C(", MathStyle::Normal);
                emit_inline(num, out);
                push_span(out, ", ", MathStyle::Normal);
                emit_inline(den, out);
                push_span(out, ")", MathStyle::Normal);
                return;
            }
            let wrap_num = needs_parens_in_frac(num);
            let wrap_den = needs_parens_in_frac(den);
            if wrap_num {
                push_span(out, "(", MathStyle::Normal);
            }
            emit_inline(num, out);
            if wrap_num {
                trim_trailing_space(out);
                push_span(out, ")", MathStyle::Normal);
            }
            trim_trailing_space(out);
            push_span(out, "/", MathStyle::Normal);
            if wrap_den {
                push_span(out, "(", MathStyle::Normal);
            }
            emit_inline(den, out);
            if wrap_den {
                trim_trailing_space(out);
                push_span(out, ")", MathStyle::Normal);
            }
        }
        MathNode::Sqrt { index, body } => {
            if let Some(idx) = index {
                let idx_text = node_to_plain(idx);
                if let Some(sup) = to_superscript(&idx_text) {
                    push_span(out, sup, MathStyle::Normal);
                } else {
                    push_span(out, format!("({idx_text})"), MathStyle::Normal);
                }
            }
            push_span(out, "√", MathStyle::Normal);
            let simple = is_simple_atom(body);
            if !simple {
                push_span(out, "(", MathStyle::Normal);
            }
            emit_inline(body, out);
            if !simple {
                trim_trailing_space(out);
                push_span(out, ")", MathStyle::Normal);
            }
        }
        MathNode::Scripts { base, sub, sup, .. } => {
            emit_inline(base, out);
            trim_trailing_space(out);
            if let Some(sub) = sub {
                let plain = node_to_plain(sub);
                if let Some(mapped) = to_subscript(&plain) {
                    push_span(out, mapped, MathStyle::Normal);
                } else {
                    push_span(out, format!("_({plain})"), MathStyle::Normal);
                }
            }
            if let Some(sup) = sup {
                let plain = node_to_plain(sup);
                if let Some(mapped) = to_superscript(&plain) {
                    push_span(out, mapped, MathStyle::Normal);
                } else {
                    push_span(out, format!("^({plain})"), MathStyle::Normal);
                }
            }
        }
        MathNode::Delimited { left, right, body } => {
            push_span(out, left.as_str(), MathStyle::Normal);
            emit_inline(body, out);
            trim_trailing_space(out);
            push_span(out, right.as_str(), MathStyle::Normal);
        }
        MathNode::Accent { kind, body } => {
            let combining = match kind {
                AccentKind::Hat => '\u{0302}',
                AccentKind::Bar | AccentKind::Overline => '\u{0304}',
                AccentKind::Underline => '\u{0332}',
                AccentKind::Tilde => '\u{0303}',
                AccentKind::Vec => '\u{20D7}',
                AccentKind::Dot => '\u{0307}',
                AccentKind::Ddot => '\u{0308}',
            };
            let start = out.len();
            emit_inline(body, out);
            if let Some(last) = out.get_mut(start) {
                last.text.push(combining);
            }
        }
        MathNode::Matrix {
            left, right, rows, ..
        } => {
            push_span(out, left.as_str(), MathStyle::Normal);
            for (r_ix, row) in rows.iter().enumerate() {
                if r_ix > 0 {
                    trim_trailing_space(out);
                    push_span(out, "; ", MathStyle::Normal);
                }
                for (c_ix, cell) in row.iter().enumerate() {
                    if c_ix > 0 {
                        trim_trailing_space(out);
                        push_span(out, ", ", MathStyle::Normal);
                    }
                    emit_inline(cell, out);
                }
            }
            trim_trailing_space(out);
            push_span(out, right.as_str(), MathStyle::Normal);
        }
        MathNode::Space(kind) => {
            let s = match kind {
                SpaceKind::Thin => "\u{2009}",
                SpaceKind::Medium => " ",
                SpaceKind::Quad => "  ",
                SpaceKind::QQuad => "   ",
            };
            push_span(out, s, MathStyle::Normal);
        }
    }
}

fn trim_trailing_space(out: &mut Vec<InlineMathSpan>) {
    while let Some(last) = out.last_mut() {
        if last.text == " " {
            out.pop();
        } else {
            break;
        }
    }
}

fn merge_inline_spans(spans: Vec<InlineMathSpan>) -> Vec<InlineMathSpan> {
    let mut out: Vec<InlineMathSpan> = Vec::with_capacity(spans.len());
    for span in spans {
        if span.text.is_empty() {
            continue;
        }
        if let Some(last) = out.last_mut()
            && last.style == span.style
        {
            last.text.push_str(&span.text);
        } else {
            out.push(span);
        }
    }
    // Trim leading/trailing operator space on the whole expression.
    if let Some(first) = out.first_mut() {
        let trimmed = first.text.trim_start_matches(' ');
        if trimmed.len() != first.text.len() {
            first.text = trimmed.to_string();
        }
    }
    if let Some(last) = out.last_mut() {
        let trimmed = last.text.trim_end_matches(' ');
        if trimmed.len() != last.text.len() {
            last.text = trimmed.to_string();
        }
    }
    out.retain(|s| !s.text.is_empty());
    out
}

fn node_to_plain(node: &MathNode) -> String {
    let mut spans = Vec::new();
    emit_inline(node, &mut spans);
    merge_inline_spans(spans)
        .into_iter()
        .map(|s| s.text)
        .collect()
}

fn is_named_function(node: &MathNode) -> bool {
    let MathNode::Text {
        text,
        style: MathStyle::Normal,
        is_operator: false,
    } = node
    else {
        return false;
    };
    text.len() > 1 && text.chars().all(|c| c.is_ascii_alphabetic() || c == ' ')
}

fn starts_alnum(node: &MathNode) -> bool {
    match node {
        MathNode::Text { text, .. } => text.chars().next().is_some_and(|c| c.is_alphanumeric()),
        MathNode::Scripts { base, .. } => starts_alnum(base),
        _ => false,
    }
}

fn ends_alnum(node: &MathNode) -> bool {
    match node {
        MathNode::Text { text, .. } => text
            .chars()
            .next_back()
            .is_some_and(|c| c.is_alphanumeric()),
        MathNode::Scripts { .. } => true,
        _ => false,
    }
}

fn needs_function_space(prev: &MathNode, next: &MathNode) -> bool {
    (is_named_function(prev) && starts_alnum(next)) || (is_named_function(next) && ends_alnum(prev))
}

fn is_simple_atom(node: &MathNode) -> bool {
    matches!(node, MathNode::Text { .. })
}

fn needs_parens_in_frac(node: &MathNode) -> bool {
    match node {
        MathNode::Row(items) => items.len() > 1,
        MathNode::Frac { .. } => true,
        _ => false,
    }
}

pub fn to_superscript(s: &str) -> Option<String> {
    let mut out = String::with_capacity(s.len() * 2);
    for ch in s.chars() {
        let mapped = match ch {
            '0' => '⁰',
            '1' => '¹',
            '2' => '²',
            '3' => '³',
            '4' => '⁴',
            '5' => '⁵',
            '6' => '⁶',
            '7' => '⁷',
            '8' => '⁸',
            '9' => '⁹',
            '+' => '⁺',
            '-' | '−' => '⁻',
            '=' => '⁼',
            '(' => '⁽',
            ')' => '⁾',
            'a' => 'ᵃ',
            'b' => 'ᵇ',
            'c' => 'ᶜ',
            'd' => 'ᵈ',
            'e' => 'ᵉ',
            'f' => 'ᶠ',
            'g' => 'ᵍ',
            'h' => 'ʰ',
            'i' => 'ⁱ',
            'j' => 'ʲ',
            'k' => 'ᵏ',
            'l' => 'ˡ',
            'm' => 'ᵐ',
            'n' => 'ⁿ',
            'o' => 'ᵒ',
            'p' => 'ᵖ',
            'r' => 'ʳ',
            's' => 'ˢ',
            't' => 'ᵗ',
            'u' => 'ᵘ',
            'v' => 'ᵛ',
            'w' => 'ʷ',
            'x' => 'ˣ',
            'y' => 'ʸ',
            'z' => 'ᶻ',
            '*' | '∗' => '∗',
            '°' | '∘' => '°',
            ' ' => ' ',
            _ => return None,
        };
        out.push(mapped);
    }
    Some(out)
}

pub fn to_subscript(s: &str) -> Option<String> {
    let mut out = String::with_capacity(s.len() * 2);
    for ch in s.chars() {
        let mapped = match ch {
            '0' => '₀',
            '1' => '₁',
            '2' => '₂',
            '3' => '₃',
            '4' => '₄',
            '5' => '₅',
            '6' => '₆',
            '7' => '₇',
            '8' => '₈',
            '9' => '₉',
            '+' => '₊',
            '-' | '−' => '₋',
            '=' => '₌',
            '(' => '₍',
            ')' => '₎',
            'a' => 'ₐ',
            'e' => 'ₑ',
            'h' => 'ₕ',
            'i' => 'ᵢ',
            'j' => 'ⱼ',
            'k' => 'ₖ',
            'l' => 'ₗ',
            'm' => 'ₘ',
            'n' => 'ₙ',
            'o' => 'ₒ',
            'p' => 'ₚ',
            'r' => 'ᵣ',
            's' => 'ₛ',
            't' => 'ₜ',
            'u' => 'ᵤ',
            'v' => 'ᵥ',
            'x' => 'ₓ',
            ' ' => ' ',
            _ => return None,
        };
        out.push(mapped);
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_screenshot_examples_cleanly() {
        assert_eq!(format_plain(r"10^{403}"), "10⁴⁰³");
        assert_eq!(format_plain(r"\sigma(a)/a"), "σ(a)/a");
        assert_eq!(
            format_plain(r"2 \cdot 3 \cdot 5 \cdot 7 \cdot 11"),
            "2 · 3 · 5 · 7 · 11"
        );
        assert_eq!(format_plain(r"\ge 13"), "≥ 13");
        assert_eq!(format_plain(r"\sigma(n) = 12n"), "σ(n) = 12n");
        assert_eq!(format_plain(r"\sigma^*(p^k) = 1 + p^k"), "σ∗(pᵏ) = 1 + pᵏ");
        assert_eq!(
            format_plain(
                r"198{,}585{,}576{,}189 = 3^2 \cdot 7^2 \cdot 11^2 \cdot 13^2 \cdot 22021"
            ),
            "198,585,576,189 = 3² · 7² · 11² · 13² · 22021"
        );
        assert_eq!(
            format_plain(r"s(n_1) = n_2, s(n_2) = n_3, s(n_3) = n_1"),
            "s(n₁) = n₂, s(n₂) = n₃, s(n₃) = n₁"
        );
    }

    #[test]
    fn formats_fractions_roots_sets_and_accents() {
        assert_eq!(format_plain(r"\frac{1}{2}"), "1/2");
        assert_eq!(format_plain(r"\frac{a+b}{c+d}"), "(a + b)/(c + d)");
        assert_eq!(format_plain(r"\sqrt{x}"), "√x");
        assert_eq!(format_plain(r"\sqrt[3]{x+1}"), "³√(x + 1)");
        assert_eq!(format_plain(r"x \in \mathbb{R}"), "x ∈ ℝ");
        assert_eq!(format_plain(r"\mathcal{O}(n \log n)"), "𝒪(n log n)");
    }

    #[test]
    fn parses_display_structures_into_ast() {
        let ast = parse_latex(r"\sum_{i=1}^{n} \frac{1}{i^2} = \frac{\pi^2}{6}");
        let MathNode::Row(items) = ast else {
            panic!("expected row, got {ast:?}");
        };
        assert!(matches!(items[0], MathNode::Scripts { limits: true, .. }));
        assert!(matches!(items[1], MathNode::Frac { bar: true, .. }));
    }

    #[test]
    fn parses_matrix_and_cases_environments() {
        let ast = parse_latex(r"\begin{pmatrix} a & b \\ c & d \end{pmatrix}");
        let MathNode::Matrix {
            left, right, rows, ..
        } = ast
        else {
            panic!("expected matrix, got {ast:?}");
        };
        assert_eq!(left, "(");
        assert_eq!(right, ")");
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].len(), 2);
        assert_eq!(rows[1].len(), 2);
    }
}
