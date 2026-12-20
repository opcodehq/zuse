//! Self-contained browser pages for sign-in, integration, and checkout
//! callbacks. Every page shares one plain backdrop: a finished sign-in or
//! integration shows an Intern mascot that reacts to the result, a payment
//! prints a receipt, and a compact card covers steps where the browser still
//! has a choice to make.
//!
//! Pages carry no external resources except GitHub account avatars on card
//! rows (see [`Row::avatar`]). Serve pages with [`content_security_policy`]
//! unless they return their own script policy, as [`antigravity_sign_in`] does.

use base64::Engine as _;
use sha2::{Digest, Sha256};
use std::sync::OnceLock;
use std::time::{SystemTime, UNIX_EPOCH};
use zuse_protocol::presentation::intern_mascots::{self as intern, Cell, Mood, Temper};
use zuse_protocol::interns::InternAvatar;

const BASE_CSS: &str = include_str!("../assets/base.css");
const RESULT_CSS: &str = include_str!("../assets/result.css");
const RECEIPT_CSS: &str = include_str!("../assets/receipt.css");
const CARD_CSS: &str = include_str!("../assets/card.css");
const MASCOT_JS: &str = include_str!("../assets/mascot.js");
const SUBMIT_JS: &str = include_str!("../assets/submit.js");

const SUCCESS_TONE: &str = "#caff00";
const ERROR_TONE: &str = "#ff7a6b";
/// Pebble: round and steady, with tall pill eyes.
const MASCOT: &str = "bolt";
/// The mascot's tile, in CSS pixels; `result.css` sizes the hero to match.
/// Its pixel grid comes from `grid_for`, as for avatars in the app.
const MASCOT_SIZE: f32 = 128.;
const MESSAGE_MAX: usize = 220;
const NAME_MAX: usize = 40;
const VALUE_MAX: usize = 100;
/// The only origin images may load from, mirrored in the CSP `img-src`.
const AVATAR_ORIGIN: &str = "https://avatars.githubusercontent.com";
const AVATAR_URL_MAX: usize = 512;
/// Twice the 28px tile, for sharp avatars on high-density screens.
const AVATAR_SIZE: &str = "64";

/// Escape a value for HTML text or a quoted attribute.
pub fn escape(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for character in value.chars() {
        match character {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            other => out.push(other),
        }
    }
    out
}

/// Trim and truncate untrusted text on a character boundary.
fn truncate(value: &str, max: usize) -> String {
    let trimmed = value.trim();
    if trimmed.chars().count() <= max {
        return trimmed.to_string();
    }
    let cut: String = trimmed.chars().take(max - 1).collect();
    format!("{}…", cut.trim_end())
}

/// [`truncate`], then [`escape`].
fn clamp(value: &str, max: usize) -> String {
    escape(&truncate(value, max))
}

fn script_source(script: &str) -> String {
    let digest = Sha256::digest(script.as_bytes());
    format!(
        "'sha256-{}'",
        base64::engine::general_purpose::STANDARD.encode(digest)
    )
}

/// CSP for every page in this crate: inline styles, the two hashed inline
/// scripts, GitHub avatar images, same-origin form posts, and nothing else.
pub fn content_security_policy() -> &'static str {
    static CSP: OnceLock<String> = OnceLock::new();
    CSP.get_or_init(|| {
        format!(
            "default-src 'none'; style-src 'unsafe-inline'; img-src {AVATAR_ORIGIN}; script-src {} {}; form-action 'self'; frame-ancestors 'none'; base-uri 'none'",
            script_source(MASCOT_JS),
            script_source(SUBMIT_JS),
        )
    })
}

/// [`content_security_policy`] for a page whose form posts here and is then
/// redirected to `origin` (an OAuth provider). Browsers apply `form-action` to
/// every redirect after the submit, so the provider must be listed too.
pub fn content_security_policy_redirecting_to(origin: &str) -> String {
    content_security_policy().replace(
        "form-action 'self'",
        &format!("form-action 'self' {origin}"),
    )
}

/// A complete `HTTP/1.1` response for loopback listeners that write raw
/// sockets instead of going through a web framework.
pub fn http_response(status: &str, html: &str) -> String {
    format!(
        "HTTP/1.1 {status}\r\ncontent-type: text/html; charset=utf-8\r\ncache-control: no-store\r\n\
         referrer-policy: no-referrer\r\nx-content-type-options: nosniff\r\n\
         content-security-policy: {}\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{html}",
        content_security_policy(),
        html.len()
    )
}

/// Whether the flow behind a page finished.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    Success,
    Failure,
}

impl Outcome {
    fn ok(self) -> bool {
        self == Outcome::Success
    }
}

/// The current UTC time as `YYYY.MM.DD HH:MM`.
fn issued_now() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64);
    let (year, month, day) = civil_from_days(secs.div_euclid(86_400));
    let minute_of_day = secs.rem_euclid(86_400) / 60;
    let (hour, minute) = (minute_of_day / 60, minute_of_day % 60);
    format!("{year}.{month:02}.{day:02} {hour:02}:{minute:02}")
}

/// Days since 1970-01-01 to a proleptic Gregorian date (H. Hinnant).
fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let month = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    let year = yoe + era * 400 + i64::from(month <= 2);
    (year, month, day)
}

