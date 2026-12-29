//! Sounds (`.wav`): Xbox ADPCM, which is IMA ADPCM in blocks of 4 bytes and 64 samples a channel, or PCM.

use crate::disc::{u16le, u32le};
use anyhow::{Context, Result, bail, ensure};
use ok_converter_common::psx::Pcm;

const INDEX: [i32; 8] = [-1, -1, -1, -1, 2, 4, 6, 8];
const STEP: [i32; 89] = [
    7, 8, 9, 10, 11, 12, 13, 14, 16, 17, 19, 21, 23, 25, 28, 31, 34, 37, 41, 45, 50, 55, 60, 66, 73, 80, 88, 97, 107,
    118, 130, 143, 157, 173, 190, 209, 230, 253, 279, 307, 337, 371, 408, 449, 494, 544, 598, 658, 724, 796, 876, 963,
    1060, 1166, 1282, 1411, 1552, 1707, 1878, 2066, 2272, 2499, 2749, 3024, 3327, 3660, 4026, 4428, 4871, 5358, 5894,
    6484, 7132, 7845, 8630, 9493, 10442, 11487, 12635, 13899, 15289, 16818, 18500, 20350, 22385, 24623, 27086, 29794,
    32767,
];

/// A chunk's bytes, cut where the file ends.
pub fn chunk<'a>(d: &'a [u8], id: &[u8]) -> Option<&'a [u8]> {
    let mut o = 12;
    while o + 8 <= d.len() {
        let size = u32le(d, o + 4) as usize;
        if &d[o..o + 4] == id {
            return Some(&d[o + 8..d.len().min((o + 8).saturating_add(size))]);
        }
        o = (o + 8).checked_add(size.checked_next_multiple_of(2)?)?;
    }
    None
}

pub fn wav(d: &[u8]) -> Result<Pcm> {
    let f = chunk(d, b"fmt ").filter(|f| f.len() >= 16).context("not a WAV")?;
    let data = chunk(d, b"data").context("a WAV without data")?;
    let (kind, channels, rate) = (u16le(f, 0), u16le(f, 2), u32le(f, 4));
    ensure!((1..=2).contains(&channels) && rate > 0, "a WAV of {channels} channels at {rate} Hz");
    let samples = match (kind, u16le(f, 14)) {
        (0x69, _) => adpcm(data, usize::from(channels)),
        (1, 16) => data.as_chunks::<2>().0.iter().map(|s| i16::from_le_bytes(*s)).collect(),
        (kind, bits) => bail!("a WAV of kind {kind:#x} with {bits} bits"),
    };
    Ok(Pcm { rate, channels, samples })
}

fn adpcm(data: &[u8], channels: usize) -> Vec<i16> {
    let mut out = vec![0; data.len() / (36 * channels) * 64 * channels];
    for (block, out) in data.chunks_exact(36 * channels).zip(out.chunks_exact_mut(64 * channels)) {
        for c in 0..channels {
            let mut sample = i32::from(u16le(block, 4 * c) as i16);
            let mut index = i32::from(block[4 * c + 2]).min(88);
            // after the heads the channels take turns with 4 bytes, the low half of a byte first
            let words = block[4 * channels..].as_chunks::<4>().0.iter().skip(c).step_by(channels).flatten();
            for (k, code) in words.flat_map(|b| [b & 15, b >> 4]).enumerate() {
                let (step, code) = (STEP[index as usize], i32::from(code));
                let change = step / 8 + (0..3).filter(|b| code & 4 >> b != 0).map(|b| step >> b).sum::<i32>();
                sample = (sample + if code & 8 != 0 { -change } else { change }).clamp(-32768, 32767);
                index = (index + INDEX[(code & 7) as usize]).clamp(0, 88);
                out[k * channels + c] = sample as i16;
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn two_channels_take_turns() {
        let mut d =
            b"RIFF\0\0\0\0WAVEfmt \x10\0\0\0\x69\0\x02\0\x80\xbb\0\0\0\0\0\0\x48\0\x04\0data\x48\0\0\0".to_vec();
        let mut block = vec![100, 0, 0, 0, 0x9c, 0xff, 0, 0]; // the left starts at 100, the right at -100
        for k in 0..16 {
            block.extend([if k % 2 == 0 { 0x07 } else { 0x0f }; 4]);
        }
        d.extend(&block);
        let pcm = wav(&d).unwrap();
        assert_eq!((pcm.rate, pcm.channels, pcm.samples.len()), (48000, 2, 128));
        // 7: 7/8 + 7 + 3 + 1 up; 15: as much down
        assert_eq!(pcm.samples[..2], [111, -111]);
        assert!(pcm.samples[126] > 111 && pcm.samples[127] < -111);
        assert!(wav(&d[..30]).is_err());
    }
}
