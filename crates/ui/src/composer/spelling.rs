//! Spelling in the message composer: underlines under misspelled words, the
//! right-click menu that fixes them, and auto-correct. The words themselves
//! are judged by `zuse_spelling`; both features follow Settings → General.

use std::collections::BTreeSet;
use std::sync::Arc;

use super::*;
use crate::localization::message as tr;
use crate::popover::{self, Popup};
use crate::settings::SavePolicy;
use zuse_i18n::messages as msg;

/// Drafts past the size the Markdown parser accepts are not checked: code in
/// them could not be told from prose.
const MAX_CHECKED: usize = 128 * 1024;

#[derive(Default)]
pub(super) struct Spelling {
    /// The dictionary is in memory, so a check costs microseconds.
    loaded: bool,
    task: Option<Task<()>>,
    /// What the last check read, and the misspelled words it found there.
    checked: Option<(Arc<str>, BTreeSet<String>)>,
    misspelled: Vec<Range<usize>>,
    menu: Popup<SpellingMenu>,
    menu_task: Option<Task<()>>,
    /// The last auto-correction: the revision it left and the typed word.
    corrected: Option<(u64, String)>,
    /// Words whose correction was undone; they are not corrected again.
    kept: BTreeSet<String>,
}

struct SpellingMenu {
    position: Point<Pixels>,
    range: Range<usize>,
    word: String,
    revision: u64,
    suggestions: Vec<String>,
}

impl ComposerInput {
    /// Bring the underlines up to date with the draft and the settings.
    pub(super) fn refresh_spelling(&mut self, cx: &mut Context<Self>) {
        let Some(settings) = crate::settings::spelling(cx).filter(|settings| {
            self.mentions_enabled && !self.read_only && (settings.check || settings.auto_correct)
        }) else {
            self.spelling.task = None;
            self.spelling.checked = None;
            self.spelling.misspelled.clear();
            self.close_spelling_menu(cx);
            return;
        };
        let check = settings.check;
        let current = if check {
            self.spelling
                .checked
                .as_ref()
                .is_some_and(|(text, words)| **text == *self.content && *words == settings.words)
        } else {
            self.spelling.checked = None;
            self.spelling.misspelled.clear();
            self.spelling.loaded
        };
        let words = (!current && self.spelling.task.is_none()).then(|| settings.words.clone());
        if self
            .spelling
            .menu
            .as_open()
            .is_some_and(|menu| !check || menu.revision != self.edit_revision)
        {
            self.close_spelling_menu(cx);
        }
        let Some(words) = words else {
            return;
        };
        let text: Arc<str> = Arc::from(self.content.as_str());
        let chips: Vec<_> = self
            .projection
            .mentions
            .iter()
            .map(|(link, _)| link.range.clone())
            .collect();
        self.spelling.task = Some(cx.spawn(async move |input, cx| {
            let (text, words, misspelled) = cx
                .background_executor()
                .spawn(async move {
                    zuse_spelling::load();
                    let misspelled = if check && text.len() <= MAX_CHECKED {
                        let mut skip = chips;
                        skip.extend(
                            composer_markdown::faces(&text)
                                .into_iter()
                                .filter(|(_, face)| *face == composer_markdown::Face::Code)
                                .map(|(range, _)| range),
                        );
                        zuse_spelling::misspellings(&text, &skip, &words)
                    } else {
                        Vec::new()
                    };
                    (text, words, misspelled)
                })
                .await;
            input
                .update(cx, |input, cx| {
                    input.spelling.task = None;
                    input.spelling.loaded = true;
                    if check {
                        input.spelling.checked = Some((text, words));
                        input.spelling.misspelled = misspelled;
                    }
                    // The next render checks whatever was typed meanwhile.
                    cx.notify();
                })
                .ok();
        }));
    }

    /// The misspelled words of the draft as it is now. Until a check of the
    /// newest text returns, words outside the edited part keep their marks.
    fn misspelled_words(&self) -> Vec<Range<usize>> {
        let Some((checked, _)) = &self.spelling.checked else {
            return Vec::new();
        };
        let words = self.spelling.misspelled.iter();
        if **checked == *self.content {
            return words.cloned().collect();
        }
        carry_over(checked, &self.content, words)
    }

    /// The word still being typed is not marked until it is finished.
    fn is_being_typed(&self, word: &Range<usize>) -> bool {
        self.selected_range == (word.end..word.end)
            && matches!(&self.last_edit, Some((_, at, _)) if *at == word.end)
    }

