//! Dedicated Stripe seat items under the existing durable Brokeboy operation.
//! Base quantity remains one, so member counts never multiply wallet grants.
use super::*;
use brokeboy::{
    provider::{PaymentCommand, ProviderEvent},
    storage::BillingFuture,
};
use std::collections::BTreeMap;
use zeroize::Zeroizing;
mod invoices;
pub(super) struct SeatStripe {
    inner: Arc<dyn PaymentProvider>,
    key: Zeroizing<String>,
    http: reqwest::Client,
    origin: String,
}
fn bad() -> BillingError {
    BillingError::new("workspace_seat_reconciliation_required")
}
fn field<'a>(v: &'a Value, k: &str) -> Result<&'a str, BillingError> {
    v[k].as_str().filter(|s| !s.is_empty()).ok_or_else(bad)
}
fn form(prefix: &str, value: &Value, output: &mut Vec<(String, String)>) {
    match value {
        Value::Object(map) => {
            for (k, v) in map {
                form(
                    &if prefix.is_empty() {
                        k.clone()
                    } else {
                        format!("{prefix}[{k}]")
                    },
                    v,
                    output,
                )
            }
        }
        Value::Array(items) => {
            for (i, v) in items.iter().enumerate() {
                form(&format!("{prefix}[{i}]"), v, output)
            }
        }
        Value::Null => {}
        Value::String(s) => output.push((prefix.into(), s.clone())),
        _ => output.push((prefix.into(), value.to_string())),
    }
}
fn line_price(item: &Value) -> Option<&str> {
    item["price"]
        .as_str()
        .or_else(|| item["price"]["id"].as_str())
}
fn base_line<'a>(
    sub: &'a Value,
    seat: &str,
    plan_base: Option<&str>,
) -> Result<&'a Value, BillingError> {
    let items = sub["items"]["data"].as_array().ok_or_else(bad)?;
    if let Some(base) = sub["metadata"]["zuse_base_price_id"].as_str().or(plan_base) {
        if let Some(item) = items.iter().find(|i| line_price(i) == Some(base)) {
            return Ok(item);
        }
    }
    let nonseat: Vec<_> = items
        .iter()
        .filter(|i| line_price(i) != Some(seat))
        .collect();
    if nonseat.len() != 1 {
        return Err(bad());
    }
    Ok(nonseat[0])
}
fn paid_quantity(sub: &Value, price: &str) -> Result<u32, BillingError> {
    let items = sub["items"]["data"].as_array().ok_or_else(bad)?;
    let count = items
        .iter()
        .filter(|i| line_price(i) == Some(price))
        .collect::<Vec<_>>();
    if count.len() > 1 {
        return Err(bad());
    }
    let quantity = count
        .first()
        .map(|i| i["quantity"].as_u64().ok_or_else(bad))
        .transpose()?
        .unwrap_or(0);
    let old_paid_pending = sub["pending_update"].is_object()
        && sub["status"] == "active"
        && base_line(sub, price, None)
            .ok()
            .and_then(|i| i["current_period_end"].as_i64())
            .is_some_and(|end| end > chrono::Utc::now().timestamp());
    let paid = (sub["pending_update"].is_null()
        && sub["latest_invoice"]["status"] == "paid"
        && sub["status"] == "active")
        || old_paid_pending;
    if !paid {
        return Ok(0);
    }
    u32::try_from(quantity).map_err(|_| bad())
}
impl SeatStripe {
    pub(super) fn wrap(
        inner: Arc<dyn PaymentProvider>,
        key: String,
    ) -> Result<Arc<dyn PaymentProvider>, ApiError> {
        #[cfg(not(feature = "local-acceptance"))]
        let origin = "https://api.stripe.com".into();
        #[cfg(feature = "local-acceptance")]
        let origin = crate::local_acceptance::directory_origin()
            .map_err(|_| ApiError::unavailable("billing_provider_unavailable"))?
            .origin()
            .ascii_serialization();
        Ok(Arc::new(Self {
            inner,
            key: Zeroizing::new(key),
            origin,
            http: reqwest::Client::builder()
                .timeout(std::time::Duration::from_secs(15))
                .redirect(reqwest::redirect::Policy::none())
                .build()
                .map_err(|_| ApiError::unavailable("billing_provider_unavailable"))?,
        }))
    }
    async fn request(
        &self,
        method: reqwest::Method,
        path: &str,
        payload: Value,
        key: &str,
    ) -> Result<Value, BillingError> {
        if !path
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || c == b'/' || c == b'_')
        {
            return Err(bad());
        }
        let mut params = vec![];
        form("", &payload, &mut params);
        let mut call = self
            .http
            .request(method.clone(), format!("{}/v1/{path}", self.origin))
            .bearer_auth(self.key.as_str());
        if method == reqwest::Method::GET {
            call = call.query(&params);
        } else {
            call = call.header("Idempotency-Key", key).form(&params);
        }
        call.send()
            .await
            .map_err(|_| bad())?
            .error_for_status()
            .map_err(|_| bad())?
            .json()
            .await
            .map_err(|_| bad())
    }
    async fn subscription(&self, id: &str, customer: &str) -> Result<Value, BillingError> {
        let sub = self
            .request(
                reqwest::Method::GET,
                &format!("subscriptions/{id}"),
                json!({"expand":["latest_invoice"]}),
                "",
            )
            .await?;
        if sub["customer"] != customer || sub["livemode"] != self.key.starts_with("sk_live_") {
            return Err(bad());
        }
        Ok(sub)
    }
    async fn seat_price(
        &self,
        price: &str,
        micros: i64,
        interval: &Value,
    ) -> Result<(), BillingError> {
        let p = self
            .request(
                reqwest::Method::GET,
                &format!("prices/{price}"),
                json!({}),
                "",
            )
            .await?;
        let price_micros = p["unit_amount"]
            .as_i64()
            .and_then(|n| n.checked_mul(10000))
            .or_else(|| {
                let cents = p["unit_amount_decimal"]
                    .as_str()?
                    .parse::<brokeboy::core::decimal::Decimal>()
                    .ok()?
                    .scaled();
                if cents % 100 != 0 {
                    return None;
                }
                i64::try_from(cents / 100).ok()
            });
        if p["active"] != true
            || p["livemode"] != self.key.starts_with("sk_live_")
            || p["currency"] != "usd"
            || price_micros != Some(micros)
            || p["recurring"]["interval"] != *interval
            || p["recurring"]["usage_type"] != "licensed"
        {
            return Err(bad());
        }
        Ok(())
    }
    async fn probe(&self, c: &PaymentCommand) -> Result<String, BillingError> {
        let result = self
            .inner
            .execute(PaymentCommand {
                id: format!("{}:customer-proof", c.id),
                kind: "customer_refresh".into(),
                customer: c.customer.clone(),
                input: json!({"subscriptions":[],"provider":"stripe"}),
                resources: c.resources.clone(),
            })
            .await?;
        Ok(field(&result, "stripeCustomerId")?.into())
    }
    async fn enrich(&self, mut event: ProviderEvent) -> Result<ProviderEvent, BillingError> {
        if let Some(id) = event.data["subscription"]["id"].as_str() {
            // Pinned reconciliation intentionally drops providerCustomerId from
            // normalized subscription events. Re-read the verified subscription
            // and bind seat metadata to the original financial customer instead.
            let sub = self
                .request(
                    reqwest::Method::GET,
                    &format!("subscriptions/{id}"),
                    json!({"expand":["latest_invoice"]}),
                    "",
                )
                .await?;
            if sub["livemode"] != self.key.starts_with("sk_live_") {
                return Err(bad());
            }
            if let Some(price) = sub["metadata"]["zuse_seat_price_id"].as_str() {
                if sub["metadata"]["brokeboy_customer"] != event.customer_id {
                    return Err(bad());
                }
                if base_line(&sub, price, None)?["quantity"] != 1 {
                    return Err(bad());
                }

                // The pinned Stripe parser takes the first licensed line's quantity.
                // Stripe ordering is not an authority: force the separately verified
                // base quantity even when the seat item is returned first.
                event.data["subscription"]["quantity"] = json!("1");
                event.data["subscription"]["workspaceSeatQuantity"] =
                    json!(paid_quantity(&sub, price)?);
            }
        }
        Ok(event)
    }
    async fn execute_seats(&self, c: PaymentCommand) -> Result<Value, BillingError> {
        let seats = &c.input["workspaceSeats"];
        let seat = field(seats, "priceId")?;
        let quantity = seats["quantity"]
            .as_u64()
            .filter(|n| *n <= u64::from(u32::MAX))
            .ok_or_else(bad)?;
        let plan = c
            .input
            .get("plan")
            .or_else(|| {
                c.input["phases"]
                    .as_array()
                    .and_then(|p| p.first())
                    .and_then(|p| p.get("plan"))
            })
            .ok_or_else(bad)?;
        let base = field(plan, "stripePriceId")?;
        let customer = self.probe(&c).await?;
        let base_micros = field(plan, "amount")?
            .parse::<brokeboy::core::decimal::Decimal>()?
            .scaled();
        self.seat_price(
            base,
            i64::try_from(base_micros).map_err(|_| bad())?,
            &plan["interval"],
        )
        .await?;
        self.seat_price(
            seat,
            seats["unitPriceMicros"].as_i64().ok_or_else(bad)?,
            &plan["interval"],
        )
        .await?;
        let mut metadata = json!({"brokeboy_customer":c.customer["id"],"brokeboy_environment":if self.key.starts_with("sk_live_"){"live"}else{"test"},"brokeboy_plan":plan["id"],"brokeboy_version":plan["version"],"zuse_seat_price_id":seat,"zuse_base_price_id":base});
        if c.kind == "checkout" {
            if quantity == 0 {
                return Err(bad());
            }
            metadata["brokeboy_purchase"] = json!(c.id);
            metadata["brokeboy_quantity"] = json!("1");
            let payload = json!({"mode":"subscription","customer":customer,"success_url":c.input["successUrl"],"cancel_url":c.input["cancelUrl"],"line_items":[{"price":base,"quantity":1},{"price":seat,"quantity":quantity}],"metadata":metadata,"subscription_data":{"metadata":metadata},"automatic_tax":{"enabled":c.input["automaticTax"].as_bool().unwrap_or(true)},"billing_address_collection":"required","customer_update":{"address":"auto","name":"auto"}});
            let value = self
                .request(reqwest::Method::POST, "checkout/sessions", payload, &c.id)
                .await?;
            return Ok(json!({"id":value["id"],"url":value["url"],"stripeCustomerId":customer}));
        }
        let id = field(&c.input, "subscriptionId")?;
        let sub = self.subscription(id, &customer).await?;
        let items = sub["items"]["data"].as_array().ok_or_else(bad)?;
        let base_item = base_line(&sub, seat, Some(base))?;
        if base_item["quantity"] != 1 {
            return Err(bad());
        }
        // A short shared quote window lets the membership confirmation compare
        // exactly the same proration as its preceding preview. At renewal the
        // current period start supersedes the previous window's anchor.
        let proration_date = c.input["prorationDate"]
            .as_i64()
            .unwrap_or_else(|| chrono::Utc::now().timestamp())
            .max(
                base_item["current_period_start"]
                    .as_i64()
                    .or_else(|| sub["current_period_start"].as_i64())
                    .unwrap_or(0),
            );
        let mut change = vec![json!({"id":base_item["id"],"price":base,"quantity":1})];
        if let Some(item) = items.iter().find(|i| line_price(i) == Some(seat)) {
            change.push(if quantity == 0 {
                json!({"id":item["id"],"deleted":true})
            } else {
                json!({"id":item["id"],"price":seat,"quantity":quantity})
            });
        } else if quantity > 0 {
            change.push(json!({"price":seat,"quantity":quantity}));
        }
        for item in items {
            if item["id"] != base_item["id"] && line_price(item) != Some(seat) {
                if line_price(item) != sub["metadata"]["zuse_seat_price_id"].as_str() {
                    return Err(bad());
                }
                change.push(json!({"id":item["id"],"deleted":true}));
            }
        }
        if c.kind == "preview" {
            let invoice=self.request(reqwest::Method::POST,"invoices/create_preview",json!({"customer":customer,"subscription":id,"subscription_details":{"items":change,"proration_behavior":"always_invoice","proration_date":proration_date}}),&c.id).await?;
            return Ok(
                json!({"amountDue":invoice["amount_due"],"currency":invoice["currency"],"paidSeatQuantity":paid_quantity(&sub,seat)?,"stripeCustomerId":customer,"prorationDate":proration_date}),
            );
        }
        if c.kind == "subscription_update" {
            if c.input["workspaceSeats"]["syncScheduleOnly"] == true {
                if u64::from(paid_quantity(&sub, seat)?) < quantity {
                    return Err(bad());
                }
                let Some(schedule_id) = sub["schedule"].as_str() else {
                    return Ok(
                        json!({"id":id,"status":sub["status"],"paidSeatQuantity":paid_quantity(&sub,seat)?,"stripeCustomerId":customer}),
                    );
                };
                let schedule = self
                    .request(
                        reqwest::Method::GET,
                        &format!("subscription_schedules/{schedule_id}"),
                        json!({}),
                        "",
                    )
                    .await?;
                let mut phases = Vec::new();
                for phase in schedule["phases"].as_array().ok_or_else(bad)? {
                    if phase["end_date"]
                        .as_i64()
                        .is_some_and(|end| end <= chrono::Utc::now().timestamp())
                    {
                        continue;
                    }
                    let phase_seat = phase["metadata"]["zuse_seat_price_id"]
                        .as_str()
                        .ok_or_else(bad)?;
                    let mut lines = Vec::new();
                    let mut found = false;
                    for item in phase["items"].as_array().ok_or_else(bad)? {
                        let price = line_price(item).ok_or_else(bad)?;
                        if price == phase_seat {
                            found = true;
                            if quantity > 0 {
                                lines.push(json!({"price":price,"quantity":quantity}));
                            }
                        } else {
                            lines.push(json!({"price":price,"quantity":item["quantity"]}));
                        }
                    }
                    if !found && quantity > 0 {
                        lines.push(json!({"price":phase_seat,"quantity":quantity}));
                    }
                    phases.push(json!({"start_date":phase["start_date"],"end_date":phase["end_date"],"items":lines,"metadata":phase["metadata"]}));
                }
                if phases.is_empty() {
                    return Err(bad());
                }
                // The preceding durable subscription update already invoiced
                // the exact preview date. Synchronizing renewal phases must
                // never trigger another current-period proration.
                self.request(
                    reqwest::Method::POST,
                    &format!("subscription_schedules/{schedule_id}"),
                    json!({"phases":phases,"end_behavior":"release","proration_behavior":"none"}),
                    &c.id,
                )
                .await?;
                let updated = self.subscription(id, &customer).await?;
                return Ok(
                    json!({"id":id,"status":updated["status"],"paidSeatQuantity":paid_quantity(&updated,seat)?,"stripeCustomerId":customer}),
                );
            }
            self.request(reqwest::Method::POST,&format!("subscriptions/{id}"),json!({"items":change,"metadata":metadata,"proration_behavior":"always_invoice","proration_date":proration_date,"payment_behavior":"pending_if_incomplete"}),&c.id).await?;
            let updated = self.subscription(id, &customer).await?;
            return Ok(
                json!({"id":id,"status":updated["status"],"paidSeatQuantity":paid_quantity(&updated,seat)?,"stripeCustomerId":customer}),
            );
        }
        if c.kind == "subscription_schedule" {
            let schedule = if let Some(id) = sub["schedule"].as_str() {
                self.request(
                    reqwest::Method::GET,
                    &format!("subscription_schedules/{id}"),
                    json!({}),
                    "",
                )
                .await?
            } else {
                self.request(
                    reqwest::Method::POST,
                    "subscription_schedules",
                    json!({"from_subscription":id}),
                    &format!("{}:create", c.id),
                )
                .await?
            };
            let current_items: Vec<_> = items
                .iter()
                .map(|i| json!({"price":line_price(i),"quantity":i["quantity"]}))
                .collect();
            let phases = json!([{"start_date":schedule["current_phase"]["start_date"],"end_date":schedule["current_phase"]["end_date"],"items":current_items,"metadata":sub["metadata"]},{"items":[{"price":base,"quantity":1},{"price":seat,"quantity":quantity}],"duration":{"interval":plan["interval"],"interval_count":1},"metadata":metadata}]);
            let saved = self
                .request(
                    reqwest::Method::POST,
                    &format!("subscription_schedules/{}", field(&schedule, "id")?),
                    json!({"phases":phases,"end_behavior":"release"}),
                    &c.id,
                )
                .await?;
            return Ok(json!({"id":saved["id"],"stripeCustomerId":customer}));
        }
        Err(bad())
    }
}
impl PaymentProvider for SeatStripe {
    fn provider_id(&self) -> &str {
        self.inner.provider_id()
    }
    fn supports_customer_refresh(&self, p: &str) -> bool {
        self.inner.supports_customer_refresh(p)
    }
    fn close(&self) -> BillingFuture<'_, ()> {
        self.inner.close()
    }
    fn verify_resource(&self, k: String, id: String) -> BillingFuture<'_, ()> {
        self.inner.verify_resource(k, id)
    }
    fn verify(
        &self,
        h: BTreeMap<String, String>,
        b: Vec<u8>,
    ) -> BillingFuture<'_, Option<ProviderEvent>> {
        self.inner.verify(h, b)
    }
    fn reconcile(&self, e: ProviderEvent) -> BillingFuture<'_, ProviderEvent> {
        Box::pin(async move {
            let e = self.inner.reconcile(e).await?;
            self.enrich(e).await
        })
    }
    fn execute(&self, c: PaymentCommand) -> BillingFuture<'_, Value> {
        Box::pin(async move {
            if !c.input["workspaceSeats"].is_null() {
                return self.execute_seats(c).await;
            }
            let invoice_customer = if c.kind == "invoices" {
                Some(self.probe(&c).await?)
            } else {
                None
            };
            let mut result = self.inner.execute(c).await?;
            if result["hasMore"] == true {
                if let Some(customer) = invoice_customer {
                    return self.all_invoices(&customer).await;
                }
            }

            if let Some(events) = result["providerEvents"].as_array_mut() {
                for raw in events {
                    let event = serde_json::from_value(raw.clone()).map_err(|_| bad())?;
                    *raw = serde_json::to_value(self.enrich(event).await?).map_err(|_| bad())?;
                }
            }
            Ok(result)
        })
    }
}
#[cfg(test)]
mod loopback_tests;
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn dedicated_seat_quantity_requires_paid_canonical_invoice() {
        let mut sub = json!({"status":"active","pending_update":null,"latest_invoice":{"status":"paid"},"items":{"data":[{"price":{"id":"base"},"quantity":1},{"price":{"id":"seats"},"quantity":7}]}});
        assert_eq!(paid_quantity(&sub, "seats").unwrap(), 7);
        sub["pending_update"] = json!({"expires_at":1});
        assert_eq!(paid_quantity(&sub, "seats").unwrap(), 0);
        assert_eq!(sub["items"]["data"][0]["quantity"], 1);
    }
}
