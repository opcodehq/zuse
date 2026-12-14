#[cfg(target_family = "wasm")]
extern crate zkit_core as gpui;
#[cfg(target_family = "wasm")]
extern crate zkit_platform as gpui_platform;

#[cfg(target_family = "wasm")]
mod account_connection;
#[cfg(target_family = "wasm")]
mod attachments;
#[cfg(target_family = "wasm")]
mod audio;
#[cfg(target_family = "wasm")]
mod browser_frame;
#[cfg(target_family = "wasm")]
mod cloud_upload;
#[cfg(target_family = "wasm")]
mod computers;
#[cfg(target_family = "wasm")]
mod connection;
#[cfg(target_family = "wasm")]
mod drafts;
#[cfg(target_family = "wasm")]
mod environment;
#[cfg(target_family = "wasm")]
mod history_cache;
#[cfg(target_family = "wasm")]
mod socket;
#[cfg(target_family = "wasm")]
mod voice_media;
#[cfg(not(target_family = "wasm"))]
fn main() {
    eprintln!("Build this target with scripts/build-web.sh");
}

#[cfg(all(target_family = "wasm", feature = "browser-input-fixture"))]
mod input_fixture;

#[cfg(target_family = "wasm")]
mod browser {
    use futures::channel::mpsc;
    use gpui::{App, AppContext, Bounds, WindowBounds, WindowOptions, px, size};
    use serde_json::{Value, json};
    use std::cell::RefCell;
    use wasm_bindgen::{JsCast, closure::Closure};
    use wasm_bindgen_futures::{JsFuture, spawn_local};
    use web_sys::{Request, RequestInit, Response};
    use zuse_viewport::{Transport, WorkspaceView};

    thread_local! {
        // Browser event loops return immediately; keep GPUI's application owner
        // alive so window callbacks and resize/frame observers remain valid.
        static APPLICATION: RefCell<Option<gpui::ApplicationHandle>> = const { RefCell::new(None) };
    }

    pub(super) async fn unlock() -> Result<(), wasm_bindgen::JsValue> {
        let window = web_sys::window().unwrap();
        let hash = window.location().hash()?;
        let Some(token) = hash.strip_prefix("#token=") else {
            return Ok(());
        };
        let init = RequestInit::new();
        init.set_method("POST");
        init.set_credentials(web_sys::RequestCredentials::SameOrigin);
        init.set_body(&wasm_bindgen::JsValue::from_str(
            &json!({"token":token}).to_string(),
        ));
        let request = Request::new_with_str_and_init("/api/session", &init)?;
        request.headers().set("Content-Type", "application/json")?;
        let response: Response = JsFuture::from(window.fetch_with_request(&request))
            .await?
            .dyn_into()?;
        if !response.ok() {
            return Err(wasm_bindgen::JsValue::from_str(
                "Engine authentication failed. Open the access link printed by zuse serve.",
            ));
        }
        window
            .history()?
            .replace_state_with_url(&wasm_bindgen::JsValue::NULL, "", Some("/"))?;
        Ok(())
    }