fn document(title: &str, styles: &str, body: &str, script: Option<&str>) -> String {
    document_with_head(title, styles, body, script, "")
}

/// [`document`] with extra `<head>` markup the caller already escaped.
/// `script` must be one of the hashed scripts in [`content_security_policy`].
fn document_with_head(
    title: &str,
    styles: &str,
    body: &str,
    script: Option<&str>,
    head: &str,
) -> String {
    let script = script
        .map(|script| format!("<script>{script}</script>"))
        .unwrap_or_default();
    format!(
        "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\">\
         <meta name=\"viewport\" content=\"width=device-width,initial-scale=1\">\
         <title>{} · Zuse</title>{head}<style>{BASE_CSS}{styles}</style></head>\
         <body>{body}{script}</body></html>",
        escape(title)
    )
}

/// SVG path data covering every cell of `kind`, one rectangle per run in a
/// row, matching `cellPath` in `mascot.js`.
fn cell_path(cells: &[Option<Cell>], grid: usize, kind: Cell) -> String {
    let mut out = String::new();
    for y in 0..grid {
        let row = &cells[y * grid..(y + 1) * grid];
        let mut x = 0;
        while x < grid {
            if row[x] != Some(kind) {
                x += 1;
                continue;
            }
            let start = x;
            while x < grid && row[x] == Some(kind) {
                x += 1;
            }
            out.push_str(&format!("M{start} {y}h{}v1h-{}z", x - start, x - start));
        }
    }
    out
}

const CHECK: &str = "<svg viewBox=\"0 0 18 18\" fill=\"none\" aria-hidden=\"true\" focusable=\"false\"><path d=\"M4 9.5l3.2 3L14 5.5\" stroke=\"currentColor\" stroke-width=\"2.4\" stroke-linecap=\"round\" stroke-linejoin=\"round\"/></svg>";
const CROSS: &str = "<svg viewBox=\"0 0 18 18\" fill=\"none\" aria-hidden=\"true\" focusable=\"false\"><path d=\"M5 5l8 8M13 5l-8 8\" stroke=\"currentColor\" stroke-width=\"2.4\" stroke-linecap=\"round\"/></svg>";

/// The mascot for a result, drawn in its still pose so the page reads without
/// script or with reduced motion; `mascot.js` animates it from there. Success
/// smiles, then settles into looking around; failure looks worried.
fn mascot(outcome: Option<Outcome>) -> String {
    let (mood, mood_name, then, color, seal) = match outcome {
        Some(Outcome::Success) => (Mood::Done, "done", " data-then=\"awake\"", "lime", CHECK),
        Some(Outcome::Failure) => (Mood::Blocked, "blocked", "", "coral", CROSS),
        None => (Mood::Awake, "awake", "", "lime", ""),
    };
    let seal = if seal.is_empty() {
        String::new()
    } else {
        format!("<span class=\"seal\">{seal}</span>")
    };
    let (mascot, color) = intern::resolve(&InternAvatar {
        mascot: MASCOT.into(),
        color: color.into(),
    });
    let body = mascot.body;
    let grid = intern::grid_for(MASCOT_SIZE);
    let cells = intern::raster(mascot, grid, intern::still_pose(mood));
    let eyes: Vec<String> = body
        .eyes
        .iter()
        .map(|eye| {
            format!(
                "{{\"x\":{},\"y\":{},\"w\":{},\"h\":{}}}",
                eye.x, eye.y, eye.w, eye.h
            )
        })
        .collect();
    let temper = match body.temper {
        Temper::Calm => "calm",
        Temper::Normal => "normal",
        Temper::Bright => "bright",
        Temper::Sleepy => "sleepy",
    };
    let data = format!(
        "{{\"id\":\"{}\",\"a\":{},\"b\":{},\"n\":{},\"taper\":{},\"dy\":{},\"temper\":\"{temper}\",\"eyes\":[{}]}}",
        mascot.id,
        body.a,
        body.b,
        body.n,
        body.taper,
        body.dy,
        eyes.join(",")
    );
    format!(
        "<div class=\"hero\"><svg class=\"mascot\" viewBox=\"0 0 {grid} {grid}\" width=\"{size}\" height=\"{size}\" \
         shape-rendering=\"crispEdges\" data-mood=\"{mood_name}\"{then} data-mascot=\"{data}\" aria-hidden=\"true\">\
         <path fill=\"#{body_color:06x}\" d=\"{body_path}\"/><path fill=\"#{eye_color:06x}\" d=\"{eye_path}\"/></svg>\
         {seal}</div>",
        size = MASCOT_SIZE,
        data = escape(&data),
        body_color = color.body,
        body_path = cell_path(&cells, grid, Cell::Body),
        eye_color = intern::EYE,
        eye_path = cell_path(&cells, grid, Cell::Eye),
    )
}

/// A finished flow: the mascot, a headline, the copy and a closing note.
/// `headline` and `copy` must already be escaped.
fn result(title: &str, outcome: Outcome, headline: &str, copy: &str) -> String {
    let body = format!(
        "<main class=\"stage result\">{}<h1>{headline}</h1><p class=\"copy\">{copy}</p>\
         <p class=\"note\" role=\"status\">{}</p></main>",
        mascot(Some(outcome)),
        if outcome.ok() {
            "Close this tab · Return to Zuse"
        } else {
            "Nothing changed · Return to Zuse"
        },
    );
    document(title, RESULT_CSS, &body, Some(MASCOT_JS))
}

