//! The English dictionary behind Check spelling and Auto-correct. It is not
//! part of the app: whoever wants it downloads it in Settings → General. This
//! is the one place that knows whether it is here.
use std::path::PathBuf;
use std::sync::Arc;

use gpui::{App, Global, Task};
use zuse_protocol::dictation::DownloadProblem;
use zuse_spelling::Speller;

use crate::settings::SavePolicy;

struct Dictionary {
    folder: PathBuf,
    state: State,
}

impl Global for Dictionary {}

enum State {
    Missing,
    /// Dropping the task stops the download.
    Downloading(#[allow(dead_code)] Task<()>),
    Failed(DownloadProblem),
    Downloaded,
    Opening(#[allow(dead_code)] Task<()>),
    Open(Arc<Speller>),
}

/// What Settings shows.
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Status {
    Missing,
    Downloading,
    Failed(DownloadProblem),
    Ready,
}

pub(crate) fn init(data_dir: PathBuf, cx: &mut App) {
    let folder = data_dir.join("spelling").join("en");
    cx.set_global(Dictionary {
        state: found(&folder),
        folder,
    });
}

fn found(folder: &std::path::Path) -> State {
    if zuse_spelling::is_downloaded(folder) {
        State::Downloaded
    } else {
        State::Missing
    }
}

pub(crate) fn status(cx: &App) -> Status {
    match cx.try_global::<Dictionary>().map(|it| &it.state) {
        None | Some(State::Missing) => Status::Missing,
        Some(State::Downloading(_)) => Status::Downloading,
        Some(State::Failed(problem)) => Status::Failed(*problem),
        Some(State::Downloaded | State::Opening(_) | State::Open(_)) => Status::Ready,
    }
}

/// The dictionary, if it is in memory.
pub(crate) fn speller(cx: &App) -> Option<Arc<Speller>> {
    match &cx.try_global::<Dictionary>()?.state {
        State::Open(speller) => Some(speller.clone()),
        _ => None,
    }
}

/// Read a downloaded dictionary into memory. Windows redraw once it is there.
pub(crate) fn open(cx: &mut App) {
    let Some(dictionary) = cx.try_global::<Dictionary>() else {
        return;
    };
    if !matches!(dictionary.state, State::Downloaded) {
        return;
    }
    let folder = dictionary.folder.clone();
    let task = cx.spawn(async move |cx| {
        let opened = cx
            .background_executor()
            .spawn(async move { Speller::open(&folder) })
            .await;
        cx.update(|cx| {
            let state = match opened {
                Ok(speller) => State::Open(Arc::new(speller)),
                Err(error) => {
                    tracing::warn!(%error, "the spelling dictionary could not be read");
                    State::Failed(DownloadProblem::Checksum)
                }
            };
            set(state, cx);
        });
    });
    set(State::Opening(task), cx);
}

/// Get the dictionary and, once it is here, start underlining: that is what
/// someone who asks for it wants. Auto-correct stays their choice.
pub(crate) fn download(cx: &mut App) {
    let Some(dictionary) = cx.try_global::<Dictionary>() else {
        return;
    };
    if !matches!(dictionary.state, State::Missing | State::Failed(_)) {
        return;
    }
    let job = gpui_tokio::Tokio::spawn(cx, zuse_spelling::download(dictionary.folder.clone()));
    let task = cx.spawn(async move |cx| {
        let result = job.await.unwrap_or(Err(DownloadProblem::Other));
        cx.update(|cx| match result {
            Ok(()) => {
                set(State::Downloaded, cx);
                crate::settings::update(SavePolicy::Immediate, cx, |settings| {
                    settings.spelling.check = true;
                });
            }
            Err(problem) => set(State::Failed(problem), cx),
        });
    });
    set(State::Downloading(task), cx);
}

pub(crate) fn cancel(cx: &mut App) {
    if status(cx) == Status::Downloading {
        set(State::Missing, cx);
    }
}

/// Delete the dictionary and switch off what needs it. The person's own words
/// stay for the next time.
pub(crate) fn remove(cx: &mut App) {
    let Some(dictionary) = cx.try_global::<Dictionary>() else {
        return;
    };
    let folder = dictionary.folder.clone();
    if let Err(error) = std::fs::remove_dir_all(&folder) {
        tracing::warn!(%error, "the spelling dictionary could not be deleted");
    }
    let state = found(&folder);
    if matches!(state, State::Missing) {
        crate::settings::update(SavePolicy::Immediate, cx, |settings| {
            settings.spelling.check = false;
            settings.spelling.auto_correct = false;
        });
    }
    set(state, cx);
}

fn set(state: State, cx: &mut App) {
    cx.global_mut::<Dictionary>().state = state;
    cx.refresh_windows();
}
