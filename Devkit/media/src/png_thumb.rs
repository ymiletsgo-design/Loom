use super::{MAX_INPUT, Size, premultiply, still};
use png::{BitDepth, ColorType, Decoder, Limits, Transformations};
use std::io::Cursor;

pub(super) fn take(data: &[u8], expected: Option<(u32, u32)>, side: u32) -> Option<(u32, u32, Vec<u8>)> {
    if data.is_empty() || data.len() > MAX_INPUT { return None; }
    let mut decoder = Decoder::new_with_limits(Cursor::new(data), Limits { bytes: 8 << 20 });
    decoder.set_ignore_text_chunk(true);
    decoder.set_transformations(Transformations::normalize_to_color8());
    let header = decoder.read_header_info().ok()?;
    let (width, height) = (header.width, header.height);
    if expected.is_some_and(|size| size != (width, height)) { return None; }
    let size = Size::new(width, height)?;
    let step = still::step((width, height), side);
    if header.interlaced || step < 2 || size.bytes < 4 << 20 { return None; }
    if header.bit_depth != BitDepth::Eight && header.color_type != ColorType::Indexed { return None; }
    let mut reader = decoder.read_info().ok()?;
    let info = reader.info();
    if info.animation_control.is_some() || info.frame_control.is_some() || info.icc_profile.is_some() || info.exif_metadata.is_some() { return None; }
    let (color, depth) = reader.output_color_type();
    if depth != BitDepth::Eight || (info.trns.is_some() && color != ColorType::Rgba) { return None; }
    let (w,h) = (width.div_ceil(step), height.div_ceil(step));
    let pixels = match color {
        ColorType::Grayscale => stripes::<1>(&mut reader, width, height, step, false)?,
        ColorType::Rgb => stripes::<3>(&mut reader, width, height, step, false)?,
        ColorType::Rgba if step == 2 || step == 4 => {
            stripes_rgba(&mut reader, width, height, step)?
        }
        ColorType::Rgba => stripes::<4>(&mut reader, width, height, step, true)?,
        _ => return None,
    };
    reader.finish().ok()?;
    if pixels.len() != w as usize * h as usize * 4 { return None; }
    Some((w,h,pixels))
}

const M32: u32 = 0x00ff_00ff;
const M64: u64 = 0x00ff_00ff_00ff_00ff;

#[inline(always)]
fn premul_word(word: u32) -> u32 {
    let alpha = word >> 24;
    let rb = (word & M32) * alpha + 0x007f_007f;
    let rb = (rb + 0x0001_0001 + ((rb >> 8) & M32)) >> 8 & M32;
    let g = ((word >> 8) & 0xff) * alpha + 0x007f;
    let g = (g + 1 + (g >> 8)) >> 8 & 0xff;
    rb | (g << 8) | (alpha << 24)
}

#[inline(always)]
fn premul_u64(word: u64) -> u64 {
    let lo = premul_word(word as u32) as u64;
    let hi = premul_word((word >> 32) as u32) as u64;
    lo | (hi << 32)
}

#[inline(always)]
fn load_u64(bytes: &[u8], offset: usize) -> u64 {
    u64::from_le_bytes([
        bytes[offset],
        bytes[offset + 1],
        bytes[offset + 2],
        bytes[offset + 3],
        bytes[offset + 4],
        bytes[offset + 5],
        bytes[offset + 6],
        bytes[offset + 7],
    ])
}

#[inline(always)]
fn alpha_state(and_all: u64, or_all: u64) -> u8 {
    let all_a = ((and_all >> 24) & (and_all >> 56)) as u8;
    let any_a = ((or_all >> 24) | (or_all >> 56)) as u8;
    if all_a == 255 {
        2
    } else if any_a == 0 {
        0
    } else {
        1
    }
}

#[inline(always)]
fn avg2x2_u64(a: u64, b: u64) -> [u8; 4] {
    let mut rb = (a & M64) + (b & M64);
    let mut ga = ((a >> 8) & M64) + ((b >> 8) & M64);
    rb = (rb + (rb >> 32) + 0x0002_0002) >> 2;
    ga = (ga + (ga >> 32) + 0x0002_0002) >> 2;
    (((rb & M32 as u64) | ((ga & M32 as u64) << 8)) as u32).to_le_bytes()
}

