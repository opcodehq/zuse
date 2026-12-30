// The page around an MCP server's view. Its headers name what the view may reach, like `shell_headers` in
// crates/mcp-apps/src/domains.rs, so they depend on the request and can't come from the _headers file.
async function viewPage(url, env) {
  const response = await env.ASSETS.fetch(new URL("/mcp-view", url));
  const origins = (url.searchParams.get("allow") ?? "").split(",")
    .filter(origin => /^(https|wss):\/\/(\*\.)?[a-z0-9._-]+(:\d+)?$/.test(origin)).map(origin => `"${origin.replace(/^wss/, "https")}"`);
  const headers = new Headers(response.headers);
  headers.set("connection-allowlist", `(${["response-origin", ...new Set(origins)].join(" ")});webrtc=allow`);
  headers.set("cross-origin-embedder-policy", url.searchParams.get("embedder") === "credentialless" ? "credentialless" : "require-corp");
  headers.set("x-content-type-options", "nosniff");
  headers.set("referrer-policy", "no-referrer");
  headers.set("cache-control", "no-cache");
  return new Response(response.body, { status: response.status, headers });
}

// The browser keeps one origin for its session cookie, account callback, RPC and cloud API.
export default {
  async fetch(request, env) {
    const url = new URL(request.url);
    if (url.pathname === "/mcp-view.html") return viewPage(url, env);
    // A chat link opens its own small page. Its secret is after the #, so it never reaches this code.
    if (url.pathname.startsWith("/j/")) return env.ASSETS.fetch(new Request(new URL("/share", url), request));
    const unavailable = () => Response.json({ controllerUnavailable: true, message: "The cloud workspace service is unavailable. Please try again shortly." }, {
      status: 503,
      headers: { "cache-control": "no-store", "retry-after": "5" },
    });
    let upstream;
    try {
      upstream = new URL(env.ZUSE_CLOUD_BROWSER_UPSTREAM);
      if (upstream.protocol !== "https:" || upstream.username || upstream.password || upstream.pathname !== "/" || upstream.search || upstream.hash || upstream.origin === url.origin) return unavailable();
    } catch { return unavailable(); }
    upstream.pathname = url.pathname;
    upstream.search = url.search;
    try {
      // Preserve Origin, cookies, bodies and WebSocket upgrades; never follow redirects with credentials.
      const response = await fetch(new Request(upstream, request), { redirect: "manual" });
      if (url.pathname === "/api/session/check" && [404, 405].includes(response.status)) return unavailable();
      return response;
    } catch { return unavailable(); }
  },
};
