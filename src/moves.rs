//! A fighter's motions with their names, and what the scripts (`.ss`) do with them.
//!
//! An instruction is a word (u8 kind, u8 form, u16 number) and its arguments, as many as the kind and form say; times are
//! milliseconds of the motion, speeds thousandths. Known: `3/*` starts the motion `number`; `1/*` plays on at a speed, or
//! from one to another, until a time; `4/2 6` and `4/3 50|51` move the fighter; `4/2 61` is a blow's strength and
//! `4/3 96` the reaction to it and the bone it lands with; `6/2` starts a blow; `4/2 112` leaves the script if the player
//! did not press on; `4/1` with a sound's number plays it; `4/2 63` is what a guarded blow is worth, and `4/0 102` to
//! `4/0 104` begin a stage, `number`, of what is seen of the first to the third chi attack.

use crate::convert::{self, FIGHTERS, Game};
use crate::cues;
use crate::disc::Wad;
use crate::model::Model;
use crate::motion::{self, Motion, Scripts};
use anyhow::{Context, Result};
use serde_json::{Value, json};

pub struct Moves {
    pub model: Model,
    /// The number of the first motion.
    pub first: u32,
    pub motions: Vec<Motion>,
    pub names: Vec<String>,
    pub scripts: Scripts,
    pub wad: Wad,
}

/// How many arguments an instruction has; None if there is no such instruction.
fn arguments(word: u32) -> Option<usize> {
    let form = word >> 8 & 0xff;
    Some(match (word & 0xff, form) {
        (0, 3 | 12) | (1, 3) | (2, 1) | (6, 2) => 1,
        (0 | 5, _) | (2, 0 | 4) | (6, 1) => 0,
        (1, 2 | 5) | (6, 0) => 2,
        (1, 4) | (6, 3 | 4) => 3,
        (3, _) => 2 + usize::from(form & 0x10 != 0),
        (4, 0..8) => 1 + form as usize,
        _ => return None,
    })
}

/// The instructions of a script with their arguments, up to the first unknown one.
pub fn instructions(mut script: &[u32]) -> impl Iterator<Item = (u32, &[u32])> {
    std::iter::from_fn(move || {
        let (&word, rest) = script.split_first()?;
        let (args, rest) = rest.split_at_checked(arguments(word)?)?;
        script = rest;
        Some((word, args))
    })
}

/// The bones the scripts number, told by which one moves the most in the blows of each.
fn bone(number: u32) -> Option<&'static str> {
    Some(match number {
        7 => "L_LowerArm",
        8 => "L_Wrist",
        10 => "R_LowerArm",
        11 => "R_Wrist",
        18 => "L_Ankle",
        19 => "R_Ankle",
        31 => "L_Sword_Tip",
        33 => "R_Sword_Tip",
        _ => return None,
    })
}

impl Moves {
    pub fn read(game: &Game, code: &str) -> Result<Moves> {
        let wad = game.disc.wad(&format!("media/{code}0.jwad"))?;
        let model = convert::parse_model(&game.find(&wad, &format!("/{code}_0_c0.ptmf"))?)?;
        let (first, motions) = motion::parse(&game.find(&wad, &format!("/motion{code}.mn"))?)?;
        let scripts = motion::scripts(&game.find(&wad, &format!("/g{code}script.ss"))?);
        let names = motion::names(&scripts, code, first, motions.len());
        Ok(Moves { model, first, motions, names, scripts, wad })
    }

    /// What happens to this fighter in everybody's throws (`motionXXYY.mn`), named `YY 1` to `YY 3`.
    pub fn victim(&self, game: &Game, code: &str) -> Result<Vec<(String, Motion)>> {
        let mut named = Vec::new();
        for (attacker, ..) in FIGHTERS {
            let (first, motions) = motion::parse(&game.find(&self.wad, &format!("/motion{code}{attacker}.mn"))?)?;
            let mut motions: Vec<Option<Motion>> = motions.into_iter().map(Some).collect();
            let wanted: Vec<usize> = (1..=3)
                .map(|k| {
                    let (own, other) = (code.to_ascii_uppercase(), attacker.to_ascii_uppercase());
                    let script = self.scripts.get(&format!("scr{own}{other}Throw{k}Reaction"));
                    let mut plays = script.into_iter().flat_map(|s| motion::plays(s));
                    // (against Zhao Yen only Fiery Phoenix has scripts; the others' motions are there, in the throws' order)
                    plays.find_map(|p| motion::out_index(p.0, first, motions.len())).unwrap_or(k - 1)
                })
                .collect();
            for (k, i) in wanted.into_iter().enumerate() {
                let motion = motions.get_mut(i).and_then(Option::take);
                named.push((format!("{attacker} {}", k + 1), motion.with_context(|| format!("{attacker} {}", k + 1))?));
            }
        }
        Ok(named)
    }

