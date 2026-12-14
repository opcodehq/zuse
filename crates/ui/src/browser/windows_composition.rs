use std::{
    cell::RefCell,
    collections::HashMap,
    rc::{Rc, Weak},
};
use webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2CompositionController;
use windows::{
    Win32::{Foundation::HWND, Graphics::DirectComposition::*},
    core::{IUnknown, Interface, Result},
};

/// Fast uses the lower DirectComposition target (topmost=false). All tabs
/// in a window must share its one remaining target, on the UI thread.
pub(super) struct BrowserLayer {
    device: IDCompositionDesktopDevice,
    _target: IDCompositionTarget,
    root: IDCompositionVisual,
}

impl BrowserLayer {
    pub(super) fn for_window(hwnd: HWND) -> Result<Rc<Self>> {
        thread_local! {
            static LAYERS: RefCell<HashMap<isize, Weak<BrowserLayer>>> = RefCell::default();
        }
        let key = hwnd.0 as isize;
        if let Some(layer) = LAYERS.with_borrow(|layers| layers.get(&key).and_then(Weak::upgrade)) {
            return Ok(layer);
        }
        // WebView2 supplies the surfaces, so no rendering device is needed.
        let layer = unsafe {
            let device: IDCompositionDesktopDevice = DCompositionCreateDevice2(None::<&IUnknown>)?;
            let target = device.CreateTargetForHwnd(hwnd, true)?;
            let root: IDCompositionVisual = device.CreateVisual()?.cast()?;
            target.SetRoot(&root)?;
            device.Commit()?;
            Rc::new(Self {
                device,
                _target: target,
                root,
            })
        };
        LAYERS.with_borrow_mut(|layers| {
            layers.retain(|_, layer| layer.strong_count() != 0);
            layers.insert(key, Rc::downgrade(&layer));
        });
        Ok(layer)
    }

    pub(super) fn attach(
        &self,
        controller: &ICoreWebView2CompositionController,
    ) -> Result<(IDCompositionVisual, IDCompositionVisual, u64)> {
        unsafe {
            let visual: IDCompositionVisual = self.device.CreateVisual()?.cast()?;
            controller.SetRootVisualTarget(&visual)?;
            // The device lives with the host, independent of renderer generations.
            Ok((visual, self.root.clone(), 0))
        }
    }

    pub(super) fn commit(&self) {
        if let Err(error) = unsafe { self.device.Commit() } {
            tracing::warn!(%error, "browser composition commit failed");
        }
    }
}