/// The Zuse account sign-in result. `message` replaces the default line
/// under the headline.
pub fn sign_in(outcome: Outcome, message: Option<&str>) -> String {
    let ok = outcome.ok();
    let copy = match message.filter(|m| !m.trim().is_empty()) {
        Some(message) => clamp(message, MESSAGE_MAX),
        None if ok => "Your Zuse account is ready. You can close this tab.".into(),
        None => "The sign-in was cancelled or rejected. Return to Zuse and try again.".into(),
    };
    if ok {
        result("Signed in", outcome, "You’re signed in", &copy)
    } else {
        result("Sign-in failed", outcome, "Sign-in didn’t finish", &copy)
    }
}

/// An integration result (an agent subscription, a plugin, Slack). `message`
/// replaces the default line under the headline.
pub fn integration(name: &str, outcome: Outcome, message: Option<&str>) -> String {
    let ok = outcome.ok();
    let raw = match truncate(name, NAME_MAX) {
        n if n.is_empty() => "Plugin".to_string(),
        n => n,
    };
    let name = escape(&raw);
    let copy = match message.filter(|m| !m.trim().is_empty()) {
        Some(message) => clamp(message, MESSAGE_MAX),
        None if ok => format!("{name} is connected to Zuse. You can close this tab."),
        None => format!("{name} did not finish connecting. Return to Zuse and try again."),
    };
    if ok {
        result(
            &format!("{raw} connected"),
            outcome,
            &format!("{name} connected"),
            &copy,
        )
    } else {
        result(
            &format!("{raw} not connected"),
            outcome,
            &format!("{name} didn’t connect"),
            &copy,
        )
    }
}

/// Where a payment stands when the browser returns from checkout.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Payment {
    Confirmed,
    Pending,
    Failed,
}

pub struct Amount<'a> {
    pub cents: i64,
    pub currency: &'a str,
}

/// An external follow-up button rendered beneath a [`Receipt`].
pub struct ReceiptAction<'a> {
    pub label: &'a str,
    /// Must be an `https://` URL; anything else is omitted.
    pub href: &'a str,
}

/// A checkout return, printed as a receipt feeding out of a printer.
pub struct Receipt<'a> {
    pub payment: Payment,
    /// Short status shown on the printer screen and receipt tag.
    pub status: &'a str,
    /// The purchased line item.
    pub product: &'a str,
    pub amount: Option<Amount<'a>>,
    /// Human-quotable order reference.
    pub reference: Option<&'a str>,
    pub message: &'a str,
    /// One line under the printer.
    pub hint: &'a str,
    /// Optional external call-to-action beneath the receipt (for example,
    /// booking the 1-on-1 setup call included with a subscription).
    pub action: Option<ReceiptAction<'a>>,
}

fn format_amount(amount: &Amount<'_>) -> String {
    let currency: String = amount
        .currency
        .trim()
        .chars()
        .filter(char::is_ascii_alphabetic)
        .take(3)
        .collect::<String>()
        .to_ascii_uppercase();
    let sign = if amount.cents < 0 { "-" } else { "" };
    let cents = amount.cents.unsigned_abs();
    format!("{currency} {sign}{}.{:02}", cents / 100, cents % 100)
}

pub fn receipt(receipt: &Receipt<'_>) -> String {
    let issued = issued_now();
    let failed = receipt.payment == Payment::Failed;
    let status = clamp(receipt.status, NAME_MAX);
    let indicator = match receipt.payment {
        Payment::Pending => "<span class=\"spinner\" aria-hidden=\"true\"></span>",
        Payment::Failed => "<span class=\"dot failed\" aria-hidden=\"true\"></span>",
        Payment::Confirmed => "<span class=\"dot\" aria-hidden=\"true\"></span>",
    };
    let reference = receipt
        .reference
        .filter(|r| !r.trim().is_empty())
        .map_or_else(
            || "Zuse billing".to_string(),
            |r| format!("Order {}", clamp(r, 24)),
        );
    let product = clamp(receipt.product, VALUE_MAX);
    let lines = match &receipt.amount {
        Some(amount) => {
            let amount = escape(&format_amount(amount));
            format!(
                "<div class=\"line\"><span class=\"label\">{product}</span><span class=\"value\">{amount}</span></div>\
                 <div class=\"rule\"></div>\
                 <div class=\"line total\"><span class=\"label\">Total</span><span class=\"value\">{amount}</span></div>"
            )
        }
        None => format!("<div class=\"line\"><span class=\"label\">{product}</span></div>"),
    };
    let cta = receipt
        .action
        .as_ref()
        .filter(|a| a.href.starts_with("https://"))
        .map(|a| {
            format!(
                "<div class=\"cta\"><a class=\"cta-btn\" href=\"{href}\" target=\"_blank\" rel=\"noopener noreferrer\">{label} <span aria-hidden=\"true\">↗</span></a></div>",
                href = escape(a.href),
                label = clamp(a.label, NAME_MAX),
            )
        })
        .unwrap_or_default();
    let body = format!(
        "<main class=\"stage\"><div class=\"printer\">\
         <div class=\"printer-head\"><span class=\"micro\">Zuse · Billing</span><span class=\"micro\">{issued} UTC</span></div>\
         <div class=\"screen\"><div class=\"screen-row\">{indicator}<span role=\"status\">{status}</span></div></div>\
         <div class=\"slot\" aria-hidden=\"true\"></div></div>\
         <div class=\"output\"><article class=\"receipt\" aria-label=\"Zuse purchase receipt\">\
         <h1>Zuse</h1>\
         <div class=\"receipt-meta\"><span>{reference}</span><span>{issued}</span></div>\
         <div class=\"rule\"></div>{lines}\
         <span class=\"status{tag}\">{status}</span>\
         <p>{message}</p>\
         <div class=\"barcode\" aria-hidden=\"true\"></div>\
         </article></div>\
         {cta}\
         <p class=\"hint\">{hint}</p></main>",
        tag = if failed { " failed" } else { "" },
        message = clamp(receipt.message, MESSAGE_MAX),
        hint = clamp(receipt.hint, MESSAGE_MAX),
    );
    document(
        if failed {
            "Checkout not completed"
        } else {
            "Checkout complete"
        },
        RECEIPT_CSS,
        &body,
        None,
    )
}

