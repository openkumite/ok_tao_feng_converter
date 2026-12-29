//! Names and words: the textures' names (`texture_info.cls`), the languages' texts (`guistrings.str`) and the movies'
//! subtitles (`.sub`).

use crate::disc::{Reader, u16le, u32le};
use anyhow::Result;
use std::collections::{BTreeMap, HashMap};

/// The names of the textures of each picture file, by the file's number.
pub type TextureNames = BTreeMap<u16, Vec<String>>;

/// u32 count, each {u32 length, name, u32 n, n u16 file numbers, n u16 places in those files}.
pub fn texture_names(data: &[u8]) -> Result<TextureNames> {
    let mut r = Reader::new(data);
    let mut out = TextureNames::new();
    for _ in 0..r.count(8)? {
        let n = r.count(1)?;
        let name = r.text(n)?;
        let n = r.count(4)?;
        let (files, places) = r.bytes(4 * n)?.split_at(2 * n);
        for (f, p) in files.as_chunks::<2>().0.iter().zip(places.as_chunks::<2>().0) {
            let (names, p) = (out.entry(u16::from_le_bytes(*f)).or_default(), usize::from(u16::from_le_bytes(*p)));
            names.resize(names.len().max(p + 1), String::new());
            names[p].clone_from(&name);
        }
    }
    Ok(out)
}

/// The numbers of the files that hold more than one texture. (They follow the files' names in the alphabet; the fighters'
/// are found by the textures' names.)
const FILES: [(&str, u16); 38] = [
    ("advanced", 1),
    ("ar_z01_n", 3),
    ("ar_z02_n", 4),
    ("bios", 7),
    ("blankexplotion", 8),
    ("bs_01_n", 18),
    ("df", 55),
    ("drips", 82),
    ("error", 83),
    ("ex", 84),
    ("ff", 109),
    ("finalbattlemode", 116),
    ("ft", 126),
    ("im", 149),
    ("introtitle", 159),
    ("items", 164),
    ("jd", 168),
    ("load", 179),
    ("mc_z01_n", 184),
    ("mc_z03_n", 185),
    ("ms", 188),
    ("ms_z01_n", 198),
    ("ms_z02_n", 199),
    ("mu_z01_n", 203),
    ("mu_z02_n", 204),
    ("pi_z01_n", 216),
    ("pi_z02_n", 217),
    ("ptextures", 224),
    ("questmode", 225),
    ("standard", 246),
    ("streetfrags", 247),
    ("ticker", 249),
    ("tournamentmode", 251),
    ("training", 252),
    ("vaporchi", 267),
    ("versus", 268),
    ("versusmode", 269),
    ("yl_z01_n", 284),
];

/// The names of the `n` textures of the file `stem`: the game's, or numbers.
pub fn names_of(all: &TextureNames, stem: &str, n: usize) -> Vec<String> {
    if n == 1 {
        return vec![stem.to_owned()];
    }
    let number = FILES.iter().find(|f| f.0 == stem).map(|f| f.1).or_else(|| fighter_file(all, stem));
    let number = number.or((stem == "yl_z02_n").then_some(285));
    let known = number.and_then(|i| all.get(&i)).filter(|v| v.len() == n);
    known.cloned().unwrap_or_else(|| (0..n).map(|i| format!("{stem}_{i:03}")).collect())
}

/// `fp_0_names_dm0`: the fighter's own textures (fp_0_c0_head), `fp_0_names_grad` the file after it, `fp_0_damage_1`
/// those with dm2 in their names.
fn fighter_file(all: &TextureNames, stem: &str) -> Option<u16> {
    let costume = stem.get(..4)?;
    let own = |damage: Option<&str>| {
        let fits = |n: &String| {
            let n = n.strip_prefix("ab_").unwrap_or(n);
            n.starts_with(costume) && damage.map_or(!n.contains("_dm"), |d| n.contains(d))
        };
        all.iter().find(|(_, v)| v.len() > 2 && v.iter().filter(|n| !n.is_empty()).all(fits)).map(|f| *f.0)
    };
    match stem.get(5..)? {
        "names_dm0" => own(None),
        "names_grad" => own(None).map(|i| i + 1),
        "damage_0" => own(Some("_dm1_")),
        "damage_1" => own(Some("_dm2_")),
        "damage_2" => own(Some("_dm3_")),
        _ => None,
    }
}

