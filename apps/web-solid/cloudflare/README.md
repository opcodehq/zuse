# Browser cloud entry

The edge serves the client and forwards `/api/*` and `/v1/*` to the cloud API.
The browser uses the same origin for its session cookie, RPC, sign-in callback,
and cloud API. No local engine is required. Private computer links remain an
optional way to connect an existing computer.

Build the backend from the repository root:

```sh
docker build -f infra/cloud/browser.Dockerfile -t zuse-cloud-browser .
```

Use that image with the existing API deployment's database, identity, storage,
and worker settings. On the API service set:

```text
ZUSE_CLOUD_BROWSER_ORIGIN=https://code.zuse.sh
CLOUD_PUBLIC_API_URL=https://code.zuse.sh
```

The image sets `ZUSE_CLOUD_BROWSER_ASSETS=/opt/zuse/browser` and compiles the
`hosted-browser` feature. Register `https://code.zuse.sh/app/` as a redirect URI
for the deployment's public `WORKOS_CLIENT_ID`. The backend's HTTPS address
must reach this deployment directly, without redirecting back to the edge.

Set the edge's `ZUSE_CLOUD_BROWSER_UPSTREAM` to that backend HTTPS origin through
Wrangler configuration or the deployment environment. Dashboard variables are
preserved across web deployments. It must be an origin only,
without credentials, a path, query, or fragment. Deploy the edge through the
existing web workflow. Missing configuration or a backend without browser support
returns an unavailable state; it never asks web users to start a local server.

The controller currently keeps sessions in memory: an API restart requires
sign-in again. Browser sessions share one controller process; replicas need
session affinity. These remain deployment limitations, not durable-login claims.

Validation:

```sh
bun run typecheck
bun run lint
bun run test
node --test cloudflare/worker.test.mjs
bun run e2e:connection
bun run e2e:web-workspace
```

The browser fixture validates navigation and account isolation without paid
compute or a real identity-provider login. Live sign-in, repository connection,
and a cloud task must also pass against the configured deployment before release.
