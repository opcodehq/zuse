# Browser cloud entry

The edge (`https://code.zuse.sh`) serves the Solid client and forwards `/api/*`
and `/v1/*` to the cloud API (`https://api-rust.zuse.sh`). The browser uses one
origin (`https://code.zuse.sh`) for its session cookie, RPC, sign-in callback,
and cloud API. No local engine or paired computer is required. Private computer
links remain an optional way to connect an existing computer.

## Deploying with the existing Hetzner cloud API (recommended)

`zuse-cloud-api` compiles the `hosted-browser` feature by default, and stays
disabled until `ZUSE_CLOUD_BROWSER_ORIGIN` is set.

1. On the production API service (`api.env` or `runtime.env`), set:

   ```text
   ZUSE_CLOUD_BROWSER_ORIGIN=https://code.zuse.sh
   ```

   `ZUSE_CLOUD_BROWSER_ASSETS` is not needed when Cloudflare serves the client.
   `API_ISSUER` stays `https://api-rust.zuse.sh`, so desktop, mobile, sandbox
   runtimes, and browser cloud-chat gateway tickets all share the same API
   issuer, while API-root returns (billing, plugin OAuth) redirect to
   `https://code.zuse.sh/app/`.

2. Register `https://code.zuse.sh/app/` as a redirect URI for the deployment's
   public `WORKOS_CLIENT_ID`.

3. On the `zuse-web-solid` Cloudflare Worker, set `ZUSE_CLOUD_BROWSER_UPSTREAM`
   to `https://api-rust.zuse.sh` (an origin only, without credentials, path,
   query, or fragment). `wrangler.jsonc` has `"keep_vars": true`, so dashboard
   variables are preserved across web deployments.

## Self-hosted single-container build (optional)

To serve the browser assets directly from `zuse-cloud-api` without Cloudflare:

```sh
docker build -f infra/cloud/browser.Dockerfile -t zuse-cloud-browser .
```

The image sets `ZUSE_CLOUD_BROWSER_ASSETS=/opt/zuse/browser`. Set
`ZUSE_CLOUD_BROWSER_ORIGIN` and `API_ISSUER` to the container's HTTPS origin.

The controller currently keeps sessions in memory: an API restart requires
sign-in again. Browser sessions share one controller process; replicas need
session affinity. These remain deployment limitations, not durable-login claims.

Validation:

```sh
cd apps/web-solid
bun run typecheck
bun run lint
bun run test
bun run test:edge
bun run e2e:connection
bun run e2e:web-workspace
```

The browser fixture validates navigation and account isolation without paid
compute or a real identity-provider login. Live sign-in, repository connection,
and a cloud task must also pass against the configured deployment before release.
