//! Every host against a local server that answers in the shapes its public API
//! documentation shows. Nothing here reaches a real host.
use std::sync::{Arc, Mutex};

use axum::extract::{Request, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use serde_json::{Value, json};
use zuse_protocol::ChangeRequestMergeMethod as Method;
use zuse_protocol::code_hosts::{CodeHostKind, CodeHostSource, ConnectCodeHost};
use zuse_protocol::{ChangeRequestFilter, ChangeRequestUpdate};

use super::address::{Remote, Site, recognize};
use super::connections::{Connections, Tools};
use super::*;
use crate::source_control::BranchHeadContext;

const HEAD: &str = "6104942438c14ec7bd21c6cd5bd995272b3faff6";
const BASE: &str = "ae1d9fb46aa2b07ee9836d49862ec4e2c46fbbba";
const TOKEN: &str = "good-token-1234";

#[derive(Clone)]
struct Route {
    method: String,
    path: String,
    query: String,
    status: u16,
    headers: Vec<(String, String)>,
    body: String,
}

#[derive(Default)]
struct FakeState {
    routes: Vec<Route>,
    /// `METHOD /path?query`, and the body.
    seen: Vec<(String, Value)>,
    refused: bool,
}

/// One host. A request without the token gets 401, an unknown one 404.
#[derive(Clone)]
struct Fake {
    url: String,
    state: Arc<Mutex<FakeState>>,
}

impl Fake {
    async fn start() -> Self {
        let state = Arc::new(Mutex::new(FakeState::default()));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let app = axum::Router::new()
            .fallback(answer)
            .with_state(state.clone());
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        Self { url, state }
    }

    /// `path` may end in `?…`, which the request's query then has to contain.
    /// A later answer replaces an earlier one.
    fn on(&self, method: &str, path: &str, body: impl Into<Value>) {
        self.reply(method, path, 200, &[], &text(body.into()));
    }

    fn reply(&self, method: &str, path: &str, status: u16, headers: &[(&str, &str)], body: &str) {
        let (path, query) = path.split_once('?').unwrap_or((path, ""));
        self.state.lock().unwrap().routes.insert(
            0,
            Route {
                method: method.into(),
                path: path.into(),
                query: query.into(),
                status,
                headers: headers
                    .iter()
                    .map(|(a, b)| ((*a).into(), (*b).into()))
                    .collect(),
                body: body.into(),
            },
        );
    }

    fn refuse_token(&self) {
        self.state.lock().unwrap().refused = true;
    }

    fn seen(&self, start: &str) -> Vec<(String, Value)> {
        let state = self.state.lock().unwrap();
        state
            .seen
            .iter()
            .filter(|(line, _)| line.starts_with(start))
            .cloned()
            .collect()
    }

    fn sent(&self, start: &str) -> Value {
        let seen = self.seen(start);
        assert_eq!(seen.len(), 1, "{start} was sent {} times", seen.len());
        seen[0].1.clone()
    }
}

fn text(value: Value) -> String {
    match value {
        Value::String(text) => text,
        value => value.to_string(),
    }
}

async fn answer(State(state): State<Arc<Mutex<FakeState>>>, request: Request) -> Response {
    let method = request.method().to_string();
    let path = request.uri().path().to_owned();
    let query = request.uri().query().unwrap_or_default().to_owned();
    let auth = request
        .headers()
        .get("authorization")
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default()
        .to_owned();
    let body = axum::body::to_bytes(request.into_body(), 1 << 20)
        .await
        .unwrap();
    let mut state = state.lock().unwrap();
    let line = if query.is_empty() {
        format!("{method} {path}")
    } else {
        format!("{method} {path}?{query}")
    };
    state
        .seen
        .push((line, serde_json::from_slice(&body).unwrap_or_default()));
    use base64::Engine as _;
    let basic = |user: &str| {
        let pair = format!("{user}:{TOKEN}");
        format!(
            "Basic {}",
            base64::engine::general_purpose::STANDARD.encode(pair)
        )
    };
    let accepted = [
        format!("Bearer {TOKEN}"),
        format!("token {TOKEN}"),
        basic(""),
        basic("ana@acme.dev"),
    ];
    if state.refused || !accepted.contains(&auth) {
        let body = json!({ "message": format!("401 Unauthorized {TOKEN}") }).to_string();
        return (StatusCode::UNAUTHORIZED, body).into_response();
    }
    let found = state
        .routes
        .iter()
        .find(|r| r.method == method && r.path == path && query.contains(&r.query));
    let Some(route) = found else {
        return (StatusCode::NOT_FOUND, r#"{"message":"404 Not Found"}"#).into_response();
    };
    let mut response = (
        StatusCode::from_u16(route.status).unwrap(),
        route.body.clone(),
    )
        .into_response();
    for (name, value) in &route.headers {
        response.headers_mut().append(
            axum::http::HeaderName::from_bytes(name.as_bytes()).unwrap(),
            value.parse().unwrap(),
        );
    }
    response
}

struct Rig {
    dir: tempfile::TempDir,
    fake: Fake,
    hosts: CodeHosts,
}

fn no_tools() -> Tools {
    Tools {
        glab: "/nonexistent/glab".into(),
        az: "/nonexistent/az".into(),
        fj: "/nonexistent/fj".into(),
        fj_keys: Vec::new(),
    }
}

impl Rig {
    async fn new() -> Self {
        Self::with(no_tools()).await
    }

    async fn with(tools: Tools) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let fake = Fake::start().await;
        let hosts = CodeHosts::open(Connections::for_tests(
            dir.path(),
            &format!("{}/2.0", fake.url),
            tools,
        ));
        Self { dir, fake, hosts }
    }

    async fn connect(&self, kind: CodeHostKind, token: &str) -> std::result::Result<(), String> {
        let address = match kind {
            CodeHostKind::Azure => format!("{}/acme", self.fake.url),
            _ => self.fake.url.clone(),
        };
        self.hosts
            .connect(ConnectCodeHost {
                kind,
                address,
                username: if kind == CodeHostKind::Bitbucket {
                    "ana@acme.dev".into()
                } else {
                    String::new()
                },
                token: token.into(),
            })
            .await
    }

    async fn host(&self, url: &str) -> Hosted {
        self.hosts.hosted_url(url).await.unwrap()
    }

    fn source(&self, remote: &str, branch: &str) -> CheckoutSourceContext {
        CheckoutSourceContext {
            checkout_root: self.dir.path().to_owned(),
            branch: BranchHeadContext {
                local_branch: branch.into(),
                upstream_ref: None,
                remote_name: Some("origin".into()),
                remote_url: Some(remote.into()),
                host: None,
                repository: None,
                owner: None,
                head_branch: branch.into(),
                head_selectors: Vec::new(),
            },
            default_branch: Some("main".into()),
        }
    }
}

fn detail(value: Value) -> ChangeRequestDetail {
    serde_json::from_value(value).unwrap()
}

fn new_request<'a>(head_repository: &'a str, draft: bool) -> NewPullRequest<'a> {
    NewPullRequest {
        head_repository,
        head_branch: "ana/checkout",
        head_sha: HEAD,
        title: "Speed up checkout",
        body: "Caches the cart.",
        base: "",
        base_repository: None,
        draft,
    }
}

fn found(remote: &str) -> Option<(CodeHostKind, String, String)> {
    let remote = Remote::parse(remote)?;
    let (kind, site) = recognize(&remote)?;
    Some((kind, site.web().to_owned(), site.repository(kind, &remote)?))
}