/// A browser action on a [`Card`].
pub enum Action<'a> {
    /// A navigation; `external` opens a new tab.
    Link {
        label: &'a str,
        href: &'a str,
        external: bool,
    },
    /// A same-origin `POST` with hidden fields. `pending` is announced while
    /// the request is in flight.
    Form {
        label: &'a str,
        action: &'a str,
        fields: Vec<(&'a str, String)>,
        pending: &'a str,
    },
}

/// A selectable account or installation in a [`Card`] list.
pub struct Row<'a> {
    pub name: &'a str,
    pub meta: Option<&'a str>,
    /// A GitHub avatar URL shown over the letter tile. Anything other than
    /// an `https://avatars.githubusercontent.com/` URL is ignored and only
    /// the letter tile is shown.
    pub avatar: Option<&'a str>,
    pub action: Action<'a>,
}

/// A validated, sized avatar `src`, or `None` when `url` is not a plain
/// GitHub avatar URL. The result is still escaped before it is emitted.
fn avatar_src(url: &str) -> Option<String> {
    if url.len() > AVATAR_URL_MAX {
        return None;
    }
    // A literal prefix ending in `/` pins the scheme and the exact host, and
    // leaves no room for credentials or a port.
    let rest = url.strip_prefix(AVATAR_ORIGIN)?.strip_prefix('/')?;
    let allowed = |b: u8| b.is_ascii_alphanumeric() || b"-._~/?=&%".contains(&b);
    if !rest.bytes().all(allowed) {
        return None;
    }
    let (path, query) = rest.split_once('?').unwrap_or((rest, ""));
    if path.is_empty() || query.contains('?') {
        return None;
    }
    let size = format!("s={AVATAR_SIZE}");
    let pairs: Vec<&str> = query
        .split('&')
        .filter(|pair| !pair.is_empty() && pair.split('=').next() != Some("s"))
        .chain([size.as_str()])
        .collect();
    Some(format!("{AVATAR_ORIGIN}/{path}?{}", pairs.join("&")))
}

/// The tone of the dot next to a card's status badge.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tone {
    Success,
    Waiting,
    Failure,
}

/// A compact card for steps that still need the browser: choose an account,
/// confirm a connection, wait for approval, or a plain notice.
pub struct Card<'a> {
    /// Eyebrow after "Zuse /", such as "GitHub".
    pub integration: &'a str,
    pub status: &'a str,
    pub tone: Tone,
    pub title: &'a str,
    pub description: &'a str,
    pub facts: Vec<(&'a str, String)>,
    pub rows: Vec<Row<'a>>,
    /// Shown inside the list when `rows` is empty but a list was expected.
    pub empty: Option<&'a str>,
    pub actions: Vec<Action<'a>>,
    pub hint: Option<&'a str>,
}

impl<'a> Card<'a> {
    /// A plain notice: eyebrow, title, description, nothing to choose.
    pub fn notice(
        integration: &'a str,
        status: &'a str,
        tone: Tone,
        title: &'a str,
        description: &'a str,
    ) -> Self {
        Self {
            integration,
            status,
            tone,
            title,
            description,
            facts: Vec::new(),
            rows: Vec::new(),
            empty: None,
            actions: Vec::new(),
            hint: None,
        }
    }
}

const EXTERNAL: &str = "<svg viewBox=\"0 0 12 12\" fill=\"none\" aria-hidden=\"true\" focusable=\"false\"><path d=\"M3.5 8.5l5-5M4.5 3.5h4v4\" stroke=\"currentColor\" stroke-width=\"1.4\" stroke-linecap=\"round\" stroke-linejoin=\"round\"/></svg>";