#[inline(always)]
fn avg2x2_u32(a0: u32, a1: u32, b0: u32, b1: u32) -> [u8; 4] {
    let rb = ((a0 & M32) + (a1 & M32) + (b0 & M32) + (b1 & M32) + 0x0002_0002) >> 2 & M32;
    let ga = (((a0 >> 8) & M32)
        + ((a1 >> 8) & M32)
        + ((b0 >> 8) & M32)
        + ((b1 >> 8) & M32)
        + 0x0002_0002)
        >> 2
        & M32;
    (rb | (ga << 8)).to_le_bytes()
}

fn band_rgba_s2(r0: &[u8], r1: &[u8], width: usize, out: &mut [[u8; 4]]) {
    let whole = width / 2;
    let blocks = whole / 8;
    let c0 = r0.as_chunks::<64>().0;
    let c1 = r1.as_chunks::<64>().0;
    let (bo, remo) = out[..whole].as_chunks_mut::<8>();
    for ((dst, s0), s1) in bo.iter_mut().zip(&c0[..blocks]).zip(&c1[..blocks]) {
        let p0 = s0.as_chunks::<8>().0;
        let p1 = s1.as_chunks::<8>().0;
        let mut a = [0_u64; 8];
        let mut b = [0_u64; 8];
        let mut and_all = u64::MAX;
        let mut or_all = 0_u64;
        for i in 0..8 {
            let x = u64::from_le_bytes(p0[i]);
            let y = u64::from_le_bytes(p1[i]);
            a[i] = x;
            b[i] = y;
            and_all &= x & y;
            or_all |= x | y;
        }
        match alpha_state(and_all, or_all) {
            2 => {
                for i in 0..8 {
                    dst[i] = avg2x2_u64(a[i], b[i]);
                }
            }
            0 => *dst = [[0; 4]; 8],
            _ => {
                let mut wa = [0_u32; 16];
                let mut wb = [0_u32; 16];
                let u0 = s0.as_chunks::<4>().0;
                let u1 = s1.as_chunks::<4>().0;
                for i in 0..16 {
                    wa[i] = premul_word(u32::from_le_bytes(u0[i]));
                    wb[i] = premul_word(u32::from_le_bytes(u1[i]));
                }
                for i in 0..8 {
                    dst[i] = avg2x2_u32(wa[i * 2], wa[i * 2 + 1], wb[i * 2], wb[i * 2 + 1]);
                }
            }
        }
    }
    let start = blocks * 64;
    let p0 = r0[start..].as_chunks::<8>().0;
    let p1 = r1[start..].as_chunks::<8>().0;
    for ((dst, &s0), &s1) in remo.iter_mut().zip(p0).zip(p1) {
        let x = u64::from_le_bytes(s0);
        let y = u64::from_le_bytes(s1);
        *dst = match alpha_state(x & y, x | y) {
            2 => avg2x2_u64(x, y),
            0 => [0; 4],
            _ => avg2x2_u64(premul_u64(x), premul_u64(y)),
        };
    }
    if width % 2 != 0 {
        let off = whole * 8;
        let p0 = premul_word(u32::from_le_bytes([
            r0[off],
            r0[off + 1],
            r0[off + 2],
            r0[off + 3],
        ]))
        .to_le_bytes();
        let p1 = premul_word(u32::from_le_bytes([
            r1[off],
            r1[off + 1],
            r1[off + 2],
            r1[off + 3],
        ]))
        .to_le_bytes();
        out[whole] =
            std::array::from_fn(|c| ((u16::from(p0[c]) + u16::from(p1[c]) + 1) >> 1) as u8);
    }
}

