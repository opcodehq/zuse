//! Desktop assistant replies use the same device-scoped thumbnail cache as
//! tool output. The gallery loads full resolution on click.
use super::*;
use crate::tool_images::{ImageKey, Loader, Thumb};
use crate::workspace_links::{FileLinkResolution, FileLinkRoot, first_root_owning};

const MAX_PREVIEWS: usize = 12;

fn source(run: &InlineRun) -> Option<&str> {
    run.style
        .image
        .as_ref()
        .map(|image| image.source.as_str())
        .or(run.style.link.as_deref())
}

fn image_path<'a>(source: &str, roots: &'a [FileLinkRoot]) -> Option<(String, &'a str)> {
    let source = source.trim();
    let source = source.strip_prefix("./").unwrap_or(source);
    let FileLinkResolution::Owned { root, link } =
        first_root_owning(source, roots.iter().map(|r| r.root.as_str()))?
    else {
        return None;
    };
    let root = &roots[root];
    if !crate::attachments::is_image_path(&link.path) {
        return None;
    }
    Some((
        root.absolute(&link).to_string_lossy().into_owned(),
        root.chat.as_deref()?,
    ))
}

/// Collect only rendered links. A fenced code sample never triggers a read.
fn links<'a>(block: &'a Block, out: &mut Vec<&'a str>) {
    match block {
        Block::Paragraph { runs } | Block::Heading { runs, .. } => {
            out.extend(runs.iter().filter_map(source));
        }
        Block::List { items, .. } => {
            for child in items.iter().flatten() {
                links(child, out);
            }
        }
        Block::BlockQuote { children } | Block::Callout { children, .. } => {
            for child in children {
                links(child, out);
            }
        }
        _ => {}
    }
}

impl Transcript {
    fn reply_image_keys(
        &self,
        block: &Block,
        roots: &[FileLinkRoot],
        cx: &gpui::App,
    ) -> Vec<ImageKey> {
        let mut sources = Vec::new();
        links(block, &mut sources);
        let mut keys = Vec::new();
        for source in sources {
            if let Some((path, chat)) = image_path(source, roots)
                && let Some(device) = self.linked_file_device(Some(chat), cx)
            {
                let key = ImageKey { device, path };
                if !keys.contains(&key) {
                    keys.push(key);
                }
                if keys.len() == MAX_PREVIEWS {
                    break;
                }
            }
        }
        keys
    }

