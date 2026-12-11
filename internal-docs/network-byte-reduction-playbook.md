# Network Byte Reduction (NBR) & Hill-Climbing Playbook

Practical guide for agents and contributors continuing bandwidth, round-trip, and slow-link (`2G`/`3G`/cellular) improvements across Zuse. Every claim below reflects code and fixture measurements from PRs `#714`–`#757`; benchmark figures come from unit and integration fixtures rather than production telemetry.

## 1. The Hill-Climbing Loop

Hill climbing is a disciplined local-search loop—not ad-hoc tweaking:

1. **Pick one concrete bottleneck and metric** (wire bytes, HTTP round trips, cold-boot transfer size, timeout survival on stalled links).
2. **Write a repeatable baseline measurement first** inside the crate or client test suite (`MEASURED_*` log line + regression assertion), using realistic representative payloads.
3. **Make one focused, backward-compatible change.** Keep older clients and older servers working cleanly without flag days.
4. **Re-measure and keep only what moves the needle.** Revert changes that add complexity for marginal (<5%) savings.
5. **Know when to switch hills.** Early steps on a wire-bytes hill save 50–98%. Once responses are delta-encoded, ETagged, and stream-compressed, shaving another 2% off JSON keys hits diminishing returns—either **eliminate the request** (`304`, targeted events, cursor revalidation, local cache) or **change hills** (DB/R2 latency, cold-start time, client rendering, timeout resilience).

### Prioritization Ladder

Attack inefficiencies from top to bottom because each layer multiplies the ones below it:

1. **Eliminate the request (`0 B` / `0`–`1` RTT):** HTTP `ETag` / `If-None-Match` (`304`), targeted event invalidation instead of full-catalog refetches, cursor validators (`not-modified`), `includeWorkspace=true` coalescing, local LRU/disk caches.
2. **Shrink semantically:** keyed list deltas (`reset` / `upsert` / `remove` / `order` / `count`), prefix-page upload deduplication, `projectionOnly=true` (avoiding duplicate plaintext+sealed copies), `#[serde(default, skip_serializing_if = ...)]` on entity defaults, lazy-loading cold-boot assets (CJK fonts).
3. **Batch and compress:** ready-frame NDJSON coalescing (`batch-ndjson-v1`), stateful per-connection zlib (`deflate-stream-v1`) on WebSockets, static-dictionary stateless per-frame deflate (`deflate-dict-v1`) on resumable paired links, HTTP gzip, Brotli-11 `.br`/`.gz` static asset sidecars + 1-year `immutable` caching.
4. **Harden for constrained / 2G links:** avoid sub-RTT or packet-loss-sensitive write/handshake timeouts, keep async frame decoders cancel-safe inside `select!` loops, enforce strict upfront size caps against decompression bombs.

## 2. How to Execute an NBR PR (Agent Workflow)

- **One cohesive concern per branch/PR** (`nbr/<area>` or `docs/<area>`), branched from fresh `origin/main`.
- **Negotiate opt-in capabilities cleanly:**
  - WebSocket streams (`?rpcCompression=deflate-stream-v1` on `/api/rpc` and `/api/account-rpc`, `?compression=deflate-stream-v1` + `x-zuse-gateway-compression` on Cloud Gateway) leave plain `Message::Text` active for legacy clients.
  - List watches negotiate `{ "delta": true }` per subscription and fall back seamlessly when a peer emits a legacy JSON array.
  - Paired links negotiate `Codec::offered_caps()` (`["deflate-dict-v1", "lz4"]`) and `CAP_BATCH_NDJSON_V1` (`batch-ndjson-v1`) inside `AttachRequest.caps` / `AttachReply.caps`.
