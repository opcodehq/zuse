//! HTML visualization references are read on the conversation's computer and
//! run in an opaque-origin iframe, without access to the app or host files.
use crate::{
    files::{
        client::{FilesRequestContext, WorkspaceFilesClient},
        web_preview::WebPreview,
    },
    state::AppState,
    theme::Theme,
};
use gpui::{
    Context, Entity, EventEmitter, Render, SharedString, Subscription, Task, Window, div,
    prelude::*, px,
};
use zuse_viewport::privacy::SensitiveText;

const LIMIT: usize = 256_000;

pub(crate) struct HtmlVisualLayoutChanged;
impl EventEmitter<HtmlVisualLayoutChanged> for HtmlVisual {}

pub(crate) struct HtmlVisual {
    pub path: String,
    state: Entity<AppState>,
    chat: String,
    source: Option<String>,
    error: Option<SharedString>,
    preview: Option<WebPreview>,
    hidden: bool,
    height: f32,
    measurement: Option<Task<()>>,
    task: Option<Task<()>>,
    _watch: Subscription,
}

impl HtmlVisual {
    pub fn new(
        path: String,
        chat: String,
        state: Entity<AppState>,
        cx: &mut Context<Self>,
    ) -> Self {
        let watch = cx.observe(&state, |this, _, cx| {
            if this.source.is_none() && this.task.is_none() && this.error.is_none() {
                this.load(cx);
            }
        });
        let mut view = Self {
            path,
            chat,
            state,
            source: None,
            error: None,
            preview: None,
            hidden: false,
            height: 160.0,
            measurement: None,
            task: None,
            _watch: watch,
        };
        view.load(cx);
        view
    }

    pub(crate) fn height(&self) -> f32 {
        self.height
    }

    pub(crate) fn set_hidden(&mut self, hidden: bool, cx: &mut Context<Self>) {
        if self.hidden == hidden {
            return;
        }
        self.hidden = hidden;
        if let Some(preview) = &self.preview {
            let presentation = if hidden {
                crate::browser::model::Presentation::Hidden
            } else {
                crate::browser::model::Presentation::Live
            };
            preview
                .browser
                .update(cx, |browser, cx| browser.set_presentation(presentation, cx));
        }
        cx.notify();
    }

    pub(crate) fn close(&mut self, cx: &mut Context<Self>) {
        if let Some(preview) = self.preview.take() {
            preview.browser.update(cx, |browser, cx| browser.close(cx));
        }
    }

    fn load(&mut self, cx: &mut Context<Self>) {
        let state = self.state.read(cx);
        let Some(engine) = state.engine().cloned() else {
            return;
        };
        let Some(context) = FilesRequestContext::for_chat(state, &self.chat) else {
            return;
        };
        let request = zuse_protocol::ReadWorkspaceFileRequest {
            target: context.target.clone(),
            path: self.path.clone(),
        };
        let client = WorkspaceFilesClient::new(engine, context);
        self.error = None;
        self.source = None;
        self.preview = None;
        self.measurement = None;
        self.task = Some(cx.spawn(async move |this, cx| {
            let result = client.read_file(request).await;
            let _ = this.update(cx, |this, cx| {
                this.task = None;
                match result {
                    Ok(file)
                        if !file.truncated
                            && file.text.as_ref().is_some_and(|text| text.len() <= LIMIT) =>
                    {
                        this.source = file.text
                    }
                    Ok(_) => {
                        this.error =
                            Some("This visualization is too large or isn't a text document.".into())
                    }
                    Err(error) => {
                        this.error = Some(format!("Couldn't load visualization: {error}").into())
                    }
                }
                cx.emit(HtmlVisualLayoutChanged);
                cx.notify();
            });
        }));
    }
}

