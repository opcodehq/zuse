//! Numbered marble study shared with the web onboarding panel.
use gpui::{prelude::*, *};
use std::sync::{Arc, LazyLock};

pub fn panel() -> impl IntoElement {
    static ART: LazyLock<Arc<Image>> = LazyLock::new(|| {
        Arc::new(Image::from_bytes(
            ImageFormat::Webp,
            include_bytes!("../../../ui/assets/pegasus.webp").to_vec(),
        ))
    });
    img(ART.clone())
        .size_full()
        .object_fit(ObjectFit::Cover)
        .rounded(px(16.))
}