/// number -> text of a language (`guistrings.str`): from 28 u32 size, u32 n, n + 1 {u16 number, u32 offset in characters},
/// UTF-16 texts.
pub fn texts(data: &[u8]) -> Result<HashMap<u16, String>> {
    let mut r = Reader { data, at: 28 };
    let end = 28 + r.u32()? as usize;
    let n = r.u32()? as usize;
    let table = r.bytes((n + 1).saturating_mul(6))?;
    let text = |o: u32| {
        let text = data.get(r.at + 2 * o as usize..end).unwrap_or_default();
        let text = text.as_chunks::<2>().0.iter().map(|c| u16::from_le_bytes(*c)).take_while(|c| *c != 0);
        String::from_utf16_lossy(&text.collect::<Vec<_>>())
    };
    Ok(table.as_chunks::<6>().0.iter().take(n).map(|e| (u16le(e, 0), text(u32le(e, 2)))).collect())
}

/// name (`IDS_...`) -> number, the same in every language but only in the English file: at 16 the u32 offset of {u32
/// size, u32 n, n {u16 number, u16, u32 offset}, the names}.
pub fn text_numbers(data: &[u8]) -> Result<HashMap<String, u16>> {
    let mut r = Reader { data, at: 16 };
    r.at = r.u32()? as usize + 4;
    let n = r.count(8)?;
    let table = r.bytes(n * 8)?;
    let name = |o: u32| {
        let name = data.get(r.at + o as usize..).unwrap_or_default();
        String::from_utf8_lossy(name.split(|c| *c == 0).next().unwrap_or_default()).into_owned()
    };
    Ok(table.as_chunks::<8>().0.iter().map(|e| (name(u32le(e, 4)), u16le(e, 0))).collect())
}

/// A `.sub` (lines of a text's name, a tab and the seconds it stays) as WebVTT; None if it says nothing.
pub fn subtitles(sub: &str, numbers: &HashMap<String, u16>, texts: &HashMap<u16, String>) -> Option<String> {
    let time = |t: f64| {
        let ms = (t * 1000.0).round() as u64;
        format!("{:02}:{:02}:{:02}.{:03}", ms / 3_600_000, ms / 60_000 % 60, ms / 1000 % 60, ms % 1000)
    };
    let (mut at, mut out) = (0.0, String::from("WEBVTT\n"));
    for line in sub.lines() {
        let mut parts = line.split_whitespace();
        let (Some(name), Some(Ok(length))) = (parts.next(), parts.next().map(str::parse::<f64>)) else { continue };
        let text = numbers.get(name).and_then(|n| texts.get(n)).map_or("", |s| s.trim());
        // (an empty line would end the cue)
        let text: Vec<&str> = text.lines().filter(|l| !l.trim().is_empty()).collect();
        if !text.is_empty() {
            let text = text.join("\n").replace('&', "&amp;").replace('<', "&lt;");
            out += &format!("\n{} --> {}\n{text}\n", time(at), time(at + length));
        }
        at += length;
    }
    out.contains("-->").then_some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn subtitles_follow_each_other() {
        let numbers = HashMap::from([("A".into(), 7), ("E".into(), 2)]);
        let words = HashMap::from([(7, "one <b>\n\ntwo".to_owned()), (2, String::new())]);
        let vtt = subtitles("E\t0.5\r\nA\t1.25\r\n", &numbers, &words).unwrap();
        assert_eq!(vtt, "WEBVTT\n\n00:00:00.500 --> 00:00:01.750\none &lt;b>\ntwo\n");
        assert_eq!(subtitles("E\t0.5", &numbers, &words), None);
    }
}
