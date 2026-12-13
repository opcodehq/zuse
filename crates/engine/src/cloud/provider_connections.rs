//! Desktop only: the account API enforces content access for listing and
//! administration for writes. Never put setup fields in URLs or diagnostics.
use super::{CloudApi, CloudHttpFailure};
use anyhow::{Result, ensure};
use reqwest::Method;
use serde_json::{Value, json};
use zuse_rpc::RpcError;

pub(super) async fn request(
    api: &CloudApi,
    token: &str,
    account: &str,
    organization: Option<&str>,
    mut params: Value,
) -> Result<Value> {
    ensure!(
        !api.hosted && params.get("targetDeviceId").is_none(),
        "Manage cloud providers on the local desktop."
    );
    ensure!(
        params["expectedAccountId"].as_str() == Some(account)
            && params.get("expectedOrganizationId") == Some(&json!(organization)),
        "Your account changed. Reopen this view."
    );
    let body = params.as_object_mut().and_then(|map| map.remove("body"));
    let (method, path) = route(&params)?;
    ensure!(
        if method == Method::POST {
            body.as_ref().is_some_and(Value::is_object)
        } else {
            body.is_none()
        },
        "Invalid provider connection request."
    );
    let listing = method == Method::GET;
    api.request_unmapped(token, &path, body, organization, method)
        .await
        .map_err(|error| {
            let Some(failure) = error.downcast_ref::<CloudHttpFailure>() else {
                return error;
            };
            // Only known server codes may cross the RPC boundary.
            let code = match failure.code() {
                _ if listing && failure.status() == 404 => "cloud_provider_connections_missing",
                _ if failure.status() == 403 => "workspace_access_denied",
                Some(
                    code @ ("provider_connection_in_use"
                    | "provider_connection_limit"
                    | "provider_connection_rate_limited"
                    | "provider_connection_not_found"),
                ) => code,
                _ => "provider_connection_unavailable",
            };
            RpcError::Capability(code.to_owned()).into()
        })
}

fn route(params: &Value) -> Result<(Method, Vec<&str>)> {
    let mut path = vec!["v1", "cloud", "provider-connections"];
    let method = match (params["action"].as_str(), params.get("connectionId")) {
        (Some("list"), None) => Method::GET,
        (Some("create"), None) => Method::POST,
        (Some(action @ ("rotate" | "remove")), Some(Value::String(id))) => {
            ensure!(
                !id.is_empty()
                    && id.len() <= 128
                    && id
                        .bytes()
                        .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-')),
                "Invalid provider connection ID."
            );
            path.push(id.as_str());
            if action == "rotate" {
                path.push("rotate");
                Method::POST
            } else {
                Method::DELETE
            }
        }
        _ => anyhow::bail!("Invalid provider connection action."),
    };
    Ok((method, path))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn provider_connection_routes_are_closed() {
        for (params, method, suffix) in [
            (json!({"action":"list"}), Method::GET, ""),
            (json!({"action":"create"}), Method::POST, ""),
            (
                json!({"action":"rotate","connectionId":"pconn_1"}),
                Method::POST,
                "/pconn_1/rotate",
            ),
            (
                json!({"action":"remove","connectionId":"pconn_1"}),
                Method::DELETE,
                "/pconn_1",
            ),
        ] {
            let (verb, path) = route(&params).unwrap();
            assert_eq!(verb, method);
            assert_eq!(
                path.join("/"),
                format!("v1/cloud/provider-connections{suffix}")
            );
        }
        for invalid in [
            json!({"action":"remove"}),
            json!({"action":"read"}),
            json!({"action":"rotate","connectionId":".."}),
            json!({"action":"remove","connectionId":"a/b"}),
            json!({"action":"create","connectionId":"pconn_1"}),
        ] {
            assert!(route(&invalid).is_err());
        }
    }

    #[tokio::test]
    async fn provider_connection_request_requires_local_owner_and_post_body() {
        let api = CloudApi::new("http://127.0.0.1:1").unwrap();
        let scope = json!({"expectedAccountId":"user", "expectedOrganizationId":null});
        for (params, expected) in [
            (json!({"action":"list"}), "account changed"),
            (
                json!({"action":"list","expectedAccountId":"user","expectedOrganizationId":"other"}),
                "account changed",
            ),
            (
                json!({"action":"list","targetDeviceId":"other"}),
                "local desktop",
            ),
        ] {
            let error = request(&api, "token", "user", None, params)
                .await
                .unwrap_err();
            assert!(error.to_string().contains(expected));
        }
        for action in ["create", "list"] {
            let mut params = scope.clone();
            params["action"] = json!(action);
            if action == "list" {
                params["body"] = json!({"fields":{"api_key":"test-token"}});
            }
            let error = request(&api, "token", "user", None, params)
                .await
                .unwrap_err();
            assert_eq!(error.to_string(), "Invalid provider connection request.");
        }
    }
}