#[test]
fn a_remote_names_its_host_and_repository() {
    use CodeHostKind::{Azure, Bitbucket, Gitea, Gitlab};
    for (remote, kind, site, repository) in [
        (
            "git@gitlab.com:acme/shop/web.git",
            Gitlab,
            "https://gitlab.com",
            "acme/shop/web",
        ),
        (
            "ssh://git@altssh.gitlab.com:443/acme/web.git",
            Gitlab,
            "https://gitlab.com",
            "acme/web",
        ),
        (
            "https://gitlab.acme.dev:8443/a/b.git",
            Gitlab,
            "https://gitlab.acme.dev:8443",
            "a/b",
        ),
        (
            "ssh://git@gitlab.acme.dev:2222/a/b",
            Gitlab,
            "https://gitlab.acme.dev",
            "a/b",
        ),
        (
            "https://ana@bitbucket.org/acme/web.git",
            Bitbucket,
            "https://bitbucket.org",
            "acme/web",
        ),
        (
            "git@codeberg.org:acme/web.git",
            Gitea,
            "https://codeberg.org",
            "acme/web",
        ),
        (
            "git@forgejo.acme.dev:acme/web.git",
            Gitea,
            "https://forgejo.acme.dev",
            "acme/web",
        ),
        (
            "https://acme@dev.azure.com/acme/My%20Shop/_git/web",
            Azure,
            "https://dev.azure.com/acme",
            "My%20Shop/web",
        ),
        (
            "https://dev.azure.com/acme/_git/web",
            Azure,
            "https://dev.azure.com/acme",
            "web/web",
        ),
        (
            "git@ssh.dev.azure.com:v3/acme/Shop/web",
            Azure,
            "https://dev.azure.com/acme",
            "Shop/web",
        ),
        (
            "https://acme.visualstudio.com/DefaultCollection/Shop/_git/web",
            Azure,
            "https://dev.azure.com/acme",
            "Shop/web",
        ),
        (
            "acme@vs-ssh.visualstudio.com:v3/acme/Shop/web",
            Azure,
            "https://dev.azure.com/acme",
            "Shop/web",
        ),
        (
            "https://tfs.acme.dev/tfs/Main/Shop/_git/web.git",
            Azure,
            "https://tfs.acme.dev/tfs/Main",
            "Shop/web.git",
        ),
    ] {
        assert_eq!(
            found(remote),
            Some((kind, site.into(), repository.into())),
            "{remote}"
        );
    }
    for remote in [
        "git@git.acme.dev:a/b.git",
        "https://notgitlab.com/a/b",
        "https://bitbucket.org.evil.dev/a/b",
        "https://gitlab.com/only",
        "https://gitlab.com/a/../b/-x",
        "/home/ana/web",
        "file:///home/ana/web",
    ] {
        assert_eq!(found(remote), None, "{remote}");
    }
}

#[test]
fn a_link_has_one_form() {
    for (link, one) in [
        (
            "https://gitlab.com/acme/shop/web/-/merge_requests/7?tab=x#note_1",
            "https://gitlab.com/acme/shop/web/-/merge_requests/7",
        ),
        (
            "https://acme.visualstudio.com/Shop/_git/web/pullrequest/9?_a=files",
            "https://dev.azure.com/acme/Shop/_git/web/pullrequest/9",
        ),
        (
            "https://dev.azure.com/acme/_git/web/pullrequest/9",
            "https://dev.azure.com/acme/web/_git/web/pullrequest/9",
        ),
    ] {
        assert_eq!(validated_url(link).unwrap(), one);
    }
    for link in [
        "https://ana:secret@gitlab.com/a/b/-/merge_requests/7",
        "https://gitlab.com/a/b/-/merge_requests/0",
        "https://gitlab.com/a/b/-/merge_requests/7/diffs/../../x",
        "ftp://gitlab.com/a/b/-/merge_requests/7",
        "https://bitbucket.org/a%2Fb/c/pull-requests/1",
    ] {
        assert!(validated_url(link).is_err(), "{link}");
    }
}

#[test]
fn a_token_is_only_sent_in_the_clear_to_a_private_address() {
    for address in [
        "http://gitlab.acme.dev",
        "http://8.8.8.8",
        "ftp://x.dev",
        "https://a:b@x.dev",
    ] {
        assert!(Site::parse(address).is_err(), "{address}");
    }
    for address in [
        "gitlab.acme.dev",
        "http://localhost:3000",
        "http://192.168.1.4/git",
    ] {
        assert!(Site::parse(address).is_ok(), "{address}");
    }
    for (typed, address) in [
        ("acme", "dev.azure.com/acme"),
        ("https://dev.azure.com/acme/", "dev.azure.com/acme"),
        ("acme.visualstudio.com", "dev.azure.com/acme"),
        ("https://tfs.acme.dev/tfs/Main", "tfs.acme.dev/tfs/Main"),
    ] {
        assert_eq!(Site::parse_azure(typed).unwrap().address(), address);
    }
    assert!(Site::parse_azure("dev.azure.com").is_err());
}

#[tokio::test]
async fn a_token_is_checked_then_kept_in_a_private_file() {
    let rig = Rig::new().await;
    rig.fake
        .on("GET", "/api/v4/user", json!({ "id": 1, "username": "ana" }));

    let error = rig
        .connect(CodeHostKind::Gitlab, "wrong-token")
        .await
        .unwrap_err();
    assert!(
        error.starts_with("GitLab didn't accept this token."),
        "{error}"
    );
    assert!(!error.contains("token-") && !error.contains("wrong-token"));
    let file = rig.dir.path().join("code-hosts.json");
    assert!(!file.exists());

    rig.connect(CodeHostKind::Gitlab, TOKEN).await.unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&file).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
    }
    let github = GitHubCli::new();
    let rows = rig.hosts.inner.connections.list(&rig.hosts).await;
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].account.as_deref(), Some("ana"));
    assert_eq!(rows[0].source, CodeHostSource::Token);
    assert!(!serde_json::to_string(&rows).unwrap().contains(TOKEN));

    // A token revoked later shows on its row, without its text.
    rig.fake.refuse_token();
    let rows = rig.hosts.inner.connections.list(&rig.hosts).await;
    let error = rows[0].error.as_deref().unwrap();
    assert!(error.contains("connect again"), "{error}");
    assert!(!error.contains(TOKEN));

    let before = rig.hosts.scope();
    rig.hosts.disconnect(&rows[0].id).unwrap();
    assert_ne!(rig.hosts.scope(), before);
    assert!(!std::fs::read_to_string(&file).unwrap().contains(TOKEN));
    let url = format!("{}/acme/web/-/merge_requests/7", rig.fake.url);
    let error = rig.hosts.for_url(&github, &url).await.err().unwrap();
    assert!(error.to_string().starts_with("GitLab isn't connected."));
}

#[tokio::test]
async fn an_address_with_no_such_server_says_so() {
    let rig = Rig::new().await;
    let error = rig.connect(CodeHostKind::Gitea, TOKEN).await.unwrap_err();
    assert!(
        error.starts_with("No Gitea or Forgejo server answered at 127.0.0.1"),
        "{error}"
    );
}

#[cfg(unix)]
fn script(dir: &Path, name: &str, body: &str) -> String {
    use std::os::unix::fs::PermissionsExt;
    let path = dir.join(name);
    std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    path.to_string_lossy().into_owned()
}

#[cfg(unix)]
#[tokio::test]
async fn a_hosts_own_tool_signs_in_without_a_token() {
    let dir = tempfile::tempdir().unwrap();
    let keys = dir.path().join("keys.json");
    std::fs::write(
        &keys,
        json!({ "hosts": { "code.acme.dev": { "type": "Application", "token": "fj-token" } } })
            .to_string(),
    )
    .unwrap();
    let tools = Tools {
        // Known: gitlab.acme.dev. For any other server glab answers with its
        // default token, which must not leave for that server.
        glab: script(
            dir.path(),
            "glab",
            r#"[ -n "$GITLAB_TOKEN" ] && exit 9
case "$*" in
  "config get token --host gitlab.acme.dev") echo own-token ;;
  "config get token --host "*) echo default-token ;;
  "config get token") echo default-token ;;
  "config get user --host gitlab.acme.dev") echo ana ;;
esac"#,
        ),
        az: script(
            dir.path(),
            "az",
            r#"case "$*" in *get-access-token*) echo az-token ;; *) echo ana@acme.dev ;; esac"#,
        ),
        fj: "/nonexistent/fj".into(),
        fj_keys: vec![keys],
    };
    let rig = Rig::with(tools).await;
    for (remote, id, repository) in [
        (
            "git@gitlab.acme.dev:a/b/c.git",
            Some("gitlab:gitlab.acme.dev"),
            "a/b/c",
        ),
        ("git@gitlab.com:a/b.git", None, ""),
        (
            "git@code.acme.dev:a/b.git",
            Some("gitea:code.acme.dev"),
            "a/b",
        ),
        (
            "git@ssh.dev.azure.com:v3/acme/Shop/web",
            Some("azure:dev.azure.com/acme"),
            "Shop/web",
        ),
    ] {
        let found = rig
            .hosts
            .inner
            .connections
            .for_remote(&Remote::parse(remote).unwrap())
            .await;
        assert_eq!(found.as_ref().map(|(c, _)| c.id.as_str()), id, "{remote}");
        if let Some((connection, found)) = found {
            assert_eq!(found, repository);
            // `fj` only knows Forgejo servers.
            assert_eq!(
                connection.name() == "Forgejo",
                connection.kind == CodeHostKind::Gitea
            );
            assert_eq!(connection.source, CodeHostSource::Cli);
        }
    }

    // A managed computer doesn't borrow a person's login.
    let launcher = GitHubCommandLauncher::default();
    launcher.require();
    rig.hosts.set_launcher(launcher);
    let remote = Remote::parse("git@gitlab.acme.dev:a/b.git").unwrap();
    assert!(
        rig.hosts
            .inner
            .connections
            .for_remote(&remote)
            .await
            .is_none()
    );
}