    pub fn run() {
        crate::audio::install();
        // Opening an invitation in an existing tab is a fragment navigation,
        // so import it through the same fresh connection path as a cold load.
        let import = Closure::<dyn FnMut()>::new(|| {
            let window = web_sys::window().unwrap();
            if window
                .location()
                .hash()
                .ok()
                .is_some_and(|hash| hash.starts_with("#pair=") || hash.starts_with("#token="))
            {
                let _ = window.location().reload();
            }
        });
        web_sys::window()
            .unwrap()
            .add_event_listener_with_callback("hashchange", import.as_ref().unchecked_ref())
            .expect("install invitation import");
        import.forget();
        gpui_platform::web_init();
        let (requests, outbound) = mpsc::unbounded::<Value>();
        let (events, inbound) = mpsc::unbounded::<Value>();
        if let Ok(Some(storage)) = web_sys::window().unwrap().local_storage() {
            if let Ok(Some(value)) = storage.get_item("zuse.workspace.preferences.v1") {
                if value.len() <= 64 * 1024 {
                    if let Ok(value) = serde_json::from_str::<Value>(&value) {
                        let _ = events.unbounded_send(json!({"preferences":value}));
                    }
                }
            }
        }
        super::environment::install(events.clone());
        spawn_local(super::connection::run(outbound, events));
        let browser_window = web_sys::window().unwrap();
        let language = browser_window
            .local_storage()
            .ok()
            .flatten()
            .and_then(|storage| storage.get_item("zuse.language.v1").ok().flatten())
            .unwrap_or_else(|| "system".into());
        let language = zuse_i18n::LanguagePreference::from(language);
        let languages = browser_window
            .navigator()
            .languages()
            .iter()
            .filter_map(|v| v.as_string())
            .collect::<Vec<_>>();
        let resolved_locale = language.resolve(&languages);
        let eager_cjk = zuse_viewport::language_fonts::is_cjk_locale(resolved_locale)
            || zuse_viewport::language_fonts::has_cjk_language_tag(&languages);
        if let Some(root) = browser_window
            .document()
            .and_then(|document| document.document_element())
        {
            let _ = root.set_attribute("lang", resolved_locale.code());
        }
        let application = gpui_platform::application()
            .with_assets(zuse_viewport::assets::Assets)
            .run_embedded(move |cx: &mut App| {
                zuse_viewport::initialize(cx);
                zuse_viewport::localization::configure(language, languages, cx);
                let bounds = Bounds::centered(None, size(px(1320.), px(880.)), cx);
                let opened = cx.open_window(
                    WindowOptions {
                        window_bounds: Some(WindowBounds::Windowed(bounds)),
                        ..Default::default()
                    },
                    move |window, cx| {
                        cx.new(|cx| {
                            WorkspaceView::new(
                                Transport {
                                    requests,
                                    events: inbound,
                                },
                                window,
                                cx,
                            )
                        })
                    },
                );
                let Ok(workspace) = opened else {
                    super::show_unsupported_browser();
                    return;
                };
                crate::attachments::install_paste(workspace, cx.to_async());
                crate::lazy_fonts::init(resolved_locale, cx.to_async(), eager_cjk);
                if let Some(boot) = web_sys::window()
                    .unwrap()
                    .document()
                    .and_then(|d| d.get_element_by_id("boot"))
                {
                    boot.remove();
                }
                cx.activate(true);
            });
        APPLICATION.with(|owner| *owner.borrow_mut() = Some(application));
    }
}

#[cfg(target_family = "wasm")]
pub(crate) mod lazy_fonts {
    use std::cell::RefCell;
    use std::collections::HashSet;
    use wasm_bindgen::JsCast;
    use wasm_bindgen_futures::{JsFuture, spawn_local};
    use web_sys::Response;

    struct State {
        async_cx: Option<gpui::AsyncApp>,
        locale: zuse_i18n::Locale,
        /// URLs that are downloading or already installed. A failed download
        /// leaves this set so later CJK text can try it again.
        queued: HashSet<&'static str>,
        /// After a failed download, CJK text does not retry before this time
        /// (ms since epoch), so a missing asset is not refetched on every frame.
        retry_after: f64,
    }

    /// How long a failed font download waits before CJK text may retry it.
    const RETRY_DELAY_MS: f64 = 30_000.;

    thread_local! {
        static STATE: RefCell<State> = RefCell::new(State {
            async_cx: None,
            locale: zuse_i18n::Locale::En,
            queued: HashSet::new(),
            retry_after: 0.,
        });
    }

    pub(crate) fn init(locale: zuse_i18n::Locale, async_cx: gpui::AsyncApp, eager: bool) {
        STATE.with(|cell| {
            let mut state = cell.borrow_mut();
            state.locale = locale;
            state.async_cx = Some(async_cx);
        });
        if eager {
            request_for_locale(locale);
        }
    }

    pub(crate) fn set_locale(locale: zuse_i18n::Locale) {
        STATE.with(|cell| {
            cell.borrow_mut().locale = locale;
        });
        if zuse_viewport::language_fonts::is_cjk_locale(locale) {
            request_for_locale(locale);
        }
    }

    pub(crate) fn maybe_load_for_json(value: &serde_json::Value) {
        // Skip the scan once every font for the locale is downloading or
        // installed, or while a recent failure is cooling down.
        let locale = STATE.with(|cell| {
            let state = cell.borrow();
            let covered = zuse_viewport::language_fonts::asset_urls_for_locale(state.locale)
                .iter()
                .all(|url| state.queued.contains(url));
            (!covered && js_sys::Date::now() >= state.retry_after).then_some(state.locale)
        });
        let Some(locale) = locale else {
            return;
        };
        if json_contains_cjk(value) {
            request_for_locale(locale);
        }
    }

