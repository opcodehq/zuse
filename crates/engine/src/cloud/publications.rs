use super::*;
use zuse_protocol::methods as m;

pub(super) async fn request(
    api: &CloudApi,
    token: &str,
    organization: Option<&str>,
    method: &str,
    params: &Value,
) -> Result<Value> {
    let text = |key: &str| {
        params[key]
            .as_str()
            .filter(|v| !v.is_empty() && v.len() <= 256 && !v.chars().any(char::is_control))
            .ok_or_else(|| anyhow::anyhow!("Missing {key}"))
    };
    let mut body = params.clone();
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
    let publication = ["v1", "cloud", "publications"];
    let (path, payload, query) = match method {
        m::CLOUD_LIST_PUBLICATIONS => (
            publication.to_vec(),
            None,
            params["workspaceId"]
                .as_str()
                .map(|id| vec![("workspaceId".into(), id.into())])
                .unwrap_or_default(),
        ),
        m::CLOUD_LIST_PUBLICATION_VERSIONS => (
            vec![
                "v1",
                "cloud",
                "publications",
                text("publicationId")?,
                "versions",
            ],
            None,
            vec![],
        ),
        m::CLOUD_SET_PUBLICATION_VISIBILITY
        | m::CLOUD_UNPUBLISH_OUTPUT
        | m::CLOUD_ACTIVATE_PUBLICATION_VERSION => {
            let action = match method {
                m::CLOUD_SET_PUBLICATION_VISIBILITY => "visibility",
                m::CLOUD_UNPUBLISH_OUTPUT => "unpublish",
                _ => "activate",
            };
            if let Some(object) = body.as_object_mut() {
                object.remove("publicationId");
            }
            (
                vec![
                    "v1",
                    "cloud",
                    "publications",
                    text("publicationId")?,
                    action,
                ],
                Some(body),
                vec![],
            )
        }
        m::CLOUD_LIST_PREVIEWS => (
            vec![
                "v1",
                "cloud",
                "workspaces",
                text("workspaceId")?,
                "previews",
            ],
            None,
            vec![],
        ),
        m::CLOUD_WAKE_PREVIEW | m::CLOUD_CONFIGURE_PREVIEW | m::CLOUD_STOP_PREVIEW => {
            if let Some(object) = body.as_object_mut() {
                object.remove("workspaceId");
                object.remove("serviceId");
            }
            let action = match method {
                m::CLOUD_WAKE_PREVIEW => "wake",
                m::CLOUD_STOP_PREVIEW => "stop",
                _ => "configure",
            };
            (
                vec![
                    "v1",
                    "cloud",
                    "workspaces",
                    text("workspaceId")?,
                    "previews",
                    text("serviceId")?,
                    action,
                ],
                Some(body),
                vec![],
            )
        }
        m::CLOUD_SET_PREVIEW_ACCESS => {
            if let Some(object) = body.as_object_mut() {
                object.remove("workspaceId");
            }
            (
                vec![
                    "v1",
                    "cloud",
                    "workspaces",
                    text("workspaceId")?,
                    "previews",
                    "access",
                ],
                Some(body),
                vec![],
            )
        }
        _ => anyhow::bail!("Unknown publication operation"),
    };
    api.request_scoped(token, &path, payload, organization, &query)
        .await
}
