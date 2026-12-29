//! The disc's models as glTF binaries. The game is left-handed: x is mirrored.

use crate::arena::{self, Arena, Corner, hidden, intact};
use crate::disc::{Disc, Reader, Wad};
use crate::gltf::{Channel, Gltf, Prim, Values};
use crate::model::{self, M3, Model, V3, turn};
use crate::motion::{self, FPS, Keys, Motion};
use crate::text::{self, TextureNames, names_of};
use crate::xpr::{self, Texture};
use anyhow::{Context, Result};
use ok_converter_common::io::DiscFile;
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap};

/// Code, name, and the name in the damage pictures' files.
pub const FIGHTERS: [(&str, &str, &str); 13] = [
    ("df", "Divine Fist", "divinefist"),
    ("di", "Divinity", "divinity"),
    ("ex", "Exile", "exile"),
    ("fa", "Fatalist", "fatalist"),
    ("fp", "Fiery Phoenix", "fieryphoenix"),
    ("ft", "Fierce Tiger", "fiercetiger"),
    ("ge", "Geist", "geist"),
    ("im", "Iron Monk", "ironmonk"),
    ("jd", "Jade Dragon", "jadedragon"),
    ("ms", "Master Sage", "mastersage"),
    ("va", "Vapor", "vapor"),
    ("wg", "Wulong Goth", "wulonggoth"),
    ("zy", "Zhao Yen", "zhaoyen"),
];

/// Named after the game's own texts and what its narrator says.
pub const ARENAS: [(&str, &str); 13] = [
    ("pi_z01", "Pier Boardwalk"),
    ("pi_z02", "Pier Arcade"),
    ("mc_z01", "Peking Palace Rooftop"),
    ("mc_z03", "Peking Palace Street"),
    ("mu_z01", "Arms & Armor Hall"),
    ("mu_z02", "Museum Lobby"),
    ("ar_z01", "Shipwreck"),
    ("ar_z02", "South Pole Excavation"),
    ("ms_z01", "Neidan Training Room"),
    ("ms_z02", "Neidan Courtyard"),
    ("yl_z01", "Yan-Lo Penthouse"),
    ("yl_z02", "Yan-Lo Lobby"),
    ("bs_01", "Palace of Shou-Hsing"),
];

pub const LANGUAGES: [(&str, &str); 5] =
    [("en", "english"), ("fr", "french"), ("de", "german"), ("es", "spanish"), ("it", "italian")];

/// Hair and torn cloth: their pictures' alpha cuts shapes out. In the others it is the shine.
const CUT_OUT: [u32; 3] = [0x295, 0x262, 0x19a];
/// Glows, which the game adds to what is behind them.
const GLOW: [u32; 2] = [0x7, 0x1a99];

pub struct Game {
    pub disc: Disc,
    pub names: TextureNames,
}

/// Textures by their names in small letters.
pub type Pictures = BTreeMap<String, Picture>;

pub struct Picture {
    /// The file it is from.
    pub file: String,
    pub texture: Texture,
}

pub fn stem(path: &str) -> &str {
    let name = path.rsplit('/').next().unwrap_or(path);
    name.split('.').next().unwrap_or(name)
}

/// The damage pictures under one kind of name: `fp_0_damage_1`.
pub fn canonical(stem: &str) -> String {
    let long = FIGHTERS.iter().find_map(|f| Some((f.0, stem.strip_prefix(f.2)?.strip_prefix("_damage")?)));
    match long {
        Some((code, rest)) => format!("{code}_0_damage{rest}"),
        None => stem.replace("_c0_damage", "_damage"),
    }
}

impl Game {
    pub fn open(image: &dyn DiscFile) -> Result<Game> {
        let disc = Disc::open(image)?;
        let names = text::texture_names(&disc.file("media/textures/texture_info.cls")?)
            .context("not Tao Feng: Fist of the Lotus")?;
        Ok(Game { disc, names })
    }