/// The shared failures, once a host is connected and `path` is its request.
async fn fails_in_words(rig: &Rig, url: &str, path: &str) {
    let host = rig.host(url).await;
    let name = host.kind().name();

    rig.fake.reply("GET", path, 404, &[], "{}");
    let error = host.fresh_summary(url).await.unwrap_err();
    assert_eq!(error, ChangeRequestError::RepositoryUnavailable);
    assert!(
        host.describe(error)
            .starts_with(&format!("{name} has no such"))
    );

    rig.fake
        .reply("GET", path, 429, &[("Retry-After", "60")], "slow down");
    let error = host.fresh_summary(url).await.unwrap_err();
    assert_eq!(error, ChangeRequestError::RateLimited);
    assert!(host.describe(error).contains("limiting requests"));
    // The host asked for a pause, so nothing more is sent.
    let sent = rig.fake.state.lock().unwrap().seen.len();
    assert_eq!(
        host.fresh_summary(url).await.unwrap_err(),
        ChangeRequestError::RateLimited
    );
    assert_eq!(rig.fake.state.lock().unwrap().seen.len(), sent);

    rig.hosts.inner.shared.clear();
    let host = rig.host(url).await;
    rig.fake.refuse_token();
    let error = host.fresh_summary(url).await.unwrap_err();
    assert_eq!(error, ChangeRequestError::Authentication);
    let words = host.describe(error);
    assert!(words.contains("refused this sign-in") && !words.contains(TOKEN));
}

/// Watching a request that doesn't change costs `cheap` requests a time, and
/// `change` makes the next one read everything.
async fn polls_cheaply(rig: &Rig, url: &str, cheap: usize, change: impl FnOnce(&Fake)) {
    let host = rig.host(url).await;
    let sent = || rig.fake.state.lock().unwrap().seen.len();
    let first = host.poll(url).await.unwrap();
    let all = sent();
    // Another watch of the same request asks for nothing.
    assert_eq!(host.poll(url).await.unwrap(), first);
    assert_eq!(sent(), all);

    host.due(url).await;
    assert_eq!(host.poll(url).await.unwrap(), first);
    assert_eq!(sent() - all, cheap);

    change(&rig.fake);
    host.due(url).await;
    let before = sent();
    assert_ne!(host.poll(url).await.unwrap(), first);
    assert!(sent() - before > cheap + 2);

    // A write is read back at once.
    let before = sent();
    host.written(url);
    host.poll(url).await.unwrap();
    assert!(sent() - before > cheap + 2);
}

// --- GitLab ---------------------------------------------------------------

const GL: &str = "/api/v4/projects/acme%2Fshop%2Fweb";

fn gitlab_request() -> Value {
    json!({
        "id": 1, "iid": 7, "project_id": 3, "target_project_id": 3, "source_project_id": 3,
        "title": "Draft: Speed up checkout", "description": "Caches the cart.",
        "state": "opened", "draft": true, "merged_at": null,
        "source_branch": "ana/checkout", "target_branch": "main", "sha": HEAD,
        "author": { "id": 1, "username": "ana", "avatar_url": "https://gitlab.com/a.png" },
        "reviewers": [{ "id": 2, "username": "ben" }],
        "has_conflicts": false, "merge_status": "can_be_merged",
        "detailed_merge_status": "ci_still_running", "squash": false,
        "merge_when_pipeline_succeeds": false,
        "diff_refs": { "base_sha": BASE, "head_sha": HEAD, "start_sha": BASE },
        "created_at": "2026-12-01T10:00:00.000Z", "updated_at": "2026-12-02T10:00:00.000Z",
        "head_pipeline": {
            "id": 123, "project_id": 3, "status": "failed",
            "web_url": "https://gitlab.com/acme/shop/web/-/pipelines/123",
        },
    })
}

async fn gitlab() -> (Rig, String) {
    let rig = Rig::new().await;
    let fake = &rig.fake;
    fake.on("GET", "/api/v4/user", json!({ "id": 1, "username": "ana" }));
    rig.connect(CodeHostKind::Gitlab, TOKEN).await.unwrap();
    fake.on(
        "GET",
        GL,
        json!({
            "id": 3, "path_with_namespace": "acme/shop/web", "default_branch": "main",
            "merge_method": "ff", "squash_option": "default_off",
        }),
    );
    let mr = format!("{GL}/merge_requests/7");
    fake.on("GET", &mr, gitlab_request());
    fake.on(
        "GET",
        &format!("{mr}/approvals"),
        json!({
            "approvals_left": 0,
            "approved_by": [{ "user": { "id": 2, "username": "ben" }, "approved_at": "2026-12-02T09:00:00Z" }],
        }),
    );
    fake.on(
        "GET",
        &format!("{mr}/discussions"),
        json!([
            { "id": "a1", "individual_note": true, "notes": [{
                "id": 11, "body": "Nice.", "system": false, "resolvable": false,
                "author": { "username": "ben" }, "created_at": "2026-12-02T08:00:00Z",
            }] },
            { "id": "a2", "notes": [{ "id": 12, "body": "added 1 commit", "system": true, "author": { "username": "ana" } }] },
            { "id": "a3", "individual_note": false, "notes": [
                { "id": 13, "body": "Why 5?", "system": false, "resolvable": true, "resolved": false,
                  "author": { "username": "ben" }, "created_at": "2026-12-02T08:10:00Z",
                  "position": { "position_type": "text", "head_sha": HEAD, "base_sha": BASE,
                    "old_path": "src/cart.rs", "new_path": "src/cart.rs", "old_line": null, "new_line": 2 } },
                { "id": 14, "body": "A guess.", "system": false, "resolvable": true, "resolved": false,
                  "author": { "username": "ana" }, "created_at": "2026-12-02T08:20:00Z" },
            ] },
        ]),
    );
    fake.on(
        "GET",
        &format!("{mr}/diffs"),
        json!([
            { "old_path": "src/cart.rs", "new_path": "src/cart.rs", "a_mode": "100644", "b_mode": "100644",
              "diff": "@@ -1,2 +1,3 @@\n fn cart() {\n+    cache(5);\n }\n" },
            { "old_path": "big.json", "new_path": "big.json", "diff": "", "too_large": true, "collapsed": true },
        ]),
    );
    fake.on(
        "POST",
        "/api/graphql",
        json!({ "data": { "project": { "mergeRequest": { "diffStats": [
            { "path": "big.json", "additions": 900, "deletions": 4 },
        ] } } } }),
    );
    fake.on(
        "GET",
        &format!("{mr}/commits"),
        json!([
            { "id": HEAD, "title": "Cache it", "author_name": "Ana", "created_at": "2026-12-01T12:00:00Z",
              "stats": { "additions": 1, "deletions": 0, "total": 1 } },
            { "id": BASE, "title": "Start", "author_name": "Ana", "created_at": "2026-12-01T11:00:00Z" },
        ]),
    );
    let link = |id: u32| format!("{}/acme/shop/web/-/jobs/{id}", fake.url);
    fake.on(
        "GET",
        "/api/v4/projects/3/pipelines/123/jobs",
        json!([
            { "id": 6, "name": "test", "stage": "test", "status": "failed", "allow_failure": false, "web_url": link(6) },
            { "id": 7, "name": "lint", "stage": "test", "status": "failed", "allow_failure": true, "web_url": link(7) },
            { "id": 8, "name": "build", "stage": "build", "status": "success", "web_url": link(8) },
        ]),
    );
    fake.on(
        "GET",
        "/api/v4/projects/3/pipelines/123/bridges",
        json!([{ "id": 9, "name": "deploy", "status": "success", "web_url": link(9),
            "downstream_pipeline": { "id": 5, "status": "running", "web_url": "https://gitlab.com/acme/ops/-/pipelines/5" } }]),
    );
    let url = format!("{}/acme/shop/web/-/merge_requests/7", fake.url);
    (rig, url)
}

