# Zuse marketing site

The new zuse.sh, built with [Astro](https://astro.build) and deployed to
Cloudflare Workers with `@astrojs/cloudflare`. It replaces `apps/website`
page by page; until it does, `apps/website` keeps serving production.

Pages are static by default. Routes that need the request, such as
`/download` (which picks the installer for the visitor's OS and CPU), opt out
with `export const prerender = false` and run in the Worker.

## Commands

```bash
bun install
bun run dev      # http://localhost:4321
bun run check    # astro check (TypeScript and .astro files)
bun run test     # vitest
bun run build    # static pages + Worker in dist/
bun run preview  # build, then serve the Worker locally with Wrangler
```

## Layout

- `src/styles/global.css`: theme tokens (light by default, `.dark` on
  `<html>`), Geist and Geist Mono, and the shared button and container utilities.
- `src/layouts/Base.astro`: document head, header and footer.
- `src/components/site/`: header, footer, theme toggle and download button.
  These are plain Astro with small inline scripts, so they ship no framework code.
- `src/components/demos/`: the interactive landing demos, loaded as React
  islands with `client:visible`.
- `src/components/stageshow/kit/`: the [Stageshow](https://github.com/benjitaylor/skills)
  kit (MIT, see `src/components/stageshow/LICENSE`), vendored for the
  product demos. Its bundled third-party brand artwork was removed.