    pub fn textures(&self, stem: &str, data: &[u8]) -> Result<Vec<(String, Texture)>> {
        let t = xpr::parse(data).with_context(|| stem.to_owned())?;
        Ok(names_of(&self.names, &canonical(stem), t.len()).into_iter().zip(t).collect())
    }

    /// The textures of an archive, but its fonts.
    pub fn pictures(&self, wad: &Wad) -> Result<Pictures> {
        let mut out = Pictures::new();
        for (path, e) in wad.iter().filter(|(p, _)| p.ends_with(".xpr") && !p.contains("fonts/")) {
            for (name, texture) in self.textures(stem(path), &self.disc.unpack(e)?)? {
                out.insert(name, Picture { file: stem(path).to_owned(), texture });
            }
        }
        Ok(out)
    }

    /// An archive's file whose path ends so.
    pub fn find(&self, wad: &Wad, end: &str) -> Result<Vec<u8>> {
        let e = wad.iter().find(|(p, _)| p.ends_with(end)).with_context(|| format!("no {end}"))?;
        self.disc.unpack(e.1).with_context(|| end.to_owned())
    }

    /// The stages of damage of a costume: texture name -> picture.
    pub fn damage(&self, code: &str, long: &str, costume: usize) -> Result<Vec<Pictures>> {
        let stage = |n: usize| {
            let stem = if costume == 0 { format!("{long}_damage_{n}") } else { format!("{code}_1_c0_damage_{n}") };
            let data = self.disc.file(&format!("media/textureresources/{stem}.xpr"))?;
            let whole = |name: &str| name.replace(&format!("_dm{}", n + 1), "");
            let all = self.textures(&stem, &data)?.into_iter();
            Ok(all.map(|(name, texture)| (whole(&name), Picture { file: canonical(&stem), texture })).collect())
        };
        (0..3).map(stage).collect()
    }
}

fn mirror([x, y, z]: V3) -> V3 {
    [-x, y, z]
}
fn mirror_turn([x, y, z, w]: [f32; 4]) -> [f32; 4] {
    [x, -y, -z, w]
}

/// The pictures already in a glTF, by name.
type Have = HashMap<String, usize>;

fn picture(g: &mut Gltf, have: &mut Have, pictures: &Pictures, name: &str) -> Result<Option<usize>> {
    let Some(p) = pictures.get(name) else { return Ok(None) };
    if let Some(&i) = have.get(name) {
        return Ok(Some(i));
    }
    let i = g.add_png(&xpr::png(&p.texture)?);
    have.insert(name.to_owned(), i);
    Ok(Some(i))
}

/// The meshes of a model as one mesh, the skin's joints being its bones.
fn body(g: &mut Gltf, m: &Model, pictures: &Pictures, skinned: bool) -> Result<(Option<usize>, usize)> {
    let (mut prims, mut have, mut triangles) = (Vec::new(), Have::new(), 0);
    for mesh in &m.meshes {
        let name = mesh.textures.first().map(|t| stem(t).to_ascii_lowercase()).unwrap_or_default();
        let texture = picture(g, &mut have, pictures, &name)?;
        let alpha = pictures.get(&name).is_some_and(|p| p.texture.alpha);
        let glow = GLOW.contains(&mesh.shader);
        let cut = alpha && (CUT_OUT.contains(&mesh.shader) || !skinned);
        let mode = if glow {
            "BLEND"
        } else if cut {
            "MASK"
        } else {
            "OPAQUE"
        };
        let material = g.add_material_mode(&name, texture, mode);
        let slot = &mut g.materials[material];
        slot["extras"] = json!({"part": mesh.name, "shader": mesh.shader});
        if glow {
            slot["extras"]["additive"] = json!(true);
        }
        if texture.is_none() {
            let [r, gr, b] = mesh.diffuse.map(|c| c.clamp(0.0, 1.0));
            slot["pbrMetallicRoughness"]["baseColorFactor"] = json!([r, gr, b, 1.0]);
        }
        triangles += mesh.index.len() / 3;
        prims.push(Prim {
            pos: mesh.pos.iter().map(|&p| mirror(p)).collect(),
            nrm: mesh.normal.iter().map(|&n| mirror(n)).collect(),
            uv: mesh.uv.clone(),
            idx: mesh.index.clone(),
            material: Some(material),
            col: (!mesh.colour.is_empty()).then(|| mesh.colour.iter().map(|&c| colour(c)).collect()),
            joints: skinned.then(|| mesh.skin.iter().map(|s| s.0).collect()),
            weights: skinned.then(|| mesh.skin.iter().map(|s| s.1).collect()),
        });
    }
    Ok((g.add_mesh("body", prims), triangles))
}