#[tokio::test]
async fn gitlab_reads_a_merge_request() {
    let (rig, url) = gitlab().await;
    let host = rig.host(&url).await;
    let found = detail(host.detail(&url, false, None, None).await.unwrap());
    let info = found.host.clone().unwrap();
    assert_eq!(
        (info.noun.as_str(), info.prefix.as_str()),
        ("merge request", "!")
    );
    // This project only fast-forwards.
    assert_eq!(info.merge_methods, [Method::Squash, Method::Rebase]);
    assert_eq!(found.title, "Speed up checkout");
    assert!(found.is_draft);
    assert_eq!(
        (found.state.as_str(), found.mergeable.as_str()),
        ("OPEN", "MERGEABLE")
    );
    assert_eq!(found.review_decision, "APPROVED");
    assert_eq!(found.viewer_did_author, Some(true));
    let checks: Vec<_> = found
        .status_check_rollup
        .iter()
        .map(|c| (c.name.as_str(), c.status.as_str(), c.conclusion.as_str()))
        .collect();
    assert_eq!(
        checks,
        [
            ("test", "COMPLETED", "FAILURE"),
            ("lint", "COMPLETED", "NEUTRAL"),
            ("build", "COMPLETED", "SUCCESS"),
            ("deploy", "IN_PROGRESS", ""),
        ]
    );
    assert_eq!(found.comments.len(), 1);
    assert_eq!(found.comments[0].body, "Nice.");
    let threads = found.review_threads.as_ref().unwrap();
    assert_eq!(threads.len(), 1);
    assert_eq!(
        (threads[0].path.as_str(), threads[0].line),
        ("src/cart.rs", Some(2))
    );
    assert_eq!(threads[0].comments.len(), 2);
    assert!(!threads[0].is_resolved);
    assert_eq!((found.additions, found.deletions), (901, 4));
    let commits = found.commits.unwrap();
    assert_eq!(commits[0].message_headline, "Start");
    assert_eq!(commits[1].additions, Some(1));

    let diff = host.diff(&url, false, None, None).await.unwrap();
    let diff = diff.as_str().unwrap();
    assert!(diff.starts_with("diff --git a/src/cart.rs b/src/cart.rs\n--- a/src/cart.rs\n+++ b/src/cart.rs\n@@ -1,2 +1,3 @@\n"));

    rig.fake.reply(
        "GET",
        &format!("{GL}/jobs/6/trace"),
        200,
        &[],
        "error: no cart",
    );
    let mut found = detail(host.detail(&url, false, None, None).await.unwrap());
    found.url = url.clone();
    let logs = host.failure_logs(&found).await.unwrap();
    assert!(logs.contains("Check: test\nerror: no cart"), "{logs}");
}

#[tokio::test]
async fn an_unchanged_gitlab_request_is_polled_cheaply() {
    let (rig, url) = gitlab().await;
    polls_cheaply(&rig, &url, 2, |fake| {
        let mut request = gitlab_request();
        request["title"] = "Speed up the cart".into();
        request["updated_at"] = "2026-12-02T11:00:00.000Z".into();
        fake.on("GET", &format!("{GL}/merge_requests/7"), request);
    })
    .await;
}

#[tokio::test]
async fn an_older_gitlab_still_lists_its_files() {
    let (rig, url) = gitlab().await;
    let mr = format!("{GL}/merge_requests/7");
    rig.fake
        .reply("GET", &format!("{mr}/diffs"), 404, &[], "{}");
    rig.fake.on(
        "GET",
        &format!("{mr}/changes"),
        json!({ "changes": [{ "old_path": "a", "new_path": "b", "renamed_file": true, "diff": "" }] }),
    );
    let host = rig.host(&url).await;
    let diff = host.diff(&url, false, None, None).await.unwrap();
    assert_eq!(diff, "diff --git a/a b/b\nrename from a\nrename to b\n");
}

#[tokio::test]
async fn gitlab_merges_at_the_head_that_was_seen() {
    let (rig, url) = gitlab().await;
    let merge = format!("{GL}/merge_requests/7/merge");
    rig.fake.on("PUT", &merge, json!({ "state": "merged" }));
    let host = rig.host(&url).await;
    let update = ChangeRequestUpdate::Merge {
        method: Method::Squash,
    };
    assert_eq!(host.update(&url, update, Some(HEAD)).await.unwrap(), None);
    let sent = rig.fake.sent(&format!("PUT {merge}"));
    assert_eq!(sent, json!({ "squash": true, "sha": HEAD }));

    rig.fake.reply(
        "PUT",
        &merge,
        409,
        &[],
        r#"{"message":"SHA does not match"}"#,
    );
    let update = ChangeRequestUpdate::Merge {
        method: Method::Rebase,
    };
    let refusal = host.update(&url, update, Some(HEAD)).await.unwrap();
    assert!(refusal.unwrap().starts_with("New commits were pushed"));

    rig.fake.reply(
        "PUT",
        &merge,
        405,
        &[],
        r#"{"message":"405 Method Not Allowed"}"#,
    );
    let update = ChangeRequestUpdate::Merge {
        method: Method::Squash,
    };
    let refusal = host.update(&url, update, Some(HEAD)).await.unwrap();
    assert_eq!(
        refusal.unwrap(),
        "The pipeline must succeed before this can merge."
    );
}

#[tokio::test]
async fn a_gitlab_merge_train_is_joined_by_an_automatic_merge() {
    let (rig, url) = gitlab().await;
    rig.fake.on(
        "GET",
        GL,
        json!({ "id": 3, "merge_method": "merge", "merge_trains_enabled": true }),
    );
    let merge = format!("{GL}/merge_requests/7/merge");
    rig.fake.on("PUT", &merge, json!({}));
    let update = ChangeRequestUpdate::Merge {
        method: Method::Merge,
    };
    rig.host(&url)
        .await
        .update(&url, update, Some(HEAD))
        .await
        .unwrap();
    assert_eq!(rig.fake.sent(&format!("PUT {merge}"))["auto_merge"], true);
}

#[tokio::test]
async fn gitlab_creates_finds_and_lists() {
    let (rig, url) = gitlab().await;
    let fake = &rig.fake;
    let remote = format!("{}/acme/shop/web.git", fake.url);
    let (host, repository) = rig.hosts.for_remote(&remote).await.unwrap().unwrap();
    assert_eq!(repository, "acme/shop/web");

    // Not pushed yet.
    let refusal = host.create(new_request(&repository, true)).await.unwrap();
    assert!(refusal.unwrap_err().contains("Push it"));
    fake.on(
        "GET",
        &format!("{GL}/repository/branches/ana%2Fcheckout"),
        json!({ "commit": { "id": HEAD } }),
    );
    fake.reply(
        "POST",
        &format!("{GL}/merge_requests"),
        201,
        &[],
        r#"{"iid":7}"#,
    );
    let created = host.create(new_request(&repository, true)).await.unwrap();
    assert_eq!(created.unwrap(), url);
    let sent = fake.sent(&format!("POST {GL}/merge_requests"));
    assert_eq!(sent["title"], "Draft: Speed up checkout");
    assert_eq!(sent["target_branch"], "main");

    fake.on(
        "GET",
        &format!("{GL}/merge_requests"),
        json!([gitlab_request()]),
    );
    let summary = host
        .find_for_branch(&rig.source(&remote, "ana/checkout"))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        (summary.provider.as_str(), summary.url),
        ("gitlab", url.clone())
    );

    fake.on(
        "POST",
        "/api/graphql",
        json!({ "data": { "project": { "mergeRequests": { "nodes": [{
            "iid": "7", "approved": true, "approvedBy": { "nodes": [{ "username": "ben" }] },
            "reviewers": { "nodes": [] }, "headPipeline": { "status": "SUCCESS" },
            "diffStatsSummary": { "additions": 3, "deletions": 1 },
        }] } } } }),
    );
    let page = host
        .list_page(
            &repository,
            ChangeRequestFilter::Authored,
            None,
            false,
            false,
        )
        .await
        .unwrap();
    assert_eq!(page.items.len(), 1);
    assert_eq!(page.items[0].additions, 3);
    assert_eq!(
        page.items[0].review_decision,
        zuse_protocol::ChangeRequestReviewDecision::Approved
    );
    assert_eq!(page.next_cursor, None);
    assert!(
        !fake
            .seen(&format!(
                "GET {GL}/merge_requests?state=opened&author_username=ana"
            ))
            .is_empty()
    );

    // The board's name for it finds the same repository again.
    let board = rig.hosts.board_repository(&remote).await.unwrap();
    let (_, again) = rig.hosts.for_repository(&board).await.unwrap().unwrap();
    assert_eq!(again, repository);
}

#[tokio::test]
async fn gitlab_failures_are_told_apart() {
    let (rig, url) = gitlab().await;
    fails_in_words(&rig, &url, &format!("{GL}/merge_requests/7")).await;
}

// --- Bitbucket ------------------------------------------------------------

const BB: &str = "/2.0/repositories/acme/web";
const BB_URL: &str = "https://bitbucket.org/acme/web/pull-requests/7";

