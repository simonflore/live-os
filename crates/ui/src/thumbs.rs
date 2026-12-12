// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! Catalog screenshots as small pictures for the store's cards and details (`store.rs`): a PNG or
//! JPEG decoded and scaled down to fit `MAX_W` × `MAX_H`, on a worker thread. Ours: one size for
//! both, so a page of twelve costs about 4 MB.

pub const MAX_W: u32 = 400;
pub const MAX_H: u32 = 250;
/// Largest input screenshot dimension accepted before decoding (prevents decompression bombs).
pub const MAX_DIM: u32 = 4096;
const MAX_BYTES: usize = (MAX_DIM as usize) * (MAX_DIM as usize) * 4;

/// RGBA pixels, `w` × `h`.
#[derive(Debug, Clone, PartialEq)]
pub struct Thumb {
    pub w: u32,
    pub h: u32,
    pub rgba: Vec<u8>,
}

fn check_dims(w: u32, h: u32) -> Option<usize> {
    if w == 0 || h == 0 || w > MAX_DIM || h > MAX_DIM {
        return None;
    }
    (w as usize).checked_mul(h as usize)?.checked_mul(4)
}

fn decode_png(b: &[u8]) -> Option<(u32, u32, Vec<u8>)> {
    let mut dec = png::Decoder::new_with_limits(
        std::io::Cursor::new(b),
        png::Limits { bytes: MAX_BYTES },
    );
    dec.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
    let mut r = dec.read_info().ok()?;
    check_dims(r.info().width, r.info().height)?;
    let out_size = r.output_buffer_size()?;
    if out_size > MAX_BYTES {
        return None;
    }
    let mut buf = vec![0; out_size];
    let info = r.next_frame(&mut buf).ok()?;
    let expected = check_dims(info.width, info.height)?;
    let px = &buf[..info.buffer_size()];
    let rgba: Vec<u8> = match info.color_type {
        png::ColorType::Rgba => px.to_vec(),
        png::ColorType::Rgb => px.chunks_exact(3).flat_map(|c| [c[0], c[1], c[2], 255]).collect(),
        png::ColorType::GrayscaleAlpha => px.chunks_exact(2).flat_map(|c| [c[0], c[0], c[0], c[1]]).collect(),
        png::ColorType::Grayscale => px.iter().flat_map(|&g| [g, g, g, 255]).collect(),
        png::ColorType::Indexed => return None,
    };
    if rgba.len() < expected {
        return None;
    }
    Some((info.width, info.height, rgba))
}

fn decode_jpeg(b: &[u8]) -> Option<(u32, u32, Vec<u8>)> {
    let mut d = jpeg_decoder::Decoder::new(std::io::Cursor::new(b));
    d.read_info().ok()?;
    let info = d.info()?;
    let expected = check_dims(info.width as u32, info.height as u32)?;
    let px = d.decode().ok()?;
    let rgba: Vec<u8> = match info.pixel_format {
        jpeg_decoder::PixelFormat::RGB24 => px.chunks_exact(3).flat_map(|c| [c[0], c[1], c[2], 255]).collect(),
        jpeg_decoder::PixelFormat::L8 => px.iter().flat_map(|&g| [g, g, g, 255]).collect(),
        _ => return None,
    };
    if rgba.len() < expected {
        return None;
    }
    Some((info.width as u32, info.height as u32, rgba))
}

