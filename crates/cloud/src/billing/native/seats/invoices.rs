//! Read all canonical invoices before declaring an account financially drained.
use super::*;
impl SeatStripe {
    pub(super) async fn all_invoices(&self, customer: &str) -> Result<Value, BillingError> {
        let rejected = || BillingError::new("workspace_invoice_reconciliation_required");
        let mut rows = BTreeMap::<String, Value>::new();
        let mut cursors = std::collections::HashSet::new();
        let mut cursor: Option<String> = None;
        for _ in 0..100 {
            let mut params = json!({"customer":customer,"limit":100});
            if let Some(cursor) = &cursor {
                params["starting_after"] = json!(cursor);
            }
            let page = self
                .request(reqwest::Method::GET, "invoices", params, "")
                .await?;
            let data = page["data"]
                .as_array()
                .filter(|data| data.len() <= 100)
                .ok_or_else(rejected)?;
            let more = page["has_more"].as_bool().ok_or_else(rejected)?;
            for raw in data {
                let id = raw["id"]
                    .as_str()
                    .filter(|id| {
                        !id.is_empty()
                            && id.len() <= 256
                            && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
                    })
                    .ok_or_else(rejected)?;
                if raw["customer"].as_str() != Some(customer)
                    || raw["livemode"] != self.key.starts_with("sk_live_")
                    || !matches!(
                        raw["status"].as_str(),
                        Some("draft" | "open" | "paid" | "void" | "uncollectible")
                    )
                    || !raw["total"].is_i64()
                    || raw["currency"].as_str().is_none()
                {
                    return Err(rejected());
                }
                let row = json!({"id":id,"status":raw["status"],"total":raw["total"],"currency":raw["currency"],"url":raw["hosted_invoice_url"]});
                if rows.get(id).is_some_and(|old| old != &row) {
                    return Err(rejected());
                }
                rows.insert(id.into(), row);
            }
            if !more {
                return Ok(
                    json!({"invoices":rows.into_values().collect::<Vec<_>>(),"hasMore":false,"stripeCustomerId":customer}),
                );
            }
            let next = data
                .last()
                .and_then(|v| v["id"].as_str())
                .ok_or_else(rejected)?
                .to_owned();
            if !cursors.insert(next.clone()) {
                return Err(rejected());
            }
            cursor = Some(next);
        }
        Err(rejected())
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use axum::{
        Json, Router,
        extract::{Query, State},
        http::HeaderMap,
        routing::get,
    };
    use std::sync::atomic::{AtomicUsize, Ordering};
    struct Proof;
    impl PaymentProvider for Proof {
        fn provider_id(&self) -> &str {
            "stripe"
        }
        fn execute(&self, c: PaymentCommand) -> BillingFuture<'_, Value> {
            Box::pin(async move {
                assert_eq!(c.customer["id"], "financial-original");
                match c.kind.as_str() {
                    "customer_refresh" => Ok(json!({"stripeCustomerId":"cus_bound"})),
                    "invoices" => Ok(json!({"invoices":[],"hasMore":true})),
                    _ => Err(bad()),
                }
            })
        }
        fn verify(
            &self,
            _: BTreeMap<String, String>,
            _: Vec<u8>,
        ) -> BillingFuture<'_, Option<ProviderEvent>> {
            Box::pin(async { Ok(None) })
        }
        fn reconcile(&self, e: ProviderEvent) -> BillingFuture<'_, ProviderEvent> {
            Box::pin(async move { Ok(e) })
        }
    }
    struct Registry;
    impl brokeboy::provider::ResourceRegistry for Registry {
        fn get_or_create(
            &self,
            _: String,
            _: brokeboy::provider::ResourceFactory,
        ) -> BillingFuture<'_, String> {
            Box::pin(async { Err(bad()) })
        }
    }
    async fn invoices(
        State(mode): State<Arc<AtomicUsize>>,
        headers: HeaderMap,
        Query(query): Query<BTreeMap<String, String>>,
    ) -> Json<Value> {
        assert_eq!(headers["authorization"], "Bearer sk_test_fixture");
        assert_eq!(query["customer"], "cus_bound");
        assert_eq!(query["limit"], "100");
        let mode = mode.load(Ordering::SeqCst);
        let next = query.contains_key("starting_after");
        if next {
            assert_eq!(query["starting_after"], "in_99");
        }
        let indices: Vec<_> = if !next || (mode == 2) {
            (0..100).collect()
        } else {
            vec![99, 100]
        };
        let rows:Vec<_>=indices.into_iter().map(|i|json!({"id":format!("in_{i}"),"customer":if next&&mode==1{"cus_another"}else{"cus_bound"},"livemode":false,"status":if next&&mode==3&&i==99{"open"}else{"paid"},"total":4000,"currency":"usd"})).collect();
        Json(json!({"data":rows,"has_more":if mode==4{Value::Null}else{json!(!next||mode==2)}}))
    }
    #[tokio::test]
    async fn invoice_pagination_verifies_customer_and_deduplicates_without_guessing() {
        let mode = Arc::new(AtomicUsize::new(0));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let fixture = mode.clone();
        let server = tokio::spawn(async move {
            axum::serve(
                listener,
                Router::new()
                    .route("/v1/invoices", get(invoices))
                    .with_state(fixture),
            )
            .await
            .unwrap()
        });
        let provider = SeatStripe {
            inner: Arc::new(Proof),
            key: Zeroizing::new("sk_test_fixture".into()),
            http: reqwest::Client::new(),
            origin,
        };
        let command = || PaymentCommand {
            id: "read-invoices".into(),
            kind: "invoices".into(),
            customer: json!({"id":"financial-original"}),
            input: json!({}),
            resources: Arc::new(Registry),
        };
        let result = provider.execute(command()).await.unwrap();
        assert_eq!(result["invoices"].as_array().unwrap().len(), 101);
        assert_eq!(result["hasMore"], false);
        assert!(
            result["invoices"]
                .as_array()
                .unwrap()
                .iter()
                .all(|v| v["status"] == "paid")
        );
        for invalid in 1..=4 {
            mode.store(invalid, Ordering::SeqCst);
            assert!(provider.execute(command()).await.is_err(), "mode {invalid}");
        }
        server.abort();
    }
}