/// glTF wants a linear colour; the game multiplies the bytes as they are.
fn colour(c: [u8; 4]) -> [f32; 4] {
    let linear = |b: u8| (f32::from(b) / 255.0).powf(2.2);
    [linear(c[0]), linear(c[1]), linear(c[2]), f32::from(c[3]) / 255.0]
}

/// The bones as nodes, the first of them a root. In the rest pose none is turned: the motions turn about the model's axes.
fn skeleton(g: &mut Gltf, m: &Model) {
    for (i, b) in m.bones.iter().enumerate() {
        let from = b.parent.map_or([0.0; 3], |p| m.bones[p].at);
        let at: V3 = std::array::from_fn(|k| b.at[k] - from[k]);
        let children: Vec<usize> = (0..m.bones.len()).filter(|&c| m.bones[c].parent == Some(i)).collect();
        let mut node = json!({"name": b.name, "translation": mirror(at)});
        if !children.is_empty() {
            node["children"] = json!(children);
        }
        g.add_node(node);
        if b.parent.is_none() {
            g.add_root(i);
        }
    }
}

fn animate(g: &mut Gltf, m: &Model, name: &str, motion: &Motion) {
    let times = |k: &[f32]| k.to_vec();
    let mut channels = vec![Channel {
        node: 0,
        times: motion.root.iter().map(|k| k.0).collect(),
        values: Values::Translation(motion.root.iter().map(|k| mirror(k.1)).collect()),
    }];
    let split = |k: &Keys<4>| -> (Vec<f32>, Vec<[f32; 4]>) { k.iter().copied().unzip() };
    for (node, b) in m.bones.iter().enumerate() {
        let Some((track, part)) = b.track else { continue };
        let Some(keys) = motion.tracks.get(track) else { continue };
        let (t, v) = split(keys);
        let turned = v.into_iter().map(|q| mirror_turn(if part == 1.0 { q } else { motion::partly(q, part) }));
        channels.push(Channel { node, times: times(&t), values: Values::Rotation(turned.collect()) });
    }
    g.add_animation(name, channels);
}

/// A costume; with its motions if they are given with their names.
pub fn fighter(m: &Model, pictures: &Pictures, motions: &[(String, &Motion)]) -> Result<(Vec<u8>, Value)> {
    let mut g = Gltf::default();
    skeleton(&mut g, m);
    let (mesh, triangles) = body(&mut g, m, pictures, true)?;
    let inverse: Vec<[f32; 16]> = m
        .bones
        .iter()
        .map(|b| {
            let [x, y, z] = mirror(b.at);
            [1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1., 0., -x, -y, -z, 1.]
        })
        .collect();
    let skin = g.add_skin((0..m.bones.len()).collect(), &inverse, 0);
    let node = g.add_node(json!({"name": "body", "mesh": mesh, "skin": skin}));
    g.add_root(node);
    for (name, motion) in motions {
        animate(&mut g, m, name, motion);
    }
    let top = m.meshes.iter().filter(|m| m.shader != 7).flat_map(|m| &m.pos).map(|p| p[1]).fold(0.0, f32::max);
    let height = (f64::from(top) * 100.0).round() / 100.0;
    Ok((g.into_glb(), json!({"triangles": triangles, "animations": motions.len(), "height": height})))
}

