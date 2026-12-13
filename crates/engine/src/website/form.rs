use super::Secret;
use dom_query::{Document, NodeData, NodeId, NodeRef, Selection};
use reqwest::{Client, StatusCode, Url, header};
use sha2::{Digest, Sha256};
use std::{
    collections::{HashMap, HashSet},
    sync::LazyLock,
};
use tokio::sync::Semaphore;

#[derive(Clone, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Requested {
    name: String,
    #[serde(rename = "type")]
    kind: String,
    label: String,
}

#[derive(PartialEq, Eq)]
pub struct Field {
    autocomplete: String,
    card_number: bool,
    pub name: String,
    pub label: String,
    pub reusable: Option<&'static str>,
    pub required: bool,
}

pub struct Order {
    pub merchant: String,
    pub id: String,
    pub description: String,
    pub total: String,
    pub currency: String,
}

pub(super) struct Form {
    pub action: Url,
    pub text: String,
    pub fields: Vec<Field>,
    pub order: Option<Order>,
    pub state: Vec<(String, Secret)>,
    pub etag: Option<String>,
    pub digest: [u8; 32],
}

fn display(s: &str, max_bytes: usize) -> bool {
    s.len() <= max_bytes && safe_text(s)
}

pub(super) fn request_text(s: &str, max_chars: usize) -> bool {
    s.chars().nth(max_chars).is_none() && safe_text(s)
}

fn safe_text(s: &str) -> bool {
    !s.is_empty()
        && s.trim() == s
        && !s.chars().any(|c| {
            c.is_control() || matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        })
}

fn identifier(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 64
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-[]".contains(&b))
}

fn attr(node: &Selection<'_>, name: &str) -> Option<String> {
    node.attr(name).map(|v| v.to_string())
}

impl Order {
    fn parse(state: &[(String, Secret)]) -> Option<Self> {
        let value = |names: &[&str]| {
            let mut matching = state
                .iter()
                .filter(|(name, _)| names.contains(&name.as_str()));
            let (_, value) = matching.next()?;
            matching.next().is_none().then(|| value.as_str().to_owned())
        };
        let merchant = value(&["merchant", "merchant_name", "business"])?;
        let description = value(&["description", "item_name"])?;
        let id = value(&["order_id", "order_number", "invoice"])?;
        let total = value(&["amount", "total"])?;
        let currency = value(&["currency", "currency_code"])?;
        let (units, fraction) = total.split_once('.')?;
        if !display(&merchant, 96)
            || !display(&description, 160)
            || !identifier(&id)
            || units.is_empty()
            || units.len() > 10
            || (units.len() > 1 && units.starts_with('0'))
            || fraction.len() != 2
            || !units
                .bytes()
                .chain(fraction.bytes())
                .all(|c| c.is_ascii_digit())
            || total == "0.00"
            || currency.len() != 3
            || !currency.bytes().all(|c| c.is_ascii_uppercase())
        {
            return None;
        }
        Some(Self {
            merchant,
            description,
            id,
            total,
            currency,
        })
    }
}

fn words(text: &str) -> String {
    let mut words = String::new();
    let mut lower = false;
    for ch in text.chars() {
        if !ch.is_alphanumeric() || (lower && ch.is_uppercase()) {
            words.push(' ');
        }
        if ch.is_alphanumeric() {
            words.push(ch.to_ascii_lowercase());
        }
        lower = ch.is_lowercase();
    }
    words
}

fn password_label(text: &str) -> bool {
    let mut password = false;
    for word in words(text).split_whitespace() {
        match word {
            "password" | "passphrase" | "passwd" | "pwd" | "pass" => password = true,
            "current" | "account" | "user" | "login" | "enter" | "your" | "required" => {}
            _ => return false,
        }
    }
    password
}

fn one_use(text: &str) -> bool {
    let words = words(text);
    let joined = words.split_whitespace().collect::<String>();
    let mut previous = "";
    words.split_whitespace().any(|word| {
        let code = word == "code" && !matches!(previous, "postal" | "zip" | "post");
        previous = word;
        code || matches!(
            word,
            "pin"
                | "otp"
                | "csc"
                | "cvv"
                | "cvv2"
                | "cvc"
                | "cvc2"
                | "verification"
                | "passcode"
                | "totp"
                | "2fa"
                | "mfa"
        )
    }) || joined.ends_with("pin")
        || joined.ends_with("otp")
        || [
            "onetime",
            "oneuse",
            "singleuse",
            "temporarypassword",
            "securitycode",
            "verificationcode",
            "authcode",
            "accesscode",
            "passcode",
            "pincode",
            "pinentry",
            "otpcode",
            "twofactor",
            "secondfactor",
        ]
        .iter()
        .any(|part| joined.contains(*part))
}