/// A screenshot's bytes as a thumbnail: averaged down (a box filter) to fit, never up.
pub fn thumb(bytes: &[u8]) -> Option<Thumb> {
    let (w, h, rgba) = if bytes.starts_with(b"\x89PNG") { decode_png(bytes)? } else if bytes.starts_with(&[0xff, 0xd8]) { decode_jpeg(bytes)? } else { return None };
    let expected = check_dims(w, h)?;
    if rgba.len() < expected {
        return None;
    }
    let scale = (MAX_W as f64 / w as f64).min(MAX_H as f64 / h as f64).min(1.0);
    let (tw, th) = (((w as f64 * scale).round() as u32).max(1), ((h as f64 * scale).round() as u32).max(1));
    let out_len = check_dims(tw, th)?;
    let mut out = vec![0u8; out_len];
    for y in 0..th {
        let (y0, y1) = (y * h / th, ((y + 1) * h / th).max(y * h / th + 1));
        for x in 0..tw {
            let (x0, x1) = (x * w / tw, ((x + 1) * w / tw).max(x * w / tw + 1));
            let mut sum = [0u32; 4];
            for sy in y0..y1 {
                for sx in x0..x1 {
                    let i = (sy as usize * w as usize + sx as usize) * 4;
                    for c in 0..4 {
                        sum[c] += rgba[i + c] as u32;
                    }
                }
            }
            let n = (y1 - y0) * (x1 - x0);
            let o = (y as usize * tw as usize + x as usize) * 4;
            for c in 0..4 {
                out[o + c] = (sum[c] / n) as u8;
            }
        }
    }
    Some(Thumb { w: tw, h: th, rgba: out })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn png_of(w: u32, h: u32) -> Vec<u8> {
        let mut out = Vec::new();
        {
            let mut e = png::Encoder::new(&mut out, w, h);
            e.set_color(png::ColorType::Rgb);
            e.set_depth(png::BitDepth::Eight);
            let mut wr = e.write_header().unwrap();
            let data: Vec<u8> = (0..w * h).flat_map(|i| if i % w < w / 2 { [255, 0, 0] } else { [0, 0, 255] }).collect();
            wr.write_image_data(&data).unwrap();
        }
        out
    }

    fn crc32(data: &[u8]) -> u32 {
        let mut crc = 0xffff_ffffu32;
        for &b in data {
            crc ^= b as u32;
            for _ in 0..8 {
                crc = if crc & 1 != 0 { (crc >> 1) ^ 0xedb8_8320 } else { crc >> 1 };
            }
        }
        !crc
    }

    fn png_header_only(w: u32, h: u32) -> Vec<u8> {
        let mut out = b"\x89PNG\r\n\x1a\n".to_vec();
        let mut ihdr = Vec::with_capacity(17);
        ihdr.extend_from_slice(b"IHDR");
        ihdr.extend_from_slice(&w.to_be_bytes());
        ihdr.extend_from_slice(&h.to_be_bytes());
        ihdr.extend_from_slice(&[8, 6, 0, 0, 0]); // 8-bit RGBA
        out.extend_from_slice(&13u32.to_be_bytes());
        out.extend_from_slice(&ihdr);
        out.extend_from_slice(&crc32(&ihdr).to_be_bytes());
        // Empty IDAT so read_info succeeds on the header.
        out.extend_from_slice(&0u32.to_be_bytes());
        out.extend_from_slice(b"IDAT");
        out.extend_from_slice(&crc32(b"IDAT").to_be_bytes());
        out
    }

    fn jpeg_header_only(w: u16, h: u16) -> Vec<u8> {
        let mut out = vec![0xff, 0xd8, 0xff, 0xc0, 0x00, 0x0b, 0x08];
        out.extend_from_slice(&h.to_be_bytes());
        out.extend_from_slice(&w.to_be_bytes());
        out.extend_from_slice(&[0x01, 0x01, 0x11, 0x00, 0xff, 0xd9]);
        out
    }

    #[test]
    fn a_screenshot_is_scaled_down_to_fit_and_keeps_its_shape() {
        let t = thumb(&png_of(1280, 628)).unwrap();
        assert_eq!((t.w, t.h), (400, 196));
        assert_eq!(&t.rgba[..4], &[255, 0, 0, 255], "left half red");
        assert_eq!(&t.rgba[(399 * 4)..(400 * 4)], &[0, 0, 255, 255], "right half blue");
        let small = thumb(&png_of(100, 50)).unwrap();
        assert_eq!((small.w, small.h), (100, 50), "never scaled up");
        assert!(thumb(b"GIF89a....").is_none());
    }

    #[test]
    fn rejects_oversized_and_malformed_png_and_jpeg_headers() {
        // 65536x65536 would overflow u32 w*h*4 to 0 if unchecked; must be rejected at header check.
        let huge_png = png_header_only(65536, 65536);
        let r = png::Decoder::new(std::io::Cursor::new(&huge_png)).read_info().unwrap();
        assert_eq!((r.info().width, r.info().height), (65536, 65536));
        assert!(thumb(&huge_png).is_none());

        assert!(thumb(&png_header_only(MAX_DIM + 1, 16)).is_none());
        assert!(thumb(&png_header_only(16, MAX_DIM + 1)).is_none());
        assert!(thumb(&png_header_only(0, 16)).is_none());

        // Oversized JPEG SOF0 header must be rejected before pixel allocation.
        let huge_jpg = jpeg_header_only(65535, 65535);
        let mut dec = jpeg_decoder::Decoder::new(std::io::Cursor::new(&huge_jpg));
        dec.read_info().unwrap();
        assert_eq!((dec.info().unwrap().width, dec.info().unwrap().height), (65535, 65535));
        assert!(thumb(&huge_jpg).is_none());
        assert!(thumb(&jpeg_header_only((MAX_DIM + 1) as u16, 100)).is_none());

        // Truncated/malformed inputs return None without panicking.
        assert!(thumb(b"\x89PNG\r\n\x1a\n").is_none());
        assert!(thumb(b"\xff\xd8\xff\xc0\x00").is_none());
    }
}
