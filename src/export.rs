//! The disc's files into modern formats and the gallery's `manifest.json`, on all cores and with ffmpeg (feature `cli`).

use crate::convert::{self, ARENAS, FIGHTERS, Game, LANGUAGES, Pictures, canonical, stem};
use crate::disc::{Packed, Wad};
use crate::model::Model;
use crate::motion::{self, Motion, Scripts};
use crate::text;
use crate::xpr;
use anyhow::{Context, Result, bail, ensure};
use ok_converter_common::io::{StdFs, Vfs};
use rayon::prelude::*;
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Mutex;

struct Out {
    dir: StdFs,
    assets: Mutex<Vec<Value>>,
    errors: Mutex<Vec<String>>,
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

impl Out {
    fn write(&self, rel: &str, data: &[u8]) -> Result<()> {
        self.dir.write(rel, data)
    }

    /// Where ffmpeg writes a file.
    fn path(&self, rel: &str) -> Result<PathBuf> {
        let p = self.dir.path(rel);
        std::fs::create_dir_all(p.parent().context("no folder")?)?;
        Ok(p)
    }

    fn add(&self, kind: &str, group: &str, name: &str, file: &str, meta: Value) {
        lock(&self.assets).push(json!({"kind": kind, "group": group, "name": name, "files": [file], "meta": meta}));
    }

    /// `r`'s error noted: one bad file does not stop the rest.
    fn note(&self, what: &str, r: Result<()>) {
        if let Err(e) = r {
            eprintln!("{what}: {e:#}");
            lock(&self.errors).push(format!("{what}: {e:#}"));
        }
    }

