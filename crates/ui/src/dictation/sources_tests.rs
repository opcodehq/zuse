use super::*;
use crate::settings::UiSettings;
use gpui::TestAppContext;

/// Keep the folder: settings are saved in it.
#[must_use]
fn with(
    prepare: impl FnOnce(&mut UiSettings),
    state: &str,
    cx: &mut TestAppContext,
) -> tempfile::TempDir {
    let mut settings = UiSettings::default();
    prepare(&mut settings);
    let folder = tempfile::tempdir().unwrap();
    cx.update(|cx| {
        settings::init(settings, folder.path(), cx);
        fixture(state, cx);
    });
    folder
}

#[gpui::test]
fn a_new_person_is_asked_before_anything_is_downloaded(cx: &mut TestAppContext) {
    let _folder = with(|_| {}, "setup", cx);
    cx.update(|cx| {
        assert!(!ready(cx));
        assert_eq!(pending(cx).unwrap().source, DictationSource::Local);
        assert!(!settings::current(cx).dictation_enabled);
    });
}

#[gpui::test]
fn the_first_press_turns_dictation_on_when_the_computer_is_ready(cx: &mut TestAppContext) {
    let _folder = with(|_| {}, "ready", cx);
    cx.update(|cx| {
        assert!(ready(cx));
        let settings = settings::current(cx);
        assert!(settings.dictation_enabled);
        assert_eq!(settings.dictation_source, Some(DictationSource::Local));
    });
}

#[gpui::test]
fn dictation_that_was_turned_off_stays_off(cx: &mut TestAppContext) {
    // Before any press, and by a person who had it on before the choice existed.
    for enabled in [false, true] {
        let prepare = |settings: &mut UiSettings| settings.dictation_enabled = enabled;
        let _folder = with(prepare, "ready", cx);
        cx.update(|cx| {
            turn_off(cx);
            assert!(!ready(cx));
            assert!(!settings::current(cx).dictation_enabled);
        });
    }
}

#[gpui::test]
fn dictation_set_up_before_the_choice_existed_stays_with_codex(cx: &mut TestAppContext) {
    let prepare = |settings: &mut UiSettings| {
        settings.dictation_enabled = true;
    };
    let _folder = with(prepare, "ready", cx);
    cx.update(|cx| {
        assert_eq!(chosen(cx), Some(DictationSource::Codex));
        assert!(ready(cx));
    });
}

#[gpui::test]
fn codex_is_never_used_without_being_chosen(cx: &mut TestAppContext) {
    let _folder = with(|_| {}, "none", cx);
    cx.update(|cx| {
        assert_eq!(chosen(cx), None);
        assert!(!ready(cx));
        shared(cx).update(cx, |sources, _| {
            sources.offer = Offer::Options(DictationOptions {
                options: vec![DictationOption {
                    source: DictationSource::Codex,
                    readiness: DictationReadiness::Ready,
                    size: None,
                }],
                words: None,
            });
        });
        assert_eq!(chosen(cx), None);
        assert!(!ready(cx));
    });
}

#[gpui::test]
fn a_removed_model_asks_for_the_setup_again(cx: &mut TestAppContext) {
    let prepare = |settings: &mut UiSettings| {
        settings.dictation_enabled = true;
        settings.dictation_source = Some(DictationSource::Local);
    };
    let _folder = with(prepare, "setup", cx);
    cx.update(|cx| {
        assert!(!ready(cx));
        assert_eq!(chosen(cx), Some(DictationSource::Local));
    });
}