async fn bitbucket() -> Rig {
    let rig = Rig::new().await;
    let fake = &rig.fake;
    fake.on(
        "GET",
        "/2.0/user",
        json!({ "uuid": "{a}", "nickname": "ana", "display_name": "Ana A" }),
    );
    rig.connect(CodeHostKind::Bitbucket, TOKEN).await.unwrap();
    let side = |branch: &str, hash: &str| {
        json!({
            "branch": { "name": branch }, "commit": { "hash": &hash[..12] },
            "repository": { "full_name": "acme/web" },
        })
    };
    let pr = format!("{BB}/pullrequests/7");
    fake.on(
        "GET",
        &pr,
        json!({
            "id": 7, "title": "Speed up checkout", "description": "Caches the cart.", "state": "OPEN", "draft": false,
            "author": { "uuid": "{a}", "nickname": "ana" },
            "source": side("ana/checkout", HEAD), "destination": side("main", BASE),
            "reviewers": [{ "uuid": "{b}", "nickname": "ben" }],
            "participants": [{ "user": { "uuid": "{b}", "nickname": "ben" }, "role": "REVIEWER",
                "approved": false, "state": "changes_requested", "participated_on": "2026-12-02T09:00:00+00:00" }],
            "created_on": "2026-12-01T10:00:00+00:00", "updated_on": "2026-12-02T10:00:00+00:00",
        }),
    );
    for hash in [HEAD, BASE] {
        fake.on(
            "GET",
            &format!("{BB}/commit/{}", &hash[..12]),
            json!({ "hash": hash }),
        );
    }
    fake.on(
        "GET",
        &format!("{pr}/comments"),
        json!({ "values": [
            { "id": 1, "content": { "raw": "Nice." }, "user": { "nickname": "ben" }, "created_on": "2026-12-02T08:00:00+00:00" },
            { "id": 2, "content": { "raw": "Why 5?" }, "user": { "nickname": "ben" }, "created_on": "2026-12-02T08:10:00+00:00",
              "inline": { "path": "src/cart.rs", "from": null, "to": 2 } },
            { "id": 3, "content": { "raw": "A guess." }, "user": { "nickname": "ana" }, "parent": { "id": 2 }, "created_on": "2026-12-02T08:20:00+00:00" },
            { "id": 4, "content": { "raw": "" }, "deleted": true, "user": { "nickname": "ana" } },
        ] }),
    );
    fake.on(
        "GET",
        &format!("{pr}/statuses"),
        json!({ "values": [
            { "key": "p", "name": "Pipeline", "state": "FAILED", "url": "https://bitbucket.org/acme/web/pipelines/results/12" },
            { "key": "l", "name": "Lint", "state": "INPROGRESS", "url": "https://ci.acme.dev/1" },
        ] }),
    );
    fake.on(
        "GET",
        &format!("{pr}/diffstat"),
        json!({ "values": [{ "status": "modified", "lines_added": 3, "lines_removed": 1,
            "old": { "path": "src/cart.rs" }, "new": { "path": "src/cart.rs" } }] }),
    );
    fake.on("GET", &format!("{pr}/conflicts"), json!({ "values": [] }));
    fake.on("GET", &format!("{pr}/commits"), json!({ "values": [{ "hash": HEAD, "message": "Cache it\n\nMore", "date": "2026-12-01T12:00:00+00:00" }] }));
    fake.reply(
        "GET",
        &format!("{pr}/diff"),
        200,
        &[],
        "diff --git a/x b/x\n",
    );
    rig
}

#[tokio::test]
async fn bitbucket_reads_a_pull_request() {
    let rig = bitbucket().await;
    let host = rig.host(BB_URL).await;
    let found = detail(host.detail(BB_URL, false, None, None).await.unwrap());
    let info = found.host.clone().unwrap();
    assert!(!info.auto_merge && !info.reopen);
    assert_eq!(
        (found.head_ref_oid.as_str(), found.base_ref_oid.as_str()),
        (HEAD, BASE)
    );
    assert_eq!(
        (found.mergeable.as_str(), found.review_decision.as_str()),
        ("MERGEABLE", "CHANGES_REQUESTED")
    );
    assert_eq!((found.additions, found.deletions), (3, 1));
    let checks: Vec<_> = found
        .status_check_rollup
        .iter()
        .map(|c| (c.name.as_str(), c.conclusion.as_str()))
        .collect();
    assert_eq!(checks, [("Pipeline", "FAILURE"), ("Lint", "")]);
    assert_eq!(found.comments.len(), 1);
    let threads = found.review_threads.as_ref().unwrap();
    assert_eq!(threads.len(), 1);
    assert_eq!(threads[0].comments.len(), 2);
    assert_eq!(
        found.commits.as_ref().unwrap()[0].message_headline,
        "Cache it"
    );
    assert_eq!(
        host.diff(BB_URL, false, None, None).await.unwrap(),
        "diff --git a/x b/x\n"
    );

    let steps = format!("{BB}/pipelines/12/steps");
    rig.fake.on(
        "GET",
        &steps,
        json!({ "values": [{ "uuid": "{s}", "name": "Test", "state": { "result": { "name": "FAILED" } } }] }),
    );
    rig.fake.reply(
        "GET",
        &format!("{steps}/%7Bs%7D/log"),
        200,
        &[],
        "error: no cart\n\n",
    );
    let logs = host.failure_logs(&found).await.unwrap();
    assert!(logs.contains("Test\nerror: no cart"), "{logs}");
}

#[tokio::test]
async fn an_unchanged_bitbucket_request_is_polled_cheaply() {
    let rig = bitbucket().await;
    polls_cheaply(&rig, BB_URL, 2, |fake| {
        fake.on(
            "GET",
            &format!("{BB}/pullrequests/7/statuses"),
            json!({ "values": [{ "key": "p", "name": "Pipeline", "state": "SUCCESSFUL" }] }),
        );
    })
    .await;
}

#[tokio::test]
async fn bitbucket_merges_only_what_was_seen() {
    let rig = bitbucket().await;
    let host = rig.host(BB_URL).await;
    let merge = format!("{BB}/pullrequests/7/merge");
    rig.fake.on("POST", &merge, json!({ "state": "MERGED" }));
    let update = || ChangeRequestUpdate::Merge {
        method: Method::Merge,
    };
    let refusal = host.update(BB_URL, update(), Some(BASE)).await.unwrap();
    assert!(refusal.unwrap().starts_with("New commits were pushed"));
    assert_eq!(
        host.update(BB_URL, update(), Some(HEAD)).await.unwrap(),
        None
    );
    assert_eq!(
        rig.fake.sent(&format!("POST {merge}")),
        json!({ "merge_strategy": "merge_commit" })
    );
    rig.fake.reply(
        "POST",
        &merge,
        400,
        &[],
        r#"{"type":"error","error":{"message":"You need 1 approval."}}"#,
    );
    let refusal = host.update(BB_URL, update(), Some(HEAD)).await.unwrap();
    assert_eq!(refusal.unwrap(), "You need 1 approval.");
}

#[tokio::test]
async fn bitbucket_creates_and_finds() {
    let rig = bitbucket().await;
    let fake = &rig.fake;
    let remote = "git@bitbucket.org:acme/web.git";
    let (host, repository) = rig.hosts.for_remote(remote).await.unwrap().unwrap();
    fake.on(
        "GET",
        BB,
        json!({ "full_name": "acme/web", "mainbranch": { "name": "main" } }),
    );
    fake.on(
        "GET",
        &format!("{BB}/refs/branches/ana%2Fcheckout"),
        json!({ "target": { "hash": HEAD } }),
    );
    fake.reply(
        "POST",
        &format!("{BB}/pullrequests"),
        201,
        &[],
        r#"{"id":7}"#,
    );
    let created = host.create(new_request(&repository, true)).await.unwrap();
    assert_eq!(created.unwrap(), BB_URL);
    let sent = fake.sent(&format!("POST {BB}/pullrequests"));
    assert_eq!(sent["source"]["branch"]["name"], "ana/checkout");
    assert_eq!(sent["draft"], true);
    // The repository's main branch is Bitbucket's own default.
    assert!(sent["destination"].is_null());

    fake.on(
        "GET",
        &format!("{BB}/pullrequests"),
        json!({ "values": [
            { "id": 9, "state": "OPEN", "title": "Theirs", "source": { "branch": { "name": "ana/checkout" }, "repository": { "full_name": "else/web" } } },
            { "id": 7, "state": "OPEN", "title": "Ours", "source": { "branch": { "name": "ana/checkout" }, "repository": { "full_name": "acme/web" } } },
        ] }),
    );
    let summary = host
        .find_for_branch(&rig.source(remote, "ana/checkout"))
        .await
        .unwrap();
    assert_eq!(summary.unwrap().number, 7);
}