    /// A picture's file, written once whoever needs it.
    fn picture(&self, p: &convert::Picture, name: &str) -> Result<String> {
        let rel = safe(&format!("images/{}/{name}.png", canonical(&p.file)));
        self.write(&rel, &xpr::png(&p.texture)?)?;
        Ok(rel)
    }
}

/// A path from the disc that stays inside the output on every system.
fn safe(path: &str) -> String {
    let part =
        |p: &str| p.chars().map(|c| if c.is_ascii_alphanumeric() || "-_.".contains(c) { c } else { '_' }).collect();
    let parts = path.split(['/', '\\']).filter(|p| !p.trim_matches('.').is_empty());
    parts.map(part).collect::<Vec<String>>().join("/")
}

/// The phases and the kinds of asset each makes.
pub const PHASES: [(&str, &[&str]); 7] = [
    ("model", &["fighter", "throw"]),
    ("arena", &["arena"]),
    ("prop", &["prop"]),
    ("effect", &["effect"]),
    ("image", &["image"]),
    ("audio", &["audio", "music"]),
    ("video", &["video"]),
];

/// Converts `phases` into `dir`; the manifest keeps the other phases' assets of earlier runs.
pub fn run(game: &Game, dir: &Path, phases: &[String]) -> Result<()> {
    let all = PHASES.map(|p| p.0);
    if let Some(p) = phases.iter().find(|p| !all.contains(&p.as_str())) {
        bail!("no phase {p:?} (there are {})", all.join(", "));
    }
    std::fs::create_dir_all(dir)?;
    let out = Out { dir: StdFs(dir.to_owned()), assets: Mutex::default(), errors: Mutex::default() };
    let manifest = dir.join("manifest.json");
    if let Ok(old) = std::fs::read(&manifest) {
        let old: Value = serde_json::from_slice(&old).context("the output's manifest.json is damaged")?;
        let redone: HashSet<&str> =
            PHASES.iter().filter(|p| phases.iter().any(|q| q == p.0)).flat_map(|p| p.1.iter().copied()).collect();
        let keep = old["assets"].as_array().into_iter().flatten();
        let keep = keep.filter(|a| a["kind"].as_str().is_none_or(|k| !redone.contains(k)));
        lock(&out.assets).extend(keep.cloned());
    }
    for p in phases {
        eprintln!("[{p}]");
        let r = match p.as_str() {
            "model" => models(game, &out),
            "arena" => arenas(game, &out),
            "prop" => props(game, &out),
            "effect" => effects(game, &out),
            "image" => images(game, &out),
            "audio" => audio(game, &out),
            _ => video(game, &out),
        };
        out.note(p, r);
    }
    let mut assets = std::mem::take(&mut *lock(&out.assets));
    let key = |a: &Value| ["kind", "group", "name"].map(|k| a[k].as_str().unwrap_or_default().to_owned());
    assets.sort_by_key(key);
    let names = |l: &[(&str, &str)]| l.iter().map(|x| (x.0.to_owned(), json!(x.1))).collect::<serde_json::Map<_, _>>();
    let fighters: serde_json::Map<_, _> = FIGHTERS.iter().map(|f| (f.0.to_owned(), json!(f.1))).collect();
    let head =
        json!({"assets": assets, "fighters": fighters, "arenas": names(&ARENAS), "languages": names(&LANGUAGES)});
    std::fs::write(&manifest, serde_json::to_vec(&head)?)?;
    std::fs::write(dir.join("index.html"), include_str!("../gallery/index.html"))?;
    let errors = lock(&out.errors);
    eprintln!("{} assets, {} errors", assets.len(), errors.len());
    ensure!(errors.is_empty(), "{} files could not be converted (listed above)", errors.len());
    Ok(())
}

/// What the motions of a fighter need.
struct Moves {
    model: Model,
    first: u32,
    motions: Vec<Motion>,
    names: Vec<String>,
    scripts: Scripts,
    wad: Wad,
}

fn moves(game: &Game, code: &str) -> Result<Moves> {
    let wad = game.disc.wad(&format!("media/{code}0.jwad"))?;
    let model = convert::parse_model(&game.find(&wad, &format!("/{code}_0_c0.ptmf"))?)?;
    let (first, motions) = motion::parse(&game.find(&wad, &format!("/motion{code}.mn"))?)?;
    let scripts = motion::scripts(&game.find(&wad, &format!("/g{code}script.ss"))?);
    let names = motion::names(&scripts, code, first, motions.len());
    Ok(Moves { model, first, motions, names, scripts, wad })
}

fn models(game: &Game, out: &Out) -> Result<()> {
    let all: Vec<Moves> = FIGHTERS.par_iter().map(|f| moves(game, f.0).with_context(|| f.0)).collect::<Result<_>>()?;
    let work: Vec<(usize, usize)> = (0..FIGHTERS.len()).flat_map(|f| [(f, 0), (f, 1)]).collect();
    work.par_iter().for_each(|&(f, costume)| {
        let (code, _, long) = FIGHTERS[f];
        let id = format!("{code}_{costume}");
        out.note(&id, one_costume(game, out, &all[f], (code, long, costume), &id));
    });
    (0..FIGHTERS.len()).into_par_iter().for_each(|f| out.note(FIGHTERS[f].0, victims(game, out, &all, f)));
    for (f, m) in all.iter().enumerate() {
        for k in 1..=3 {
            let (code, up) = (FIGHTERS[f].0, FIGHTERS[f].0.to_ascii_uppercase());
            let throw = m.scripts.get(&format!("scr{up}Throw{k}")).and_then(|s| motion::throw(s));
            let Some((number, start, gap)) = throw else { continue };
            let Some(i) = motion::out_index(number, m.first, m.motions.len()) else { continue };
            let meta = json!({"throw": k, "clip": m.names[i], "start": f64::from(start) / 1000.0, "gap": f64::from(gap) / 1000.0});
            out.add("throw", code, &format!("Throw {k}"), &format!("models/fighter/{code}_0.glb"), meta);
        }
    }
    Ok(())
}

fn one_costume(game: &Game, out: &Out, m: &Moves, (code, long, costume): (&str, &str, usize), id: &str) -> Result<()> {
    let wad = if costume == 0 { m.wad.clone() } else { game.disc.wad(&format!("media/{code}{costume}.jwad"))? };
    let pictures = game.pictures(&wad)?;
    let named: Vec<(String, &Motion)> =
        if costume == 0 { m.names.iter().cloned().zip(&m.motions).collect() } else { Vec::new() };
    let own;
    let model = if costume == 0 {
        &m.model
    } else {
        own = convert::parse_model(&game.find(&wad, &format!("/{id}_c0.ptmf"))?)?;
        &own
    };
    let (glb, mut meta) = convert::fighter(model, &pictures, &named)?;
    let mut stages = Vec::new();
    for stage in game.damage(code, long, costume)? {
        let mut files = serde_json::Map::new();
        for (whole, p) in stage.iter().filter(|(n, _)| !n.starts_with("ab_")) {
            files.insert(whole.clone(), json!(out.picture(p, whole)?));
        }
        stages.push(Value::Object(files));
    }
    meta["damage"] = json!(stages);
    let rel = format!("models/fighter/{id}.glb");
    out.write(&rel, &glb)?;
    out.add("fighter", code, id, &rel, meta);
    Ok(())
}

/// What happens to the fighter `v` in everybody's throws (`motionXXYY.mn`), named `YY 1` to `YY 3`.
fn victims(game: &Game, out: &Out, all: &[Moves], v: usize) -> Result<()> {
    let (code, m) = (FIGHTERS[v].0, &all[v]);
    let files = FIGHTERS.iter().map(|a| {
        let file = game.find(&m.wad, &format!("/motion{code}{}.mn", a.0))?;
        Ok((a.0, motion::parse(&file)?))
    });
    let files = files.collect::<Result<Vec<_>>>()?;
    let mut named = Vec::new();
    for (attacker, (first, motions)) in &files {
        for k in 1..=3 {
            let name = format!("scr{}{}Throw{k}Reaction", code.to_ascii_uppercase(), attacker.to_ascii_uppercase());
            let plays = m.scripts.get(&name).map(|s| motion::plays(s));
            let found = plays.and_then(|mut p| p.find_map(|p| motion::out_index(p.0, *first, motions.len())));
            // (against Zhao Yen only Fiery Phoenix has scripts; the others' motions are there, in the throws' order)
            let i = found.unwrap_or(k - 1);
            named.push((format!("{attacker} {k}"), motions.get(i).with_context(|| format!("no motion for {name}"))?));
        }
    }
    out.write(&format!("models/throw/{code}.glb"), &convert::motions(&m.model, &named))
}

fn arenas(game: &Game, out: &Out) -> Result<()> {
    ARENAS.par_iter().for_each(|(id, _)| {
        out.note(
            id,
            (|| {
                let wad = game.disc.wad(&format!("media/{id}_n.jwad"))?;
                let a = convert::parse_arena(&game.find(&wad, ".cbk")?)?;
                let (glb, mut meta) = convert::arena(&a, &game.pictures(&wad)?)?;
                let settings = String::from_utf8_lossy(&game.find(&wad, ".scp")?).into_owned();
                let start = |k: &str| -> f32 {
                    let line = settings.lines().find_map(|l| l.trim().strip_prefix(k));
                    line.and_then(|v| v.trim().parse().ok()).unwrap_or_default()
                };
                meta["start"] = json!([-start("STARTPOSX"), start("STARTPOSY"), start("STARTPOSZ")]);
                let rel = format!("models/arena/{id}.glb");
                out.write(&rel, &glb)?;
                out.add("arena", "arena", id, &rel, meta);
                Ok(())
            })(),
        );
    });
    Ok(())
}

/// The archives with loose models: the arenas' and what the game always has.
fn props(game: &Game, out: &Out) -> Result<()> {
    let common = "media/lang/english/init.jwad";
    let wads = ARENAS.iter().map(|(id, _)| (*id, format!("media/{id}_n.jwad")));
    let wads: Vec<(&str, String)> =
        wads.chain([("common", common.to_owned()), ("ex", "media/exchi.jwad".into())]).collect();
    let shared = game.pictures(&game.disc.wad(common)?)?;
    wads.par_iter().for_each(|(id, file)| {
        out.note(
            id,
            (|| {
                let wad = game.disc.wad(file)?;
                let mut pictures = game.pictures(&wad)?;
                if let Some(e) = wad.iter().find(|(p, _)| p.ends_with(".cbk")) {
                    let a = convert::parse_arena(&game.disc.unpack(e.1)?)?;
                    for (name, glb, meta) in convert::breakables(&a, &pictures)? {
                        let rel = safe(&format!("models/prop/{id}/{name}.glb"));
                        out.write(&rel, &glb)?;
                        out.add("prop", id, &name, &rel, meta);
                    }
                }
                let models = || wad.iter().filter(|(p, _)| p.ends_with(".ptmf"));
                let mut wanted = Vec::new();
                for (path, e) in models() {
                    wanted
                        .push((stem(path), convert::parse_model(&game.disc.unpack(e)?).with_context(|| path.clone())?));
                }
                for t in wanted.iter().flat_map(|m| &m.1.meshes).filter_map(|m| m.textures.first()) {
                    let name = stem(t).to_ascii_lowercase();
                    if let (false, Some(p)) = (pictures.contains_key(&name), shared.get(&name)) {
                        pictures.insert(name, convert::Picture { file: p.file.clone(), texture: p.texture.clone() });
                    }
                }
                for (name, m) in &wanted {
                    let path = wad.iter().find(|(p, _)| p.ends_with(&format!("/{name}.baf")));
                    let path = path.map(|p| game.disc.unpack(p.1)).transpose()?;
                    let (glb, meta) = convert::piece(m, &pictures, path.as_deref())?;
                    let rel = safe(&format!("models/prop/{id}/{name}.glb"));
                    out.write(&rel, &glb)?;
                    out.add("prop", id, name, &rel, meta);
                }
                Ok(())
            })(),
        );
    });
    Ok(())
}

/// What the game shows on the meshes that name no picture of their own, judged by the names.
const SHOWN: [(&str, &str); 4] = [
    ("chi_fa_runeblade_01", "chi_fa_runeblade_loop"),
    ("chi_gs_blade_01a", "chi_gs_blade"),
    ("chi_gs_spinmovie", "gs_bladespin"),
    ("wg_vomitball", "vomitballa"),
];

/// The pictures `name00`, `name01`... that `name` starts or is one of.
fn frames(pictures: &Pictures, name: &str) -> Vec<String> {
    let base = |n: &str| n.trim_end_matches(|c: char| c.is_ascii_digit()).to_owned();
    let mut all: Vec<&String> = pictures.keys().filter(|n| n.len() > base(n).len() && base(n) == base(name)).collect();
    all.sort_by_key(|n| n[base(n).len()..].parse::<u32>().unwrap_or(0));
    all.into_iter().cloned().collect()
}

fn effects(game: &Game, out: &Out) -> Result<()> {
    let shared = game.pictures(&game.disc.wad("media/lang/english/init.jwad")?)?;
    FIGHTERS.par_iter().for_each(|(code, ..)| {
        let file = format!("media/{code}chi.jwad");
        if game.disc.files.contains_key(&file) {
            out.note(&file, game.disc.wad(&file).and_then(|wad| chi(game, out, code, &wad, &shared)));
        }
    });
    Ok(())
}

fn chi(game: &Game, out: &Out, code: &str, wad: &Wad, shared: &Pictures) -> Result<()> {
    let pictures = game.pictures(wad)?;
    let look = |n: &str| pictures.get(n).or_else(|| shared.get(n));
    let movies: BTreeMap<&str, &Packed> =
        wad.iter().filter(|(p, _)| p.ends_with(".xmv")).map(|(p, e)| (stem(p), e)).collect();
    let mut used: HashSet<String> = HashSet::new();
    let mut write = |name: &str, corners: Option<&[_]>, texture: &str| -> Result<()> {
        let group = frames(&pictures, texture);
        let first = if group.len() > 2 { group[0].as_str() } else { texture };
        let mut extras = json!({});
        used.insert(texture.to_owned());
        if group.len() > 2 {
            let files = group.iter().map(|n| out.picture(&pictures[n], n)).collect::<Result<Vec<_>>>()?;
            extras["frames"] = json!(files);
            used.extend(group.iter().cloned());
        } else if let Some(e) = movies.get(texture) {
            let rel = safe(&format!("video/effect/{texture}.mp4"));
            movie(&game.disc.unpack(e)?, &out.path(&rel)?)?;
            extras["video"] = json!(rel);
        }
        let moving = extras.clone();
        let (glb, mut meta) = convert::effect(corners, texture, look(first).map(|p| &p.texture), extras)?;
        let rel = safe(&format!("models/effect/{code}/{name}.glb"));
        out.write(&rel, &glb)?;
        meta["frames"] = json!(moving["frames"].as_array().map_or(0, Vec::len));
        meta["video"] = json!(!moving["video"].is_null());
        meta["sprite"] = json!(corners.is_none());
        out.add("effect", code, name, &rel, meta);
        Ok(())
    };
    for (path, e) in wad {
        let name = stem(path);
        if path.ends_with(".act") {
            let (corners, texture) = convert::act(&game.disc.unpack(e)?).with_context(|| path.clone())?;
            let texture = texture.to_ascii_lowercase();
            let named = SHOWN.iter().find(|s| s.0 == name).map_or(stem(&texture), |s| s.1);
            // (`blastloop001` is `b_blastloop001` in Divine Fist's)
            let other = || pictures.keys().find(|n| n.ends_with(&format!("_{named}")));
            let known = look(named).is_some() || movies.contains_key(named);
            write(name, Some(&corners), if known { named } else { other().map_or(named, |n| n) })?;
        } else if path.ends_with(".bst") {
            let corners = convert::bst(&game.disc.unpack(e)?).with_context(|| path.clone())?;
            // (a tree does not say its picture: it has the same name)
            let start = name.trim_end_matches(|c: char| c.is_ascii_digit() || c == '_');
            let texture = [&pictures, shared].into_iter().find_map(|p| p.keys().find(|n| n.starts_with(start)));
            write(name, Some(&corners), texture.map_or(name, |t| t.as_str()))?;
        }
    }
    let loose: Vec<String> = pictures.keys().cloned().chain(movies.keys().map(|m| (*m).to_owned())).collect();
    let mut done = HashSet::new();
    for n in loose {
        let group = frames(&pictures, &n);
        let id = if group.len() > 2 { group[0].clone() } else { n };
        if done.insert(id.clone()) {
            write(&format!("sprite_{id}"), None, &id)?;
        }
    }
    Ok(())
}

fn hash(d: &[u8]) -> u64 {
    let mut h = DefaultHasher::new();
    d.hash(&mut h);
    h.finish()
}

/// The files of the languages' archives with their language, or "" for one that is the same in all that have it.
fn languages(game: &Game, end: &str) -> Result<Vec<(String, &'static str, Packed)>> {
    let mut by_path: BTreeMap<String, Vec<(&'static str, Packed, u64)>> = BTreeMap::new();
    for (code, name) in LANGUAGES {
        for file in ["init", "sounds"] {
            let wad = game.disc.wad(&format!("media/lang/{name}/{file}.jwad"))?;
            for (path, e) in wad.into_iter().filter(|(p, _)| p.contains(end)) {
                let h = hash(&game.disc.packed(&e)?);
                let versions = by_path.entry(path).or_default();
                if !versions.iter().any(|v| v.0 == code) {
                    versions.push((code, e, h));
                }
            }
        }
    }
    let mut out = Vec::new();
    for (path, v) in by_path {
        if v.iter().all(|x| x.2 == v[0].2) {
            out.push((path, "", v[0].1));
        } else {
            out.extend(v.into_iter().map(|(code, e, _)| (path.clone(), code, e)));
        }
    }
    Ok(out)
}

fn images(game: &Game, out: &Out) -> Result<()> {
    // (the same file is in many archives)
    let seen = Mutex::new(HashSet::new());
    let one = |group: &str, lang: &str, file: &str, data: &[u8]| -> Result<()> {
        if !lock(&seen).insert(hash(data)) {
            return Ok(());
        }
        for (name, texture) in game.textures(file, data)? {
            let meta = json!({"w": texture.width, "h": texture.height, "lang": lang});
            let p = convert::Picture {
                file: if lang.is_empty() { file.into() } else { format!("{lang}-{file}") },
                texture,
            };
            // (the damaged textures are stored under the names of the whole ones)
            let whole = (1..4).fold(name.clone(), |n, k| n.replace(&format!("_dm{k}"), ""));
            let rel = out.picture(&p, &whole)?;
            out.add("image", group, &name, &rel, meta);
        }
        Ok(())
    };
    // shortcut: the fonts (a texture for each letter) are left out, when somebody wants them
    let files: Vec<&String> = game.disc.files.keys().filter(|p| p.ends_with(".xpr") && !p.contains("fonts/")).collect();
    files.par_iter().for_each(|p| {
        let group = if p.contains("_damage_") { "Damage" } else { "Common" };
        // (Shou Hsing was never made: his files are empty)
        if !p.contains("shouhsing") {
            out.note(p, game.disc.file(p).and_then(|d| one(group, "", stem(p), &d)));
        }
    });
    languages(game, ".xpr")?.par_iter().filter(|f| !f.0.contains("fonts/")).for_each(|(path, lang, e)| {
        out.note(path, game.disc.unpack(e).and_then(|d| one("Menus", lang, stem(path), &d)));
    });
    let wads: Vec<&String> = game.disc.files.keys().filter(|p| p.ends_with(".jwad") && !p.contains("/lang/")).collect();
    wads.par_iter().for_each(|w| {
        let id = stem(w);
        let arena = ARENAS.iter().find(|a| id.strip_suffix("_n") == Some(a.0)).map(|a| format!("Arenas/{}", a.1));
        let fighter = || FIGHTERS.iter().find(|f| id.starts_with(f.0)).map(|f| format!("Fighters/{}", f.1));
        let group = arena.or_else(fighter).unwrap_or_else(|| "Menus".into());
        let r = game.disc.wad(w).map(|wad| {
            for (path, e) in wad.iter().filter(|(p, _)| p.ends_with(".xpr")) {
                out.note(path, game.disc.unpack(e).and_then(|d| one(&group, "", stem(path), &d)));
            }
        });
        out.note(w, r);
    });
    Ok(())
}

/// ffmpeg from a file with `input` beside `to`: its XMV reader goes back and forth, which a pipe cannot (it then stops
/// early without an error).
fn ffmpeg(input: &[u8], args: &[&str], to: &Path) -> Result<()> {
    let mut from = to.as_os_str().to_owned();
    from.push(".part");
    std::fs::write(&from, input)?;
    let mut c = Command::new("ffmpeg");
    c.args(["-v", "error", "-nostdin", "-y", "-i"]).arg(&from).args(args).arg(to);
    let end = c.output();
    std::fs::remove_file(&from)?;
    let end = end.context("cannot run ffmpeg (is it installed?)")?;
    ensure!(end.status.success(), "ffmpeg: {}", String::from_utf8_lossy(&end.stderr).trim());
    Ok(())
}

fn movie(input: &[u8], to: &Path) -> Result<()> {
    let args = "-map 0:v:0 -map 0:a:0? -vf pad=ceil(iw/2)*2:ceil(ih/2)*2 -c:v libx264 -crf 20 -pix_fmt yuv420p -c:a aac -b:a 160k -movflags +faststart";
    ffmpeg(input, &args.split(' ').collect::<Vec<_>>(), to)
}

/// The length of a WAV in seconds, from its chunks (Xbox ADPCM: 64 samples in 36 bytes a channel).
fn seconds(d: &[u8]) -> Option<f64> {
    let at = |id: &[u8]| {
        let mut o = 12;
        while o + 8 <= d.len() && &d[o..o + 4] != id {
            o += 8 + (crate::disc::u32le(d, o + 4) as usize).checked_next_multiple_of(2)?;
        }
        (o + 8 <= d.len()).then_some(o)
    };
    let (f, data) = (at(b"fmt ")?, at(b"data")?);
    let f = d.get(f + 8..f + 24)?;
    let size = (crate::disc::u32le(d, data + 4) as usize).min(d.len() - data - 8);
    let frame = f64::from(crate::disc::u16le(f, 12)).max(1.0);
    let samples = if crate::disc::u16le(f, 0) == 0x69 { 64.0 } else { 1.0 };
    let s = size as f64 / frame * samples / f64::from(crate::disc::u32le(f, 4)).max(1.0);
    Some((s * 100.0).round() / 100.0)
}

fn audio(game: &Game, out: &Out) -> Result<()> {
    languages(game, ".wav")?.par_iter().for_each(|(path, lang, e)| {
        out.note(
            path,
            (|| {
                // (one name on the disc goes on after its .wav)
                let name = path.trim_start_matches("sounds/adpcm/").split(".wav").next().unwrap_or(path);
                let (group, name) = name.rsplit_once('/').unwrap_or(("other", name));
                let d = game.disc.unpack(e)?;
                let folder = if lang.is_empty() { "all" } else { lang };
                let rel = safe(&format!("audio/{folder}/{group}/{name}.ogg"));
                ffmpeg(&d, &["-vn", "-c:a", "libopus", "-b:a", "96k", "-ar", "48000"], &out.path(&rel)?)?;
                let kind = if group.starts_with("music") { "music" } else { "audio" };
                out.add(kind, group, name, &rel, json!({"seconds": seconds(&d), "lang": lang}));
                Ok(())
            })(),
        );
    });
    Ok(())
}

fn video(game: &Game, out: &Out) -> Result<()> {
    // subtitles: movie -> language -> WebVTT
    let mut subs: HashMap<String, BTreeMap<&str, String>> = HashMap::new();
    let numbers = text::text_numbers(&game.disc.file("media/lang/english/guistrings.str")?)?;
    for (code, name) in LANGUAGES {
        let texts = text::texts(&game.disc.file(&format!("media/lang/{name}/guistrings.str"))?)?;
        for (path, e) in
            game.disc.wad(&format!("media/lang/{name}/init.jwad"))?.iter().filter(|(p, _)| p.ends_with(".sub"))
        {
            let sub = String::from_utf8_lossy(&game.disc.unpack(e)?).into_owned();
            if let Some(vtt) = text::subtitles(&sub, &numbers, &texts) {
                subs.entry(stem(path).to_owned()).or_default().insert(code, vtt);
            }
        }
    }
    let movies: Vec<&String> = game.disc.files.keys().filter(|n| n.ends_with(".xmv")).collect();
    // (x264 uses many cores itself)
    let pool = rayon::ThreadPoolBuilder::new().num_threads(2).build()?;
    pool.install(|| {
        movies.par_iter().for_each(|path| {
            out.note(
                path,
                (|| {
                    let id = stem(path);
                    let lang = LANGUAGES
                        .iter()
                        .find(|l| path.starts_with(&format!("media/lang/{}/", l.1)))
                        .map_or("", |l| l.0);
                    let group = if path.starts_with("demos/") {
                        "Other games"
                    } else if lang.is_empty() {
                        "Movies"
                    } else {
                        "Story"
                    };
                    let base = safe(&format!("video/{}/{id}", if lang.is_empty() { "all" } else { lang }));
                    let (rel, poster) = (format!("{base}.mp4"), format!("{base}.jpg"));
                    movie(&game.disc.file(path)?, &out.path(&rel)?)?;
                    let shot = Command::new("ffmpeg")
                        .args(["-v", "error", "-y", "-i"])
                        .arg(out.path(&rel)?)
                        .args(["-vf", "thumbnail=100,scale=480:-2", "-frames:v", "1"])
                        .arg(out.path(&poster)?)
                        .status()?;
                    ensure!(shot.success(), "no poster picture");
                    let mut files = serde_json::Map::new();
                    for (code, vtt) in subs.get(id).into_iter().flatten().filter(|s| lang.is_empty() || *s.0 == lang) {
                        let rel = safe(&format!("video/subtitles/{code}/{id}.vtt"));
                        out.write(&rel, vtt.as_bytes())?;
                        files.insert((*code).to_owned(), json!(rel));
                    }
                    out.add("video", group, id, &rel, json!({"thumb": poster, "lang": lang, "subtitles": files}));
                    Ok(())
                })(),
            );
        });
    });
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_stay_inside() {
        assert_eq!(safe("audio/../../etc/a b:c.ogg"), "audio/etc/a_b_c.ogg");
        assert_eq!(safe("a\\..\\b//./c"), "a/b/c");
    }

    #[test]
    fn length_of_xbox_adpcm() {
        let mut d = b"RIFF\0\0\0\0WAVEfmt \x14\0\0\0".to_vec();
        for (v, n) in [(0x69u32, 2), (1, 2), (6400, 4), (3600, 4), (36, 2), (4, 2), (2, 2), (64, 2)] {
            d.extend(&v.to_le_bytes()[..n]);
        }
        d.extend(b"data\x68\x01\0\0");
        d.resize(d.len() + 360, 0);
        assert_eq!(seconds(&d), Some(0.1));
        assert_eq!(seconds(&d[..30]), None);
    }
}
