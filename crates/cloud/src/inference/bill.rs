//! What the provider billed us for one request. A reply cut in the middle has no
//! last event to say what it used; its bill does, moments after the cut.
use super::*;

/// How long to wait before each reading. The bill is there after 0.3 to 3 s.
const WAITS_MS: [u64; 6] = [300, 700, 1_000, 1_000, 2_000, 3_000];
const TIMEOUT: Duration = Duration::from_secs(3);

/// `https://host/v1/responses` -> `https://host/v1/requests/{id}`.
fn url(endpoint: &str, id: &str) -> Option<String> {
    let base = ["/responses", "/chat/completions"]
        .iter()
        .find_map(|path| endpoint.strip_suffix(path))?;
    let plain = !id.is_empty() && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-');
    plain.then(|| format!("{base}/requests/{id}"))
}
/// The bill as the provider words it: a decimal number of dollars.
pub(super) fn usage(bill: &Value) -> Option<Usage> {
    let dollars = bill["cost"]
        .as_f64()
        .filter(|cost| (0.0..1_000.0).contains(cost))?;
    if bill["currency"] != "usd" {
        return None;
    }
    Some(Usage {
        input_tokens: bill["input_tokens"].as_u64()?,
        output_tokens: bill["output_tokens"].as_u64()?,
        // Rounded up like every charge, except for what a decimal number loses
        // as a binary one.
        charge_micros: (dollars * 1e6 - 1e-6).ceil() as i64,
    })
}
pub(super) async fn read(
    http: &reqwest::Client,
    upstream: &Upstream<'_>,
    id: &str,
) -> Option<Usage> {
    let url = url(upstream.endpoint, id)?;
    for wait in WAITS_MS {
        tokio::time::sleep(Duration::from_millis(wait)).await;
        let request = http.get(&url).bearer_auth(upstream.bearer.as_str());
        let Ok(response) = request.timeout(TIMEOUT).send().await else {
            continue;
        };
        if !response.status().is_success() {
            continue;
        }
        if let Some(usage) = response.json().await.ok().as_ref().and_then(usage) {
            return Some(usage);
        }
    }
    tracing::warn!(request = %id, "A stopped reply has no bill");
    None
}