    fn json_contains_cjk(value: &serde_json::Value) -> bool {
        match value {
            serde_json::Value::String(text) => {
                zuse_viewport::language_fonts::contains_cjk_script(text)
            }
            serde_json::Value::Array(items) => items.iter().any(json_contains_cjk),
            serde_json::Value::Object(map) => map.values().any(json_contains_cjk),
            _ => false,
        }
    }

    fn request_for_locale(locale: zuse_i18n::Locale) {
        let (pending, async_cx) = STATE.with(|cell| {
            let mut state = cell.borrow_mut();
            let Some(async_cx) = state.async_cx.clone() else {
                return (Vec::new(), None);
            };
            let mut pending = Vec::new();
            for url in zuse_viewport::language_fonts::asset_urls_for_locale(locale) {
                if state.queued.insert(url) {
                    pending.push(url);
                }
            }
            (pending, Some(async_cx))
        });
        let Some(async_cx) = async_cx else {
            return;
        };
        if pending.is_empty() {
            return;
        }
        spawn_local(async move {
            let Some(window) = web_sys::window() else {
                for url in pending {
                    forget_failed(url);
                }
                return;
            };
            let pathname = window.location().pathname().unwrap_or_default();
            for url in pending {
                let full_url = zuse_viewport::language_fonts::resolve_asset_url(&pathname, url);
                let loaded = async {
                    let val = JsFuture::from(window.fetch_with_str(&full_url))
                        .await
                        .ok()?;
                    let resp: Response = val.dyn_into().ok()?;
                    if !resp.ok() {
                        return None;
                    }
                    let html = resp
                        .headers()
                        .get("content-type")
                        .ok()
                        .flatten()
                        .is_some_and(|ct| ct.to_ascii_lowercase().starts_with("text/html"));
                    if html {
                        return None;
                    }
                    let buf_promise = resp.array_buffer().ok()?;
                    let buf = JsFuture::from(buf_promise).await.ok()?;
                    let bytes = js_sys::Uint8Array::new(&buf).to_vec();
                    zuse_viewport::language_fonts::is_valid_sfnt_font(&bytes).then_some(bytes)
                }
                .await;
                let installed = loaded.is_some_and(|bytes| {
                    // Kept for the session: GPUI and SVG outlining both read it.
                    let face: &'static [u8] = Box::leak(bytes.into_boxed_slice());
                    async_cx.update(|cx| {
                        let added = cx
                            .text_system()
                            .add_fonts(vec![std::borrow::Cow::Borrowed(face)])
                            .is_ok();
                        if added {
                            zuse_viewport::language_fonts::keep_downloaded(face);
                            cx.refresh_windows();
                        }
                        added
                    })
                });
                if !installed {
                    forget_failed(url);
                }
            }
        });
    }

    /// Lets later CJK text retry `url` once the cool-down has passed.
    fn forget_failed(url: &'static str) {
        STATE.with(|cell| {
            let mut state = cell.borrow_mut();
            state.queued.remove(url);
            state.retry_after = js_sys::Date::now() + RETRY_DELAY_MS;
        });
    }
}

/// Without a usable GPU the window cannot open, so say why instead of leaving
/// the loading screen up forever.
#[cfg(target_family = "wasm")]
fn show_unsupported_browser() {
    let Some(boot) = web_sys::window()
        .and_then(|window| window.document())
        .and_then(|document| document.get_element_by_id("boot"))
    else {
        return;
    };
    let _ = boot.set_attribute("role", "alert");
    let _ = boot.remove_attribute("aria-label");
    boot.set_text_content(Some(
        "This browser can't open Zuse because WebGPU isn't available. Use a current version of Chrome or Edge with hardware acceleration on, or turn on WebGPU in this browser's settings.",
    ));
}

#[cfg(target_family = "wasm")]
fn main() {
    #[cfg(feature = "browser-input-fixture")]
    input_fixture::run();
    #[cfg(not(feature = "browser-input-fixture"))]
    browser::run();
}
