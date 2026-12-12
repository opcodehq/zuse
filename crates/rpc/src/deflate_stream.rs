//! Per-connection streaming zlib codec matching `ZD` + `u32 LE` + sync-flush framing.
use flate2::{Compress, Compression, Decompress, FlushDecompress, Status};

/// Stateful zlib encoder reusing the sliding window within a single WebSocket connection.
pub struct DeflateStreamEncoder {
    compress: Compress,
}

impl Default for DeflateStreamEncoder {
    fn default() -> Self {
        Self::new()
    }
}

impl DeflateStreamEncoder {
    pub fn new() -> Self {
        Self {
            compress: Compress::new(Compression::new(3), true),
        }
    }

    /// One frame: `ZD`, the uncompressed length, then everything the
    /// compressor emits up to a completed sync flush. zlib finishes a sync
    /// flush only when a call takes all input and leaves output space unused.
    /// The streaming writer stopped earlier on poorly compressible frames
    /// (images), so a frame's tail arrived in the next frame and the
    /// receiver rejected it.
    pub fn encode(&mut self, data: &[u8]) -> Result<Vec<u8>, ()> {
        let length = u32::try_from(data.len()).map_err(|_| ())?;
        let mut bytes = Vec::with_capacity(6 + data.len() / 2 + 1024);
        bytes.extend_from_slice(b"ZD");
        bytes.extend_from_slice(&length.to_le_bytes());
        let mut input = data;
        loop {
            if bytes.capacity() - bytes.len() < 1024 {
                bytes.reserve(bytes.len().max(64 * 1024));
            }
            let before = self.compress.total_in();
            self.compress
                .compress_vec(input, &mut bytes, flate2::FlushCompress::Sync)
                .map_err(|_| ())?;
            let taken = usize::try_from(self.compress.total_in() - before).map_err(|_| ())?;
            input = input.get(taken..).ok_or(())?;
            if input.is_empty() && bytes.len() < bytes.capacity() {
                return Ok(bytes);
            }
        }
    }
}

/// Stateful zlib decoder enforcing an upfront decompressed size bound per frame.
pub struct DeflateStreamDecoder {
    decompress: Decompress,
    max_bytes: usize,
}

impl DeflateStreamDecoder {
    pub fn new(max_bytes: usize) -> Self {
        Self {
            decompress: Decompress::new(true),
            max_bytes,
        }
    }

    pub fn decode(&mut self, frame: &[u8]) -> Result<Vec<u8>, ()> {
        if frame.len() < 6 || &frame[..2] != b"ZD" {
            return Err(());
        }
        let expected_len = u32::from_le_bytes([frame[2], frame[3], frame[4], frame[5]]) as usize;
        if expected_len > self.max_bytes {
            return Err(());
        }
        let compressed = &frame[6..];
        let mut out = vec![0u8; expected_len];
        let start_in = self.decompress.total_in();
        let start_out = self.decompress.total_out();
        let mut consumed = 0usize;
        let mut written = 0usize;
        let mut overflow_probe = [0u8; 1];

        loop {
            let in_slice = &compressed[consumed..];
            let prev_in = self.decompress.total_in();
            let prev_out = self.decompress.total_out();
            let status = if written < expected_len {
                self.decompress
                    .decompress(in_slice, &mut out[written..], FlushDecompress::Sync)
                    .map_err(|_| ())?
            } else {
                self.decompress
                    .decompress(in_slice, &mut overflow_probe, FlushDecompress::Sync)
                    .map_err(|_| ())?
            };
            let delta_in = (self.decompress.total_in() - prev_in) as usize;
            let delta_out = (self.decompress.total_out() - prev_out) as usize;
            if written == expected_len && delta_out > 0 {
                return Err(());
            }
            consumed += delta_in;
            written += delta_out;
            if consumed == compressed.len() && delta_out == 0 {
                break;
            }
            if delta_in == 0 && delta_out == 0 {
                return Err(());
            }
            if status == Status::StreamEnd && consumed < compressed.len() {
                return Err(());
            }
        }

        if written != expected_len
            || consumed != compressed.len()
            || (self.decompress.total_out() - start_out) as usize != expected_len
            || (self.decompress.total_in() - start_in) as usize != compressed.len()
        {
            return Err(());
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every frame must decode on its own. A poorly compressible frame (a
    /// chat with images) used to leave its tail for the next frame, and the
    /// desktop dropped the channel on it.
    #[test]
    fn each_frame_is_complete_even_for_large_image_like_payloads() {
        let mut enc = DeflateStreamEncoder::new();
        let mut dec = DeflateStreamDecoder::new(8 * 1024 * 1024);
        let alphabet = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        let mut seed = 7u64;
        for size in [559usize, 283, 150_678, 722, 400_000, 1895, 90_000] {
            let mut data = Vec::new();
            while data.len() < size / 2 {
                seed ^= seed << 13;
                seed ^= seed >> 7;
                seed ^= seed << 17;
                data.extend_from_slice(
                    &format!(
                        r#"{{"id":"msg_{seed:x}","text":"step {} of the plan","ts":{}}},"#,
                        seed % 97,
                        seed % 100_000
                    )
                    .as_bytes(),
                );
            }
            while data.len() < size {
                seed ^= seed << 13;
                seed ^= seed >> 7;
                seed ^= seed << 17;
                data.push(alphabet[(seed % 64) as usize]);
            }
            let frame = enc.encode(&data).unwrap();
            assert_eq!(dec.decode(&frame).unwrap(), data, "frame of {size} bytes");
        }
    }

    #[test]
    fn roundtrips_empty_and_multi_frame_and_rejects_decompression_bombs() {
        let mut enc = DeflateStreamEncoder::new();
        let mut dec = DeflateStreamDecoder::new(64 * 1024);

        let empty = enc.encode(b"").unwrap();
        assert_eq!(dec.decode(&empty).unwrap(), b"");

        let payload_a = br#"{"id":1,"item":{"transcript":{"delta":"hello world "}}}"#.repeat(10);
        let payload_b = br#"{"id":1,"item":{"transcript":{"delta":"hello world "}}}"#.repeat(10);
        let frame_a = enc.encode(&payload_a).unwrap();
        let frame_b = enc.encode(&payload_b).unwrap();
        // Persistent dictionary compresses the repeated second message much tighter.
        assert!(frame_b.len() < frame_a.len());
        assert_eq!(dec.decode(&frame_a).unwrap(), payload_a);
        assert_eq!(dec.decode(&frame_b).unwrap(), payload_b);

        // Lying header: claims length 8 while encoded payload expands to 60 KiB.
        let mut small_enc = DeflateStreamEncoder::new();
        let big = vec![b'A'; 60 * 1024];
        let mut bomb = small_enc.encode(&big).unwrap();
        bomb[2..6].copy_from_slice(&8u32.to_le_bytes());
        assert!(DeflateStreamDecoder::new(64 * 1024).decode(&bomb).is_err());

        // Header exceeds max_bytes -> rejected immediately.
        let mut over = enc.encode(&vec![b'B'; 1024]).unwrap();
        over[2..6].copy_from_slice(&((64 * 1024 + 1) as u32).to_le_bytes());
        assert!(DeflateStreamDecoder::new(64 * 1024).decode(&over).is_err());
    }
}