/// The skeleton alone with motions: what happens to a fighter in the others' throws.
pub fn motions(m: &Model, motions: &[(String, &Motion)]) -> Vec<u8> {
    let mut g = Gltf::default();
    skeleton(&mut g, m);
    for (name, motion) in motions {
        animate(&mut g, m, name, motion);
    }
    g.into_glb()
}

/// Triangles as a glTF mesh, equal corners joined.
fn prim(corners: &[Corner], centre: V3, material: usize) -> Prim {
    let mut p = Prim { material: Some(material), col: Some(Vec::new()), ..Prim::default() };
    let mut seen: HashMap<Corner, u32> = HashMap::new();
    for c in corners {
        let i = *seen.entry(*c).or_insert_with(|| {
            let at = c.pos();
            p.pos.push(mirror(std::array::from_fn(|k| at[k] - centre[k])));
            p.uv.push(c.uv());
            if let Some(col) = &mut p.col {
                col.push(colour(c.colour));
            }
            p.pos.len() as u32 - 1
        });
        p.idx.push(i);
    }
    p
}

/// A material that shows its picture as it is, times the corners' colours.
fn plain(g: &mut Gltf, name: &str, texture: Option<usize>, look: Option<&Texture>, glow: bool) -> usize {
    let mode = match look {
        _ if glow => "BLEND",
        Some(t) if t.translucent => "BLEND",
        Some(t) if t.alpha => "MASK",
        _ => "OPAQUE",
    };
    let m = g.add_material_mode(name, texture, mode);
    g.materials[m]["extensions"] = json!({"KHR_materials_unlit": {}});
    if glow {
        g.materials[m]["extras"] = json!({"additive": true});
    }
    m
}

/// Whether a picture without alpha is light that the game adds.
fn glows(name: &str, t: &Texture) -> bool {
    !t.alpha && ["additive", "corona", "glow", "neon_trans", "_add", "light_beam"].iter().any(|w| name.contains(w))
}

struct Scene<'a> {
    g: Gltf,
    have: Have,
    materials: HashMap<(String, bool), usize>,
    pictures: &'a Pictures,
}

impl Scene<'_> {
    /// A node with the object `k` of an arena; None if the game never draws it.
    fn object(&mut self, a: &Arena, k: usize, centre: V3) -> Result<Option<usize>> {
        let mut prims = Vec::new();
        for b in a.batches.iter().filter(|b| b.object == k) {
            let file = &a.textures[b.texture];
            if hidden(&a.objects[k], file) {
                continue;
            }
            let name = stem(file).to_ascii_lowercase();
            // (water and floors with a reflection: only the corners say that they are clear)
            let clear = b.corners.iter().any(|c| c.colour[3] < 250);
            let key = (name.clone(), clear);
            let material = match self.materials.get(&key) {
                Some(&m) => m,
                None => {
                    let texture = picture(&mut self.g, &mut self.have, self.pictures, &name)?;
                    let look = self.pictures.get(&name).map(|p| &p.texture);
                    let m = plain(&mut self.g, &name, texture, look, look.is_some_and(|t| glows(&name, t)));
                    if clear {
                        self.g.materials[m]["alphaMode"] = json!("BLEND");
                    }
                    self.materials.insert(key, m);
                    m
                }
            };
            prims.push(prim(&b.corners, centre, material));
        }
        let name = a.objects[k].as_str();
        let mesh = self.g.add_mesh(name, prims);
        Ok(mesh.map(|mesh| self.g.add_node(json!({"name": name, "mesh": mesh}))))
    }
}

