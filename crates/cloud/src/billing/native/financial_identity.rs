//! Translate logical workspace owners to immutable Brokeboy financial identities.
//! Processor customers, wallet scopes, movements and operation keys are never copied.
use super::*;
use std::{collections::BTreeMap, ops::Deref, sync::RwLock};
#[derive(Clone)]
pub(super) struct FinancialEngine {
    inner: Billing,
    bindings: Arc<RwLock<BTreeMap<String, String>>>,
}
impl From<Billing> for FinancialEngine {
    fn from(inner: Billing) -> Self {
        Self {
            inner,
            bindings: Default::default(),
        }
    }
}
impl Deref for FinancialEngine {
    type Target = Billing;
    fn deref(&self) -> &Billing {
        &self.inner
    }
}
impl FinancialEngine {
    /// Called before acquiring a host financial fence, never from inside a held transaction.
    pub(super) async fn refresh(&self, pool: &PgPool, owner: &str) -> Result<(), ApiError> {
        let installed: bool = crate::db::schema::present(
            pool,
            "SELECT to_regclass('zuse_brokeboy_financial_bindings') IS NOT NULL",
        )
        .await?;
        let bindings: Vec<(String, String)> = if installed {
            sqlx::query_as(
                "SELECT workspace_owner,financial_owner FROM zuse_brokeboy_financial_bindings WHERE workspace_owner=$1",
            )
            .bind(owner)
            .fetch_all(pool)
            .await?
        } else {
            vec![]
        };
        let mut cache = self
            .bindings
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        cache.remove(owner);
        cache.extend(bindings);
        Ok(())
    }
    pub(super) async fn call(&self, method: &str, mut input: Value) -> Result<Value, BillingError> {
        if let Some(owner) = input["customerId"].as_str() {
            let financial = self
                .bindings
                .read()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .get(owner)
                .cloned();
            if let Some(financial) = financial {
                input["customerId"] = json!(financial);
            }
        }
        self.inner.call(method, input).await
    }
}
impl BillingControl {
    pub(in crate::billing) async fn financial_customer_owner(
        &self,
        owner: &str,
    ) -> Result<String, ApiError> {
        let installed: bool = crate::db::schema::present(
            &self.pool,
            "SELECT to_regclass('zuse_brokeboy_financial_bindings') IS NOT NULL",
        )
        .await?;
        if !installed {
            return Ok(owner.into());
        }
        Ok(sqlx::query_scalar(
            "SELECT financial_owner FROM zuse_brokeboy_financial_bindings WHERE workspace_owner=$1",
        )
        .bind(owner)
        .fetch_optional(&self.pool)
        .await?
        .unwrap_or_else(|| owner.into()))
    }
    pub(in crate::billing) async fn financial_host_owner(
        &self,
        financial: &str,
    ) -> Result<String, ApiError> {
        let installed: bool = crate::db::schema::present(
            &self.pool,
            "SELECT to_regclass('zuse_brokeboy_financial_bindings') IS NOT NULL",
        )
        .await?;
        if !installed {
            return Ok(financial.into());
        }
        Ok(sqlx::query_scalar(
            "SELECT workspace_owner FROM zuse_brokeboy_financial_bindings WHERE financial_owner=$1",
        )
        .bind(financial)
        .fetch_optional(&self.pool)
        .await?
        .unwrap_or_else(|| financial.into()))
    }
}
