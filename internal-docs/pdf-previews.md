# PDF previews and local downloads

The desktop and browser Files panes render PDF pages explicitly. Desktop uses
its existing native PDF rasterizer and image viewer; the DOM client loads PDF.js
and its bundled worker on demand and paints one page at a time into a canvas.
Neither path needs a browser PDF plugin or opens the document as active HTML.

PDFs use `ReadWorkspaceFileChunk` through the selected chat's owning engine,
including cloud and paired hosts. The first chunk establishes the snapshot;
subsequent chunks pin checkout and content hash and validate size, MIME continuity,
progress and completion. Files are limited to 32 MiB by the existing host contract.
Archived host reads remain refused by the existing service: restore the thread
before opening a PDF. The browser additionally requires the PDF MIME type. Desktop accepts files the
native PDF parser can decode. Page raster dimensions are bounded.

Previous/Next navigation reuses the downloaded bytes. Native previews retain
existing image zoom/pan controls. Closing or suspending a native preview releases
its page and PDF bytes; reopening fetches a fresh snapshot. The browser cancels
obsolete page renders, destroys retired document workers, and prevents late reads
from replacing the selected document. File changes reload through the existing
workspace watch. Invalid or unavailable documents show a retry action.

This is a page viewer: embedded PDF scripts, forms, attachments, document links,
and browser-native PDF controls are not enabled. Password-protected documents
currently fail with a visible error rather than prompting for a password.

## Local downloads

The Files header offers a download-arrow icon for saved files on the execution
host. Its tooltip and accessible label identify the action. Desktop
uses a local Save dialog and publishes the complete file atomically from a private
temporary file in the chosen directory. Cancelling the dialog performs no read.
Transfer failures preserve any existing destination. Browser downloads use an
inert octet-stream URL and the download manager, with progress, cancellation and
visible retryable errors. Both support binary and empty files.

Downloads share the existing 32 MiB host transfer limit and archived-thread
restriction. They transfer saved host bytes, not unsaved editor drafts. Native
source checkout identity is pinned where available; browser reads also pin the
open snapshot's content hash. Rename invalidates a native download control's old
path. Browser target changes invalidate in-flight reads before starting a save.

## Validation

- `bun test src/features/workspace/files/pdf.test.ts`: chunk identity, size,
  progress, cancellation and cross-snapshot refusal.
- `ZUSE_CHROME=/path/to/chrome node e2e/pdf-preview.mjs`: actual PDF worker/canvas,
  red/blue page pixels, bidirectional navigation, malformed-file retry, host
  routing and view disposal. Set `PDF_PREVIEW_PRODUCTION=1` to test bundled assets.
  Optional `PDF_PREVIEW_DOCUMENT=/path/to/document.pdf` also renders a supplied
  document; the current optional scenario expects the 15-page roadmap artifact.
- `ZUSE_CHROME=/path/to/chrome node e2e/file-download.mjs`: the actual Files pane,
  byte-exact browser PDF/binary/empty downloads, cancellation, failure/retry and
  host routing. Optional `PDF_PREVIEW_DOCUMENT` supplies a sample PDF and
  `ZUSE_CAPTURE_DIR` selects the screenshot directory.
- `python3 scripts/cargo_dev.py test -p zuse-ui --lib files::`:
  native raster pixels, owning-host reads, page reuse, suspension/reopen and
  existing image lifetime regressions, local Save-dialog cancellation, remote
  download routing, exact binary saves and preservation after failure.

- `ZUSE_SERVER=/path/to/zuse-cli ZUSE_ASSETS=/path/to/web-build
  ZUSE_CHROME=/path/to/chrome node e2e/file-download-live.mjs`: full production
  application, a separately started real Rust engine and actual filesystem reads.
  Creates a fresh profile and project/chat metadata, opens Files through the UI,
  navigates PDF pages and verifies downloaded bytes against the host files. No
  agents are run and no host responses are mocked. `ZUSE_LIVE_PDF`,
  `ZUSE_LIVE_NOTE` and `ZUSE_CAPTURE_DIR` select existing workspace files and
  screenshot output. The default PDF is the committed two-page test document.

The committed screenshots show this real-engine application scenario using the
workspace's generated roadmap PDF and Markdown. They are captures of the full
application in a fresh local profile, not a signed-in production cloud session.

Browser fixtures use deterministic host responses, not live cloud accounts.
Linux compilation does not establish physical macOS/Windows input acceptance.