/// An arena: its objects, the broken ones in a second scene. `extras.replaces` of those are the nodes each stands for.
pub fn arena(a: &Arena, pictures: &Pictures) -> Result<(Vec<u8>, Value)> {
    let mut s = Scene { g: Gltf::default(), have: Have::new(), materials: HashMap::new(), pictures };
    let mut whole: HashMap<String, Vec<usize>> = HashMap::new();
    let mut broken = Vec::new();
    for (k, name) in a.objects.iter().enumerate() {
        let Some(node) = s.object(a, k, [0.0; 3])? else { continue };
        let (key, is_broken) = intact(name);
        if is_broken {
            broken.push((node, key));
            s.g.broken.push(node);
        } else {
            whole.entry(key).or_default().push(node);
            s.g.add_root(node);
        }
    }
    let n = broken.len();
    for (node, key) in broken {
        for &w in whole.get(&key).into_iter().flatten() {
            s.g.nodes[w]["extras"] = json!({"breaks": true});
        }
        s.g.nodes[node]["extras"] = json!({"replaces": whole.get(&key)});
    }
    let triangles: usize = a.batches.iter().map(|b| b.corners.len() / 3).sum();
    Ok((s.g.into_glb(), json!({"triangles": triangles, "objects": a.objects.len(), "broken": n})))
}

/// Each object that can break: a glTF with the whole one and, in a second scene, the broken one, at the origin.
pub fn breakables(a: &Arena, pictures: &Pictures) -> Result<Vec<(String, Vec<u8>, Value)>> {
    let keys: Vec<(String, bool)> = a.objects.iter().map(|o| intact(o)).collect();
    let mut out = Vec::new();
    for (k, (key, _)) in keys.iter().enumerate().filter(|(_, x)| x.1) {
        let mut s = Scene { g: Gltf::default(), have: Have::new(), materials: HashMap::new(), pictures };
        let points = a.batches.iter().filter(|b| b.object == k).flat_map(|b| &b.corners).map(|c| c.pos());
        let (mut low, mut high) = ([f32::MAX; 3], [f32::MIN; 3]);
        for p in points {
            low = std::array::from_fn(|i| low[i].min(p[i]));
            high = std::array::from_fn(|i| high[i].max(p[i]));
        }
        let centre = [(low[0] + high[0]) / 2.0, low[1], (low[2] + high[2]) / 2.0];
        let Some(node) = s.object(a, k, centre)? else { continue };
        s.g.broken.push(node);
        let mut has_whole = false;
        for w in (0..keys.len()).filter(|&w| !keys[w].1 && keys[w].0 == *key) {
            if let Some(node) = s.object(a, w, centre)? {
                s.g.add_root(node);
                has_whole = true;
            }
        }
        if !has_whole {
            // (a file must show something in its first scene)
            s.g.add_root(node);
            s.g.broken.clear();
        }
        let name = a.objects[k].split("__").next().unwrap_or_default().to_owned();
        out.push((name, s.g.into_glb(), json!({"whole": has_whole})));
    }
    Ok(out)
}

fn quaternion(m: &M3) -> [f32; 4] {
    let t = m[0][0] + m[1][1] + m[2][2];
    let i = if t > 0.0 { 3 } else { (0..3).max_by(|&a, &b| m[a][a].total_cmp(&m[b][b])).unwrap_or(0) };
    if i == 3 {
        let s = (1.0 + t).sqrt() * 2.0;
        return [(m[2][1] - m[1][2]) / s, (m[0][2] - m[2][0]) / s, (m[1][0] - m[0][1]) / s, s / 4.0];
    }
    let (j, k) = ((i + 1) % 3, (i + 2) % 3);
    let s = (1.0 + m[i][i] - m[j][j] - m[k][k]).max(0.0).sqrt() * 2.0;
    let mut q = [0.0; 4];
    (q[i], q[j], q[k]) = (s / 4.0, (m[i][j] + m[j][i]) / s, (m[i][k] + m[k][i]) / s);
    q[3] = (m[k][j] - m[j][k]) / s;
    q
}