impl Render for HtmlVisual {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.hidden {
            if let Some(preview) = &self.preview {
                preview.browser.update(cx, |browser, cx| {
                    browser.set_presentation(crate::browser::model::Presentation::Hidden, cx);
                });
            }
            return div().w_full().h(px(self.height));
        }
        let theme = Theme::of(cx).clone();
        let text = theme.text_muted;
        if self.preview.is_none()
            && self.error.is_none()
            && let Some(source) = &self.source
        {
            let (sizes, mut incoming) = tokio::sync::watch::channel(160.0_f32);
            let measurement = cx.spawn(async move |this, cx| {
                while incoming.changed().await.is_ok() {
                    let height = *incoming.borrow_and_update();
                    if this
                        .update(cx, |this, cx| {
                            if (this.height - height).abs() >= 1.0 {
                                this.height = height;
                                cx.emit(HtmlVisualLayoutChanged);
                                cx.notify();
                            }
                        })
                        .is_err()
                    {
                        break;
                    }
                }
            });
            match WebPreview::inline_document(
                document(source, &theme),
                std::sync::Arc::new(move |height| {
                    sizes.send_replace(height);
                }),
                window,
                cx,
            ) {
                Ok(preview) => {
                    self.preview = Some(preview);
                    self.measurement = Some(measurement);
                }
                Err(error) => self.error = Some(error.into()),
            }
        }
        let mut view = div().w_full().flex().flex_col().gap(px(8.0));
        if let Some(preview) = &self.preview {
            view = view.child(
                div()
                    .w_full()
                    .h(px(self.height))
                    .overflow_hidden()
                    .child(preview.browser.clone()),
            );
        } else {
            view = view.child(
                div().text_color(text).child(SensitiveText::new(
                    self.error
                        .clone()
                        .unwrap_or_else(|| "Loading visualization…".into()),
                )),
            );
        }
        if self.error.is_some() {
            view = view.child(
                div()
                    .id("retry-html-visual")
                    .cursor_pointer()
                    .text_color(text)
                    .child("Retry visualization")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.load(cx);
                        cx.notify();
                    })),
            );
        }
        view
    }
}

fn escape(source: &str) -> String {
    source
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

fn fonts() -> &'static str {
    use base64::Engine as _;
    static CSS: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    CSS.get_or_init(|| {
        let regular = base64::engine::general_purpose::STANDARD.encode(include_bytes!("../assets/fonts/Geist.ttf"));
        let medium = base64::engine::general_purpose::STANDARD.encode(include_bytes!("../assets/fonts/Geist-Medium.ttf"));
        format!(r#"@font-face {{font-family:'Zuse Visual';src:url('data:font/ttf;base64,{regular}') format('truetype');font-weight:400}}@font-face {{font-family:'Zuse Visual';src:url('data:font/ttf;base64,{medium}') format('truetype');font-weight:500 900}}"#)
    })
}

fn document(source: &str, theme: &Theme) -> String {
    let bg = theme.bg.to_string();
    let fg = theme.text.to_string();
    let muted = theme.text_muted.to_string();
    let border = theme.border.to_string();
    let accent = theme.accent.to_string();
    let panel = theme.surface_raised.to_string();
    let child = format!(
        r#"<!doctype html><html><head><meta charset="utf-8"><meta name="viewport" content="width=device-width, initial-scale=1"><meta http-equiv="Content-Security-Policy" content="default-src 'none'; script-src 'unsafe-inline'; style-src 'unsafe-inline'; img-src data: blob:; font-src data:; connect-src 'none'; frame-src 'none'; object-src 'none'; base-uri 'none'; form-action 'none'"><style>
        :root {{color-scheme:{appearance};--bg:{bg};--text:{fg};--muted:{muted};--border:{border};--accent:{accent};--panel:{panel}}}
        {fonts}{utilities}</style><script>
        (() => {{ let pending=false; const report=()=>{{if(pending)return;pending=true;requestAnimationFrame(()=>{{pending=false;parent.postMessage({{type:'size',height:Math.ceil(document.body.getBoundingClientRect().height)}},'*');}});}};
        addEventListener('DOMContentLoaded',()=>{{new ResizeObserver(report).observe(document.body);document.fonts.ready.then(report);report();}}); }})();
        </script></head><body>{source}</body></html>"#,
        appearance = if theme.appearance.is_dark() {
            "dark"
        } else {
            "light"
        },
        fonts = fonts(),
        utilities = include_str!("../../markdown/src/visualization.css")
    );
    format!(
        r#"<!doctype html><html><head><meta charset="utf-8"><meta name="viewport" content="width=device-width, initial-scale=1"><style>html,body,iframe{{margin:0;width:100%;height:100%;border:0;display:block;background:{bg}}}</style></head><body><iframe title="Interactive visualization" sandbox="allow-scripts" referrerpolicy="no-referrer" srcdoc="{}"></iframe><script>
    const frame=document.querySelector('iframe');let last=0;
    addEventListener('message',event=>{{if(event.source!==frame.contentWindow||event.data?.type!=='size')return;const value=event.data.height;if(typeof value!=='number'||!Number.isFinite(value))return;const height=Math.min(2048,Math.max(32,Math.ceil(value)));if(height===last)return;last=height;fetch('./__size/'+height).catch(()=>{{}});}});
    </script></body></html>"#,
        escape(&child)
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn author_markup_is_confined_to_opaque_frame() {
        let html = document(
            "\"</iframe><script>parent.evil=true</script>",
            &Theme::default(),
        );
        assert_eq!(html.matches("<iframe ").count(), 1);
        assert!(!html.contains("<script>parent.evil=true</script>"));
        assert!(html.contains("sandbox=\"allow-scripts\""));
        assert!(!html.contains("allow-same-origin"));
        assert!(html.contains("connect-src 'none'"));
    }
}