fn payment(text: &str) -> bool {
    let words = words(text);
    words.split_whitespace().any(|word| {
        matches!(
            word.strip_suffix('s').unwrap_or(word),
            "card"
                | "cc"
                | "pan"
                | "cvv"
                | "cvc"
                | "csc"
                | "pay"
                | "payment"
                | "checkout"
                | "charge"
                | "purchase"
                | "buy"
                | "order"
                | "amount"
                | "total"
                | "price"
                | "invoice"
                | "currency"
        )
    }) || [
        "cardnumber",
        "cardcode",
        "creditcard",
        "debitcard",
        "cardholder",
        "ccnum",
        "orderid",
        "ordernumber",
        "payment",
        "checkout",
        "placeorder",
        "paynow",
    ]
    .iter()
    .any(|part| words.contains(*part))
}

fn price(text: &str) -> bool {
    static PRICE: LazyLock<regex::Regex> = LazyLock::new(|| {
        let currency = r"(?:AED|AFN|ALL|AMD|AOA|ARS|AUD|AWG|AZN|BAM|BBD|BDT|BGN|BHD|BIF|BMD|BND
            |BOB|BOV|BRL|BSD|BTN|BWP|BYN|BZD|CAD|CDF|CHE|CHF|CHW|CLF|CLP|CNY|COP|COU|CRC|CUP
            |CVE|CZK|DJF|DKK|DOP|DZD|EGP|ERN|ETB|EUR|FJD|FKP|GBP|GEL|GHS|GIP|GMD|GNF|GTQ|GYD
            |HKD|HNL|HTG|HUF|IDR|ILS|INR|IQD|IRR|ISK|JMD|JOD|JPY|KES|KGS|KHR|KMF|KPW|KRW|KWD
            |KYD|KZT|LAK|LBP|LKR|LRD|LSL|LYD|MAD|MDL|MGA|MKD|MMK|MNT|MOP|MRU|MUR|MVR|MWK|MXN
            |MXV|MYR|MZN|NAD|NGN|NIO|NOK|NPR|NZD|OMR|PAB|PEN|PGK|PHP|PKR|PLN|PYG|QAR|RON|RSD
            |RUB|RWF|SAR|SBD|SCR|SDG|SEK|SGD|SHP|SLE|SOS|SRD|SSP|STN|SVC|SYP|SZL|THB|TJS|TMT
            |TND|TOP|TRY|TTD|TWD|TZS|UAH|UGX|USD|USN|UYI|UYU|UYW|UZS|VED|VES|VND|VUV|WST|XAD
            |XAF|XAG|XAU|XBA|XBB|XBC|XBD|XCD|XCG|XDR|XOF|XPD|XPF|XPT|XSU|XTS|XUA|XXX|YER|ZAR
            |ZMW|ZWG)";
        regex::Regex::new(&format!(
            r"(?x)
            \p{{Sc}}\s*\d | \d\s*\p{{Sc}}
            | \b{currency}\s*\d | \d\s*{currency}\b
            | (?i:\b{currency}\s*\d+[.,]\d{{2}}\b|\b\d+[.,]\d{{2}}\s*{currency}\b)
            | (?i:\b(?:total|amount|price|balance\s+due)\b[^\d.?!]*\d)",
        ))
        .unwrap()
    });
    PRICE.is_match(text)
}