    pub(super) fn with_reply_images(
        &mut self,
        text: AnyElement,
        tree: &Arc<BlockTree>,
        block_ix: usize,
        opts: &RenderOptions,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(roots) = opts.link.as_ref().and_then(|link| link.file_roots.clone()) else {
            return text;
        };
        let block = &tree.blocks[block_ix].block;
        let keys = self.reply_image_keys(block, &roots, cx);
        if keys.is_empty() || self.state.read(cx).cloud_computer_asleep() {
            return text;
        }
        let state = self.state.read(cx);
        let Some(engine) = state.engine().cloned() else {
            return text;
        };
        let loader = Loader {
            engine: Some(engine),
            local_device: state.local_device_id.clone(),
        };
        let chip: SharedString = format!("{}#dimages", opts.row_key).into();
        let thumbs = self
            .tool_images
            .hold(&chip, keys.clone(), &loader, Self::tool_images_of, cx);
        // Mixed prose keeps all its original text and navigation. Standalone
        // links become the images themselves, with the label in the tooltip.
        let only_images = if let Block::Paragraph { runs } = block {
            runs.iter().all(|run| match source(run) {
                Some(src) => image_path(src, &roots)
                    .is_some_and(|(path, _)| keys.iter().any(|k| k.path == path)),
                None => run
                    .text
                    .trim_matches([' ', '\n', '\t', '·', '|', ','])
                    .is_empty(),
            })
        } else {
            false
        };
        let show_text = !only_images || thumbs.iter().any(|t| matches!(t, Thumb::Failed));
        let single = keys.len() == 1;
        let mut grid = div()
            .flex()
            .flex_wrap()
            .items_start()
            .gap(px(10.))
            .min_w_0()
            .max_w_full();
        let mut count = 0;
        for (index, (key, thumb)) in keys.into_iter().zip(thumbs).enumerate() {
            if matches!(thumb, Thumb::Failed) {
                continue;
            }
            count += 1;
            // Keep the frame on the image edges, including narrow portrait shots.
            let (max_width, max_height): (f32, f32) =
                if single { (456., 344.) } else { (288., 224.) };
            let aspect = match &thumb {
                Thumb::Ready { aspect, .. } => *aspect,
                _ => 1.6,
            };
            let width = max_width.min(max_height * aspect);
            let radius = px(16.);
            let name = file_badge_name(&key.path).to_owned();
            let label = match block {
                Block::Paragraph { runs } => runs
                    .iter()
                    .find(|run| {
                        source(run)
                            .and_then(|src| image_path(src, &roots))
                            .is_some_and(|(path, _)| path == key.path)
                    })
                    .map(|r| r.style.image.as_ref().map_or(&r.text, |img| &img.alt))
                    .filter(|s| !s.trim().is_empty())
                    .cloned()
                    .unwrap_or(name),
                _ => name,
            };
            let tree = tree.clone();
            let roots = roots.clone();
            let menu_key = key.clone();
            let frame = div()
                .id(SharedString::from(format!("{chip}-{index}")))
                .role(gpui::Role::Button)
                .aria_label(label.clone())
                .when(
                    self.attachment_preview.is_none() && !self.gallery_opening,
                    |frame| frame.tip(label),
                )
                .w(px(width))
                .max_w_full()
                .aspect_ratio(aspect)
                .rounded(radius)
                .border_1()
                .border_color(crate::theme::hairline(0.12))
                .hover(|style| style.border_color(crate::theme::hairline(0.32)))
                .overflow_hidden()
                .relative()
                .bg(theme.muted_fill())
                .cursor_pointer()
                .tab_index(0)
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(move |this, event: &gpui::MouseDownEvent, window, cx| {
                        cx.stop_propagation();
                        this.open_image_menu(
                            menu_key.path.clone(),
                            vec![menu_key.device.clone()],
                            event.position,
                            window,
                            cx,
                        );
                    }),
                )
                .on_click(cx.listener(move |this, _, window, cx| {
                    cx.stop_propagation();
                    let mut gallery = Vec::new();
                    let mut seen = HashSet::new();
                    for top in &tree.blocks {
                        for image in this.reply_image_keys(&top.block, &roots, cx) {
                            if seen.insert(image.clone())
                                && !matches!(this.tool_images.cached(&image), Some(Thumb::Failed))
                            {
                                gallery.push(image);
                            }
                        }
                    }
                    let Some(index) = gallery.iter().position(|item| item == &key) else {
                        return;
                    };
                    let entries = gallery
                        .into_iter()
                        .map(|image| GalleryEntry {
                            source: Some((vec![image.device], image.path)),
                            preview: None,
                        })
                        .collect();
                    this.open_gallery_with_fallback(
                        entries,
                        index,
                        Some((key.path.clone(), this.link_source_session())),
                        window,
                        cx,
                    );
                }));
            grid = grid.child(match thumb {
                Thumb::Ready { image, .. } => frame.child(
                    img(image)
                        .absolute()
                        .inset_0()
                        .size_full()
                        .rounded(radius - px(1.))
                        .object_fit(ObjectFit::Contain),
                ),
                _ => frame
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_color(theme.text_muted)
                    .text_size(px(12.))
                    .child(tr(cx, msg::chat::image_gallery_loading)),
            });
        }
        if count == 0 {
            return text;
        }
        div()
            .min_w_0()
            .max_w_full()
            .flex()
            .flex_col()
            .gap(px(8.))
            .when(show_text, |d| d.child(text))
            .child(grid)
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reply_images_only_resolve_files_in_chat_checkouts() {
        let roots = [FileLinkRoot {
            root: "/project".into(),
            chat: Some("chat".into()),
            local: false,
        }];
        for path in ["./.context/a%20b.png", "/project/.context/a%20b.png"] {
            assert_eq!(
                image_path(path, &roots),
                Some(("/project/.context/a b.png".into(), "chat"))
            );
        }
        for path in [
            "https://example.org/a.png",
            "../a.png",
            "/other/a.png",
            "//server/a.png",
            "x.rs",
            "data:image/png;base64,a",
        ] {
            assert_eq!(image_path(path, &roots), None);
        }
    }
    #[test]
    fn reply_images_collect_links_and_markdown_images_in_order() {
        let tree = parse_full(
            "[First](first.png) ![Second](second.jpg)\n\n- [Third](third.webp)\n\n```\n[No](no.png)\n```",
        );
        let mut paths = Vec::new();
        for top in &tree.blocks {
            links(&top.block, &mut paths);
        }
        assert_eq!(paths, ["first.png", "second.jpg", "third.webp"]);
    }
}