#[tokio::test]
async fn bitbucket_takes_a_token_without_a_person() {
    let rig = Rig::new().await;
    rig.fake.reply(
        "GET",
        "/2.0/user",
        403,
        &[],
        r#"{"error":{"message":"no scope"}}"#,
    );
    rig.connect(CodeHostKind::Bitbucket, TOKEN).await.unwrap();
    let rows = rig.hosts.inner.connections.list(&rig.hosts).await;
    assert_eq!(
        (rows[0].account.as_deref(), rows[0].error.as_deref()),
        (None, None)
    );
}

#[tokio::test]
async fn bitbucket_failures_are_told_apart() {
    let rig = bitbucket().await;
    fails_in_words(&rig, BB_URL, &format!("{BB}/pullrequests/7")).await;
}

// --- Gitea and Forgejo ----------------------------------------------------

const GT: &str = "/api/v1/repos/acme/web";

fn gitea_request() -> Value {
    json!({
        "number": 7, "title": "WIP: Speed up checkout", "body": "Caches the cart.", "state": "open", "draft": true,
        "merged": false, "mergeable": true, "user": { "login": "ana" },
        "head": { "ref": "ana/checkout", "label": "ana/checkout", "sha": HEAD, "repo": { "full_name": "acme/web" } },
        "base": { "ref": "main", "sha": BASE, "repo": { "full_name": "acme/web" } },
        "requested_reviewers": [null, { "login": "ana" }],
        "created_at": "2026-12-01T10:00:00Z", "updated_at": "2026-12-02T10:00:00Z",
    })
}

async fn gitea() -> (Rig, String) {
    let rig = Rig::new().await;
    let fake = &rig.fake;
    fake.on("GET", "/api/v1/user", json!({ "id": 1, "login": "ana" }));
    rig.connect(CodeHostKind::Gitea, TOKEN).await.unwrap();
    fake.on(
        "GET",
        GT,
        json!({ "full_name": "acme/web", "default_branch": "main", "allow_rebase": false,
            "allow_merge_commits": true, "allow_squash_merge": true }),
    );
    let pr = format!("{GT}/pulls/7");
    let html = format!("{}/acme/web/pulls/7", fake.url);
    let mut request = gitea_request();
    request["html_url"] = html.clone().into();
    fake.on("GET", &pr, request);
    fake.on(
        "GET",
        &format!("{GT}/issues/7/comments"),
        json!([{ "id": 1, "body": "Nice.", "user": { "login": "ben" }, "created_at": "2026-12-02T08:00:00Z" }]),
    );
    fake.on(
        "GET",
        &format!("{GT}/issues/7/timeline"),
        json!([null, { "type": "pull_scheduled_merge" }, { "type": "comment" }]),
    );
    fake.on(
        "GET",
        &format!("{pr}/reviews"),
        json!([
            { "id": 5, "state": "REQUEST_CHANGES", "body": "One thing.", "user": { "login": "ben" }, "comments_count": 1, "submitted_at": "2026-12-02T08:10:00Z" },
            { "id": 6, "state": "PENDING", "body": "", "user": { "login": "cy" }, "comments_count": 0 },
        ]),
    );
    fake.on(
        "GET",
        &format!("{pr}/reviews/5/comments"),
        json!([{ "id": 9, "path": "src/cart.rs", "position": 2, "original_position": 0, "body": "Why 5?",
            "resolver": null, "user": { "login": "ben" }, "created_at": "2026-12-02T08:10:00Z", "diff_hunk": "@@ -1,2 +1,3 @@" }]),
    );
    fake.on(
        "GET",
        &format!("{GT}/commits/{HEAD}/status"),
        json!({ "state": "failure", "statuses": [
            { "context": "ci/test", "status": "failure", "target_url": "/acme/web/actions/runs/1/jobs/0" },
            { "context": "ci/lint", "status": "warning", "target_url": "" },
        ] }),
    );
    fake.on(
        "GET",
        &format!("{pr}/files"),
        json!([{ "filename": "src/cart.rs", "additions": 3, "deletions": 1 }]),
    );
    fake.on(
        "GET",
        &format!("{pr}/commits"),
        json!([
            { "sha": HEAD, "parents": [{ "sha": BASE }], "commit": { "message": "Cache it" } },
            { "sha": BASE, "parents": [], "commit": { "message": "Start" } },
        ]),
    );
    fake.reply(
        "GET",
        &format!("{pr}.diff"),
        200,
        &[],
        "diff --git a/x b/x\n",
    );
    (rig, html)
}

#[tokio::test]
async fn gitea_reads_a_pull_request() {
    let (rig, url) = gitea().await;
    let host = rig.host(&url).await;
    let found = detail(host.detail(&url, false, None, None).await.unwrap());
    assert_eq!(found.title, "Speed up checkout");
    assert!(found.is_draft && found.auto_merge_request.is_some());
    assert_eq!(
        found.host.unwrap().merge_methods,
        [Method::Squash, Method::Merge]
    );
    assert_eq!(found.review_decision, "CHANGES_REQUESTED");
    assert_eq!(found.reviews.len(), 1);
    assert_eq!(found.comments.len(), 1);
    assert_eq!(found.review_threads.unwrap()[0].line, Some(2));
    assert_eq!(found.viewer_review_requested, Some(true));
    let checks = &found.status_check_rollup;
    assert_eq!(checks[0].conclusion, "FAILURE");
    assert_eq!(
        checks[0].details_url,
        format!("{}/acme/web/actions/runs/1/jobs/0", rig.fake.url)
    );
    assert_eq!(
        (
            checks[1].conclusion.as_str(),
            checks[1].details_url.as_str()
        ),
        ("NEUTRAL", "")
    );
    assert_eq!(found.commits.unwrap()[0].message_headline, "Start");
    assert_eq!(
        host.diff(&url, false, None, None).await.unwrap(),
        "diff --git a/x b/x\n"
    );
}

#[tokio::test]
async fn an_unchanged_gitea_request_is_polled_cheaply() {
    let (rig, url) = gitea().await;
    polls_cheaply(&rig, &url, 2, |fake| {
        fake.on(
            "GET",
            &format!("{GT}/commits/{HEAD}/status"),
            json!({ "statuses": [{ "id": 3, "context": "ci/test", "status": "success" }] }),
        );
    })
    .await;
}

#[tokio::test]
async fn a_forgejo_server_is_called_forgejo() {
    let rig = Rig::new().await;
    rig.fake
        .on("GET", "/api/v1/user", json!({ "id": 1, "login": "ana" }));
    rig.connect(CodeHostKind::Gitea, TOKEN).await.unwrap();
    let rows = rig.hosts.inner.connections.list(&rig.hosts).await;
    assert_eq!(rows[0].name, "Gitea");

    rig.fake.on(
        "GET",
        "/api/v1/version",
        json!({ "version": "12.0.1+gitea-1.22.0" }),
    );
    rig.connect(CodeHostKind::Gitea, TOKEN).await.unwrap();
    let rows = rig.hosts.inner.connections.list(&rig.hosts).await;
    assert_eq!((rows.len(), rows[0].name.as_str()), (1, "Forgejo"));
    let remote = format!("{}/acme/web", rig.fake.url);
    assert_eq!(rig.hosts.info_for_remote(&remote).unwrap().name, "Forgejo");
    let host = rig
        .host(&format!("{}/acme/web/pulls/7", rig.fake.url))
        .await;
    assert!(
        host.describe(ChangeRequestError::Timeout)
            .starts_with("Forgejo ")
    );
    // An address can be enough before anyone signs in.
    let info = rig.hosts.info_for_remote("git@codeberg.org:acme/web.git");
    assert_eq!(info.unwrap().name, "Forgejo");
}

#[tokio::test]
async fn a_base_repository_is_only_ever_a_repository() {
    let (rig, _) = gitea().await;
    let remote = format!("{}/acme/web", rig.fake.url);
    let (host, repository) = rig.hosts.for_remote(&remote).await.unwrap().unwrap();
    let sent = || rig.fake.state.lock().unwrap().seen.len();
    let before = sent();
    for base in [
        "../../admin",
        "acme/web?x=1",
        "acme/web/../../user",
        "acme",
        "",
    ] {
        let request = NewPullRequest {
            base_repository: Some(base),
            ..new_request(&repository, false)
        };
        assert_eq!(
            host.create(request).await.unwrap_err(),
            ChangeRequestError::Decode,
            "{base}"
        );
    }
    assert_eq!(sent(), before);
}

