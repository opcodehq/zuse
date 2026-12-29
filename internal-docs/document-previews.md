# Word, spreadsheet and book previews

The desktop Files pane shows `.docx`, `.xlsx` and `.epub` files, and the
macro-enabled `.docm` and `.xlsm`, whose macros are never read. Previews are
read-only. Other binary files keep the message they had.

## Reading

`files/binary_preview.rs` reads the file the way [PDF previews](pdf-previews.md)
do: whole, with `ReadWorkspaceFileChunk`, from the engine that owns the chat,
up to 32 MiB. It works the same on this computer, a paired one and a cloud
computer, and needs no host method of its own.

`crates/document-reader` opens the bytes off the UI thread. It knows nothing of
the UI and builds for `wasm32-unknown-unknown`, so the web client can use it
later.

| Module | What it does |
| --- | --- |
| `package` | The ZIP archive all three formats share, its limits, and the relationships of Office files |
| `xml` | XML as small trees, strict for Office files and forgiving for the pages of books |
| `blocks` | Builds a section out of blocks, nests lists and splits what is too large to draw at once |
| `word` | Styles, numbering, runs, links, fields, tables and pictures |
| `epub` | Reading order, contents, pages and the part of CSS that marks emphasis |
| `sheet` | Rows, cells, number formats and dates |

`Document::open` returns text or a workbook. A chapter, sheet or image is read
when it is asked for.

## Showing

Text comes out as the blocks of `crates/markdown`, so `MarkdownPreview` draws
it, with selection, copying, links and enlarged images. Two things were added
to those blocks: underline, and lists whose items carry their own label, such
as `iv.` or `2.1`. The Markdown parser produces neither.

`files/sheet_grid.rs` draws a sheet. It lays out only the rows and columns in
view. Text runs on over empty cells as in a spreadsheet. A number never does:
its column is made wide enough, because part of a number reads as another one.
A title, which stands alone in its row or in merged cells, widens its column
only by what doesn't fit over the columns it can run on over.

`files/document_preview.rs` holds the open file, the chapter or sheet on show
and the place in it. The place survives a file that changes on disk and a pane
that is hidden and shown again. Hiding the pane releases the file.

Images load when their row is drawn. At the preview's 64 MiB limit, images in
view replace those out of view. Markdown files use the same rule, and still
load their first 32 images ahead.

## Untrusted files

- An archive may have 10,000 entries, and one part may unpack to 64 MiB. The
  bytes that come out are counted. Sizes the archive declares are not used.
- XML may nest 128 deep, and one paragraph, table or row may have 500,000
  elements and attributes. Entities a file declares are never expanded.
- Paths resolve inside the archive or lead nowhere. Links open only on a click,
  and only `http`, `https` and `mailto` ones. Images on the web are never
  loaded. They show as a link.
- A section keeps up to 48 MiB of text and formatting, a sheet 10,000 rows, 256
  columns and 500,000 cells. Past that the preview says it is incomplete.
- A damaged, encrypted or oversized file ends in a message with Retry. The
  header keeps Download and Open in.

`hostile_tests.rs` covers these limits. It also changes and removes every byte
and character of a small file of each kind and checks that nothing panics.

## Left out

- Headers, footers, notes, comments, equations and drawn shapes in Word files,
  and drawings inside the pages of books. Tracked changes read as accepted.
- Charts, pictures and colors in spreadsheets. A negative number that only its
  color tells apart gets a minus. Cells merged over several rows show their text
  in the first one. Formulas show the result saved with them. One that was never
  calculated shows the formula.
- Fonts, scripts, audio and video in books. Books with copy protection say so.
- `.xls` and `.ods`. The usual reader for them is calamine. None of its releases
  from 0.33 to 0.41 matches both `zip` 7.2 and `quick-xml` 0.41, so it would add
  a second copy of one or both. It also allocates every cell between the first
  and the last one of an `.xls` sheet when it opens the file, so a small file
  with two cells far apart can use up the memory.

## Checking a change

- `python3 scripts/cargo_dev.py test -p zuse-document-reader`
- `python3 scripts/cargo_dev.py check -p zuse-document-reader --target wasm32-unknown-unknown`
- `python3 scripts/cargo_dev.py test -p zuse-ui --lib files::`
- `python3 scripts/cargo_dev.py run -p zuse-ui --example document-preview-fixture --features appshots-fixture,browser-fixture -- <directory>`
  writes captures of the real Files pane, read through a real engine. Set
  `FIXTURE_FILES` to a folder to look through documents of your own.
