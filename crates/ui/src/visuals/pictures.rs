//! A visual's `ui.image` nodes: decoded once per script, shown at their own
//! proportions, and opened full size with a click.
use super::*;
use crate::attachments::PreviewImage;

/// Opens one of the images it is given, able to step to the others.
pub(crate) type OpenPictures = Rc<dyn Fn(Vec<PreviewImage>, usize, &mut Window, &mut App)>;

/// An asset `ui.image` can show, ready for `img`, with its pixel size.
type Decoded = (Arc<gpui::Image>, u32, u32);

#[derive(Default)]
pub(super) struct Pictures {
    /// By asset name; `None` for one that isn't a displayable image.
    decoded: HashMap<String, Option<Decoded>>,
    pub(super) open: Option<OpenPictures>,
    /// The images of the frame being rendered that a click opens, in reading
    /// order, with their names.
    shown: Vec<(SharedString, Arc<gpui::Image>)>,
    /// Rendering inside a stack the script made clickable: a click there is
    /// the script's, on an image too.
    pub(super) in_button: bool,
}

impl Pictures {
    pub(super) fn begin_frame(&mut self) {
        self.shown.clear();
    }

    /// Drop the decoded assets, from gpui's asset cache and every window's
    /// sprite atlas too. Whoever still shows the same bytes decodes them
    /// again on its next paint.
    pub(super) fn evict(&mut self, cx: &mut App) {
        self.shown.clear();
        for (image, _, _) in self.decoded.drain().filter_map(|(_, decoded)| decoded) {
            gpui::ImageSource::Image(image).evict(None, cx);
        }
    }
}

fn decode(bytes: &[u8]) -> Option<Decoded> {
    let (width, height) = zuse_visual::image::displayable_dimensions(bytes).ok()?;
    let format = match ::image::guess_format(bytes).ok()? {
        ::image::ImageFormat::Jpeg => gpui::ImageFormat::Jpeg,
        ::image::ImageFormat::WebP => gpui::ImageFormat::Webp,
        _ => gpui::ImageFormat::Png,
    };
    Some((
        Arc::new(gpui::Image::from_bytes(format, bytes.to_vec())),
        width,
        height,
    ))
}

impl VisualFrame {
    /// An image asset at its own proportions: as wide as the column allows,
    /// never wider than its pixels or taller than `height`.
    pub(super) fn picture(
        &mut self,
        asset: &str,
        alt: Option<&str>,
        height: Option<f32>,
        path: &str,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let runtime = self.runtime.clone();
        let decoded = self
            .pictures
            .decoded
            .entry(asset.to_owned())
            .or_insert_with(|| decode(&runtime?.borrow().assets().get(asset)?))
            .clone();
        let Some((image, width, pixel_height)) = decoded else {
            return div()
                .text_size(crate::typography::text_sm())
                .text_color(theme.text_muted)
                .child(format!("Couldn't show {asset}"))
                .into_any_element();
        };
        let aspect = width as f32 / pixel_height as f32;
        let tallest = height.unwrap_or(zuse_visual::MAX_HEIGHT);
        let widest = (width as f32).min(tallest * aspect);
        let name = SharedString::from(alt.unwrap_or(asset).to_owned());
        let frame = div()
            .id(self.element_id(path))
            .w_full()
            .max_w(px(widest))
            // The box takes the proportions and the image fills it: `img`
            // alone falls back to its pixel height whenever its width is
            // relative to the column.
            .relative()
            .aspect_ratio(aspect)
            .rounded(px(6.0))
            .border_1()
            .border_color(theme.border)
            .overflow_hidden()
            .aria_label(name.clone())
            .child(
                gpui::img(image.clone())
                    .absolute()
                    .inset_0()
                    .size_full()
                    .rounded(px(5.0)),
            );
        let Some(open) = self
            .pictures
            .open
            .clone()
            .filter(|_| !self.pictures.in_button)
        else {
            return frame.role(gpui::Role::Image).into_any_element();
        };
        let index = self.pictures.shown.len();
        self.pictures.shown.push((name, image));
        let accent = theme.accent;
        frame
            .role(gpui::Role::Button)
            .tab_index(0)
            .cursor_pointer()
            .hover(|style| style.border_color(crate::theme::hairline(0.32)))
            .focus_visible(move |style| style.border_color(accent))
            .on_click(cx.listener(move |this, _, window, cx| {
                cx.stop_propagation();
                let previews = this
                    .pictures
                    .shown
                    .iter()
                    .map(|(name, image)| PreviewImage::new(name.clone(), image.clone()))
                    .collect();
                open(previews, index, window, cx);
            }))
            .into_any_element()
    }
}
