//! Textures (XPR0): a head with a resource of 20 bytes for each, then their data.

use crate::disc::{u16le, u32le};
use anyhow::{Context, Result, bail, ensure};

#[derive(Clone)]
pub struct Texture {
    pub width: usize,
    pub height: usize,
    pub rgba: Vec<u8>,
    /// Some texels are half transparent.
    pub translucent: bool,
    /// Some texels are not opaque.
    pub alpha: bool,
}

/// Every texture of a file, in its order.
pub fn parse(data: &[u8]) -> Result<Vec<Texture>> {
    ensure!(data.len() >= 12 && &data[..4] == b"XPR0", "not an XPR0 file");
    let start = u32le(data, 8) as usize;
    let mut out = Vec::new();
    for o in (12..).step_by(20) {
        ensure!(o + 4 <= data.len(), "the resource list has no end");
        if u32le(data, o) == u32::MAX {
            break;
        }
        ensure!(o + 20 <= data.len() && u32le(data, o) >> 16 & 7 == 4, "a resource that is not a texture");
        let (at, format, size) = (u32le(data, o + 4) as usize, u32le(data, o + 12), u32le(data, o + 16));
        out.push(texture(data, start + at, format, size).with_context(|| format!("texture {}", out.len()))?);
    }
    Ok(out)
}

/// The texel index of (x, y) in the NV2A's swizzled (Morton) order; the longer side's extra bits stay on top.
fn swizzle(x: usize, y: usize, w: usize, h: usize) -> usize {
    let (mut out, mut bit, mut m) = (0, 0, 1);
    while m < w || m < h {
        if m < w {
            out |= usize::from(x & m != 0) << bit;
            bit += 1;
        }
        if m < h {
            out |= usize::from(y & m != 0) << bit;
            bit += 1;
        }
        m <<= 1;
    }
    out
}

fn texture(data: &[u8], at: usize, format: u32, size: u32) -> Result<Texture> {
    let code = format >> 8 & 0xff;
    let (w, h, pitch) = if size != 0 {
        ((size & 0xfff) as usize + 1, (size >> 12 & 0xfff) as usize + 1, ((size >> 24) as usize + 1) * 64)
    } else {
        (1 << (format >> 20 & 15), 1 << (format >> 24 & 15), 0)
    };
    let block = match code {
        0x0c => 8,
        0x0e | 0x0f => 16,
        _ => 0,
    };
    let mut rgba = vec![0u8; w * h * 4];
    if block > 0 {
        let (bw, bh) = (w.div_ceil(4), h.div_ceil(4));
        let src = data.get(at..at + bw * bh * block).context("past the end")?;
        for (i, b) in src.chunks_exact(block).enumerate() {
            let px = dxt(b, code);
            for (k, c) in px.iter().enumerate() {
                let (x, y) = (i % bw * 4 + k % 4, i / bw * 4 + k / 4);
                if x < w && y < h {
                    rgba[(y * w + x) * 4..][..4].copy_from_slice(c);
                }
            }
        }
    } else {
        // (code, bytes per texel, linear)
        let (bytes, linear) = match code {
            0x00 | 0x19 => (1, false),
            0x02..=0x05 => (2, false),
            0x06 | 0x07 => (4, false),
            0x12 | 0x1e => (4, true),
            0x11 => (2, true),
            c => bail!("texture format 0x{c:x}"),
        };
        let total = if linear { pitch * h } else { w * h * bytes };
        let src = data.get(at..at + total).context("past the end")?;
        for y in 0..h {
            for x in 0..w {
                let o = if linear { y * pitch + x * bytes } else { swizzle(x, y, w, h) * bytes };
                let v = |n: u32, s: u32, bits: u32| ((n >> s & ((1 << bits) - 1)) * 255 / ((1 << bits) - 1)) as u8;
                let bgra = |b: &[u8]| [b[2], b[1], b[0], b[3]];
                let c = match code {
                    0x00 => [src[o], src[o], src[o], 255],
                    0x19 => [255, 255, 255, src[o]],
                    0x06 | 0x12 => bgra(&src[o..o + 4]),
                    0x07 | 0x1e => [src[o + 2], src[o + 1], src[o], 255],
                    _ => {
                        let n = u32::from(u16le(src, o));
                        match code {
                            0x02 => [v(n, 10, 5), v(n, 5, 5), v(n, 0, 5), v(n, 15, 1)],
                            0x03 => [v(n, 10, 5), v(n, 5, 5), v(n, 0, 5), 255],
                            0x04 => [v(n, 8, 4), v(n, 4, 4), v(n, 0, 4), v(n, 12, 4)],
                            _ => [v(n, 11, 5), v(n, 5, 6), v(n, 0, 5), 255],
                        }
                    }
                };
                rgba[(y * w + x) * 4..][..4].copy_from_slice(&c);
            }
        }
    }
    let a = || rgba.iter().skip(3).step_by(4);
    let (alpha, translucent) = (a().any(|&x| x < 250), a().any(|&x| (16..240).contains(&x)));
    Ok(Texture { width: w, height: h, rgba, translucent, alpha })
}

