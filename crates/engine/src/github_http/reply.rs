//! GraphQL answers as GitHub gave them, for writes that must not happen twice:
//! a failure says whether GitHub can have received the request.
use super::*;

#[derive(Debug)]
pub(crate) struct GraphqlReply {
    pub status: u16,
    /// What a classic token is allowed to do; other sign-ins don't say.
    pub scopes: Option<String>,
    pub body: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum NoReply {
    /// GitHub did nothing.
    SignedOut,
    RateLimited,
    Offline,
    /// GitHub may have done it: the connection broke later on.
    Lost,
}

impl GitHubHttpClient {
    /// Ask once, as one account. Unlike [`Self::graphql`], this never repeats
    /// a refused request as another one: half of it may have been done. The
    /// account of `gh` goes first, because it isn't limited to repositories
    /// that installed the GitHub App.
    pub(crate) async fn graphql_reply(&self, payload: &Value) -> Result<GraphqlReply, NoReply> {
        let cred = match self.credentials.get(true).await {
            Ok(cred) => cred,
            Err(_) => self
                .credentials
                .get(false)
                .await
                .map_err(|_| NoReply::SignedOut)?,
        };
        let _slot = self.slots.acquire().await.map_err(|_| NoReply::Offline)?;
        self.quota
            .admit("github.com", "graphql", &cred.fingerprint, true)
            .await
            .map_err(|_| NoReply::RateLimited)?;
        let response = self.post_graphql(&cred, payload).await.map_err(|error| {
            if error.is_connect() {
                NoReply::Offline
            } else {
                NoReply::Lost
            }
        })?;
        let status = response.status().as_u16();
        let headers = response.headers().clone();
        let body = response.text().await.map_err(|_| NoReply::Lost)?;
        match self.denied(&cred, status, &headers, &body).await {
            Some(ChangeRequestError::RateLimited) => Err(NoReply::RateLimited),
            Some(_) => Err(NoReply::SignedOut),
            None => Ok(GraphqlReply {
                status,
                scopes: header_str(&headers, "x-oauth-scopes").map(str::to_owned),
                body,
            }),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{Router, http::StatusCode, response::IntoResponse, routing::post};
    use std::sync::atomic::{AtomicUsize, Ordering};

    async fn serve(app: Router) -> GitHubHttpClient {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        GitHubHttpClient::with_test_server(&format!("http://{address}"), "test-token")
    }

    /// What one answer turns into, and how often GitHub was asked for it.
    async fn ask(status: StatusCode, body: &'static str) -> (Result<GraphqlReply, NoReply>, usize) {
        let asked = Arc::new(AtomicUsize::new(0));
        let count = asked.clone();
        let app = Router::new().route(
            "/graphql",
            post(move || async move {
                count.fetch_add(1, Ordering::SeqCst);
                (status, [("x-oauth-scopes", "repo, gist")], body).into_response()
            }),
        );
        let reply = serve(app).await.graphql_reply(&json!({})).await;
        (reply, asked.load(Ordering::SeqCst))
    }

    #[tokio::test]
    async fn an_answer_comes_back_whole_and_is_asked_for_once() {
        let missing = r#"{"data":{"c0":{}},"errors":[{"type":"NOT_FOUND","path":["c1"]}]}"#;
        for (status, body) in [
            (StatusCode::OK, missing),
            (StatusCode::FORBIDDEN, r#"{"message":"No"}"#),
            (StatusCode::BAD_GATEWAY, "<html>"),
        ] {
            let (reply, asked) = ask(status, body).await;
            let reply = reply.unwrap();
            assert_eq!((reply.status, reply.body.as_str()), (status.as_u16(), body));
            assert_eq!(reply.scopes.as_deref(), Some("repo, gist"));
            assert_eq!(asked, 1);
        }
    }

    #[tokio::test]
    async fn a_failure_says_whether_github_can_have_done_it() {
        let (reply, _) = ask(StatusCode::UNAUTHORIZED, "{}").await;
        assert_eq!(reply.unwrap_err(), NoReply::SignedOut);
        let limited = r#"{"message":"You have exceeded a secondary rate limit"}"#;
        let (reply, _) = ask(StatusCode::FORBIDDEN, limited).await;
        assert_eq!(reply.unwrap_err(), NoReply::RateLimited);

        let nobody = GitHubHttpClient::with_test_server("http://127.0.0.1:1", "test-token");
        let reply = nobody.graphql_reply(&json!({})).await;
        assert_eq!(reply.unwrap_err(), NoReply::Offline);

        // A connection that ends once the request is in.
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut request = [0; 1024];
            tokio::io::AsyncReadExt::read(&mut stream, &mut request)
                .await
                .unwrap();
        });
        let broken = GitHubHttpClient::with_test_server(&format!("http://{address}"), "test-token");
        let reply = broken.graphql_reply(&json!({})).await;
        assert_eq!(reply.unwrap_err(), NoReply::Lost);
    }
}
