---
name: blog-article
description: Write or rewrite a Zuse blog article with plain explanations and simple visuals. Use when asked to create, improve, expand, clean up or illustrate a post in apps/marketing/src/content/blog.
---

# Blog article

Write for a developer who arrived from a search and may be new to coding
agents. They want to understand one idea, choose something, and do it.

Posts are `apps/marketing/src/content/blog/<slug>.mdx`. Paths below are relative
to `apps/marketing`. Read `review-diffs-from-multiple-agents.mdx` (a guide) or
`free-codex-alternatives.mdx` (a roundup) first; they show the target style.

## 1. Plan

List the questions this reader would ask, in order. That list is the outline.
For a rewrite, also list every fact, limit and link in the old post, so you can
check at the end that none was lost or bent.

## 2. Check facts

- Check each claim about a product, price, flag or behaviour against a primary
  source, and link it: official docs, the vendor's site, or this repo
  (`apps/docs` and the code for Zuse, `src/lib/pricing.ts` for prices).
- Can't verify it? Leave it out.
- Keep the qualifier. "Experimental" never becomes "supported".
- Say "we ran" or "we tested" only if you did, and paste real output.
- In comparisons, be fair. Say "We make Zuse", where Zuse stops, and who
  shouldn't pick it. Other products' names belong in the post only: leave them
  out of commits, PR text and code comments outside that post's folder.

## 3. Write

- Answer the main question in the first two or three sentences.
- Explain the basic idea before details: what it is, why the problem exists,
  what to do.
- Define a term in a few plain words the first time it appears.
- Use "you", contractions, everyday words, and paragraphs of one to three
  sentences. Casual, without slang, jokes or hype. No em dashes.
- Headings say what the section tells you.
- Say each fact once, in the place it helps most.
- Table cells are a few words. A long cell belongs in prose.
- Length comes from useful things: a worked example, how to read an output,
  common mistakes, a checklist, costs worked out.

Frontmatter: copy the shape from a recent post (schema in
`src/content.config.ts`). `seoTitle` is 53 characters at most. `timeToRead` is
the word count divided by 230. FAQ answers must agree with the body.

## 4. Add visuals

A visual is a picture, not text in a box. If it still needs sentences to make
sense, write the sentences and drop the box.

Import from `@/components/blog/kit/<Name>.astro`; props are typed in each file.

| Component | Use it for |
| --- | --- |
| `AnswerTiles` | "If this is you, pick that". 2 or 4 tiles |
| `StepFlow` | A process of 3 to 5 steps, two to four words under each |
| `TickGrid` | Yes/no comparisons. A short note only where a tick misleads |
| `BarList` | A few real numbers in one unit. Light up the one that matters |
| `WorktreeSplit` | Why two agents need separate worktrees |
| `Callout` | One thing not to miss. At most 2 or 3 per post |

Icons are the names in `src/components/pages/pixel-icons.ts`, at 16 or 32px.
Agent and product logos are the `BrandName`s in `src/components/demos/brands.tsx`.

When an idea is hard to picture, draw it: one post-specific `.astro` file in
`src/components/blog/<slug>/`. Good models are `BranchOverlap`, `PriceBreak`,
`HandoffPicture` and `AppPlusModel`.

- A few words per label, one idea per picture.
- Fills from `--tile*`, no borders or shadows. `--accent` marks the one thing
  to notice; don't use it for something broken (use `--ink` as the fill).
- Static HTML, CSS and SVG. Add a text equivalent for anything only drawn.
- Must work in dark mode and at 360px wide.

Use about 4 to 7 visuals, tables included. Put text between them, and don't
repeat a table as a picture. Extend the kit only for something several posts need.

## 5. Check

Run from the repo root, with the dev server up (`bun run dev` in
`apps/marketing`; Astro needs the Node version it asks for):

```bash
.agents/skills/blog-article/scripts/preview-post <slug>            # whole post
.agents/skills/blog-article/scripts/preview-post <slug> --visuals  # visuals only
```

It saves desktop, dark and phone images and prints their paths. Open them and
look: nothing clipped, squeezed or overlapping, and each visual makes sense
without the text around it.

Then read the post top to bottom as that first-time reader and cut what is slow.
For a rewrite, compare it with the fact list from step 1. Finish with
`bun run check`, `bun run test` and `bun run build` in `apps/marketing`.

## Several posts at once

Use one agent per post, each owning only its post and `src/components/blog/<slug>/`.
One agent owns the kit and the dev server. Afterwards, check that posts
mentioning the same product agree on its facts.