#[tokio::test]
async fn gitea_merges_now_or_when_checks_pass() {
    let (rig, url) = gitea().await;
    let host = rig.host(&url).await;
    let merge = format!("{GT}/pulls/7/merge");
    rig.fake.on("POST", &merge, "");
    let update = ChangeRequestUpdate::Merge {
        method: Method::Squash,
    };
    assert_eq!(host.update(&url, update, Some(HEAD)).await.unwrap(), None);
    let sent = rig.fake.sent(&format!("POST {merge}"));
    assert_eq!(
        (&sent["Do"], &sent["head_commit_id"]),
        (&json!("squash"), &json!(HEAD))
    );
    assert!(sent["merge_when_checks_succeed"].is_null());

    let update = ChangeRequestUpdate::EnableAutoMerge {
        method: Method::Merge,
    };
    host.update(&url, update, Some(HEAD)).await.unwrap();
    let sent = rig.fake.seen(&format!("POST {merge}"));
    assert_eq!(sent[1].1["merge_when_checks_succeed"], true);

    rig.fake.reply("POST", &merge, 409, &[], "{}");
    let update = ChangeRequestUpdate::Merge {
        method: Method::Merge,
    };
    let refusal = host.update(&url, update, Some(HEAD)).await.unwrap();
    assert!(refusal.unwrap().starts_with("New commits were pushed"));
}