    /// Where to underline within `height` of visible text, as the start and
    /// width of each stroke relative to the unscrolled content.
    pub(super) fn spelling_underlines(&self, height: Pixels) -> Vec<(Point<Pixels>, Pixels)> {
        let words = self.misspelled_words();
        if words.is_empty() || self.display_is_placeholder {
            return Vec::new();
        }
        let visible = self.visible_display_range(height);
        words
            .into_iter()
            .filter(|word| {
                !self.is_being_typed(word)
                    && self
                        .marked_range
                        .as_ref()
                        .is_none_or(|marked| marked.end <= word.start || word.end <= marked.start)
            })
            .map(|word| self.display_range(&word))
            .filter(|word| word.start < visible.end && visible.start < word.end)
            .flat_map(|word| self.bounds_for_display_range(word))
            .map(|row| {
                let (ascent, descent) =
                    self.last_lines.first().map_or_else(Default::default, |l| {
                        (l.unwrapped_layout.ascent, l.unwrapped_layout.descent)
                    });
                let baseline = (self.line_height + ascent - descent) / 2.0;
                (
                    point(row.origin.x, row.origin.y + baseline + descent * 0.4),
                    row.size.width,
                )
            })
            .collect()
    }

    fn display_range(&self, raw: &Range<usize>) -> Range<usize> {
        self.projection.raw_to_display(raw.start)..self.projection.raw_to_display(raw.end)
    }

    fn visible_display_range(&self, height: Pixels) -> Range<usize> {
        let (top, bottom) = (px(self.scroll_top), px(self.scroll_top) + height);
        let mut y = px(0.0);
        let mut visible: Option<Range<usize>> = None;
        for (line, start) in self.last_lines.iter().zip(&self.line_starts) {
            let next = y + line.size(self.line_height).height;
            if next > top && y < bottom {
                let end = start + line.len();
                visible.get_or_insert(*start..end).end = end;
            }
            y = next;
        }
        visible.unwrap_or_default()
    }

    pub(super) fn on_right_mouse_down(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(bounds) = self.last_bounds else {
            return;
        };
        let local = point(
            event.position.x - bounds.left() + px(self.scroll_left),
            event.position.y - bounds.top() + px(self.scroll_top),
        );
        let Some(range) = self.misspelled_words().into_iter().find(|word| {
            self.bounds_for_display_range(self.display_range(word))
                .iter()
                .any(|row| row.contains(&local))
        }) else {
            return;
        };
        cx.stop_propagation();
        window.focus(&self.focus_handle, cx);
        let word = self.content[range.clone()].to_owned();
        let position = event.position;
        let revision = self.edit_revision;
        self.spelling.menu_task = Some(cx.spawn(async move |input, cx| {
            let (word, suggestions) = cx
                .background_executor()
                .spawn(async move {
                    let suggestions = zuse_spelling::suggestions(&word);
                    (word, suggestions)
                })
                .await;
            input
                .update(cx, |input, cx| {
                    if input.edit_revision == revision {
                        input.spelling.menu.open(SpellingMenu {
                            position,
                            range,
                            word,
                            revision,
                            suggestions,
                        });
                        cx.notify();
                    }
                })
                .ok();
        }));
    }

    pub(super) fn spelling_menu_open(&self) -> bool {
        self.spelling.menu.is_open()
    }

    /// Whether a menu was open to close.
    pub(super) fn close_spelling_menu(&mut self, cx: &mut Context<Self>) -> bool {
        let closed = self.spelling.menu.begin_close();
        if closed {
            popover::reap_popup(cx, |input: &mut Self| &mut input.spelling.menu);
            cx.notify();
        }
        closed
    }

    fn pick_suggestion(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let picked = self.spelling.menu.as_open().and_then(|menu| {
            (menu.revision == self.edit_revision)
                .then(|| Some((menu.range.clone(), menu.suggestions.get(index)?.clone())))
                .flatten()
        });
        self.close_spelling_menu(cx);
        window.focus(&self.focus_handle, cx);
        if let Some((range, text)) = picked {
            self.rewrite_typed(range, &text, window, cx);
        }
    }

    fn learn_word(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let word = self
            .spelling
            .menu
            .as_open()
            .map(|menu| zuse_spelling::personal_form(&menu.word));
        self.close_spelling_menu(cx);
        window.focus(&self.focus_handle, cx);
        if let Some(word) = word {
            crate::settings::update(SavePolicy::Immediate, cx, |settings| {
                settings.spelling.words.insert(word);
            });
            cx.refresh_windows();
        }
    }

