//! What is heard at the events a script calls (`4/1`, numbers from 10000): tables of text on the disc.
//!
//! `charsounds.txt` has a row for each event, in the order of their numbers, with a column for each fighter; its entries
//! are sounds (`soundlist.txt`: name, file), groups to choose from or to play together (`soundfx.txt`), other rows, or
//! steps, which depend on the floor (`envcharsounds.txt`).

use crate::disc::Disc;
use anyhow::{Context, Result};
use std::collections::HashMap;

/// The number of the first event.
pub const FIRST: u32 = 10000;
/// The fighters' codes in the order of the columns.
const COLUMNS: [&str; 13] = ["df", "ft", "jd", "im", "ms", "fp", "wg", "fa", "va", "di", "ex", "ge", "zy"];

type Rows = Vec<Vec<String>>;

/// What an event may sound like: one of these, each the files (without folders) that play together.
pub type Choices = Vec<Vec<String>>;

pub struct Cues {
    events: Rows,
    rows: HashMap<String, usize>,
    files: HashMap<String, String>,
    /// Groups: whether one is chosen, and the names in it.
    groups: HashMap<String, (bool, Vec<String>)>,
    steps: HashMap<String, String>,
}

fn table(data: &[u8]) -> Rows {
    let text = String::from_utf8_lossy(data);
    let row = |l: &str| l.split('\t').map(|c| c.trim().to_owned()).collect::<Vec<_>>();
    text.lines().map(row).filter(|r| !r[0].is_empty()).collect()
}

impl Cues {
    pub fn read(disc: &Disc) -> Result<Cues> {
        let file = |name: &str| disc.file(&format!("media/sounds/{name}.txt")).map(|d| table(&d));
        Self::new(file("charsounds")?, &file("soundlist")?, &file("soundfx")?, &file("envcharsounds")?)
    }

    fn new(events: Rows, list: &Rows, effects: &Rows, floors: &Rows) -> Result<Cues> {
        let pair = |r: &Vec<String>, k: usize| Some((r[0].clone(), r.get(k)?.clone()));
        let mut groups = HashMap::new();
        let mut open: Option<(String, (bool, Vec<String>))> = None;
        for r in effects {
            match r[0].as_str() {
                kind @ ("Start_Rand_Snd" | "Start_Comp_Snd") => {
                    let name = r.get(1).context("a group of sounds without a name")?;
                    open = Some((name.clone(), (kind == "Start_Rand_Snd", vec![])));
                }
                "End_Rand_Snd" | "End_Comp_Snd" => groups.extend(open.take()),
                _ => open.iter_mut().for_each(|g| g.1.1.extend(r.iter().filter(|n| !n.is_empty()).cloned())),
            }
        }
        Ok(Cues {
            rows: events.iter().enumerate().map(|(i, r)| (r[0].clone(), i)).collect(),
            files: list.iter().filter_map(|r| pair(r, 1)).map(|(n, f)| (n, f.to_ascii_lowercase())).collect(),
            groups,
            // (the second floor is what most arenas have)
            steps: floors.iter().filter_map(|r| pair(r, 2)).collect(),
            events,
        })
    }

    fn solve(&self, name: &str, column: usize, deep: usize) -> Choices {
        let next = |name: &str| if deep < 8 { self.solve(name, column, deep + 1) } else { vec![] };
        if let Some(file) = self.files.get(name) {
            vec![vec![file.clone()]]
        } else if let Some((choose, names)) = self.groups.get(name) {
            let all = names.iter().map(|n| next(n));
            if *choose {
                all.flatten().collect()
            } else {
                // (what plays together has no choices of its own)
                vec![all.filter_map(|c| c.into_iter().next()).flatten().collect()]
            }
        } else if let Some(other) = self.steps.get(name) {
            next(other)
        } else {
            self.rows.get(name).and_then(|&r| self.events[r].get(column)).map(|n| next(n)).unwrap_or_default()
        }
    }

    /// None: silence, as many events are for some fighters.
    pub fn choices(&self, code: &str, event: u32) -> Choices {
        // the first row has the fighters' names, and none of its own
        let row = event.checked_sub(FIRST).and_then(|i| self.events.get(i as usize));
        let column = COLUMNS.iter().position(|c| *c == code).map(|c| c + 1);
        let name = row.zip(column).and_then(|(r, c)| Some((r.get(c)?, c)));
        name.map(|(n, c)| self.solve(n, c, 0)).unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn events_to_files() {
        let cues = Cues::new(
            table(b"\tCID_A\tCID_B\r\nEVT_JUMP\tSND_A\t-1\r\n\t\t\r\nEVT_HIT\tEVT_REMAP\tRAND\r\nEVT_REMAP\tCOMP\tCOMP\r\nEVT_STEP\tSTEP\tSTEP"),
            &table(b"SND_A\tA.wav\tTRUE\nSND_B\tb.wav\tTRUE\n"),
            &table(b"Start_Rand_Snd\tRAND\nSND_A\tSND_B\nCOMP\t\nEnd_Rand_Snd\nStart_Comp_Snd\tCOMP\nSND_B\tSND_A\nEnd_Comp_Snd"),
            &table(b"STEP\tSND_A\tSND_B\tSND_A"),
        )
        .unwrap();
        let [a, b] = [vec!["a.wav".to_owned()], vec!["b.wav".to_owned()]];
        let both = [b.clone(), a.clone()].concat();
        assert_eq!(cues.choices("df", 10000), std::slice::from_ref(&a));
        assert!(cues.choices("ft", 10000).is_empty() && cues.choices("df", 10009).is_empty());
        // an empty row has no number
        assert_eq!(cues.choices("df", 10001), std::slice::from_ref(&both));
        assert_eq!(cues.choices("ft", 10001), [a, b.clone(), both]);
        assert_eq!(cues.choices("df", 10003), [b]);
    }
}
