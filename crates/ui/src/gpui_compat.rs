//! Native GPUI Fast adapters for Zkit extensions.
use gpui::{App, ImageSource, Window};

pub(crate) trait ImageSourceExt {
    fn evict(&self, window: Option<&mut Window>, cx: &mut App);
}

impl ImageSourceExt for ImageSource {
    fn evict(&self, window: Option<&mut Window>, cx: &mut App) {
        // Fast's decoder is private. Only already-rendered sources expose
        // the GPU handle; encoded sources can release the asset cache entry.
        if let ImageSource::Render(image) = self {
            cx.drop_image(image.clone(), window);
        } else {
            self.remove_asset(cx);
        }
    }
}