    pub(super) fn render_spelling_menu(&self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let menu = self.spelling.menu.get()?;
        let theme = Theme::of(cx).for_popup();
        let row = |id: String, label: SharedString| {
            popover::menu_row(&theme, false, id.clone())
                .id(SharedString::from(id))
                .py(px(5.0))
                .role(Role::MenuItem)
                .aria_label(label.clone())
                .child(label)
        };
        let mut card = popover::popover_card(&theme)
            .min_w(px(168.0))
            .flex()
            .flex_col()
            .cursor(CursorStyle::Arrow)
            .on_mouse_down_out(cx.listener(|input, _, _, cx| {
                input.close_spelling_menu(cx);
            }))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation());
        if menu.suggestions.is_empty() {
            card = card.child(
                div()
                    .px(px(8.0))
                    .py(px(5.0))
                    .text_size(crate::typography::text_sm())
                    .text_color(theme.text_faint)
                    .child(tr(cx, msg::native::spelling_no_suggestions)),
            );
        }
        for (index, suggestion) in menu.suggestions.iter().enumerate() {
            card = card.child(
                row(format!("spelling-{index}"), suggestion.clone().into()).on_click(cx.listener(
                    move |input, _, window, cx| input.pick_suggestion(index, window, cx),
                )),
            );
        }
        let add = row(
            "spelling-add".into(),
            tr(cx, msg::native::spelling_add_word).into(),
        )
        .on_click(cx.listener(|input, _, window, cx| input.learn_word(window, cx)));
        Some(popover::menu_at(
            "spelling-menu",
            menu.position,
            card.child(popover::menu_separator())
                .child(add)
                .into_any_element(),
            self.spelling.menu.closing_since(),
        ))
    }

    /// The auto-correction due after the whitespace typed just before `pos`:
    /// the text to replace, through the caret, and what replaces it.
    pub(super) fn due_correction(&self, pos: usize, cx: &App) -> Option<(Range<usize>, String)> {
        let settings = crate::settings::spelling(cx).filter(|settings| settings.auto_correct)?;
        if !self.spelling.loaded {
            return None;
        }
        let (range, fix) = zuse_spelling::autocorrection(&self.content, pos, &settings.words)?;
        let word = zuse_spelling::personal_form(&self.content[range.clone()]);
        if self.spelling.kept.contains(&word) || in_code(&self.content, range.start) {
            return None;
        }
        let after = &self.content[range.end..pos];
        Some((range.start..pos, fix + after))
    }

    /// Remember the correction just made, so undoing it can be told apart.
    pub(super) fn note_correction(&mut self, typed: &str) {
        self.spelling.corrected = Some((self.edit_revision, typed.trim_end().to_owned()));
    }

    /// Undoing a correction means the word was meant: leave it alone from now on.
    pub(super) fn keep_undone_correction(&mut self) {
        if let Some((revision, typed)) = self.spelling.corrected.take()
            && revision == self.edit_revision
        {
            let word = typed.trim_end_matches(|ch: char| !ch.is_alphabetic());
            self.spelling
                .kept
                .insert(zuse_spelling::personal_form(word));
        }
    }
}

/// Words found in `old` that lie wholly in the text `new` shares with it at
/// either end, at their place in `new`. One that typing has made longer since
/// is another word now.
fn carry_over<'a>(
    old: &str,
    new: &str,
    words: impl Iterator<Item = &'a Range<usize>>,
) -> Vec<Range<usize>> {
    let same =
        |pairs: &mut dyn Iterator<Item = (u8, u8)>| pairs.take_while(|(a, b)| a == b).count();
    let prefix = same(&mut old.bytes().zip(new.bytes()));
    let suffix =
        same(&mut old.bytes().rev().zip(new.bytes().rev())).min(old.len().min(new.len()) - prefix);
    words
        .filter_map(|word| {
            if word.end <= prefix {
                Some(word.clone())
            } else if word.start >= old.len() - suffix {
                let from_end = |at: usize| new.len() - (old.len() - at);
                Some(from_end(word.start)..from_end(word.end))
            } else {
                None
            }
        })
        .filter(|word| {
            !new[..word.start].ends_with(char::is_alphanumeric)
                && !new[word.end..].starts_with(char::is_alphanumeric)
        })
        .collect()
}