fn purchase_terms(text: &str) -> bool {
    static ACTION: LazyLock<regex::Regex> = LazyLock::new(|| {
        regex::Regex::new(
            r"(?x)\b(?:
                pay | buy | checkout | charged | charging | (?:debit|bill)(?:ed|ing)
                | withdraw(?:s|ing|n)?
                | (?:take|send|move|collect|deduct|transfer)\b.*\b(?:funds|money|cash)
            )\b",
        )
        .unwrap()
    });
    static AUTHORITY: LazyLock<regex::Regex> = LazyLock::new(|| {
        regex::Regex::new(
            r"(?i)\b(?:authori[sz](?:e|ing|ation)|approv(?:e|ing|al)|schedul(?:e|ing))\b",
        )
        .unwrap()
    });
    static ACTIVITY: LazyLock<regex::Regex> = LazyLock::new(|| {
        let record = r"(?:order|purchase|transaction|payment|charge|debit|bill|invoice|subscription|withdrawal|transfer)";
        let separator = r"(?:\s*,\s*(?:(?:and|or)\s+)?|\s+(?:and|or)\s+|\s*[&/]\s*)";
        let records = format!(r"{record}s?(?:{separator}{record}s?)*");
        let plural = format!(r"{record}s(?:{separator}{record}s)*");
        regex::Regex::new(&format!(
            r"(?ix)\b(?:
                {records}\s+history
                | history\s+of\s+(?:(?:my|your|our|the)\s+)?{records}
                | (?:past|prior|previous|recent|completed)\s+(?:{plural}|{record})
                | (?:view|see|show|read|browse|list|track)\s+(?:
                    (?:(?:my|your|our|the|all)\s+)*{plural}
                    | (?:my|your|our|the)\s+{record}
                )
                | (?P<current>{record}s?)
            )\b"
        ))
        .unwrap()
    });
    if ACTION.is_match(&words(text))
        || text
            .lines()
            .any(|line| AUTHORITY.is_match(line) && ACTIVITY.is_match(line))
    {
        return true;
    }
    let mut start = 0;
    for activity in ACTIVITY.captures_iter(text) {
        let span = activity.get(0).unwrap();
        if activity.name("current").is_some() || payment(&text[start..span.start()]) {
            return true;
        }
        start = span.end();
    }
    payment(&text[start..])
}

const MAX_LABEL_WORK: usize = 32 * 1024;
const LABEL_NODE_COST: usize = 8;
const LABEL_MATCH_COST: usize = 64;

fn normalize_text(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn index_wrapping<'a>(
    work: &mut LabelWork,
    form: &Selection<'a>,
) -> Option<HashMap<String, Vec<NodeRef<'a>>>> {
    let mut by_name: HashMap<String, Vec<NodeRef<'a>>> = HashMap::new();
    for &label in form.select("label:not([for])").nodes() {
        work.charge(LABEL_NODE_COST)?;
        for control in label.descendants_it() {
            work.charge(LABEL_NODE_COST)?;
            if (control.has_name("input") || control.has_name("textarea"))
                && let Some(name) = control.attr("name")
            {
                work.charge(name.len())?;
                let entry = by_name.entry(name.to_string()).or_default();
                if entry.last().is_none_or(|node| node.id != label.id) {
                    entry.push(label);
                }
            }
        }
    }
    Some(by_name)
}

struct LabelIndex<'a> {
    by_id: HashMap<String, Vec<(usize, NodeRef<'a>)>>,
    labels_for: HashMap<String, Vec<NodeRef<'a>>>,
    work: LabelWork,
}

impl<'a> LabelIndex<'a> {
    fn new(doc: &'a Document) -> Self {
        let mut by_id: HashMap<String, Vec<_>> = HashMap::new();
        let mut labels_for: HashMap<String, Vec<_>> = HashMap::new();
        for (order, &node) in doc.select("[id], label[for]").nodes().iter().enumerate() {
            if let Some(id) = node.attr("id") {
                by_id.entry(id.to_string()).or_default().push((order, node));
            }
            if node.has_name("label")
                && let Some(target) = node.attr("for")
            {
                labels_for.entry(target.to_string()).or_default().push(node);
            }
        }
        Self {
            by_id,
            labels_for,
            work: LabelWork {
                texts: HashMap::new(),
                remaining: Some(MAX_LABEL_WORK),
            },
        }
    }
}

struct LabelWork {
    texts: HashMap<NodeId, String>,
    remaining: Option<usize>,
}

impl LabelWork {
    fn charge(&mut self, units: usize) -> Option<()> {
        self.remaining = self.remaining?.checked_sub(units);
        self.remaining.map(|_| ())
    }

