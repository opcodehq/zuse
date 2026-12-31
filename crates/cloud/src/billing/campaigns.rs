//! Which campaign link brought an account that paid.
//!
//! The website keeps the campaign labels of the last tagged link in a cookie
//! for `zuse.sh` (`apps/marketing/src/analytics/campaign.ts`). Checkout returns
//! to this API in that same browser, whichever app started it, with a ticket
//! that names the account. That is the one place the two meet.
use super::*;
use crate::store::Store;
use axum::http::{HeaderMap, header};
use zuse_protocol::cloud_billing::plans;

const COOKIE: &str = "zuse_campaign";
const MAX_AGE_MS: i64 = 90 * 86_400_000;
const LABEL_MAX: usize = 64;
const TABLE: &str = "SELECT to_regclass('zuse_rust_signup_campaigns') IS NOT NULL";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Campaign {
    source: String,
    medium: Option<String>,
    campaign: Option<String>,
    content: Option<String>,
    clicked_at: i64,
}
impl Campaign {
    /// The campaign in the browser's cookie. Anyone can write that cookie, so
    /// only short plain labels and a believable time are taken from it.
    pub fn from_headers(headers: &HeaderMap, now: i64) -> Option<Self> {
        if ["dnt", "sec-gpc"]
            .iter()
            .any(|name| headers.get(*name).is_some_and(|value| value == "1"))
        {
            return None;
        }
        let cookie = headers
            .get_all(header::COOKIE)
            .iter()
            .filter_map(|value| value.to_str().ok())
            .flat_map(|value| value.split(';'))
            .find_map(|part| {
                let (name, value) = part.trim().split_once('=')?;
                (name == COOKIE).then_some(value)
            })?;
        let field = |name: &str| {
            cookie
                .split('&')
                .find_map(|part| part.split_once('=').filter(|(key, _)| *key == name))
                .map(|(_, value)| value)
        };
        let label = |name: &str| {
            field(name)
                .filter(|value| {
                    !value.is_empty()
                        && value.len() <= LABEL_MAX
                        && value.bytes().all(|b| {
                            b.is_ascii_lowercase() || b.is_ascii_digit() || b"._-".contains(&b)
                        })
                })
                .map(str::to_owned)
        };
        let clicked_at = field("at")?.parse::<i64>().ok()?;
        // A visitor's clock may run a little ahead of ours.
        if clicked_at > now + 86_400_000 || now.saturating_sub(clicked_at) > MAX_AGE_MS {
            return None;
        }
        Some(Self {
            source: label("source")?,
            medium: label("medium"),
            campaign: label("campaign"),
            content: label("content"),
            clicked_at,
        })
    }
}
impl BillingControl {
    /// Marks the account's first payment for a plan, once.
    pub(super) async fn campaign_plan_paid(&self, owner: &str, now: i64) -> Result<(), ApiError> {
        if crate::db::schema::present(&self.pool, TABLE).await? {
            sqlx::query("UPDATE zuse_rust_signup_campaigns SET first_paid_at=$2 WHERE account_id=$1 AND first_paid_at IS NULL")
                .bind(owner)
                .bind(now)
                .execute(&self.pool)
                .await?;
        }
        Ok(())
    }
}
impl Store {
    /// Keeps the campaign for the account a paid checkout belongs to. The
    /// first one stays: later purchases by the same account came from it too.
    pub async fn record_campaign(
        &self,
        ticket: &str,
        receipt: &CheckoutSummary,
        campaign: &Campaign,
        now: i64,
    ) -> Result<(), ApiError> {
        let Some(billing) = self.billing.as_ref() else {
            return Ok(());
        };
        let Some(claims) = billing.receipt_claims(ticket, now) else {
            return Ok(());
        };
        let (Some(owner), Some(offer)) = (claims["sub"].as_str(), claims["offerId"].as_str())
        else {
            return Ok(());
        };
        if !matches!(receipt.status.as_str(), "active" | "paid")
            || !crate::db::schema::present(&billing.pool, TABLE).await?
        {
            return Ok(());
        }
        // A plan bought outright is paid already, and its payment event may
        // have come before this page. The first week is only the $1.
        let paid = (offer != plans::CLOUD_TRIAL_OFFER && receipt.amount_cents > 0).then_some(now);
        let mut tx = billing.pool.begin().await?;
        crate::account_deletion::lock_active_account(&mut tx, owner).await?;
        sqlx::query("INSERT INTO zuse_rust_signup_campaigns(checkout_id,account_id,offer_id,source,medium,campaign,content,clicked_at,subscribed_at,first_paid_at) SELECT $1,$2,$3,$4,$5,$6,$7,$8,$9,$10 WHERE NOT EXISTS(SELECT 1 FROM zuse_rust_signup_campaigns WHERE account_id=$2) ON CONFLICT DO NOTHING")
            .bind(&receipt.checkout_id)
            .bind(owner)
            .bind(offer)
            .bind(&campaign.source)
            .bind(&campaign.medium)
            .bind(&campaign.campaign)
            .bind(&campaign.content)
            .bind(campaign.clicked_at)
            .bind(now)
            .bind(paid)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const NOW: i64 = 1_800_000_000_000;
    fn read(cookie: &str) -> Option<Campaign> {
        let mut headers = HeaderMap::new();
        headers.insert(header::COOKIE, cookie.parse().unwrap());
        Campaign::from_headers(&headers, NOW)
    }
    /// The cookie is written by anyone's browser and stored beside billing.
    #[test]
    fn a_campaign_cookie_yields_only_plain_recent_labels() {
        // As the website writes it.
        let found = read(&format!(
            "a=1; zuse_campaign=source=google&medium=cpc&campaign=cloud-launch&at={NOW}; b=2"
        ))
        .unwrap();
        assert_eq!(
            (found.source.as_str(), found.medium.as_deref()),
            ("google", Some("cpc"))
        );
        assert_eq!(found.campaign.as_deref(), Some("cloud-launch"));
        assert_eq!(found.content, None);
        // An address or markup in a label is dropped, not stored.
        let odd = read(&format!(
            "zuse_campaign=source=news&medium=me@example.com&campaign=<b>&content={}&at={NOW}",
            "x".repeat(65)
        ))
        .unwrap();
        assert_eq!((odd.medium, odd.campaign, odd.content), (None, None, None));
        for refused in [
            "zuse_campaign=".to_owned(),
            "zuse_campaign=source=google".to_owned(),
            format!("zuse_campaign=medium=cpc&at={NOW}"),
            format!("zuse_campaign=source=google&at={}", NOW - MAX_AGE_MS - 1),
            format!("zuse_campaign=source=google&at={}", i64::MIN),
            format!("zuse_campaign=source=google&at={}", i64::MAX),
        ] {
            assert_eq!(read(&refused), None, "{refused}");
        }
    }
}