fn band_rgba_s4(rows: &[u8], stride: usize, width: usize, out: &mut [[u8; 4]]) {
    let whole = width / 4;
    let (r0, rest) = rows.split_at(stride);
    let (r1, rest) = rest.split_at(stride);
    let (r2, r3) = rest.split_at(stride);
    let c0 = r0.as_chunks::<16>().0;
    let c1 = r1.as_chunks::<16>().0;
    let c2 = r2.as_chunks::<16>().0;
    let c3 = r3.as_chunks::<16>().0;
    for (dst, (((s0, s1), s2), s3)) in out[..whole]
        .iter_mut()
        .zip(c0.iter().zip(c1).zip(c2).zip(c3))
    {
        let (a0, a1) = (load_u64(s0, 0), load_u64(s0, 8));
        let (b0, b1) = (load_u64(s1, 0), load_u64(s1, 8));
        let (c0, c1) = (load_u64(s2, 0), load_u64(s2, 8));
        let (d0, d1) = (load_u64(s3, 0), load_u64(s3, 8));
        let and_all = (a0 & a1) & (b0 & b1) & (c0 & c1) & (d0 & d1);
        let or_all = (a0 | a1) | (b0 | b1) | (c0 | c1) | (d0 | d1);
        let (a0, a1, b0, b1, c0, c1, d0, d1) = match alpha_state(and_all, or_all) {
            2 => (a0, a1, b0, b1, c0, c1, d0, d1),
            0 => {
                *dst = [0; 4];
                continue;
            }
            _ => (
                premul_u64(a0),
                premul_u64(a1),
                premul_u64(b0),
                premul_u64(b1),
                premul_u64(c0),
                premul_u64(c1),
                premul_u64(d0),
                premul_u64(d1),
            ),
        };
        let mut rb = (a0 & M64)
            + (a1 & M64)
            + (b0 & M64)
            + (b1 & M64)
            + (c0 & M64)
            + (c1 & M64)
            + (d0 & M64)
            + (d1 & M64);
        let mut ga = ((a0 >> 8) & M64)
            + ((a1 >> 8) & M64)
            + ((b0 >> 8) & M64)
            + ((b1 >> 8) & M64)
            + ((c0 >> 8) & M64)
            + ((c1 >> 8) & M64)
            + ((d0 >> 8) & M64)
            + ((d1 >> 8) & M64);
        rb = (rb + (rb >> 32) + 0x0008_0008) >> 4;
        ga = (ga + (ga >> 32) + 0x0008_0008) >> 4;
        *dst = (((rb & M32 as u64) | ((ga & M32 as u64) << 8)) as u32).to_le_bytes();
    }
    let tail_w = width % 4;
    if tail_w != 0 {
        let off = whole * 16;
        let count = (tail_w * 4) as u32;
        let mut total = [count / 2; 4];
        for row in [r0, r1, r2, r3] {
            for px in row[off..].as_chunks::<4>().0 {
                let p = premul_word(u32::from_le_bytes(*px)).to_le_bytes();
                for c in 0..4 {
                    total[c] += u32::from(p[c]);
                }
            }
        }
        out[whole] = total.map(|t| (t / count) as u8);
    }
}

fn stripes_rgba(
    reader: &mut png::Reader<Cursor<&[u8]>>,
    width: u32,
    height: u32,
    step: u32,
) -> Option<Vec<u8>> {
    let w = width as usize;
    let h = height as usize;
    let stride = w * 4;
    let step_usize = step as usize;
    let out_w = w.div_ceil(step_usize);
    let out_h = h.div_ceil(step_usize);
    let mut band = vec![0_u8; step_usize.min(h) * stride];
    let mut pixels = vec![[0_u8; 4]; out_w * out_h];
    for (top, out_row) in (0..h).step_by(step_usize).zip(pixels.chunks_exact_mut(out_w)) {
        let down = step_usize.min(h - top);
        let block = &mut band[..down * stride];
        for line in block.chunks_exact_mut(stride) {
            reader.read_row(line).ok()??;
        }
        if down == step_usize {
            if step_usize == 2 {
                let (r0, r1) = block.split_at(stride);
                band_rgba_s2(r0, r1, w, out_row);
            } else {
                band_rgba_s4(block, stride, w, out_row);
            }
        } else {
            premultiply(block);
            let tail = still::shrunk::<4>(block, width, step);
            out_row.copy_from_slice(tail.as_chunks::<4>().0);
        }
    }
    Some(pixels.into_flattened())
}

