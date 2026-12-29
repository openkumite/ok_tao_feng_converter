//! Motions (`.mn`) and the scripts (`.ss`) that play them, which is where their names come from.
//!
//! `.mn`: u32 count, u32 number of the first, a u32 offset for each to {u32 size, motion}. Motion: u32 frames, u32 tracks,
//! u32 offset of the root's track, u32 16, a u32 offset for each track; a track starts with the offset of its keys. A key
//! is 48 bits: 5 the frames since the last key, 1 the sign of w, 3 * 14 a signed vector: metres / 1000 for the root, else
//! the x, y and z of a unit quaternion / 8192. 60 frames a second. A turn is about the model's axes, not the bone's own.

use crate::disc::{Reader, u16le, u32le};
use anyhow::{Context, Result, ensure};
use std::collections::BTreeMap;

pub const FPS: f32 = 60.0;

/// Keys: seconds and value.
pub type Keys<const N: usize> = Vec<(f32, [f32; N])>;

pub struct Motion {
    pub frames: u32,
    pub root: Keys<3>,
    pub tracks: Vec<Keys<4>>,
}

/// The motions of a file and the number of its first.
pub fn parse(data: &[u8]) -> Result<(u32, Vec<Motion>)> {
    let mut r = Reader::new(data);
    let (n, first) = (r.count(4)?, r.u32()?);
    let all = (0..n).map(|i| {
        let at = r.u32()? as usize;
        let mut e = Reader { data, at };
        let size = e.count(1)?;
        motion(e.bytes(size)?).with_context(|| format!("motion {i}"))
    });
    Ok((first, all.collect::<Result<_>>()?))
}

fn motion(d: &[u8]) -> Result<Motion> {
    let mut r = Reader::new(d);
    let (frames, n, root) = (r.u32()?, r.count(4)?, r.u32()? as usize);
    r.u32()?;
    let offsets = (0..n).map(|_| Ok(r.u32()? as usize)).collect::<Result<Vec<_>>>()?;
    let root = keys(d, root, frames)?.into_iter().map(|(t, v, _)| (t, v.map(|x| f32::from(x) * 0.001))).collect();
    let quaternion = |(t, v, minus): (f32, [i16; 3], bool)| {
        let [x, y, z] = v.map(|x| f32::from(x) / 8192.0);
        let w = (1.0 - x * x - y * y - z * z).max(0.0).sqrt();
        (t, [x, y, z, if minus { -w } else { w }])
    };
    let tracks = offsets
        .iter()
        .map(|&o| Ok(keys(d, o, frames)?.into_iter().map(quaternion).collect()))
        .collect::<Result<_>>()?;
    Ok(Motion { frames, root, tracks })
}

fn keys(d: &[u8], track: usize, frames: u32) -> Result<Vec<(f32, [i16; 3], bool)>> {
    let mut r = Reader { data: d, at: track };
    r.at = r.u32()? as usize;
    let (mut out, mut frame) = (Vec::new(), 0);
    loop {
        let b = r.bytes(6)?;
        let v = (0..3).fold(0u64, |v, i| v | u64::from(u16le(b, 2 * i)) << (16 * i));
        let part = |i: u32| ((v >> (6 + 14 * i) << 2) as u16 as i16) >> 2;
        let step = (v & 31) as u32;
        ensure!(out.is_empty() || step > 0, "a key without a time");
        if !out.is_empty() {
            frame += step;
        }
        out.push((frame as f32 / FPS, [part(0), part(1), part(2)], v & 32 != 0));
        if frame >= frames {
            return Ok(out);
        }
    }
}

/// The part `f` of a turn.
pub fn partly(q: [f32; 4], f: f32) -> [f32; 4] {
    let q = if q[3] < 0.0 { q.map(|x| -x) } else { q };
    let half = q[3].min(1.0).acos();
    let s = if half < 1e-4 { f } else { (half * f).sin() / half.sin() };
    [q[0] * s, q[1] * s, q[2] * s, (half * f).cos()]
}

/// A script's words after its name.
pub type Scripts = BTreeMap<String, Vec<u32>>;

