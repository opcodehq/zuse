// The browser keeps one origin for its session cookie, account callback, RPC and cloud API.
export default {
  async fetch(request, env) {
    const unavailable = () => Response.json({ controllerUnavailable: true, message: "The cloud workspace service is unavailable. Please try again shortly." }, {
      status: 503,
      headers: { "cache-control": "no-store", "retry-after": "5" },
    });
    let upstream;
    try {
      upstream = new URL(env.ZUSE_CLOUD_BROWSER_UPSTREAM);
      if (upstream.protocol !== "https:" || upstream.username || upstream.password || upstream.pathname !== "/" || upstream.search || upstream.hash || upstream.origin === new URL(request.url).origin) return unavailable();
    } catch { return unavailable(); }
    const url = new URL(request.url);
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
