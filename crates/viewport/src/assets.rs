//! Native and browser controls load the same embedded vector assets.
use gpui::{AssetSource, SharedString, Styled, Svg, svg};
use std::borrow::Cow;

pub struct Assets;
macro_rules! assets {
    ($($name:literal),* $(,)?) => {
        impl AssetSource for Assets {
            fn load(&self, path: &str) -> gpui::Result<Option<Cow<'static, [u8]>>> {
                if let Some(bytes) = zuse_icons::load_file_icon(path).or_else(|| zuse_icons::load_plugin_icon(path).or_else(|| zuse_icons::load(path))) { return Ok(Some(Cow::Borrowed(bytes))); }
                Ok(match path {
                    $(concat!("icons/",$name,".svg") => Some(Cow::Borrowed(include_bytes!(concat!("../../ui/assets/icons/",$name,".svg")).as_slice())),)*
                    _ => None,
                })
            }
            fn list(&self, path: &str) -> gpui::Result<Vec<SharedString>> {
                let mut names: Vec<SharedString> = [$(concat!("icons/",$name,".svg")),*].into_iter().chain(zuse_icons::NAMES.iter().copied()).filter(|p|p.starts_with(path)).map(Into::into).collect();
                names.sort(); names.dedup(); Ok(names)
            }
        }
    }
}
assets!(
    "zuse-logo",
    "cloud-boxd",
    "cloud-boat",
    "cloud-e2b",
    "cloud-daytona",
    "cloud-prized",
    "cloud-instabox",
    "cloud-blaxel",
    "cloud-morph",
    "cloud-sprites",
    "cloud-vercel",
    "site-github",
    "check-circle",
    "check-circle-filled",
    "status-permission",
    "close-circle",
    "plus",
    "pen-new-square",
    "archive-minimalistic",
    "settings-minimalistic",
    "folder",
    "file-code",
    "git-branch",
    "git-lane-branch",
    "terminal",
    "arrow-up",
    "arrow-right",
    "arrow-up-right",
    "alt-arrow-down",
    "alt-arrow-left",
    "alt-arrow-right",
    "arrow-left",
    "close",
    "paperclip",
    "claude-mark",
    "openai-mark",
    "codex-mark",
    "cursor-mark",
    "opencode-mark",
    "pi-mark",
    "omp-mark",
    "muse-mark",
    "devin-mark",
    "grok-mark",
    "gemini-mark",
    "kiro-mark",
    "hermes-mark",
    "antigravity-mark",
    "check",
    "stop",
    "refresh",
    "split-columns",
    "queue-send",
    "queue-close",
    "queue-drag-handle",
    "file-tree",
    "globe",
    "clock-circle",
    "copy",
    "magnifer",
    "star",
    "model-favorite-filled",
    "danger-triangle",
    "trash-bin-minimalistic",
    "pen",
    "eye",
    "eye-closed",
    "upload",
    "widget",
    "chat-round-line",
    "folder-open",
    "history",
    "document",
    "document-add",
    "settings",
    "info-circle",
    "more-horizontal",
    "restart",
    "return",
    "tool-agent",
    "logout-2",
);

pub(super) fn icon(name: &str) -> Svg {
    svg()
        .path(SharedString::from(format!("icons/{name}.svg")))
        .text_color(crate::palette::rgb(0xa4a8a3))
        .size(gpui::px(16.))
        .flex_none()
}

pub(super) fn file_icon(path: &str, directory: bool) -> gpui::AnyElement {
    use gpui::prelude::*;
    if directory {
        icon("folder").size(gpui::px(14.)).into_any_element()
    } else {
        gpui::img(SharedString::from(zuse_icons::file_icon_path(path)))
            .size(gpui::px(14.))
            .flex_none()
            .into_any_element()
    }
}

/// A cloud provider's mark in one colour, or a plain cloud for a provider
/// newer than this app.
pub(super) fn cloud_mark(provider: &str) -> Svg {
    let path = format!("icons/cloud-{provider}.svg");
    match Assets.load(&path) {
        Ok(Some(_)) => icon(&format!("cloud-{provider}")),
        _ => icon("cloud"),
    }
}

#[cfg(test)]
#[test]
fn every_provider_has_a_mark() {
    for provider in zuse_protocol::cloud_computers::ProviderId::ALL {
        let path = format!("icons/cloud-{}.svg", provider.as_str());
        assert!(Assets.load(&path).unwrap().is_some(), "{path}");
    }
    assert!(Assets.load("icons/cloud.svg").unwrap().is_some());
}
