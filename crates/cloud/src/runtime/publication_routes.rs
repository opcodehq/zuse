use super::*;
use crate::tunnels::previews::PublicationRoute;

impl RuntimeControl {
    #[cfg(test)]
    pub(crate) fn with_preview_provider(
        mut self,
        provider: crate::tunnels::previews::PreviewProvider,
    ) -> Self {
        self.preview_provider = Some(provider);
        self
    }

    pub(crate) async fn publication_route(
        &self,
        owner: &str,
        id: &str,
    ) -> Result<PublicationRoute, ApiError> {
        self.preview_provider
            .as_ref()
            .ok_or_else(|| ApiError::unavailable("cloud_previews_disabled"))?
            .provision_publication(owner, id)
            .await
    }
    pub(crate) async fn publication_visibility_route(
        &self,
        owner: &str,
        id: &str,
        public: bool,
    ) -> Result<PublicationRoute, ApiError> {
        self.preview_provider
            .as_ref()
            .ok_or_else(|| ApiError::unavailable("cloud_previews_disabled"))?
            .set_publication_public(owner, id, public)
            .await
    }
}