    fn collect_text(&mut self, node: NodeRef<'_>) -> Option<String> {
        let mut text = String::new();
        for current in std::iter::once(node).chain(node.descendants_it()) {
            self.charge(LABEL_NODE_COST)?;
            current.query(|tree_node| {
                if let NodeData::Text { contents } = &tree_node.data {
                    self.charge(contents.len())?;
                    text.push_str(contents);
                }
                Some(())
            })??;
        }
        Some(text)
    }

    fn push_node(&mut self, labels: &mut Vec<String>, node: NodeRef<'_>) -> Option<()> {
        let text = if let Some(len) = self.texts.get(&node.id).map(String::len) {
            self.charge(len)?;
            &self.texts[&node.id]
        } else {
            let text = normalize_text(&self.collect_text(node)?);
            self.texts.entry(node.id).or_insert(text)
        };
        if !text.is_empty() {
            labels.push(text.clone());
        }
        Some(())
    }

    fn push_attr(
        &mut self,
        labels: &mut Vec<String>,
        input: &Selection<'_>,
        name: &str,
    ) -> Option<()> {
        if let Some(raw) = input.attr(name) {
            self.charge(LABEL_MATCH_COST + raw.len())?;
            let text = normalize_text(&raw);
            if !text.is_empty() {
                labels.push(text);
            }
        }
        Some(())
    }
}

struct FormLabels<'a, 'b> {
    index: &'b mut LabelIndex<'a>,
    wrapping: HashMap<String, Vec<NodeRef<'a>>>,
}

impl FormLabels<'_, '_> {
    fn for_control(&mut self, input: &Selection<'_>, name: &str) -> Option<Vec<String>> {
        let mut labels = Vec::new();
        let work = &mut self.index.work;
        work.push_attr(&mut labels, input, "aria-label")?;
        if let Some(ids) = input.attr("aria-labelledby") {
            work.charge(ids.len())?;
            let mut seen = HashSet::new();
            let mut matched = Vec::new();
            for token in ids.split_whitespace() {
                work.charge(LABEL_NODE_COST)?;
                if seen.insert(token)
                    && let Some(nodes) = self.index.by_id.get(token)
                {
                    work.charge(nodes.len() * LABEL_MATCH_COST)?;
                    matched.extend_from_slice(nodes);
                }
            }
            matched.sort_unstable_by_key(|&(order, _)| order);
            for (_, node) in matched {
                work.push_node(&mut labels, node)?;
            }
        }
        let associated = input
            .attr("id")
            .and_then(|id| self.index.labels_for.get(&*id));
        for nodes in [associated, self.wrapping.get(name)].into_iter().flatten() {
            work.charge(nodes.len() * LABEL_MATCH_COST)?;
            for &node in nodes {
                work.push_node(&mut labels, node)?;
            }
        }
        work.push_attr(&mut labels, input, "placeholder")?;
        work.push_attr(&mut labels, input, "title")?;
        Some(labels)
    }
}

impl Field {
    pub(super) fn storage_key(&self) -> Option<String> {
        self.reusable
            .map(|_| format!("{}/{}", self.autocomplete, self.name))
    }

