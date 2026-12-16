//! What a computer's guest runtime can do, as admission judges it.
//!
//! ```text
//! runtime started (bootstrap receipt) ─▶ what it advertised (or attested after an update)
//! not started yet (new, restored,     ─▶ what the runtime its base image boots
//!  recreated machine: no receipt)         advertises (`bootstrap_capabilities` of
//!                                         the base manifest's runtime release)
//! neither known                       ─▶ nothing: judged as an old runtime
//! ```
//! A machine that has not started its runtime runs a call or message admitted
//! now on its base's runtime, so that runtime is the one to judge: a new
//! computer must not be told it "needs an update" in the seconds before its
//! first bootstrap (staging 2026-12-16: every new cloud Zapper's first call).
use super::*;

/// One computer's runtime capabilities: the one place the server decides
/// what a computer's runtime can do. Every feature that needs the runtime
/// asks [`Self::has`] for a capability the runtime advertised, never a
/// version number; a runtime without it gets the older behaviour, hidden or
/// explained, never a failed request (`internal-docs/version-skew.md`).
pub(crate) struct RuntimeCapabilities(Vec<String>);

impl RuntimeCapabilities {
    pub(crate) fn has(&self, capability: &str) -> bool {
        self.0.iter().any(|name| name == capability)
    }

    /// What the started runtime advertised at its last bootstrap, or in its
    /// last committed runtime update attestation (which replaces the stored
    /// set); nothing before its first bootstrap. For calls a running runtime
    /// makes and work only a started runtime does: a sleeping computer is
    /// judged by this record. Admission of a call or message, which may run
    /// on a runtime that has not started yet, uses [`Self::of`].
    ///
    /// Only the bootstrap receipt counts: it is replaced on every bootstrap,
    /// while a storage enrollment can outlive a replaced guest.
    pub(crate) fn recorded(row: &Value) -> Self {
        Self(started(row).unwrap_or_default())
    }

    /// [`Self::recorded`] once the runtime has started; `None` before its
    /// first bootstrap.
    pub(crate) fn started(row: &Value) -> Option<Self> {
        started(row).map(Self)
    }

    /// The started runtime's record when there is one, else the base
    /// runtime's advertised set. Reads the database only for a computer
    /// whose runtime has not started.
    pub(crate) async fn of(conn: &mut sqlx::PgConnection, row: &Value) -> Result<Self, ApiError> {
        if let Some(started) = started(row) {
            return Ok(Self(started));
        }
        Ok(Self(base_runtime(conn, row).await?))
    }
}

/// What the started runtime advertised, or `None` before its first
/// bootstrap on this machine. A receipt without a list is an old runtime.
fn started(row: &Value) -> Option<Vec<String>> {
    let receipt = &row["request_config"]["runtimeBootstrapReceipt"];
    receipt.is_object().then(|| names(&receipt["capabilities"]))
}

fn names(value: &Value) -> Vec<String> {
    value
        .as_array()
        .map(|caps| {
            caps.iter()
                .filter_map(|cap| cap.as_str().map(str::to_owned))
                .collect()
        })
        .unwrap_or_default()
}

/// The runtime release the computer's managed base boots (its candidate
/// while it is one), as creation chose it. Unknown base or release: none.
async fn base_runtime(conn: &mut sqlx::PgConnection, row: &Value) -> Result<Vec<String>, ApiError> {
    let release = row["managed_release_id"]
        .as_str()
        .or_else(|| row["request_config"]["managedReleaseId"].as_str());
    let (Some(provider), Some(release)) = (row["provider"].as_str(), release) else {
        return Ok(vec![]);
    };
    if !RuntimeControl::base_runtime_schema(&mut *conn).await? {
        return Ok(vec![]);
    }
    let capabilities: Option<Value> = sqlx::query_scalar(
        "SELECT COALESCE(r.bootstrap_capabilities,'[]'::jsonb) FROM cloud_managed_bases b JOIN zuse_rust_runtime_releases r ON r.sha256=(CASE WHEN $3 THEN b.candidate_manifest ELSE b.runtime_manifest END)#>>'{manifest,commandAdmission,runtimeSha256}' WHERE b.provider=$1 AND b.release_id=$2",
    )
    .bind(provider)
    .bind(release)
    .bind(row["request_config"]["managedCandidateSha256"].is_string())
    .fetch_optional(&mut *conn)
    .await?;
    Ok(capabilities.as_ref().map(names).unwrap_or_default())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_started_runtime_is_judged_by_its_receipt_alone() {
        let row = json!({"request_config":{"runtimeBootstrapReceipt":{"capabilities":["a"]}}});
        assert_eq!(started(&row), Some(vec!["a".to_owned()]));
        // A receipt with no list is an old runtime, never "not started".
        let old = json!({"request_config":{"runtimeBootstrapReceipt":{"generation":1}}});
        assert_eq!(started(&old), Some(vec![]));
        assert_eq!(started(&json!({"request_config":{}})), None);
    }

    /// A newer server asking what an older runtime can do gets "not this",
    /// never an error: the feature then degrades (no live catalog, no
    /// additive fields), and a runtime that never started has nothing on
    /// record for calls only a started runtime makes.
    #[test]
    fn an_older_runtime_lacks_newer_capabilities_without_failing() {
        let old =
            json!({"request_config":{"runtimeBootstrapReceipt":{"capabilities":["rust-rpc-v1"]}}});
        let recorded = RuntimeCapabilities::recorded(&old);
        assert!(recorded.has("rust-rpc-v1"));
        for newer in [
            zuse_protocol::cloud_catalog::LIVE_CATALOG_CAPABILITY,
            zuse_protocol::skew::ADDITIVE_WIRE_CAPABILITY,
        ] {
            assert!(!recorded.has(newer), "{newer}");
        }
        let malformed = json!({"request_config":{"runtimeBootstrapReceipt":{"capabilities":[1,null,"rust-rpc-v1"]}}});
        assert!(RuntimeCapabilities::recorded(&malformed).has("rust-rpc-v1"));
        let never_started = json!({"request_config":{}});
        assert!(!RuntimeCapabilities::recorded(&never_started).has("rust-rpc-v1"));
    }
}