fn action_html(action: &Action<'_>, class: &str, aria: Option<&str>) -> String {
    let aria = aria
        .map(|a| format!(" aria-label=\"{}\"", escape(a)))
        .unwrap_or_default();
    match action {
        Action::Link {
            label,
            href,
            external,
        } => {
            let (target, icon) = if *external {
                (
                    " target=\"_blank\" rel=\"noopener noreferrer\"",
                    format!("{EXTERNAL}<span class=\"sr-only\"> (opens in a new tab)</span>"),
                )
            } else {
                ("", String::new())
            };
            format!(
                "<a class=\"{class}\" href=\"{}\"{target}{aria}>{}{icon}</a>",
                escape(href),
                escape(label)
            )
        }
        Action::Form {
            label,
            action,
            fields,
            pending,
        } => {
            let inputs: String = fields
                .iter()
                .map(|(name, value)| {
                    format!(
                        "<input type=\"hidden\" name=\"{}\" value=\"{}\">",
                        escape(name),
                        escape(value)
                    )
                })
                .collect();
            format!(
                "<form method=\"post\" action=\"{}\" data-pending=\"{}\" data-pending-label=\"Working…\">{inputs}\
                 <button class=\"{class}\" type=\"submit\"{aria}>{}</button></form>",
                escape(action),
                escape(pending),
                escape(label)
            )
        }
    }
}

pub fn card(card: &Card<'_>) -> String {
    card_with_head(card, "", None)
}

/// Where a multi-step browser flow stands: its step names, which one this
/// page is (0-based), and short numbered instructions for it.
pub struct Steps<'a> {
    pub labels: &'a [&'a str],
    pub current: usize,
    /// Every step is finished; this page only says so.
    pub done: bool,
    pub guide: &'a [&'a str],
}

/// A [`card`] that shows where a multi-step flow stands, guides this step
/// and, with `go`, moves on to `href` after `seconds` on its own. `href` is
/// a same-origin path, or this computer's loopback (`http://127.0.0.1:…`).
pub fn stepped_card(card: &Card<'_>, steps: &Steps<'_>, go: Option<(&str, u32)>) -> String {
    let head = go
        .filter(|(href, _)| {
            (href.starts_with('/') && !href.starts_with("//"))
                || href.starts_with("http://127.0.0.1:")
                || href.starts_with("zuse://")
        })
        .map(|(href, seconds)| {
            format!(
                "<meta http-equiv=\"refresh\" content=\"{seconds};url={}\">",
                escape(href)
            )
        })
        .unwrap_or_default();
    card_with_head(card, &head, Some(steps))
}

/// Local Antigravity handoff and its dedicated CSP. Only this page can
/// query the same-origin status endpoint. The engine validates the URL.
pub fn antigravity_sign_in(url: &str) -> (String, String) {
    const WATCH: &str = include_str!("../assets/connection.js");
    const STYLE: &str = include_str!("../assets/connection.css");
    let policy = format!(
        "default-src 'none'; style-src 'unsafe-inline'; script-src {} {}; connect-src 'self'; frame-ancestors 'none'; base-uri 'none'; form-action 'none'",
        script_source(WATCH),
        script_source(MASCOT_JS)
    );
    let button = action_html(
        &Action::Link {
            label: "Continue with Google",
            href: url,
            external: true,
        },
        "button",
        None,
    );
    let body = format!(
        r#"<main class="stage result connect">{}
        <h1>Connect Antigravity to Zuse</h1>
        <p class="copy">Choose the Google account you want to use on this device.</p>
        <div class="buttons">{button}</div>
        <p class="hint" role="status">Keep this tab open. Zuse will confirm when you’re connected.</p></main>"#,
        mascot(None)
    );
    let html = document_with_head(
        "Connect Antigravity",
        &format!("{RESULT_CSS}{STYLE}"),
        &body,
        Some(MASCOT_JS),
        &format!("<script type=module>{WATCH}</script>"),
    );
    (html, policy)
}

/// A [`card`] that also asks the browser to open a `zuse://` link as soon as
/// it loads. A meta refresh needs no script, so the policy stays as strict.
/// Put the same link in the card's actions for browsers that want a click.
/// Anything other than a `zuse://` link renders the plain card.
pub fn card_opening_zuse(card: &Card<'_>, link: &str) -> String {
    if !link.starts_with("zuse://") {
        return self::card(card);
    }
    let refresh = format!(
        "<meta http-equiv=\"refresh\" content=\"0;url={}\">",
        escape(link)
    );
    card_with_head(card, &refresh, None)
}

/// A [`card`] that reloads `href` (a same-origin path) every `seconds`,
/// for a page waiting on something that happens elsewhere.
pub fn card_refreshing(card: &Card<'_>, href: &str, seconds: u32) -> String {
    if !href.starts_with('/') || href.starts_with("//") {
        return self::card(card);
    }
    let refresh = format!(
        "<meta http-equiv=\"refresh\" content=\"{seconds};url={}\">",
        escape(href)
    );
    card_with_head(card, &refresh, None)
}