    /// A script (`JabLeft`) as steps: `{"play": [motion, ms]}`, `{"speed": [from, to, until ms]}`, `"blow"` with its
    /// `{"hit": strength}`, `{"guarded": strength}` and `{"limb": [bone, whether it fells]}`, `{"cue": event}`, a sound
    /// (see `cues`), `"next"`, where a chain goes on or ends, `{"chi": stage}`, and `{"slide": [sideways, from mm/s, to
    /// mm/s, ms]}` (0 ms: until `"stop"`). None but the throws' motions move from their place: a slide does, and
    /// `{"rise": mm/s}`, slowed by `{"pull": mm/s²}`, leaves the floor.
    pub fn steps(&self, code: &str, script: &str) -> Vec<Value> {
        let signed = |v: u32| v as i32;
        let words = self.scripts.get(&format!("scr{}{script}", code.to_ascii_uppercase()));
        let step = |(word, a): (u32, &[u32])| {
            Some(match (word & 0xffff, a) {
                (w, [ms, ..]) if w & 0xff == 3 => {
                    json!({"play": [motion::out_index(word >> 16, self.first, self.motions.len())?, signed(*ms)]})
                }
                // (this one from its beginning)
                (0x600, []) => json!({"play": [motion::out_index(word >> 16, self.first, self.motions.len())?, 0]}),
                (0x201, &[v, ms]) => json!({"speed": [signed(v), signed(v), signed(ms)]}),
                (0x401, &[from, to, ms]) => json!({"speed": [signed(from), signed(to), signed(ms)]}),
                (0x204, &[6, x, 0]) if x != 0 => json!({"slide": [true, signed(x), signed(x), 0]}),
                (0x204, &[6, _, z]) => json!({"slide": [false, signed(z), signed(z), 0]}),
                (0x304, &[side @ (50 | 51), from, to, ms]) => {
                    json!({"slide": [side == 51, signed(from), signed(to), signed(ms)]})
                }
                (0x204, &[61, power, _]) => json!({"hit": power}),
                (0x104, &[57, v]) => json!({"rise": signed(v)}),
                (0x104, &[59, v]) => json!({"pull": signed(v)}),
                (0x204, &[63, power, _]) => json!({"guarded": power}),
                (0x004, &[102..105]) => json!({"chi": word >> 16}),
                (0x304, &[96, kind, limb, _]) => json!({"limb": [bone(limb)?, kind == 534]}),
                (0x104, &[7 | 8 | 143, _]) if word >> 16 >= cues::FIRST => json!({"cue": word >> 16}),
                (0x206, _) => json!("blow"),
                (5, []) if word == 5 => json!("stop"),
                (0x204, &[112, 0, _]) => json!("next"),
                _ => return None,
            })
        };
        words.into_iter().flat_map(|w| instructions(w)).filter_map(step).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_script_as_steps() {
        let mut m = Moves {
            model: Model { bones: vec![], meshes: vec![] },
            first: 500,
            motions: (0..34).map(|_| Motion { frames: 1, root: vec![], tracks: vec![] }).collect(),
            names: vec![],
            scripts: Scripts::new(),
            wad: Wad::new(),
        };
        let back = -4000i32 as u32;
        let jab = [0x206, 0, 0x215_0003, 100, 50, 0x204, 61, 1200, 3, 0x304, 96, 534, 8, 536, 0x401, 1000, 1875, 279];
        let rest = [0x304, 50, back, 0, 153, 0x204, 6, 0, 1750, 5, 0x2713_0104, 7, 8, 0x204, 112, 0, 25716];
        m.scripts.insert("scrDFJabLeft".into(), jab.into_iter().chain(rest).collect());
        let steps = json!(["blow", {"play": [33, 100]}, {"hit": 1200}, {"limb": ["L_Wrist", true]},
            {"speed": [1000, 1875, 279]}, {"slide": [false, -4000, 0, 153]}, {"slide": [false, 1750, 1750, 0]}, "stop",
            {"cue": 10003}, "next"]);
        assert_eq!(json!(m.steps("df", "JabLeft")), steps);
        assert!(m.steps("df", "Jab").is_empty());
        m.scripts.insert("scrDFChiAttack1".into(), vec![0x204, 63, 700, 3, 0x64_0004, 102, 0x4, 129, 0x104, 57, 9000]);
        assert_eq!(json!(m.steps("df", "ChiAttack1")), json!([{"guarded": 700}, {"chi": 100}, {"rise": 9000}]));
    }

    #[test]
    fn a_script_word_by_word() {
        // a motion from 100 ms, a blow of 1000 with the left hand, and a speed
        let script = [0, 0x215_1003, 100, 216, 1000, 0x206, 0, 0x204, 61, 1000, 3, 0x304, 96, 532, 8, 536, 0x401, 1000];
        let all: Vec<_> = instructions(&script).collect();
        assert_eq!(all[1], (0x215_1003, &[100, 216, 1000][..]));
        assert_eq!(all[4], (0x304, &[96, 532, 8, 536][..]));
        // the last one's arguments are missing
        assert_eq!(all.len(), 5);
        assert_eq!(instructions(&[0, 0x12c, 1]).count(), 1);
        assert_eq!(instructions(&[0x902, 1]).count(), 0);
    }
}