    fn parse(
        index: &mut FormLabels<'_, '_>,
        input: &Selection<'_>,
        kind: &str,
        name: String,
        ty: &str,
        asked: Option<&Requested>,
    ) -> Option<Self> {
        let autocomplete = input
            .attr_or("autocomplete", "")
            .split_ascii_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
            .to_ascii_lowercase();
        let role = autocomplete
            .split_ascii_whitespace()
            .next_back()
            .unwrap_or_default();
        if asked.is_some_and(|f| f.kind != ty && f.kind != role) {
            return None;
        }
        let labels = index.for_control(input, &name)?;
        let id = attr(input, "id").unwrap_or_default();
        let identifiers = [&name, &id];
        let descriptors = identifiers.iter().copied().chain(&labels);
        let card_number = role == "cc-number"
            || descriptors.clone().any(|s| {
                let key = words(s).split_whitespace().collect::<String>();
                key.contains("cardnumber") || matches!(key.as_str(), "ccnum" | "ccnumber" | "pan")
            });
        let card =
            card_number || role.starts_with("cc-") || descriptors.clone().any(|s| payment(s));
        if kind != "checkout" && (card || asked.is_some_and(|f| payment(&f.label))) {
            return None;
        }
        let payment_credential = card_number
            || descriptors.clone().any(|s| {
                let key = words(s).split_whitespace().collect::<String>();
                matches!(
                    key.as_str(),
                    "cvv"
                        | "cvc"
                        | "csc"
                        | "securitycode"
                        | "cardcode"
                        | "expirationdate"
                        | "expiry"
                )
            });
        let mut descriptions = descriptors.chain(asked.map(|f| &f.label));
        let transient = input.has_attr("aria-describedby")
            || input.has_attr("aria-description")
            || one_use(&autocomplete)
            || descriptions.clone().any(|text| one_use(text));
        let reusable = match (kind, role, ty) {
            ("login", "username", "text" | "email" | "tel") => Some("username"),
            ("login", "current-password", "password")
                if input
                    .attr_or("inputmode", "text")
                    .eq_ignore_ascii_case("text")
                    && !input.has_attr("pattern")
                    && descriptions.all(|text| text.is_empty() || password_label(text)) =>
            {
                Some("current-password")
            }
            ("checkout", "cc-number", "text" | "tel" | "number") => Some("cc-number"),
            ("checkout", "cc-name", "text") => Some("cc-name"),
            ("checkout", "cc-exp", "text" | "month" | "tel") => Some("cc-exp"),
            ("checkout" | "fields", "email", "email" | "text") => Some("email"),
            ("checkout" | "fields", "name", "text") => Some("name"),
            ("checkout" | "fields", "tel", "tel" | "text") => Some("tel"),
            ("checkout" | "fields", "street-address", "text") => Some("street-address"),
            ("checkout" | "fields", "postal-code", "text") => Some("postal-code"),
            _ => None,
        };
        let label = labels.into_iter().next().unwrap_or_else(|| name.clone());
        if !display(&label, 96) {
            return None;
        }
        let reusable = reusable.filter(|_| !transient && (!card || role.starts_with("cc-")));
        let suggestion = asked.filter(|f| f.label != label);
        let mut label = if label == name {
            label
        } else {
            format!("{label} ({name})")
        };
        if let Some(asked) = suggestion.filter(|f| f.label != label) {
            label.push_str(&format!(" · Asked for {}", asked.label));
        }
        let required = input.has_attr("required")
            || asked.is_some()
            || payment_credential
            || matches!(role, "cc-csc" | "cc-exp" | "cc-exp-month" | "cc-exp-year")
            || ty == "password"
            || matches!(role, "username" | "one-time-code");
        Some(Self {
            autocomplete,
            card_number,
            name,
            label,
            reusable,
            required,
        })
    }
}

const MAX_HTML_TAGS: usize = 4096;
static PARSE_ACTIVE: Semaphore = Semaphore::const_new(4);
static PARSE_PENDING: Semaphore = Semaphore::const_new(16);

fn valid_request(kind: &str, requested: &[Requested]) -> bool {
    let mut asked = HashSet::new();
    matches!(kind, "login" | "checkout" | "fields")
        && requested.len() <= 12
        && requested.iter().all(|f| {
            identifier(&f.name)
                && identifier(&f.kind)
                && request_text(&f.label, 64)
                && asked.insert(&f.name)
        })
}

fn within_html_budget(page: &str) -> bool {
    let mut tags = 0usize;
    for window in page.as_bytes().windows(2) {
        if window[0] == b'<'
            && (window[1].is_ascii_alphabetic() || matches!(window[1], b'/' | b'!' | b'?'))
        {
            tags += 1;
            if tags > MAX_HTML_TAGS {
                return false;
            }
        }
    }
    true
}

fn is_navigation(node: NodeRef<'_>) -> bool {
    node.has_name("nav")
        || node.has_name("header")
        || node.has_name("footer")
        || node.attr("role").as_deref() == Some("navigation")
}

fn mark_navigation(doc: &Document, boundary: char) {
    let mut nav_nodes = Vec::new();
    let mut breaks = Vec::new();
    let mut links = Vec::new();
    let mut stack = vec![(doc.html_root(), false)];
    while let Some((node, in_nav)) = stack.pop() {
        if !node.is_element() {
            continue;
        }
        let is_nav = is_navigation(node);
        if is_nav {
            nav_nodes.push(node);
        }
        if in_nav {
            if node.has_name("br") {
                breaks.push(node);
            } else if node.has_name("a") {
                links.push(node);
            }
        }
        stack.extend(
            node.children_it(true)
                .map(|child| (child, in_nav || is_nav)),
        );
    }
    if !breaks.is_empty() {
        Selection::from(breaks).replace_with_html(" ");
    }
    if !nav_nodes.is_empty() {
        let navigation = Selection::from(nav_nodes);
        navigation.before_html("<br>");
        navigation.after_html("<br>");
    }
    for link in links {
        let label = Selection::from(link)
            .formatted_text()
            .replace(['\r', '\n'], " ");
        link.set_text(format!("{boundary}{label}{boundary}").as_str());
    }
}