fn card_with_head(card: &Card<'_>, head: &str, steps: Option<&Steps<'_>>) -> String {
    let forms = card
        .rows
        .iter()
        .map(|row| &row.action)
        .chain(&card.actions)
        .any(|action| matches!(action, Action::Form { .. }));
    let facts = if card.facts.is_empty() {
        String::new()
    } else {
        let items: String = card
            .facts
            .iter()
            .map(|(label, value)| {
                format!(
                    "<div><dt>{}</dt><dd title=\"{value}\">{value}</dd></div>",
                    escape(label),
                    value = clamp(value, VALUE_MAX)
                )
            })
            .collect();
        format!("<dl class=\"facts\">{items}</dl>")
    };
    let list = if !card.rows.is_empty() {
        let rows: String = card
            .rows
            .iter()
            .map(|row| {
                let initial = row
                    .name
                    .chars()
                    .next()
                    .map(|c| escape(&c.to_string()))
                    .unwrap_or_default();
                // The letter stays underneath so a failed image load still
                // leaves the tile readable.
                let avatar = row
                    .avatar
                    .and_then(avatar_src)
                    .map(|src| {
                        format!(
                            "<img src=\"{}\" alt=\"\" width=\"28\" height=\"28\" \
                             referrerpolicy=\"no-referrer\" loading=\"lazy\" decoding=\"async\">",
                            escape(&src)
                        )
                    })
                    .unwrap_or_default();
                let meta = row
                    .meta
                    .map(|m| format!("<span class=\"meta\">{}</span>", clamp(m, VALUE_MAX)))
                    .unwrap_or_default();
                let label = match &row.action {
                    Action::Link { label, .. } | Action::Form { label, .. } => *label,
                };
                format!(
                    "<div class=\"row\"><span class=\"mark\" aria-hidden=\"true\">{initial}{avatar}</span>\
                     <div><span class=\"name\">{}</span>{meta}</div>{}</div>",
                    clamp(row.name, VALUE_MAX),
                    action_html(
                        &row.action,
                        "button",
                        Some(&format!("{label} {}", row.name.trim()))
                    )
                )
            })
            .collect();
        format!("<div class=\"list\">{rows}</div>")
    } else if let Some(empty) = card.empty {
        format!(
            "<div class=\"list\"><p class=\"empty\">{}</p></div>",
            escape(empty)
        )
    } else {
        String::new()
    };
    if let Some(steps) = steps {
        return stepped_document(card, head, steps, forms, &list);
    }
    let buttons = if card.actions.is_empty() {
        String::new()
    } else {
        let items: String = card
            .actions
            .iter()
            .enumerate()
            .map(|(index, action)| {
                let class = if index == 0 && card.rows.is_empty() {
                    "button"
                } else {
                    "button secondary"
                };
                action_html(action, class, None)
            })
            .collect();
        format!("<div class=\"buttons\">{items}</div>")
    };
    let tone = match card.tone {
        Tone::Success => SUCCESS_TONE,
        Tone::Waiting => "#f5b54a",
        Tone::Failure => ERROR_TONE,
    };
    let status_line = if forms {
        "<p data-submit-status role=\"status\" hidden></p>"
    } else {
        ""
    };
    let hint = card
        .hint
        .map(|h| format!("<p class=\"hint\">{}</p>", escape(h)))
        .unwrap_or_default();
    let body = format!(
        "<main class=\"stage\"><section class=\"card\">\
         <p class=\"eyebrow\"><strong>Zuse</strong><span aria-hidden=\"true\">/</span>{integration}\
         <span class=\"badge\" style=\"--tone:{tone}\">{status}</span></p>\
         <h1>{title}</h1><p class=\"description\">{description}</p>\
         {facts}{list}{buttons}{status_line}{hint}</section></main>",
        integration = escape(card.integration),
        status = escape(card.status),
        title = escape(card.title),
        description = escape(card.description),
    );
    document_with_head(
        card.title,
        CARD_CSS,
        &body,
        forms.then_some(SUBMIT_JS),
        head,
    )
}

const GITHUB_MARK: &str = "<svg viewBox=\"0 0 16 16\" aria-hidden=\"true\" focusable=\"false\"><path fill=\"currentColor\" d=\"M8 0C3.58 0 0 3.58 0 8c0 3.54 2.29 6.53 5.47 7.59.4.07.55-.17.55-.38 0-.19-.01-.82-.01-1.49-2.01.37-2.53-.49-2.69-.94-.09-.23-.48-.94-.82-1.13-.28-.15-.68-.52-.01-.53.63-.01 1.08.58 1.23.82.72 1.21 1.87.87 2.33.66.07-.52.28-.87.51-1.07-1.78-.2-3.64-.89-3.64-3.95 0-.87.31-1.59.82-2.15-.08-.2-.36-1.02.08-2.12 0 0 .67-.21 2.2.82.64-.18 1.32-.27 2-.27.68 0 1.36.09 2 .27 1.53-1.04 2.2-.82 2.2-.82.44 1.1.16 1.92.08 2.12.51.56.82 1.27.82 2.15 0 3.07-1.87 3.75-3.65 3.95.29.25.54.73.54 1.48 0 1.07-.01 1.93-.01 2.2 0 .21.15.46.55.38A8.013 8.013 0 0016 8c0-4.42-3.58-8-8-8z\"/></svg>";