fn stripes<const N: usize>(reader: &mut png::Reader<Cursor<&[u8]>>, width: u32, height: u32, step: u32, alpha: bool) -> Option<Vec<u8>> {
    let stride = width as usize * N;
    let step = step as usize;
    let rows = ((1 << 20) / stride / step).max(1) * step;
    let mut stripe = vec![0; rows.min(height as usize) * stride];
    let mut pixels = Vec::with_capacity(width.div_ceil(step as u32) as usize * height.div_ceil(step as u32) as usize * 4);
    for top in (0..height as usize).step_by(rows) {
        let block = &mut stripe[..rows.min(height as usize - top) * stride];
        for line in block.chunks_exact_mut(stride) {
            reader.read_row(line).ok()??;
        }
        if alpha { premultiply(block); }
        pixels.extend(still::shrunk::<N>(block, width, step as u32));
    }
    Some(pixels)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{loom_media_open_bytes, loom_media_take_still};

    fn encoded(width: u32, height: u32, color: ColorType) -> Vec<u8> {
        let count = color.samples();
        let pixels: Vec<_> = (0..width as usize * height as usize * count)
            .map(|at| (at.wrapping_mul(2_654_435_761) >> 17) as u8)
            .collect();
        let mut data = Vec::new();
        let mut encoder = png::Encoder::new(&mut data, width, height);
        encoder.set_color(color);
        encoder.set_depth(BitDepth::Eight);
        encoder.write_header().unwrap().write_image_data(&pixels).unwrap();
        data
    }

    #[test]
    fn strips_match_the_existing_decoder_and_every_edge_cell() {
        for (width, height) in [(1025, 1031), (1600, 900)] {
            for color in [ColorType::Grayscale, ColorType::Rgb, ColorType::Rgba] {
                let data = encoded(width, height, color);
                for side in [width.max(height).div_ceil(2), width.max(height).div_ceil(3), 334, 13, 1] {
                    let old = loom_media_take_still(loom_media_open_bytes(data.as_slice().into()), side).unwrap();
                    let new = take(&data, Some((width, height)), side).unwrap();
                    assert_eq!((new.0, new.1), (old.0, old.1));
                    assert_eq!(new.2, old.2, "{width}x{height} {color:?} {side}");
                }
            }
        }
    }

    #[test]
    fn packed_palettes_and_color_keys_match_the_full_decode() {
        let (width, height) = (1025_u32, 1031);
        for depth in [BitDepth::One, BitDepth::Two, BitDepth::Four, BitDepth::Eight] {
            for transparent in [false, true] {
                let mut data = Vec::new();
                let mut encoder = png::Encoder::new(&mut data, width, height);
                encoder.set_color(ColorType::Indexed);
                encoder.set_depth(depth);
                let colors = 1 << depth as usize;
                encoder.set_palette((0..colors * 3).map(|i| (i * 73) as u8).collect::<Vec<_>>());
                if transparent { encoder.set_trns(vec![0, 117]); }
                let stride = (width as usize * depth as usize).div_ceil(8);
                let pixels: Vec<_> = (0..stride * height as usize).map(|i| (i * 37) as u8).collect();
                encoder.write_header().unwrap().write_image_data(&pixels).unwrap();
                check_thumbnail(&data);
            }
        }
        let mut data = Vec::new();
        let mut encoder = png::Encoder::new(&mut data, width, height);
        encoder.set_color(ColorType::Rgb);
        encoder.set_trns(vec![0, 19, 0, 23, 0, 29]);
        let mut pixels = vec![177; width as usize * height as usize * 3];
        for pixel in pixels.chunks_exact_mut(3).step_by(3) {
            pixel.copy_from_slice(&[19, 23, 29]);
        }
        encoder.write_header().unwrap().write_image_data(&pixels).unwrap();
        check_thumbnail(&data);
    }

    fn check_thumbnail(data: &[u8]) {
        for side in [513, 334, 13] {
            let full = loom_media_take_still(loom_media_open_bytes(data.into()), side).unwrap();
            assert_eq!(take(data, None, side).unwrap(), full);
        }
        assert!(take(&data[..data.len() / 2], None, 334).is_none());
        assert!(take(&data[..data.len() - 12], None, 334).is_none());
    }

    #[test]
    fn unsupported_and_incomplete_pictures_keep_the_old_path() {
        let data = encoded(1031, 1025, ColorType::Rgba);
        assert!(take(&data, Some((1031, 1024)), 334).is_none());
        assert!(take(&data, None, u32::MAX).is_none());
        for end in [0, 8, 33, data.len() / 2, data.len() - 13] {
            assert!(take(&data[..end], None, 334).is_none());
        }
        assert!(take(&encoded(20, 20, ColorType::Rgb), None, 10).is_none());
        assert!(take(&encoded(1031, 1025, ColorType::GrayscaleAlpha), None, 334).is_none());
    }

    #[test]
    fn rgba_fast_paths_match_the_reference_across_alpha_modes_and_edges() {
        for alpha in 0..=255_u32 {
            for color in 0..=255_u32 {
                let word = color | (color << 8) | (color << 16) | (alpha << 24);
                assert_eq!(
                    premul_word(word).to_le_bytes(),
                    crate::premultiplied(word.to_le_bytes())
                );
            }
        }
        let make = |width: usize, height: usize, mode: u8| -> Vec<u8> {
            let mut out = vec![0_u8; width * height * 4];
            let mut seed = 0x1234_5678_u32;
            for (i, px) in out.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                let r = (seed >> 16) as u8;
                let g = (seed >> 20) as u8;
                let b = (seed >> 24) as u8;
                let a = match mode {
                    0 => 255,
                    1 => 0,
                    2 => (seed >> 12) as u8,
                    _ => match i % 19 {
                        0..=11 => 255,
                        12..=15 => 0,
                        _ => (seed >> 12) as u8,
                    },
                };
                *px = [r, g, b, a];
            }
            out
        };
        let reference = |src: &mut [u8], w: u32, step: u32| -> Vec<u8> {
            let stride = w as usize * 4;
            let rows = ((1 << 20) / stride / step as usize).max(1) * step as usize;
            let mut out = Vec::new();
            for block in src.chunks_mut(rows * stride) {
                premultiply(block);
                out.extend(still::shrunk::<4>(block, w, step));
            }
            out
        };
        for &(w, h) in &[(1_u32, 1_u32), (17, 5), (18, 6), (19, 7), (31, 9), (32, 8), (33, 10), (1025, 1031)] {
            for mode in 0..4_u8 {
                let raw = make(w as usize, h as usize, mode);
                let out_w2 = (w as usize).div_ceil(2);
                let mut got2 = vec![[0_u8; 4]; out_w2];
                let mut ref_in = raw.clone();
                let expected2 = reference(&mut ref_in, w, 2);
                for (row_idx, src_rows) in raw.chunks_exact(w as usize * 8).enumerate() {
                    let (r0, r1) = src_rows.split_at(w as usize * 4);
                    band_rgba_s2(r0, r1, w as usize, &mut got2);
                    assert_eq!(
                        got2.as_flattened(),
                        &expected2[row_idx * out_w2 * 4..(row_idx + 1) * out_w2 * 4],
                        "s2 {w}x{h} mode={mode} row={row_idx}"
                    );
                }
                let out_w4 = (w as usize).div_ceil(4);
                let mut got4 = vec![[0_u8; 4]; out_w4];
                let mut ref_in = raw.clone();
                let expected4 = reference(&mut ref_in, w, 4);
                for (row_idx, src_rows) in raw.chunks_exact(w as usize * 16).enumerate() {
                    band_rgba_s4(src_rows, w as usize * 4, w as usize, &mut got4);
                    assert_eq!(
                        got4.as_flattened(),
                        &expected4[row_idx * out_w4 * 4..(row_idx + 1) * out_w4 * 4],
                        "s4 {w}x{h} mode={mode} row={row_idx}"
                    );
                }
            }
        }
        let mut data = Vec::new();
        let raw = make(1027, 1029, 3);
        let mut encoder = png::Encoder::new(&mut data, 1027, 1029);
        encoder.set_color(ColorType::Rgba);
        encoder.set_depth(BitDepth::Eight);
        encoder.write_header().unwrap().write_image_data(&raw).unwrap();
        for (side, step) in [(515_u32, 2_u32), (258, 4)] {
            assert_eq!(still::step((1027, 1029), side), step);
            let old = loom_media_take_still(loom_media_open_bytes(data.as_slice().into()), side).unwrap();
            let new = take(&data, Some((1027, 1029)), side).unwrap();
            assert_eq!(new, old, "side={side}");
        }
    }
}
