//! GitHub behind the shared interface: its existing client, unchanged.
use super::*;
use zuse_protocol::code_hosts::{CodeHostConnection, CodeHostSource};

#[async_trait]
impl CodeHost for GitHubCli {
    fn kind(&self) -> CodeHostKind {
        CodeHostKind::Github
    }
    async fn summary(&self, url: &str, refresh: bool) -> Result<serde_json::Value> {
        self.summary_request(url, refresh).await
    }
    async fn detail(
        &self,
        url: &str,
        refresh: bool,
        head: Option<&str>,
        base: Option<&str>,
    ) -> Result<serde_json::Value> {
        self.detail_request(url, false, refresh, head, base).await
    }
    async fn diff(
        &self,
        url: &str,
        refresh: bool,
        head: Option<&str>,
        base: Option<&str>,
    ) -> Result<serde_json::Value> {
        self.detail_request(url, true, refresh, head, base).await
    }
    async fn commit_diff(&self, url: &str, oid: &str, refresh: bool) -> Result<serde_json::Value> {
        self.commit_diff_request(url, oid, refresh).await
    }
    async fn watch(&self, url: &str) -> Result<Watch> {
        self.watch_detail(url).await
    }
    async fn comment(&self, url: &str, body: &str) -> Result<ChangeRequestComment> {
        self.post_comment(url, body).await
    }
    async fn update(
        &self,
        url: &str,
        update: ChangeRequestUpdate,
        head: Option<&str>,
    ) -> Result<Option<String>> {
        self.update_pull_request_at_head(url, update, head).await
    }
    async fn list_page(
        &self,
        repository: &str,
        filter: ChangeRequestFilter,
        after: Option<&str>,
        refresh: bool,
        cached: bool,
    ) -> Result<ChangeRequestPage> {
        GitHubCli::list_page(self, repository, filter, after, refresh, cached).await
    }
    async fn find_for_branch(
        &self,
        source: &CheckoutSourceContext,
    ) -> Result<Option<ChangeRequestSummary>> {
        crate::source_control::ChangeRequestProvider::find_for_branch(self, source).await
    }
    async fn create(
        &self,
        request: NewPullRequest<'_>,
    ) -> Result<std::result::Result<String, String>> {
        self.create_pull_request(request).await.map(Ok)
    }
    async fn fresh_summary(&self, url: &str) -> Result<ChangeRequestDetail> {
        serde_json::from_value(self.uncached_summary(url).await?)
            .map_err(|_| ChangeRequestError::Decode)
    }
    async fn review_threads(&self, url: &str) -> Result<Vec<ChangeRequestReviewThread>> {
        self.fetch_review_threads(url).await
    }
    async fn failure_logs(&self, detail: &ChangeRequestDetail) -> Result<String> {
        self.ci_failure_logs(detail).await
    }
    fn describe(&self, error: ChangeRequestError) -> String {
        error.to_string()
    }
}

/// GitHub's row in Settings. Its sign-in is `gh`'s or the GitHub App's.
pub(super) async fn connection(github: &GitHubCli) -> Option<CodeHostConnection> {
    let app = match github.direct_http() {
        Some(client) => client.credentials().app_sign_in().status().await.signed_in,
        None => false,
    };
    let account = github.store_account().await;
    if !app && account.is_none() && !github.project_auth_status().await.authenticated {
        return None;
    }
    Some(CodeHostConnection {
        id: "github".into(),
        kind: CodeHostKind::Github,
        name: CodeHostKind::Github.name().into(),
        address: "github.com".into(),
        account,
        source: if app {
            CodeHostSource::Token
        } else {
            CodeHostSource::Cli
        },
        tool: (!app).then(|| "gh".into()),
        error: None,
    })
}