const ZUSE_MARK: &str = "<svg viewBox=\"390 386 484 484\" aria-hidden=\"true\" focusable=\"false\"><path fill=\"currentColor\" transform=\"translate(0 1254) scale(0.1 -0.1)\" d=\"M5730 8469 c-88 -15 -214 -63 -292 -112 -96 -60 -175 -142 -300 -312 -57 -77 -176 -237 -264 -355 -449 -601 -700 -950 -730 -1015 -64 -136 4 -310 146 -374 65 -29 60 -30 995 24 501 28 706 38 711 32 7 -7 -35 -63 -385 -517 -147 -190 -285 -368 -307 -396 -21 -29 -100 -130 -175 -225 -296 -379 -565 -736 -588 -783 -19 -37 -25 -65 -25 -115 -1 -112 53 -197 164 -257 34 -18 73 -19 970 -19 l935 0 85 23 c163 45 337 156 434 278 23 28 98 122 167 210 69 87 247 312 395 499 148 187 340 430 426 540 87 110 204 260 261 332 58 73 115 157 127 185 34 77 38 186 11 259 -26 70 -95 142 -164 175 l-52 24 -408 0 -408 0 -37 -29 c-37 -29 -613 -452 -832 -611 -106 -77 -243 -178 -475 -350 -49 -37 -166 -123 -260 -192 -93 -68 -223 -164 -288 -212 -65 -48 -114 -79 -108 -69 34 62 1258 1240 2336 2248 268 251 580 549 598 571 10 13 30 49 45 81 23 49 27 71 27 143 0 71 -4 94 -26 141 -33 71 -87 125 -158 158 l-56 26 -1220 1 c-696 1 -1243 -2 -1275 -7z\"/></svg>";

/// A step of a multi-step flow, in the site's look: the two products side
/// by side, then one card with where the flow stands, the step and its one
/// obvious action; who is connecting sits quietly under the card.
fn stepped_document(
    card: &Card<'_>,
    head: &str,
    steps: &Steps<'_>,
    forms: bool,
    list: &str,
) -> String {
    let total = steps.labels.len();
    // Where the flow stands as small dots; the current step is a bar.
    let position = if steps.done {
        String::new()
    } else {
        let dots: String = (0..total)
            .map(|index| match index.cmp(&steps.current) {
                std::cmp::Ordering::Less => "<i class=\"on\"></i>",
                std::cmp::Ordering::Equal => "<i class=\"now\"></i>",
                std::cmp::Ordering::Greater => "<i></i>",
            })
            .collect();
        format!(
            "<p class=\"dots\" role=\"img\" aria-label=\"Step {} of {}: {}\">{dots}</p>",
            steps.current + 1,
            total,
            escape(steps.labels.get(steps.current).copied().unwrap_or_default())
        )
    };
    let mark = if card.integration.eq_ignore_ascii_case("github") {
        GITHUB_MARK
    } else {
        ""
    };
    // Between the two marks: a check once done, a spinner while only
    // waiting, otherwise a quiet link.
    let link = match card.tone {
        Tone::Success if steps.done => format!("<span class=\"join ok\">{CHECK}</span>"),
        Tone::Failure => format!("<span class=\"join bad\">{CROSS}</span>"),
        Tone::Waiting if card.rows.is_empty() && card.actions.is_empty() => {
            "<span class=\"join wait\"><i></i></span>".to_owned()
        }
        _ => "<span class=\"join\"><b></b><b></b><b></b></span>".to_owned(),
    };
    let lockup = format!(
        "<div class=\"lockup\" aria-hidden=\"true\"><span class=\"tile zuse\">{ZUSE_MARK}</span>{link}\
         <span class=\"tile\">{mark}</span></div>"
    );
    let guide = if steps.guide.is_empty() {
        String::new()
    } else {
        let items: String = steps
            .guide
            .iter()
            .map(|line| format!("<li>{}</li>", escape(line)))
            .collect();
        format!("<ol class=\"guide\">{items}</ol>")
    };
    let actions: String = card
        .actions
        .iter()
        .enumerate()
        .map(|(index, action)| {
            if index == 0 && card.rows.is_empty() {
                action_html(action, "button", None)
            } else {
                action_html(action, "link", None)
            }
        })
        .collect();
    let actions = if actions.is_empty() {
        String::new()
    } else {
        format!("<div class=\"buttons\">{actions}</div>")
    };
    let status_line = if forms {
        "<p data-submit-status role=\"status\" hidden></p>"
    } else {
        ""
    };
    let facts: Vec<String> = card
        .facts
        .iter()
        .map(|(label, value)| {
            format!(
                "<span>{} <b title=\"{value}\">{value}</b></span>",
                escape(label),
                value = clamp(value, VALUE_MAX)
            )
        })
        .collect();
    let who = if facts.is_empty() {
        String::new()
    } else {
        format!("<p class=\"who\">{}</p>", facts.join(""))
    };
    let hint = card
        .hint
        .map(|h| format!("<p class=\"note\">{}</p>", escape(h)))
        .unwrap_or_default();
    let below = if who.is_empty() && hint.is_empty() {
        String::new()
    } else {
        format!("<footer class=\"below\">{who}{hint}</footer>")
    };
    let body = format!(
        "<main class=\"stage flowpage\">{lockup}<section class=\"card flow\">\
         {position}<h1>{title}</h1><p class=\"description\">{description}</p>{guide}\
         {list}{actions}{status_line}</section>{below}</main>",
        title = escape(card.title),
        description = escape(card.description),
    );
    document_with_head(
        card.title,
        CARD_CSS,
        &body,
        forms.then_some(SUBMIT_JS),
        head,
    )
}