/// The scripts of a fighter: each starts with the word 0x402, 4, 0 and its name, filled up with spaces to 4 bytes.
pub fn scripts(d: &[u8]) -> Scripts {
    let word = |i: usize| u32le(d, 4 * i);
    let words = d.len() / 4;
    let starts: Vec<usize> = (0..words.saturating_sub(3))
        .filter(|&i| word(i) == 0x402 && word(i + 1) == 4 && word(i + 2) == 0 && d[4 * i + 12..].starts_with(b"scr"))
        .collect();
    let body = |k: usize, &i: &usize| {
        let end = starts.get(k + 1).copied().unwrap_or(words);
        let text = &d[4 * i + 12..4 * end];
        let n = text.iter().position(|c| !c.is_ascii_alphanumeric() && *c != b'_').unwrap_or(text.len());
        let from = i + 3 + n.div_ceil(4);
        (String::from_utf8_lossy(&text[..n]).into_owned(), (from..end).map(word).collect())
    };
    starts.iter().enumerate().map(|(k, i)| body(k, i)).collect()
}

/// The motions a script plays: their numbers and the milliseconds at which they start.
pub fn plays(script: &[u32]) -> impl Iterator<Item = (u32, u32)> {
    script.windows(2).filter(|w| w[0] & 0xff == 3 && w[0] >> 16 >= 500).map(|w| (w[0] >> 16, w[1]))
}

/// A throw: the attacker's motion, its start in milliseconds, and how far apart the two stand then, in millimetres.
pub fn throw(script: &[u32]) -> Option<(u32, u32, u32)> {
    let grab = script.windows(5).find(|w| w[0] & 0xffff == 0x304 && w[1] == 66)?;
    // (the first motion reaches out, the next one throws)
    let after = plays(script).nth(1).or_else(|| plays(script).next())?;
    Some((after.0, after.1, grab[4]))
}

/// A name for each motion: that of the script that plays it earliest, the shortest of those.
pub fn names(scripts: &Scripts, code: &str, first: u32, n: usize) -> Vec<String> {
    let mut best: Vec<Option<(usize, usize, &str)>> = vec![None; n];
    let prefix = format!("scr{}", code.to_ascii_uppercase());
    for (name, words) in scripts {
        let name = name.strip_prefix(&prefix).unwrap_or(name);
        for (k, i) in plays(words).filter_map(|(m, _)| out_index(m, first, n)).enumerate() {
            let this = (k, name.len(), name);
            best[i] = Some(best[i].map_or(this, |b| b.min(this)));
        }
    }
    let name = |(i, b): (usize, Option<(usize, usize, &str)>)| match b {
        None => format!("Motion {i:03}"),
        Some((0, _, name)) => format!("{name} #{i:03}"),
        Some((k, _, name)) => format!("{name} ({}) #{i:03}", k + 1),
    };
    best.into_iter().enumerate().map(name).collect()
}

pub fn out_index(motion: u32, first: u32, n: usize) -> Option<usize> {
    motion.checked_sub(first).map(|i| i as usize).filter(|&i| i < n)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(step: u64, minus: bool, v: [i16; 3]) -> Vec<u8> {
        let bits = (0..3).fold(step | u64::from(minus) << 5, |b, i| b | (v[i] as u64 & 0x3fff) << (6 + 14 * i));
        bits.to_le_bytes()[..6].to_vec()
    }

    #[test]
    fn keys_unpack() {
        let mut d = 4u32.to_le_bytes().to_vec();
        d.extend([key(9, false, [1, -2, 8191]), key(3, true, [-8192, 0, 5])].concat());
        let k = keys(&d, 0, 3).unwrap();
        assert_eq!(k, [(0.0, [1, -2, 8191], false), (0.05, [-8192, 0, 5], true)]);
        assert!(keys(&d, 0, 4).is_err());
    }

    #[test]
    fn parts_of_a_turn() {
        let r = 0.5f32.sqrt();
        let half = partly([0.0, -r, 0.0, -r], 0.5);
        assert!((half[1] - (std::f32::consts::PI / 8.0).sin()).abs() < 1e-5);
        assert_eq!(partly([0.0, 0.0, 0.0, 1.0], 0.3), [0.0, 0.0, 0.0, 1.0]);
    }

    #[test]
    fn a_script_and_its_throw() {
        let mut d = vec![];
        for w in [0x402u32, 4, 0] {
            d.extend(w.to_le_bytes());
        }
        d.extend(b"scrFPThrow1 ");
        for w in [0, 0x15e5_0003, 0, 135, 0x33_0304, 66, 53800, 1500, 593, 0x15d8_0003, 600, 67] {
            d.extend(u32::to_le_bytes(w));
        }
        let s = scripts(&d);
        assert_eq!(throw(&s["scrFPThrow1"]), Some((5592, 600, 593)));
        assert_eq!(names(&s, "fp", 5592, 2), ["Throw1 #000", "Motion 001"]);
    }
}