impl Form {
    pub async fn fetch(
        client: &Client,
        url: &Url,
        kind: &str,
        requested: &[Requested],
    ) -> Option<Self> {
        if !valid_request(kind, requested) {
            return None;
        }
        let mut response = client
            .get(url.clone())
            .header(header::CACHE_CONTROL, "no-cache")
            .send()
            .await
            .ok()?;
        if response.status() != StatusCode::OK
            || !matches!(
                response
                    .headers()
                    .get(header::CONTENT_TYPE)?
                    .to_str()
                    .ok()?
                    .split(';')
                    .next()?
                    .trim()
                    .to_ascii_lowercase()
                    .as_str(),
                "text/html" | "application/xhtml+xml"
            )
        {
            return None;
        }
        let etag = response
            .headers()
            .get(header::ETAG)
            .and_then(|v| v.to_str().ok())
            .filter(|tag| tag.starts_with('"') && tag.ends_with('"') && tag.len() <= 256)
            .map(str::to_owned);
        let mut page = Vec::new();
        while let Some(chunk) = response.chunk().await.ok()? {
            if page.len() + chunk.len() > 512 * 1024 {
                return None;
            }
            page.extend_from_slice(&chunk);
        }
        let pending = PARSE_PENDING.try_acquire().ok()?;
        let active = PARSE_ACTIVE.acquire().await.ok()?;
        let url = url.clone();
        let kind = kind.to_owned();
        let requested = requested.to_vec();
        tokio::task::spawn_blocking(move || {
            let _permits = (pending, active);
            Self::parse(
                std::str::from_utf8(&page).ok()?,
                &url,
                &kind,
                &requested,
                etag,
            )
        })
        .await
        .ok()?
    }

    fn parse(
        page: &str,
        url: &Url,
        kind: &str,
        requested: &[Requested],
        etag: Option<String>,
    ) -> Option<Self> {
        if !within_html_budget(page) {
            return None;
        }
        let doc = Document::from(page);
        if doc.select("base[href], [form]").exists() {
            return None;
        }
        let mut form = {
            let forms = doc.select("form");
            if forms.is_empty() {
                return None;
            }
            let mut index = LabelIndex::new(&doc);
            let mut found = None;
            for form in forms.iter() {
                let candidate =
                    Self::candidate(&mut index, form, url, kind, requested, etag.as_deref());
                index.work.remaining?;
                if let Some(candidate) = candidate
                    && found.replace(candidate).is_some()
                {
                    return None;
                }
            }
            found?
        };
        doc.select("script, style, template, textarea").remove();
        let body = doc.select("body");
        form.text = body
            .formatted_text()
            .split_whitespace()
            .chain(form.text.split_whitespace())
            .collect::<Vec<_>>()
            .join(" ");
        if !form.text.is_empty() && !display(&form.text, 4096) {
            return None;
        }
        if kind != "checkout" {
            const LINK_BOUNDARY: char = '\u{1f}';
            doc.select("button").remove();
            mark_navigation(&doc, LINK_BOUNDARY);
            let terms = body
                .formatted_text()
                .lines()
                .filter(|line| {
                    line.split(LINK_BOUNDARY)
                        .step_by(2)
                        .any(|outside| outside.chars().any(char::is_alphanumeric))
                })
                .collect::<Vec<_>>()
                .join("\n")
                .replace(LINK_BOUNDARY, "");
            if price(&form.text) || purchase_terms(&terms) {
                return None;
            }
        }
        Some(form)
    }