#[tokio::test]
async fn gitea_creates_and_finds() {
    let (rig, url) = gitea().await;
    let fake = &rig.fake;
    let remote = format!("{}/acme/web", fake.url);
    let (host, repository) = rig.hosts.for_remote(&remote).await.unwrap().unwrap();
    fake.on(
        "GET",
        &format!("{GT}/branches/ana%2Fcheckout"),
        json!({ "commit": { "id": HEAD } }),
    );
    fake.reply("POST", &format!("{GT}/pulls"), 201, &[], r#"{"number":7}"#);
    let created = host.create(new_request(&repository, true)).await.unwrap();
    assert_eq!(created.unwrap(), url);
    let sent = fake.sent(&format!("POST {GT}/pulls"));
    assert_eq!(sent["title"], "WIP: Speed up checkout");
    assert_eq!(
        (&sent["base"], &sent["head"]),
        (&json!("main"), &json!("ana/checkout"))
    );

    // A server that caps its pages below what was asked for.
    let next = format!("<{}{GT}/pulls?page=2>; rel=\"next\"", fake.url);
    fake.reply(
        "GET",
        &format!("{GT}/pulls?page=1"),
        200,
        &[("Link", &next)],
        "[{\"number\":8}]",
    );
    fake.reply(
        "GET",
        &format!("{GT}/pulls?page=2"),
        200,
        &[("Link", "")],
        &json!([gitea_request()]).to_string(),
    );
    let summary = host
        .find_for_branch(&rig.source(&remote, "ana/checkout"))
        .await
        .unwrap()
        .unwrap();
    assert_eq!((summary.number, summary.is_draft), (7, true));
}

#[tokio::test]
async fn gitea_failures_are_told_apart() {
    let (rig, url) = gitea().await;
    fails_in_words(&rig, &url, &format!("{GT}/pulls/7")).await;
}

// --- Azure DevOps ---------------------------------------------------------

const AZ: &str = "/acme/Shop/_apis/git/repositories/web";
const OLD_BLOB: &str = "1111111111111111111111111111111111111111";
const NEW_BLOB: &str = "2222222222222222222222222222222222222222";

fn azure_request() -> Value {
    json!({
        "pullRequestId": 7, "title": "Speed up checkout", "description": "Caches the cart.",
        "status": "active", "isDraft": false, "mergeStatus": "succeeded",
        "createdBy": { "id": "a", "displayName": "Ana", "uniqueName": "ana@acme.dev" },
        "creationDate": "2026-12-01T10:00:00Z",
        "sourceRefName": "refs/heads/ana/checkout", "targetRefName": "refs/heads/main",
        "lastMergeSourceCommit": { "commitId": HEAD }, "lastMergeTargetCommit": { "commitId": BASE },
        "reviewers": [
            { "id": "b", "displayName": "Ben", "uniqueName": "ben@acme.dev", "vote": 10, "isRequired": true },
            { "id": "c", "uniqueName": "cy@acme.dev", "vote": 0 },
        ],
        "completionOptions": { "deleteSourceBranch": true, "squashMerge": true },
        "repository": { "id": "r", "name": "web", "project": { "id": "p", "name": "Shop" } },
    })
}

async fn azure() -> (Rig, String) {
    let rig = Rig::new().await;
    let fake = &rig.fake;
    fake.on(
        "GET",
        "/acme/_apis/connectionData",
        json!({ "authenticatedUser": { "id": "a", "providerDisplayName": "Ana",
            "properties": { "Account": { "$type": "System.String", "$value": "ana@acme.dev" } } } }),
    );
    rig.connect(CodeHostKind::Azure, TOKEN).await.unwrap();
    let pr = format!("{AZ}/pullrequests/7");
    fake.on("GET", &pr, azure_request());
    fake.on(
        "GET",
        &format!("{pr}/threads"),
        json!({ "value": [
            { "id": 1, "comments": [{ "id": 1, "parentCommentId": 0, "content": "Nice.", "commentType": "text",
                "author": { "displayName": "Ben", "uniqueName": "ben@acme.dev" }, "publishedDate": "2026-12-02T08:00:00Z" }] },
            { "id": 2, "comments": [{ "id": 1, "content": "Ben voted 10", "commentType": "system" }] },
            { "id": 3, "status": "active",
              "threadContext": { "filePath": "/src/cart.rs", "rightFileStart": { "line": 2 }, "rightFileEnd": { "line": 2 } },
              "comments": [
                { "id": 1, "parentCommentId": 0, "content": "Why 5?", "commentType": "text", "author": { "uniqueName": "ben@acme.dev" } },
                { "id": 2, "parentCommentId": 1, "content": "A guess.", "commentType": "text", "author": { "displayName": "Ana", "uniqueName": "ana@acme.dev" } },
                // Someone else with the same name.
                { "id": 3, "parentCommentId": 1, "content": "Mine too.", "commentType": "text", "author": { "displayName": "Ana", "uniqueName": "ana.b@acme.dev" } },
              ] },
        ] }),
    );
    let policy = |kind: &str, status: &str, settings: Value| {
        json!({ "status": status, "context": { "buildId": 44 },
            "configuration": { "isEnabled": true, "isBlocking": true, "type": { "id": kind }, "settings": settings,
                "url": "https://dev.azure.com/acme/p/_apis/policy/configurations/1" } })
    };
    fake.on(
        "GET",
        "/acme/Shop/_apis/policy/evaluations",
        json!({ "value": [
            policy("0609b952-1397-4640-95ec-e00a01b2c241", "rejected", json!({ "displayName": "Build" })),
            policy("fa4e907d-c16b-4a4c-9dfa-4916e5d171ab", "approved", json!({ "allowSquash": true, "allowRebaseMerge": true })),
            policy("fa4e907d-c16b-4a4c-9dfa-4906e5d171dd", "queued", json!({ "minimumApproverCount": 2 })),
        ] }),
    );
    fake.on(
        "GET",
        &format!("{pr}/iterations"),
        json!({ "value": [{ "id": 1, "sourceRefCommit": { "commitId": HEAD }, "commonRefCommit": { "commitId": BASE } }] }),
    );
    fake.on(
        "GET",
        &format!("{pr}/iterations/1/changes"),
        json!({ "changeEntries": [
            { "changeType": "edit", "item": { "path": "/src/cart.rs", "objectId": NEW_BLOB, "originalObjectId": OLD_BLOB } },
            { "changeType": "delete", "originalPath": "/old.txt", "item": { "originalObjectId": OLD_BLOB } },
            { "changeType": "edit", "item": { "path": "/src", "isFolder": true } },
        ] }),
    );
    fake.reply(
        "GET",
        &format!("{AZ}/blobs/{OLD_BLOB}"),
        200,
        &[],
        "fn cart() {\n}\n",
    );
    fake.reply(
        "GET",
        &format!("{AZ}/blobs/{NEW_BLOB}"),
        200,
        &[],
        "fn cart() {\n    cache(5);\n}",
    );
    fake.on(
        "GET",
        &format!("{pr}/commits"),
        json!({ "value": [{ "commitId": HEAD, "comment": "Cache it", "author": { "name": "Ana" } }] }),
    );
    let url = format!("{}/acme/Shop/_git/web/pullrequest/7", fake.url);
    (rig, url)
}

#[tokio::test]
async fn azure_reads_a_pull_request_and_makes_its_diff() {
    let (rig, url) = azure().await;
    let host = rig.host(&url).await;
    let found = detail(host.detail(&url, false, None, None).await.unwrap());
    // The branch policy allows squashing and one of the two ways to rebase.
    assert_eq!(
        found.host.clone().unwrap().merge_methods,
        [Method::Squash, Method::Rebase]
    );
    assert_eq!(found.viewer_did_author, Some(true));
    assert_eq!(
        (found.review_decision.as_str(), found.mergeable.as_str()),
        ("APPROVED", "MERGEABLE")
    );
    let checks = &found.status_check_rollup;
    assert_eq!(checks.len(), 1);
    assert_eq!(
        (checks[0].name.as_str(), checks[0].conclusion.as_str()),
        ("Build", "FAILURE")
    );
    assert_eq!(
        checks[0].details_url,
        "https://dev.azure.com/acme/p/_build/results?buildId=44"
    );
    assert_eq!(found.comments.len(), 1);
    let threads = found.review_threads.as_ref().unwrap();
    assert_eq!(
        (
            threads[0].path.as_str(),
            threads[0].line,
            threads[0].comments.len()
        ),
        ("src/cart.rs", Some(2), 3)
    );
    // People go by their names, and are told apart by their accounts.
    let people = |comments: &[ChangeRequestComment]| -> Vec<(String, bool)> {
        comments
            .iter()
            .map(|c| (c.author.login.clone(), c.viewer_did_author))
            .collect()
    };
    assert_eq!(found.author.login, "Ana");
    assert_eq!(found.viewer_login.as_deref(), Some("Ana"));
    assert_eq!(people(&found.reviews), [("Ben".into(), false)]);
    assert_eq!(
        people(&threads[0].comments)[1..],
        [("Ana".into(), true), ("Ana".into(), false)]
    );
    assert_eq!((found.additions, found.deletions), (2, 3));

    let diff = host
        .diff(&url, false, Some(HEAD), Some(BASE))
        .await
        .unwrap();
    assert_eq!(
        diff,
        "diff --git a/src/cart.rs b/src/cart.rs\n--- a/src/cart.rs\n+++ b/src/cart.rs\n\
         @@ -1,2 +1,3 @@\n fn cart() {\n-}\n+    cache(5);\n+}\n\\ No newline at end of file\n\
         diff --git a/old.txt b/old.txt\ndeleted file mode 100644\n--- a/old.txt\n+++ /dev/null\n\
         @@ -1,2 +0,0 @@\n-fn cart() {\n-}\n"
    );
    // Both came from the one read of each version.
    assert_eq!(
        rig.fake.seen(&format!("GET {AZ}/blobs/{NEW_BLOB}")).len(),
        1
    );

    rig.fake.on(
        "GET",
        "/acme/Shop/_apis/build/builds/44/timeline",
        json!({ "records": [{ "type": "Task", "name": "Test", "result": "failed", "log": { "id": 9 } }] }),
    );
    rig.fake.reply(
        "GET",
        "/acme/Shop/_apis/build/builds/44/logs/9",
        200,
        &[],
        "error: no cart",
    );
    let logs = host.failure_logs(&found).await.unwrap();
    assert!(logs.contains("Test\nerror: no cart"), "{logs}");
}

#[tokio::test]
async fn an_unchanged_azure_request_is_polled_cheaply() {
    let (rig, url) = azure().await;
    polls_cheaply(&rig, &url, 3, |fake| {
        let mut request = azure_request();
        request["reviewers"][0]["vote"] = (-10).into();
        fake.on("GET", &format!("{AZ}/pullrequests/7"), request);
    })
    .await;
}

#[tokio::test]
async fn an_azure_policy_is_not_a_conflict() {
    let (rig, url) = azure().await;
    let host = rig.host(&url).await;
    let pr = format!("{AZ}/pullrequests/7");
    for (status, mergeable) in [
        ("conflicts", "CONFLICTING"),
        ("rejectedByPolicy", "UNKNOWN"),
        ("failure", "UNKNOWN"),
    ] {
        let mut request = azure_request();
        request["mergeStatus"] = status.into();
        rig.fake.on("GET", &pr, request.clone());
        let found = host.fresh_summary(&url).await.unwrap();
        assert_eq!(found.mergeable, mergeable, "{status}");
        assert_eq!(found.policy_blocked, status == "rejectedByPolicy");
        rig.fake.on("PATCH", &pr, request);
        let update = ChangeRequestUpdate::Merge {
            method: Method::Squash,
        };
        let reason = host.update(&url, update, None).await.unwrap().unwrap();
        assert_eq!(reason.contains("conflicts"), status == "conflicts");
        assert_eq!(reason.contains("policy"), status == "rejectedByPolicy");
    }
}

#[tokio::test]
async fn azure_completes_and_keeps_the_other_options() {
    let (rig, url) = azure().await;
    let host = rig.host(&url).await;
    let pr = format!("{AZ}/pullrequests/7");
    rig.fake.on("PATCH", &pr, azure_request());
    let update = ChangeRequestUpdate::Merge {
        method: Method::Rebase,
    };
    assert_eq!(host.update(&url, update, Some(HEAD)).await.unwrap(), None);
    assert_eq!(
        rig.fake.sent(&format!("PATCH {pr}")),
        json!({
            "status": "completed", "lastMergeSourceCommit": { "commitId": HEAD },
            // The policy rules a plain rebase out.
            "completionOptions": { "deleteSourceBranch": true, "mergeStrategy": "rebaseMerge" },
        })
    );
    let update = ChangeRequestUpdate::EnableAutoMerge {
        method: Method::Squash,
    };
    host.update(&url, update, Some(HEAD)).await.unwrap();
    let sent = rig.fake.seen(&format!("PATCH {pr}"));
    assert_eq!(sent[1].1["autoCompleteSetBy"]["id"], "a");
    let update = ChangeRequestUpdate::Merge {
        method: Method::Squash,
    };
    let refusal = host.update(&url, update, Some(BASE)).await.unwrap();
    assert!(refusal.unwrap().starts_with("New commits were pushed"));
}

#[tokio::test]
async fn azure_creates_and_finds() {
    let (rig, url) = azure().await;
    let fake = &rig.fake;
    let remote = format!("{}/acme/Shop/_git/web", fake.url);
    let (host, repository) = rig.hosts.for_remote(&remote).await.unwrap().unwrap();
    assert_eq!(repository, "Shop/web");
    fake.on(
        "GET",
        AZ,
        json!({ "id": "r", "name": "web", "defaultBranch": "refs/heads/main" }),
    );
    // Only the longer name is there: not this branch.
    fake.on(
        "GET",
        &format!("{AZ}/refs"),
        json!({ "value": [{ "name": "refs/heads/ana/checkout-2", "objectId": HEAD }] }),
    );
    assert!(
        host.create(new_request(&repository, false))
            .await
            .unwrap()
            .is_err()
    );
    fake.on(
        "GET",
        &format!("{AZ}/refs"),
        json!({ "value": [{ "name": "refs/heads/ana/checkout", "objectId": HEAD }] }),
    );
    fake.reply(
        "POST",
        &format!("{AZ}/pullrequests"),
        201,
        &[],
        r#"{"pullRequestId":7}"#,
    );
    let created = host.create(new_request(&repository, false)).await.unwrap();
    assert_eq!(created.unwrap(), url);
    let sent = fake.sent(&format!("POST {AZ}/pullrequests"));
    assert_eq!(sent["targetRefName"], "refs/heads/main");
    fake.on(
        "GET",
        &format!("{AZ}/pullrequests"),
        json!({ "value": [azure_request()] }),
    );
    let summary = host
        .find_for_branch(&rig.source(&remote, "ana/checkout"))
        .await
        .unwrap();
    assert_eq!(summary.unwrap().url, url);
    let board = rig.hosts.board_repository(&remote).await.unwrap();
    let (_, again) = rig.hosts.for_repository(&board).await.unwrap().unwrap();
    assert_eq!(again, repository);
}

#[tokio::test]
async fn azure_failures_are_told_apart() {
    let (rig, url) = azure().await;
    fails_in_words(&rig, &url, &format!("{AZ}/pullrequests/7")).await;
}

#[tokio::test]
async fn azures_sign_in_page_is_a_refused_token() {
    let rig = Rig::new().await;
    rig.fake.reply(
        "GET",
        "/acme/_apis/connectionData",
        203,
        &[],
        "<html>Sign in</html>",
    );
    let error = rig.connect(CodeHostKind::Azure, TOKEN).await.unwrap_err();
    assert!(
        error.starts_with("Azure DevOps didn't accept this token."),
        "{error}"
    );
}