/// The 16 texels of a DXT1 (0x0c), DXT2/3 (0x0e) or DXT4/5 (0x0f) block.
fn dxt(b: &[u8], code: u32) -> [[u8; 4]; 16] {
    let colour = &b[b.len() - 8..];
    let (c0, c1) = (u16le(colour, 0), u16le(colour, 2));
    let rgb = |c: u16| {
        let c = u32::from(c);
        [(c >> 11) * 255 / 31, (c >> 5 & 63) * 255 / 63, (c & 31) * 255 / 31]
    };
    let (p, q) = (rgb(c0), rgb(c1));
    let mix = |a: u32, b: u32| std::array::from_fn::<u32, 3, _>(|i| (p[i] * a + q[i] * b) / (a + b));
    let (three, clear) = (code == 0x0c && c0 <= c1, 0);
    let pal = if three { [p, q, mix(1, 1), [0; 3]] } else { [p, q, mix(2, 1), mix(1, 2)] };
    let bits = u32le(colour, 4);
    let alpha: [u8; 16] = match code {
        0x0e => std::array::from_fn(|i| (b[i / 2] >> (i % 2 * 4) & 15) * 17),
        0x0f => {
            let (a0, a1) = (u32::from(b[0]), u32::from(b[1]));
            let bits = b[2..8].iter().rev().fold(0u64, |v, &x| v << 8 | u64::from(x));
            std::array::from_fn(|i| {
                let v = match (bits >> (3 * i) & 7) as u32 {
                    0 => a0,
                    1 => a1,
                    k if a0 > a1 => ((8 - k) * a0 + (k - 1) * a1) / 7,
                    6 => 0,
                    7 => 255,
                    k => ((6 - k) * a0 + (k - 1) * a1) / 5,
                };
                v as u8
            })
        }
        _ => [255; 16],
    };
    std::array::from_fn(|i| {
        let k = (bits >> (2 * i) & 3) as usize;
        let c = pal[k];
        [c[0] as u8, c[1] as u8, c[2] as u8, if three && k == 3 { clear } else { alpha[i] }]
    })
}

pub fn png(t: &Texture) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    let mut e = png::Encoder::new(&mut out, t.width as u32, t.height as u32);
    e.set_color(png::ColorType::Rgba);
    e.set_depth(png::BitDepth::Eight);
    let mut w = e.write_header()?;
    w.write_image_data(&t.rgba)?;
    w.finish()?;
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn swizzle_covers_every_texel_once() {
        for (w, h) in [(8, 8), (16, 4), (2, 32)] {
            let mut seen: Vec<usize> = (0..w * h).map(|i| swizzle(i % w, i / w, w, h)).collect();
            seen.sort_unstable();
            assert!(seen.into_iter().eq(0..w * h));
        }
        assert_eq!(swizzle(1, 1, 8, 8), 3);
        assert_eq!(swizzle(2, 0, 8, 8), 4);
    }

    #[test]
    fn dxt_blocks() {
        // c0 = white > c1 = black: indexes 0..3
        let b = [0xff, 0xff, 0, 0, 0b11_10_01_00, 0, 0, 0];
        let t = dxt(&b, 0x0c);
        assert_eq!([t[0], t[1], t[2], t[3]], [[255; 4], [0, 0, 0, 255], [170, 170, 170, 255], [85, 85, 85, 255]]);
        // c0 <= c1: index 3 is clear
        assert_eq!(dxt(&[0, 0, 0xff, 0xff, 3, 0, 0, 0], 0x0c)[0], [0; 4]);
        // DXT5 alpha ends
        let mut b5 = [0u8; 16];
        (b5[0], b5[1], b5[2]) = (200, 100, 0b1000);
        assert_eq!((dxt(&b5, 0x0f)[0][3], dxt(&b5, 0x0f)[1][3]), (200, 100));
    }
}