/// A loose piece (`.ptmf`), with the way it flies (`.baf`: u32 frames, each 3 f32 place and 3 f32 turn).
pub fn piece(m: &Model, pictures: &Pictures, path: Option<&[u8]>) -> Result<(Vec<u8>, Value)> {
    let mut g = Gltf::default();
    let (mesh, triangles) = body(&mut g, m, pictures, false)?;
    let node = g.add_node(json!({"name": "piece", "mesh": mesh}));
    g.add_root(node);
    if let Some(d) = path {
        let mut r = Reader::new(d);
        let (mut times, mut at, mut turns) = (Vec::new(), Vec::new(), Vec::new());
        for i in 0..r.count(24)? {
            let f: [f32; 6] = r.floats()?;
            times.push(i as f32 / FPS);
            at.push(mirror([f[0], f[1], f[2]]));
            turns.push(mirror_turn(quaternion(&turn([f[3], f[4], f[5]]))));
        }
        if !times.is_empty() {
            let moves = Channel { node, times: times.clone(), values: Values::Translation(at) };
            g.add_animation("path", vec![moves, Channel { node, times, values: Values::Rotation(turns) }]);
        }
    }
    Ok((g.into_glb(), json!({"triangles": triangles, "animated": path.is_some()})))
}

/// The mesh of a chi attack, or a square for a picture that has none. `extras` tells the gallery how its picture moves.
pub fn effect(
    corners: Option<&[Corner]>,
    name: &str,
    look: Option<&Texture>,
    extras: Value,
) -> Result<(Vec<u8>, Value)> {
    let mut g = Gltf::default();
    let texture = look.map(|t| xpr::png(t).map(|p| g.add_png(&p))).transpose()?;
    let material = plain(&mut g, name, texture, look, look.is_none_or(|t| !t.alpha));
    if let (Value::Object(to), Value::Object(from)) = (&mut g.materials[material]["extras"], &extras) {
        to.extend(from.clone());
    } else {
        g.materials[material]["extras"] = extras;
    }
    let p = match corners {
        Some(c) => prim(c, [0.0; 3], material),
        None => Prim {
            pos: vec![[-0.5, 0.0, 0.0], [0.5, 0.0, 0.0], [0.5, 1.0, 0.0], [-0.5, 1.0, 0.0]],
            uv: vec![[0.0, 1.0], [1.0, 1.0], [1.0, 0.0], [0.0, 0.0]],
            idx: vec![0, 1, 2, 0, 2, 3],
            material: Some(material),
            ..Prim::default()
        },
    };
    let triangles = p.idx.len() / 3;
    let mesh = g.add_mesh(name, vec![p]);
    let node = g.add_node(json!({"name": name, "mesh": mesh}));
    g.add_root(node);
    Ok((g.into_glb(), json!({"triangles": triangles})))
}

pub use arena::{act, bst, parse as parse_arena};
pub use model::parse as parse_model;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn turns_as_quaternions() {
        for v in [[0.3, -1.2, 0.7], [0.0, std::f32::consts::PI, 0.0], [3.0, 0.1, -2.0]] {
            let m = turn(v);
            let [x, y, z, w] = quaternion(&m);
            assert!((x * x + y * y + z * z + w * w - 1.0).abs() < 1e-5);
            // the image of the x axis
            let to = [1.0 - 2.0 * (y * y + z * z), 2.0 * (x * y + z * w), 2.0 * (x * z - y * w)];
            assert!((0..3).all(|i| (to[i] - m[i][0]).abs() < 1e-5), "{v:?}");
        }
    }

    #[test]
    fn damage_files_have_one_kind_of_name() {
        assert_eq!(canonical("fieryphoenix_damage_2"), "fp_0_damage_2");
        assert_eq!(canonical("df_1_c0_damage_0"), "df_1_damage_0");
        assert_eq!(canonical("vaporchi"), "vaporchi");
    }
}
