// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! Catalog screenshots as small pictures for the store's cards and details (`store.rs`): a PNG or
//! JPEG decoded and scaled down to fit `MAX_W` × `MAX_H`, on a worker thread. Ours: one size for
//! both, so a page of twelve costs about 4 MB.

pub const MAX_W: u32 = 400;
pub const MAX_H: u32 = 250;

/// RGBA pixels, `w` × `h`.
#[derive(Debug, Clone, PartialEq)]
pub struct Thumb {
    pub w: u32,
    pub h: u32,
    pub rgba: Vec<u8>,
}

fn decode_png(b: &[u8]) -> Option<(u32, u32, Vec<u8>)> {
    let mut dec = png::Decoder::new(std::io::Cursor::new(b));
    dec.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
    let mut r = dec.read_info().ok()?;
    let mut buf = vec![0; r.output_buffer_size()?];
    let info = r.next_frame(&mut buf).ok()?;
    let px = &buf[..info.buffer_size()];
    let rgba = match info.color_type {
        png::ColorType::Rgba => px.to_vec(),
        png::ColorType::Rgb => px.chunks_exact(3).flat_map(|c| [c[0], c[1], c[2], 255]).collect(),
        png::ColorType::GrayscaleAlpha => px.chunks_exact(2).flat_map(|c| [c[0], c[0], c[0], c[1]]).collect(),
        png::ColorType::Grayscale => px.iter().flat_map(|&g| [g, g, g, 255]).collect(),
        png::ColorType::Indexed => return None,
    };
    Some((info.width, info.height, rgba))
}

fn decode_jpeg(b: &[u8]) -> Option<(u32, u32, Vec<u8>)> {
    let mut d = jpeg_decoder::Decoder::new(std::io::Cursor::new(b));
    let px = d.decode().ok()?;
    let info = d.info()?;
    let rgba = match info.pixel_format {
        jpeg_decoder::PixelFormat::RGB24 => px.chunks_exact(3).flat_map(|c| [c[0], c[1], c[2], 255]).collect(),
        jpeg_decoder::PixelFormat::L8 => px.iter().flat_map(|&g| [g, g, g, 255]).collect(),
        _ => return None,
    };
    Some((info.width as u32, info.height as u32, rgba))
}

/// A screenshot's bytes as a thumbnail: averaged down (a box filter) to fit, never up.
pub fn thumb(bytes: &[u8]) -> Option<Thumb> {
    let (w, h, rgba) = if bytes.starts_with(b"\x89PNG") { decode_png(bytes)? } else if bytes.starts_with(&[0xff, 0xd8]) { decode_jpeg(bytes)? } else { return None };
    if w == 0 || h == 0 || rgba.len() < (w * h * 4) as usize {
        return None;
    }
    let scale = (MAX_W as f64 / w as f64).min(MAX_H as f64 / h as f64).min(1.0);
    let (tw, th) = (((w as f64 * scale).round() as u32).max(1), ((h as f64 * scale).round() as u32).max(1));
    let mut out = vec![0u8; (tw * th * 4) as usize];
    for y in 0..th {
        let (y0, y1) = (y * h / th, ((y + 1) * h / th).max(y * h / th + 1));
        for x in 0..tw {
            let (x0, x1) = (x * w / tw, ((x + 1) * w / tw).max(x * w / tw + 1));
            let mut sum = [0u32; 4];
            for sy in y0..y1 {
                for sx in x0..x1 {
                    let i = ((sy * w + sx) * 4) as usize;
                    for c in 0..4 {
                        sum[c] += rgba[i + c] as u32;
                    }
                }
            }
            let n = (y1 - y0) * (x1 - x0);
            let o = ((y * tw + x) * 4) as usize;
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
}