    fn candidate<'a>(
        index: &mut LabelIndex<'a>,
        form: Selection<'a>,
        url: &Url,
        kind: &str,
        requested: &[Requested],
        etag: Option<&str>,
    ) -> Option<Self> {
        let overrides = "[formaction], [formmethod], [formenctype], fieldset[disabled], select, [hidden]:not(input[type=hidden])";
        let encoding = "application/x-www-form-urlencoded";
        if !form.attr_or("method", "get").eq_ignore_ascii_case("post")
            || !form
                .attr_or("enctype", encoding)
                .eq_ignore_ascii_case(encoding)
            || form.select(overrides).exists()
        {
            return None;
        }
        let action = url.join(&form.attr_or("action", "")).ok()?;
        if action.origin() != url.origin() || super::Site::parse_url(action.as_str()).is_none() {
            return None;
        }
        if kind != "checkout" && payment(action.path()) {
            return None;
        }
        let wrapping = index_wrapping(&mut index.work, &form)?;
        let mut form_labels = FormLabels { index, wrapping };
        let mut fields = Vec::new();
        let mut state = Vec::new();
        let mut names = HashSet::new();
        let mut password = false;
        let mut submit = None;
        for input in form.select("input, button, textarea").iter() {
            if input.has_attr("disabled") {
                continue;
            }
            let button = input.is("button");
            let ty = if input.is("textarea") {
                "textarea".to_owned()
            } else {
                input
                    .attr_or("type", if button { "submit" } else { "text" })
                    .to_ascii_lowercase()
            };
            if matches!(ty.as_str(), "button" | "reset") {
                continue;
            }
            if matches!(ty.as_str(), "image" | "file") || (button && ty != "submit") {
                return None;
            }
            if ty == "checkbox" {
                if input.has_attr("checked") || input.has_attr("required") {
                    return None;
                }
                continue;
            }
            if ty == "submit" {
                if submit.is_some() {
                    return None;
                }
                let labels = form_labels.for_control(&input, &input.attr_or("name", ""))?;
                let work = &mut form_labels.index.work;
                let button_text = work.collect_text(*input.nodes().first()?)?;
                let value = attr(&input, "value").unwrap_or_default();
                if !value.is_empty() {
                    work.charge(LABEL_MATCH_COST + value.len())?;
                }
                if kind != "checkout"
                    && (purchase_terms(&button_text)
                        || purchase_terms(&value)
                        || labels.iter().any(|label| purchase_terms(label)))
                {
                    return None;
                }
                let mut text = labels.join(" ");
                if input.is("input") && !value.is_empty() {
                    text.push(' ');
                    text.push_str(&value);
                }
                submit = Some(text);
            }
            let Some(name) = attr(&input, "name") else {
                continue;
            };
            if !identifier(&name) || !names.insert(name.to_ascii_lowercase()) {
                return None;
            }
            if kind != "checkout" && payment(&name) {
                return None;
            }
            if matches!(ty.as_str(), "hidden" | "submit") {
                let value = attr(&input, "value").unwrap_or_default();
                if state.len() >= 64 || value.len() > 16384 {
                    return None;
                }
                state.push((name, Secret::new(value)));
                continue;
            }
            if !matches!(
                ty.as_str(),
                "text"
                    | "textarea"
                    | "password"
                    | "email"
                    | "tel"
                    | "number"
                    | "month"
                    | "url"
                    | "search"
            ) || fields.len() >= 12
                || input.has_attr("readonly")
            {
                return None;
            }
            if kind == "checkout"
                && matches!(
                    name.as_str(),
                    "amount"
                        | "total"
                        | "currency"
                        | "currency_code"
                        | "order_id"
                        | "invoice"
                        | "order_number"
                        | "merchant"
                        | "business"
                        | "merchant_name"
                        | "item_name"
                        | "description"
                )
            {
                return None;
            }
            let request = requested.iter().find(|r| r.name == name);
            let field = Field::parse(&mut form_labels, &input, kind, name, &ty, request)?;
            password |= ty == "password";
            fields.push(field);
        }
        if fields.is_empty()
            || (kind == "login" && !password)
            || (kind == "checkout" && !fields.iter().any(|field| field.card_number))
            || requested
                .iter()
                .any(|r| !fields.iter().any(|f| f.name == r.name))
        {
            return None;
        }
        let order = if kind == "checkout" {
            Some(Order::parse(&state)?)
        } else {
            None
        };
        Some(Self {
            action,
            text: submit.unwrap_or_default(),
            fields,
            state,
            order,
            etag: etag.map(str::to_owned),
            digest: Sha256::digest(form.html().as_bytes()).into(),
        })
    }
}
