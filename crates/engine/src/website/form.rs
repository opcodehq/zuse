use reqwest::{Client, StatusCode, Url, header};
use sha2::{Digest, Sha256};

pub struct Field {
    pub name: String,
    pub label: String,
    pub reusable: bool,
}

pub struct Order {
    pub merchant: String,
    pub id: String,
    pub description: String,
    pub total: String,
    pub currency: String,
}

pub(super) struct Form {
    pub fields: Vec<Field>,
    pub order: Option<Order>,
    pub etag: String,
    pub digest: [u8; 32],
}

pub(super) fn display(s: &str, max: usize) -> bool {
    !s.is_empty()
        && s.trim() == s
        && s.len() <= max
        && s.bytes().all(|c| c.is_ascii_graphic() || c == b' ')
}

fn identifier(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 48
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
}

impl Order {
    fn parse(root: roxmltree::Node<'_, '_>) -> Option<Self> {
        let merchant = root.attribute("data-merchant")?;
        let description = root.attribute("data-description")?;
        let id = root.attribute("data-order")?;
        let total = root.attribute("data-total")?;
        let currency = root.attribute("data-currency")?;
        let (units, fraction) = total.split_once('.')?;
        if !display(merchant, 64)
            || !display(description, 120)
            || !identifier(id)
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
            merchant: merchant.into(),
            description: description.into(),
            id: id.into(),
            total: total.into(),
            currency: currency.into(),
        })
    }
}

impl Form {
    pub async fn fetch(client: &Client, url: &Url, kind: &str) -> Option<Self> {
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
                    .next()?,
                "text/html" | "application/xhtml+xml"
            )
        {
            return None;
        }
        let etag = response
            .headers()
            .get(header::ETAG)?
            .to_str()
            .ok()?
            .to_owned();
        if !identifier(etag.strip_prefix('"')?.strip_suffix('"')?) {
            return None;
        }
        let mut page = Vec::new();
        while let Some(chunk) = response.chunk().await.ok()? {
            if page.len() + chunk.len() > 32 * 1024 {
                return None;
            }
            page.extend_from_slice(&chunk);
        }
        let doc = roxmltree::Document::parse(std::str::from_utf8(&page).ok()?).ok()?;
        let root = doc.root_element();
        if !root.has_tag_name("form")
            || root.attribute("data-zuse")? != kind
            || !root.attribute("method")?.eq_ignore_ascii_case("post")
            || url.join(root.attribute("action")?).ok()?.as_str() != url.as_str()
            || root.attributes().any(|a| {
                !matches!(a.name(), "data-zuse" | "method" | "action")
                    && !(kind == "checkout"
                        && matches!(
                            a.name(),
                            "data-merchant"
                                | "data-order"
                                | "data-description"
                                | "data-total"
                                | "data-currency"
                        ))
            })
        {
            return None;
        }
        let order = match kind {
            "checkout" => Some(Order::parse(root)?),
            "login" | "fields" => None,
            _ => return None,
        };
        let mut fields: Vec<Field> = Vec::new();
        for node in root
            .children()
            .filter(|n| !n.is_text() || !n.text().unwrap_or_default().trim().is_empty())
        {
            if fields.len() >= 8
                || !node.has_tag_name("input")
                || node.has_children()
                || node
                    .attributes()
                    .any(|a| !matches!(a.name(), "name" | "aria-label" | "type" | "autocomplete"))
                || !matches!(
                    node.attribute("type"),
                    Some("text" | "password" | "email" | "tel")
                )
            {
                return None;
            }
            let name = node.attribute("name")?;
            if !identifier(name)
                || fields
                    .iter()
                    .any(|field| field.name.eq_ignore_ascii_case(name))
            {
                return None;
            }
            let label = match (kind, name) {
                ("login", "username") => Some("Username"),
                ("login", "current-password") => Some("Password"),
                ("checkout", "cc-number") => Some("Card number"),
                ("checkout", "cc-name") => Some("Name on card"),
                ("checkout", "cc-exp") => Some("Expiry"),
                ("checkout" | "fields", "email") => Some("Email"),
                ("checkout" | "fields", "name") => Some("Full name"),
                ("checkout" | "fields", "street-address") => Some("Street address"),
                ("checkout" | "fields", "postal-code") => Some("Postal code"),
                ("checkout" | "fields", "tel") => Some("Phone"),
                _ if name.starts_with("cc-") && (kind != "checkout" || name != "cc-csc") => {
                    return None;
                }
                _ => None,
            };
            let reusable = label.is_some() && node.attribute("autocomplete") == Some(name);
            let label = match label {
                Some(label) => label,
                None => node
                    .attribute("aria-label")
                    .filter(|label| display(label, 48))?,
            };
            fields.push(Field {
                name: name.into(),
                label: label.into(),
                reusable,
            });
        }
        if fields.is_empty()
            || (kind == "login" && !fields.iter().any(|f| f.name == "current-password"))
            || (kind == "checkout" && !fields.iter().any(|f| f.name == "cc-number"))
        {
            return None;
        }
        Some(Self {
            fields,
            order,
            etag,
            digest: Sha256::digest(&page).into(),
        })
    }
}
