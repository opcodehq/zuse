use super::*;
use zuse_protocol::methods as m;

/// The cloud API path for a publication or preview method, below `v1/cloud`.
/// `{name}` segments come from that parameter, which then leaves the body;
/// methods with a body are POSTs.
pub(super) fn route(method: &str) -> Option<(&'static [&'static str], bool)> {
    Some(match method {
        m::CLOUD_LIST_PUBLICATIONS => (&["publications"], false),
        m::CLOUD_LIST_PUBLICATION_VERSIONS => {
            (&["publications", "{publicationId}", "versions"], false)
        }
        m::CLOUD_SET_PUBLICATION_VISIBILITY => {
            (&["publications", "{publicationId}", "visibility"], true)
        }
        m::CLOUD_UNPUBLISH_OUTPUT => (&["publications", "{publicationId}", "unpublish"], true),
        m::CLOUD_ACTIVATE_PUBLICATION_VERSION => {
            (&["publications", "{publicationId}", "activate"], true)
        }
        m::CLOUD_LIST_PREVIEWS => (&["workspaces", "{workspaceId}", "previews"], false),
        m::CLOUD_WAKE_PREVIEW => (
            &[
                "workspaces",
                "{workspaceId}",
                "previews",
                "{serviceId}",
                "wake",
            ],
            true,
        ),
        m::CLOUD_STOP_PREVIEW => (
            &[
                "workspaces",
                "{workspaceId}",
                "previews",
                "{serviceId}",
                "stop",
            ],
            true,
        ),
        m::CLOUD_CONFIGURE_PREVIEW => (
            &[
                "workspaces",
                "{workspaceId}",
                "previews",
                "{serviceId}",
                "configure",
            ],
            true,
        ),
        m::CLOUD_SET_PREVIEW_ACCESS => {
            (&["workspaces", "{workspaceId}", "previews", "access"], true)
        }
        _ => return None,
    })
}

pub(super) async fn request(
    api: &CloudApi,
    token: &str,
    organization: Option<&str>,
    method: &str,
    params: &Value,
) -> Result<Value> {
    let (template, has_body) =
        route(method).ok_or_else(|| anyhow::anyhow!("Unknown publication operation"))?;
    let mut body = params.clone();
    let mut path = vec!["v1", "cloud"];
    for segment in template {
        let Some(key) = segment.strip_prefix('{').and_then(|s| s.strip_suffix('}')) else {
            path.push(segment);
            continue;
        };
        path.push(
            params[key]
                .as_str()
                .filter(|v| !v.is_empty() && v.len() <= 256 && !v.chars().any(char::is_control))
                .ok_or_else(|| anyhow::anyhow!("Missing {key}"))?,
        );
        if let Some(object) = body.as_object_mut() {
            object.remove(key);
        }
    }
    if let Some(object) = body.as_object_mut() {
        for key in [
            "expectedAccountId",
            "expectedOrganizationId",
            "targetDeviceId",
            "scope",
        ] {
            object.remove(key);
        }
    }
    let query: Vec<(String, String)> = match (method, params["workspaceId"].as_str()) {
        (m::CLOUD_LIST_PUBLICATIONS, Some(id)) => vec![("workspaceId".into(), id.into())],
        _ => vec![],
    };
    api.request_scoped(token, &path, has_body.then_some(body), organization, &query)
        .await
}