/// A plain Zuse notice for stray or invalid requests to a callback listener.
pub fn message(title: &str, description: &str) -> String {
    card(&Card::notice(
        "Callback",
        "Closed",
        Tone::Failure,
        title,
        description,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn untrusted_text_is_escaped_and_clamped() {
        let page = sign_in(Outcome::Failure, Some("<script>alert(1)</script>"));
        assert!(!page.contains("<script>alert"));
        assert!(page.contains("&lt;script&gt;"));
        let long = "x".repeat(500);
        let page = integration("ChatGPT", Outcome::Failure, Some(&long));
        assert!(!page.contains(&long));
        assert!(page.contains('…'));
    }

    #[test]
    fn redirecting_policy_lists_the_provider_for_form_posts() {
        let csp = content_security_policy_redirecting_to("https://slack.com");
        assert!(csp.contains("form-action 'self' https://slack.com;"));
        assert_eq!(
            csp.replace(" https://slack.com", ""),
            content_security_policy()
        );
    }

    #[test]
    fn policy_admits_exactly_the_inline_scripts() {
        let csp = content_security_policy();
        assert!(csp.contains(&script_source(MASCOT_JS)));
        assert!(csp.contains(&script_source(SUBMIT_JS)));
        assert!(csp.starts_with("default-src 'none'"));
        // The emitted script bodies must match the hashed text byte for byte.
        let page = card(&Card {
            rows: vec![Row {
                name: "team",
                meta: None,
                avatar: None,
                action: Action::Form {
                    label: "Use",
                    action: "/select",
                    fields: vec![("state", "s".into())],
                    pending: "Connecting…",
                },
            }],
            ..Card::notice("GitHub", "Choose", Tone::Waiting, "Choose", "d")
        });
        assert!(page.contains(&format!("<script>{SUBMIT_JS}</script>")));
        assert!(!page.contains(MASCOT_JS));
        assert!(page.contains("aria-label=\"Use team\""));
        let signed_in = sign_in(Outcome::Success, None);
        assert!(signed_in.contains(&format!("<script>{MASCOT_JS}</script>")));
        assert!(!signed_in.contains(SUBMIT_JS));
    }

    #[test]
    fn avatar_urls_are_validated_and_sized() {
        assert_eq!(
            avatar_src("https://avatars.githubusercontent.com/u/81?v=4").as_deref(),
            Some("https://avatars.githubusercontent.com/u/81?v=4&s=64")
        );
        assert_eq!(
            avatar_src("https://avatars.githubusercontent.com/u/81").as_deref(),
            Some("https://avatars.githubusercontent.com/u/81?s=64")
        );
        assert_eq!(
            avatar_src("https://avatars.githubusercontent.com/u/81?s=460&v=4").as_deref(),
            Some("https://avatars.githubusercontent.com/u/81?v=4&s=64")
        );
        for rejected in [
            "",
            "http://avatars.githubusercontent.com/u/81",
            "https://avatars.githubusercontent.com",
            "https://avatars.githubusercontent.com/",
            "https://avatars.githubusercontent.com.evil.test/u/81",
            "https://avatars.githubusercontent.com:8443/u/81",
            "https://user:pass@avatars.githubusercontent.com/u/81",
            "https://avatars.githubusercontent.com@evil.test/u/81",
            "https://evil.test/avatars.githubusercontent.com/u/81",
            "//avatars.githubusercontent.com/u/81",
            "javascript:alert(1)",
            "https://avatars.githubusercontent.com/u/81\"onerror=\"x",
            "https://avatars.githubusercontent.com/u/81?v=4#frag",
            "https://avatars.githubusercontent.com/u/8 1",
            "https://avatars.githubusercontent.com/u/81?a=1?b=2",
            "HTTPS://AVATARS.GITHUBUSERCONTENT.COM/u/81",
        ] {
            assert_eq!(avatar_src(rejected), None, "{rejected}");
        }
        let long = format!("https://avatars.githubusercontent.com/{}", "a".repeat(600));
        assert_eq!(avatar_src(&long), None);
    }

    #[test]
    fn receipt_renders_https_action_and_drops_non_https() {
        let with_cta = receipt(&Receipt {
            payment: Payment::Confirmed,
            status: "Subscription active",
            product: "Zuse Cloud subscription",
            amount: None,
            reference: None,
            message: "Ready.",
            hint: "Close this tab.",
            action: Some(ReceiptAction {
                label: "Book your 1-on-1 setup call",
                href: "https://cal.com/swaraj-zuse",
            }),
        });
        assert!(with_cta.contains("https://cal.com/swaraj-zuse"));
        assert!(with_cta.contains("Book your 1-on-1 setup call"));

        let bad_cta = receipt(&Receipt {
            payment: Payment::Confirmed,
            status: "Subscription active",
            product: "Zuse Cloud subscription",
            amount: None,
            reference: None,
            message: "Ready.",
            hint: "Close this tab.",
            action: Some(ReceiptAction {
                label: "Bad",
                href: "javascript:alert(1)",
            }),
        });
        assert!(!bad_cta.contains("class=\"cta-btn\""));
        assert!(!bad_cta.contains("javascript:"));
    }
}
