//! How text looks, reduced to what a client can show.
use crate::blocks::Runs;
use zuse_markdown::InlineStyle;

/// What formatting says about text; `None` where it leaves alone what is
/// underneath.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct TextStyle {
    pub bold: Option<bool>,
    pub italic: Option<bool>,
    pub underline: Option<bool>,
    pub strikethrough: Option<bool>,
    pub code: Option<bool>,
    pub hidden: Option<bool>,
    pub shift: Option<Shift>,
}

/// Where text stands on its line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Shift {
    None,
    Above,
    Below,
}

impl TextStyle {
    pub fn over(self, base: Self) -> Self {
        Self {
            bold: self.bold.or(base.bold),
            italic: self.italic.or(base.italic),
            underline: self.underline.or(base.underline),
            strikethrough: self.strikethrough.or(base.strikethrough),
            code: self.code.or(base.code),
            hidden: self.hidden.or(base.hidden),
            shift: self.shift.or(base.shift),
        }
    }

    /// Adds `text` to `out`, looking like this.
    pub fn write(self, text: &str, link: Option<&str>, out: &mut Runs) {
        if self.hidden == Some(true) {
            return;
        }
        let shifted = match self.shift {
            Some(Shift::Above) => shifted(text, true),
            Some(Shift::Below) => shifted(text, false),
            Some(Shift::None) | None => None,
        };
        out.text(
            shifted.as_deref().unwrap_or(text),
            &InlineStyle {
                bold: self.bold == Some(true),
                italic: self.italic == Some(true),
                code: self.code == Some(true),
                // Links have an underline of their own.
                underline: self.underline == Some(true) && link.is_none(),
                strikethrough: self.strikethrough == Some(true),
                link: link.map(str::to_owned),
                ..InlineStyle::default()
            },
        );
    }
}

/// Text above or below the line, in the characters that already stand there.
/// `None` when some of it has none, which then reads best as it is.
fn shifted(text: &str, above: bool) -> Option<String> {
    const PLAIN: &str = "0123456789+-−=()";
    const ABOVE: &str = "⁰¹²³⁴⁵⁶⁷⁸⁹⁺⁻⁻⁼⁽⁾";
    const BELOW: &str = "₀₁₂₃₄₅₆₇₈₉₊₋₋₌₍₎";
    let shifted = if above { ABOVE } else { BELOW };
    text.chars()
        .map(|character| {
            let index = PLAIN.chars().position(|plain| plain == character)?;
            shifted.chars().nth(index)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_move_off_the_line_and_words_stay() {
        assert_eq!(shifted("12", true).as_deref(), Some("¹²"));
        assert_eq!(shifted("(2+1)", false).as_deref(), Some("₍₂₊₁₎"));
        assert_eq!(shifted("th", true), None);
    }
}
