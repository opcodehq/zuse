use super::{escape, file_size};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use std::fmt::Write as _;
use std::io::{Cursor, Read, Seek};

const MAX_ENTRIES: usize = 10_000;
const MAX_METADATA: usize = 2 << 20;
const MAX_IMAGE: u64 = 4 << 20;
const MAX_TEXT: u64 = 128 << 10;

pub(super) fn render(file: impl Read + Seek) -> String {
    let template = include_str!("archive.html");
    let Ok(mut zip) = zip::ZipArchive::new(file) else {
        return template
            .replace("$notice", "Could not read this ZIP archive.")
            .replace("$entries", "");
    };
    let mut entries = String::new();
    let mut metadata = 0;
    let mut budget = 12 << 20;
    let mut attempts = 256;
    let mut truncated = zip.len() > MAX_ENTRIES;
    for i in 0..zip.len().min(MAX_ENTRIES) {
        let Ok(entry) = zip.by_index_raw(i) else {
            truncated = true;
            continue;
        };
        let path = entry.name().replace('\\', "/");
        let escaped = escape(&path);
        metadata += escaped.len() + 128;
        if metadata > MAX_METADATA {
            truncated = true;
            break;
        }
        let size = entry.size();
        let packed = entry.compressed_size();
        let limit = match path
            .rsplit('.')
            .next()
            .unwrap_or("")
            .to_ascii_lowercase()
            .as_str()
        {
            "png" | "jpg" | "jpeg" | "webp" | "gif" => MAX_IMAGE,
            "txt" | "md" | "json" | "csv" | "tsv" | "log" | "xml" | "html" | "js" | "ts"
            | "css" | "rs" | "py" | "toml" | "yaml" | "yml" => MAX_TEXT,
            _ => 0,
        };
        let preview = entry.is_file()
            && limit > 0
            && size <= limit
            && packed <= limit
            && size + packed <= budget
            && attempts > 0;
        drop(entry);
        let _ = write!(
            entries,
            r#"<li data-path="{escaped}" data-size="{}" data-packed="{}">"#,
            file_size(size),
            file_size(packed)
        );
        if preview {
            // Charge failed reads too. Don't trust the declared size during inflation.
            budget -= size + packed;
            attempts -= 1;
            if let Ok(reader) = zip.by_index(i) {
                append_preview(&mut entries, reader, size, limit == MAX_IMAGE);
            }
        }
        entries.push_str("</li>");
    }
    template
        .replace(
            "$notice",
            if truncated {
                "Showing a partial listing."
            } else {
                ""
            },
        )
        .replace("$entries", &entries)
}

fn append_preview(out: &mut String, reader: impl Read, size: u64, image: bool) {
    let mut bytes = Vec::new();
    if reader.take(size + 1).read_to_end(&mut bytes).is_err() || bytes.len() as u64 != size {
        return;
    }
    if image {
        let mime = match image::guess_format(&bytes) {
            Ok(image::ImageFormat::Jpeg) => "jpeg",
            Ok(image::ImageFormat::Png) => "png",
            Ok(image::ImageFormat::WebP) => "webp",
            Ok(image::ImageFormat::Gif) => "gif",
            _ => return,
        };
        let Some((w, h)) = image::ImageReader::new(Cursor::new(&bytes))
            .with_guessed_format()
            .ok()
            .and_then(|reader| reader.into_dimensions().ok())
        else {
            return;
        };
        if u64::from(w) * u64::from(h) <= 24_000_000 {
            let _ = write!(out, "data:image/{mime};base64,{}", STANDARD.encode(&bytes));
        }
    } else if let Ok(text) = std::str::from_utf8(&bytes)
        && !text.contains('\0')
    {
        let _ = write!(out, "<span>{}</span>", escape(text));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write as _;

    #[test]
    fn archive_content_is_inert() {
        let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
        for path in ["docs/\"><img>.html", "fake.png", "unknown.bin"] {
            zip.start_file(path, zip::write::SimpleFileOptions::default())
                .unwrap();
            zip.write_all(b"</span><script>oops()</script>").unwrap();
        }
        let page = render(zip.finish().unwrap());
        assert!(page.contains("docs/&quot;&gt;&lt;img&gt;.html"));
        assert_eq!(page.matches("&lt;script&gt;oops()").count(), 1);
        assert!(!page.contains("<script>oops()"));
    }

    #[test]
    fn inline_raster_preview() {
        let mut bytes = Cursor::new(Vec::new());
        image::DynamicImage::new_rgb8(2, 2)
            .write_to(&mut bytes, image::ImageFormat::Png)
            .unwrap();
        let bytes = bytes.into_inner();
        let mut out = String::new();
        append_preview(&mut out, bytes.as_slice(), bytes.len() as u64, true);
        assert_eq!(
            out,
            format!("data:image/png;base64,{}", STANDARD.encode(bytes))
        );
    }

    #[test]
    fn preview_rejects_wrong_lengths() {
        for declared in [1, 200] {
            let mut out = String::new();
            append_preview(&mut out, &b"example"[..], declared, false);
            assert!(out.is_empty());
        }
    }
}