- **Add deterministic `MEASURED_*` assertions** to unit/integration tests so CI guards against regressions (for example: asserting compressed wire bytes stay `< 20%` of raw, or `304` returns `0` body bytes).
- **Check `Cargo.lock` hygiene** when compiling offline: `git diff --exit-code Cargo.lock` must stay clean (avoid unapproved crate additions; workspace `flate2` + Darwin `zlib` + Web `DecompressionStream` cover Rust, iOS, and browser targets).
- **Clean local Cargo target caches** (`debug/` and `browser/`) when disk gets tight on multi-crate test runs.
- **Self-review + CodeRabbit loop before squash-merge:** check CI status (`gh pr checks`) and inline review comments (`gh api repos/opcodehq/zuse/pulls/<pr>/comments`), fix every valid issue locally, re-run verification after the final edit, push, reply on review threads, wait for green CI, and `gh pr merge <pr> --squash --delete-branch`.

## 3. Architecture & Wire-Contract Map

| Layer / Surface | Key Files & Symbols | Mechanism | PRs |
|---|---|---|---|
| **Static asset precompression & caching** | `scripts/precompress-web.mjs`, `scripts/build-web.sh`, `crates/serve/src/assets.rs`, `crates/serve/src/hosted.rs`, `apps/web-solid/vite.config.ts` | Brotli-11 `.br` & Gzip-9 `.gz` sidecars; `ServeDir::precompressed_br().precompressed_gzip()`; hex-hashed filenames get `immutable` 1-yr cache, HTML gets `no-cache` | [#714](https://github.com/opcodehq/zuse/pull/714), [#727](https://github.com/opcodehq/zuse/pull/727), [#745](https://github.com/opcodehq/zuse/pull/745) |
| **WASM cold-boot assets & entity schema** | `crates/viewport/src/language_fonts.rs`, `apps/web/src/{main,connection,drafts,history_cache}.rs`, `apps/web/index.html`, `crates/ui/src/attachments.rs`, `crates/protocol/src/entities.rs` | On-demand CJK font fetching (`lazy_fonts`), lossless `CompressionType::Default` PNGs, `skip_serializing_if` on default entity fields | [#727](https://github.com/opcodehq/zuse/pull/727) |
| **Stream WS compression (`deflate-stream-v1`)** | `crates/rpc/src/deflate_stream.rs`, `crates/serve/src/{lib,hosted,managed}.rs`, `crates/rpc/src/{managed,cloud}.rs`, `crates/cloud/src/{gateway,routes}.rs`, `crates/protocol/src/cloud_gateway.rs` | `ZD` + `u32 LE` + zlib sync-flush framing with upfront `max_bytes` bomb check; ready-frame batching (32–64 KiB) before compression; `SOCKET_WRITE_TIMEOUT` (`15s`) & `20s` auth/pong bounds | [#714](https://github.com/opcodehq/zuse/pull/714), [#720](https://github.com/opcodehq/zuse/pull/720), [#756](https://github.com/opcodehq/zuse/pull/756) |
| **Browser & iOS WS stream decoding** | `apps/web-solid/src/core/{rpc-compression.ts,transport.ts}`, `apps/web-solid/src/features/connection/account.ts`, `apps/web/src/socket.rs`, `apps/ios/Sources/ZuseCore/AccountTransport.swift` | Solid `DecompressionStream` + `createOrderedFrameReceiver` FIFO ordering; WASM cancel-safe `pending_text`; iOS Darwin `zlib` `DeflateStreamDecoder` + `\n` batch splitting + `20s` bounds | [#728](https://github.com/opcodehq/zuse/pull/728), [#745](https://github.com/opcodehq/zuse/pull/745), [#756](https://github.com/opcodehq/zuse/pull/756), [#757](https://github.com/opcodehq/zuse/pull/757) |
| **Paired link codec & batching** | `crates/remote/src/{session,link}.rs`, `crates/rpc/src/paired_link.rs`, `crates/serve/src/paired_session.rs` | Stateless per-frame `Codec::DeflateDictV1` (`PROTOCOL_DICT`) + `CAP_BATCH_NDJSON_V1` eager coalescing in `OutboundQueue { rx, pending }` (0 ms added delay, preserves `Resume` replay) | [#721](https://github.com/opcodehq/zuse/pull/721), [#744](https://github.com/opcodehq/zuse/pull/744), [#745](https://github.com/opcodehq/zuse/pull/745) |
| **Keyed delta list watches** | `crates/engine/src/{rpc.rs,rpc/list_watch.rs}`, `crates/protocol/src/list_delta.rs`, `crates/viewport/src/{connection,access,zappers,lib}.rs`, `apps/web-solid/src/core/{store,connection}.ts` | Opt-in `{ delta: true }` across `WatchChats`, `WatchSessions`, `WatchSpaces`, `WatchDevices`; atomic validation (`list_delta::apply`, `apply_typed`, `applyListUpdate`) with auto-resubscribe on `ListDesync` | [#743](https://github.com/opcodehq/zuse/pull/743), [#756](https://github.com/opcodehq/zuse/pull/756) |
| **Cloud HTTP gzip, ETag `304` & targeted events** | `crates/cloud/src/routes.rs`, `crates/engine/src/{cloud.rs,cloud/sidebar_cache.rs}`, `crates/viewport/src/{cloud.rs,cloud/account_events.rs,cloud/sync.rs,cloud/transport.rs}`, `apps/ios/Sources/ZuseCore/CloudClient.swift` | Route-filtered HTTP gzip + `conditional_json_response` weak ETag `304` (`/v1/cloud/workspaces`, `/v1/cloud/context`, `/v1/cloud/agents`, `/v1/cloud/capabilities`, `/v1/environments`, `/v1/cloud/github`); single-workspace event invalidation; `CloudScopedCache` on iOS; `256 KiB` linear sidebar cache | [#715](https://github.com/opcodehq/zuse/pull/715), [#716](https://github.com/opcodehq/zuse/pull/716), [#740](https://github.com/opcodehq/zuse/pull/740), [#756](https://github.com/opcodehq/zuse/pull/756) |
| **1-RTT Cloud history, cursor revalidation & prefix dedup** | `crates/cloud/src/runtime/{task_history,transcript}.rs`, `crates/cloud/src/{runtime,transcript}.rs`, `crates/cloud-projection/src/{lib,cache,reader}.rs`, `crates/cloud-runtime/src/projection.rs`, `apps/web-solid/src/features/plugins-cloud/cloud/state.ts`, `apps/ios/Sources/ZuseCore/CloudHistory.swift` | `includeWorkspace=true`, `projectionOnly=true`, `knownGeneration`/`knownEpoch`/`knownVersion` -> `"source": "not-modified"`; SHA-256 unchanged prefix-page dedup (`preservedPrefixCount`); client cursor LRU caches | [#719](https://github.com/opcodehq/zuse/pull/719), [#725](https://github.com/opcodehq/zuse/pull/725), [#728](https://github.com/opcodehq/zuse/pull/728), [#757](https://github.com/opcodehq/zuse/pull/757) |

## 4. Verified Measurement Scorecard

| PR | Benchmark / Integration Fixture | Before | After | Reduction |
|---|---|---:|---:|---:|
| [#714](https://github.com/opcodehq/zuse/pull/714) | Hosted `/api/rpc` `StreamChat` (24 chunks) | 5,904 B | 406 B | **-93.1%** |
| [#714](https://github.com/opcodehq/zuse/pull/714) | Hosted `/app/` JS asset (raw vs gzip) | 4,160 B | 128 B | **-96.9%** |
| [#715](https://github.com/opcodehq/zuse/pull/715) | `/v1/cloud/workspaces` (30 workspaces, gzip & `304`) | 7,886 B | 560 B / 0 B | **-92.9% / -100%** |
| [#716](https://github.com/opcodehq/zuse/pull/716) | Single workspace/chat account event | 2 full RPCs | 1 row (`CLOUD_WORKSPACE`) | Revocations **-> 0** |
| [#719](https://github.com/opcodehq/zuse/pull/719) | Cloud chat head open (2→1 RTT, `projectionOnly`, `not-modified`) | 3,603 B | 1,738 B / 793 B | **-51.8% / -78.0%** |
| [#720](https://github.com/opcodehq/zuse/pull/720) | `/api/account-rpc` 3 echoed transcript RPCs (`deflate-stream-v1`) | 12,696 B | 446 B | **-96.5%** |
| [#720](https://github.com/opcodehq/zuse/pull/720) | Cloud Gateway bidirectional RPC (`deflate-stream-v1`) | 14,346 B | 690 B | **-95.2%** |
| [#721](https://github.com/opcodehq/zuse/pull/721) | Paired single `StreamChat` frame (`deflate-dict-v1` vs raw / `lz4`) | 599 B / 522 B | 184 B | **-69.3% / -64.8%** |
| [#725](https://github.com/opcodehq/zuse/pull/725) | Cloud projection gzip tuning (`fast` -> `default`) | 1,342 B | 991 B | **-26.2%** |
| [#725](https://github.com/opcodehq/zuse/pull/725) | Multi-turn transcript upload prefix dedup (Turns 2–3) | 24,150 B | 8,393 B | **-65.2%** |
| [#727](https://github.com/opcodehq/zuse/pull/727) | WASM CJK font deferral (6 fonts moved to lazy assets) | in WASM bundle | deferred | **-5.78 MB** Brotli (`-10.25 MB` raw) |
| [#727](https://github.com/opcodehq/zuse/pull/727) | Lossless PNG attachment (`Fast` -> `Default`) | 329,651 B | 71,959 B | **-78.2%** |
| [#727](https://github.com/opcodehq/zuse/pull/727) | Default entity JSON trimming | 4,197 B | 2,742 B | **-34.7%** |
| [#728](https://github.com/opcodehq/zuse/pull/728) | `web-solid` `deflate-stream-v1` RPC + NDJSON batching | 5,416 B | 709 B | **-86.9%** |
| [#740](https://github.com/opcodehq/zuse/pull/740) | iOS `/v1/cloud/workspaces` (12 workspaces) `304` revalidation | full JSON | 0 B body | **-100%** |
| [#743](https://github.com/opcodehq/zuse/pull/743) | Engine `WatchSpaces` single-row delta (50 spaces) | 8,356 B | 198 B | **-97.6%** |
| [#743](https://github.com/opcodehq/zuse/pull/743) | `web-solid` `WatchChats` + `WatchSessions` delta (60 rows) | 36,322 B | 630 B | **-98.3%** |
| [#744](https://github.com/opcodehq/zuse/pull/744) | Paired 20-item burst (`DeflateDictV1` unit / E2E WS) | 1,933 B / 2,218 B | 218 B / 477 B | **-88.7% / -78.5%** (`-85%` frames) |
| [#745](https://github.com/opcodehq/zuse/pull/745) | Solid dist asset precompression fixture (Brotli-11) | 40,436 B | 547 B | **-98.6%** |
| [#756](https://github.com/opcodehq/zuse/pull/756) | Typed `list_delta::apply_typed` single-row delta (40 spaces) | 4,101 B | 132 B | **-96.8%** |
| [#757](https://github.com/opcodehq/zuse/pull/757) | iOS `DeflateStreamDecoder` multi-frame stream (`zlib`) | 5,562 B | 398 B | **-92.8%** |
| [#757](https://github.com/opcodehq/zuse/pull/757) | iOS `CloudHistory` `not-modified` revalidation (25 messages) | 4,420 B | 107 B | **-97.6%** |

## 5. Pitfalls & Agent Guardrails

These bugs were caught and fixed during reviews in `#714`–`#757`—check them explicitly in future changes:

- **Never compress secret-bearing HTTP responses (BREACH oracle):** `crates/cloud/src/routes.rs` excludes `/data-key`, `/workload-secrets`, `/source-credential`, `/grant`, `/bootstrap`, `/dpop-token`, `/ticket`, `/credentials`, `/archive/`, `/assets/`, `/auth`, `/gateway`, `/events`, `/watch`, `/providers/`, `/agents/`, `/plugins/`, `/webhook`, and `/oauth` via `SkipCompression`. Use `"/agents/"` (with trailing slash) so secret subpaths stay uncompressed while catalog `/v1/cloud/agents` compresses safely.
- **Keep stateful async stream decoders cancel-safe:** `apps/web/src/socket.rs` runs `Socket::receive()` inside `futures::select_biased!`. Store in-flight `decode_compressed_bytes` futures in `self.pending_text` rather than awaiting them on the stack; otherwise a sibling branch firing drops the frame and permanently desyncs `deflate-stream-v1`.
- **Keep async browser decoding ordered:** `apps/web-solid/src/core/rpc-compression.ts` routes mixed binary (`DecompressionStream`) and synchronous text frames through `createOrderedFrameReceiver` so fast text frames never overtake slower binary frames.
- **Authorize before returning `304`, and scope caches tightly:** Every ETag handler calls `state.access(...)` before `conditional_json_response`. Both Rust (`crates/engine/src/cloud.rs`) and Swift (`CloudScopedCache` in `CloudClient.swift`) key caches by session, origin, workspace/organization ID, and token identity/digest, clearing them on mutations (`POST`/`PUT`/`DELETE`/`PATCH`), `401`/`403`, and sign-out.
- **Guard `not-modified` against head/page gaps:** `crates/cloud/src/runtime/task_history.rs` performs a key-only `COUNT(*)` across the opening page before answering `"source": "not-modified"`, so a checkpoint fallback is never masked when the head metadata was skipped (>2 MiB).
- **Keep paired-session codecs stateless:** `crates/remote/src/session.rs` resets its deflate dictionary per message rather than using a cross-message sliding window, because `Resume` replays unacknowledged ciphertext records across replacement sockets without reconstructing prior stream state.
- **Audit every consumer and resubscribe path when turning on deltas:** Enabling `{ "delta": true }` on a method requires updating secondary handlers (`crates/viewport/src/zappers.rs` in addition to `lib.rs`) AND preserving `{ "delta": true }` on targeted resubscribes (`crates/viewport/src/access.rs`). Also handle `\n`-delimited batched frames wherever single JSON lines were assumed (for example, guarding single-line `Control` checks with `!text.contains('\n')`).
- **Platform verification caveats on macOS dev machines:**
  - `apps/web-solid` `bun run typecheck` fails locally on case-insensitive APFS due to `Onboarding.tsx` vs `onboarding.ts`; Linux CI (`web-solid-cloudflare`) runs authoritative `tsc --noEmit`.
  - `apps/web` `wasm32-unknown-unknown` compiles on Linux CI (`dtolnay/rust-toolchain@nightly`) or locally with `RUSTC_BOOTSTRAP=1`.
  - Keep iOS shared logic inside existing files in `apps/ios/Sources/ZuseCore/` (or update Xcode project membership too) and run `ruby apps/ios/scripts/check-project.rb` + `bash apps/ios/scripts/test-portable.sh`. Guard Darwin-only frameworks like `zlib` with `#if canImport(zlib)` so Ubuntu `portable` CI still passes.
  - `apps/android` currently has no JDK or Android CI workflow in this repo, so Kotlin changes are deferred until Android build/test tooling is wired up.

## 6. Next Hills to Climb

1. **Android parity (once JDK/Gradle CI is added):**
   - Negotiate `?rpcCompression=deflate-stream-v1` + `java.util.zip.Inflater` decoding + `\n` batch splitting + relaxed 2G timeouts in `apps/android/core/src/main/kotlin/sh/zuse/core/AccountSocket.kt`.
   - Add in-memory ETag `304` and `CloudHistory` `not-modified` caching in `apps/android/core/src/main/kotlin/sh/zuse/core/CloudClient.kt`, and migrate `CanonicalWorkspace.kt` / `WorkspaceBrowser.kt` from one-shot snapshots to persistent `{ "delta": true }` watches.
2. **Engine git & workspace watch deltas:** `WATCH_CHECKOUT_DIFFS`, `WATCH_WORKSPACE_GIT_STATUS`, `WATCH_WORKSPACE_FILES`, and `WATCH_PR_WATCHES` in `crates/engine/src/rpc.rs` still push full snapshots on repo changes.
3. **Production telemetry to pick the next hill:** Add client/server p50/p95 histograms (TTFB, chat-open duration, reconnect time, compressed frame ratios) before micro-optimizing wire formats further.
4. **Latency & UI hills:** Postgres query/round-trip shaving on Cloud control-plane handlers, prepared sandbox resume time, and code splitting / virtualized transcript rendering in `apps/web-solid`.
