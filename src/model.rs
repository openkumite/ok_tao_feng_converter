//! Models (`.ptmf`): a skeleton and meshes, each with its material, its textures' names and the bones it uses.
//!
//! str = u32 length and bytes, flag = u8, `flag? x` = x only if the flag is set. Bone: 10 f32 {0, 0, 0, 3 offset from the
//! parent, 3 rotation, length}, str name, i32 track, u8, u32 parent, i32 matrix, flag? f32 twist. The rest is read in
//! `mesh`. Left-handed, metres, y up.

use crate::disc::{Reader, u16le, u32le};
use anyhow::{Result, ensure};

pub type V3 = [f32; 3];
pub type M3 = [V3; 3];

pub struct Bone {
    pub name: String,
    pub parent: Option<usize>,
    /// Where the bone starts in the rest pose, in the model's space.
    pub at: V3,
    /// The motion track that turns it, and how much of that turn it takes.
    pub track: Option<(usize, f32)>,
    /// Its number in the meshes' palettes.
    matrix: Option<u32>,
}

pub struct Mesh {
    pub name: String,
    pub shader: u32,
    pub diffuse: V3,
    pub textures: Vec<String>,
    pub pos: Vec<V3>,
    pub normal: Vec<V3>,
    pub uv: Vec<[f32; 2]>,
    pub colour: Vec<[u8; 4]>,
    /// Bones (of the model) and weights.
    pub skin: Vec<([u16; 4], [f32; 4])>,
    pub index: Vec<u32>,
}

pub struct Model {
    pub bones: Vec<Bone>,
    pub meshes: Vec<Mesh>,
}

pub fn mul(m: &M3, v: V3) -> V3 {
    std::array::from_fn(|i| m[i][0] * v[0] + m[i][1] * v[1] + m[i][2] * v[2])
}
pub fn add(a: V3, b: V3) -> V3 {
    std::array::from_fn(|i| a[i] + b[i])
}

/// The game's yaw (y), pitch (x), roll (z).
pub fn turn([x, y, z]: V3) -> M3 {
    let ((sx, cx), (sy, cy), (sz, cz)) = (x.sin_cos(), y.sin_cos(), z.sin_cos());
    [
        [cy * cz + sy * sx * sz, sy * sx * cz - cy * sz, sy * cx],
        [cx * sz, cx * cz, -sx],
        [cy * sx * sz - sy * cz, sy * sz + cy * sx * cz, cy * cx],
    ]
}

pub fn parse(data: &[u8]) -> Result<Model> {
    let mut r = Reader::new(data);
    let (mut bones, mut rest): (Vec<Bone>, Vec<M3>) = Default::default();
    for _ in 0..r.count(59)? {
        let f: [f32; 10] = r.floats()?;
        let name = string(&mut r)?;
        let track = r.u32()? as i32;
        r.u8()?;
        let link = r.u32()?;
        let matrix = r.u32()?;
        let twist = if r.flag()? { r.f32()? } else { 1.0 };
        let parent = (link >> 28 == 4).then_some((link >> 16 & 255) as usize);
        ensure!(parent.is_none_or(|p| p < bones.len()), "bone {name} comes before its parent");
        let (offset, own) = ([f[3], f[4], f[5]], turn([f[6], f[7], f[8]]));
        let (at, frame) = match parent {
            None => (offset, own),
            Some(p) => {
                let m = rest[p];
                let col: M3 = std::array::from_fn(|j| mul(&m, [own[0][j], own[1][j], own[2][j]]));
                (add(bones[p].at, mul(&m, offset)), std::array::from_fn(|i| [col[0][i], col[1][i], col[2][i]]))
            }
        };
        rest.push(frame);
        let track = match track {
            0..=21 => Some((track as usize, 1.0)),
            // (a helper along a limb, which takes a part of its bone's turn)
            -21..0 => Some((-track as usize, twist)),
            _ => None,
        };
        bones.push(Bone { name, parent, at, track, matrix: (matrix != u32::MAX).then_some(matrix) });
    }
    let n = r.count(100)?;
    let meshes = (0..n).map(|_| mesh(&mut r, &bones)).collect::<Result<_>>()?;
    // shortcut: the face shapes that follow are not read, when faces should talk in the gallery
    Ok(Model { bones, meshes })
}

fn string(r: &mut Reader) -> Result<String> {
    let n = r.count(1)?;
    r.text(n)
}

fn strings(r: &mut Reader) -> Result<Vec<String>> {
    (0..r.count(4)?).map(|_| string(r)).collect()
}

/// Its diffuse colour (ambient, diffuse, emissive, f32, specular, power, f32).
fn material(r: &mut Reader) -> Result<V3> {
    let m: [f32; 15] = r.floats()?;
    Ok([m[3], m[4], m[5]])
}

/// Pairs of a bone's matrix and the palette slot that takes it.
fn palette(r: &mut Reader) -> Result<Vec<(u32, u32)>> {
    let n = r.count(8)?;
    let b = r.bytes(n * 8)?;
    Ok((0..n).map(|i| (u32le(b, 4 * i), u32le(b, 4 * (n + i)))).collect())
}

fn mesh(r: &mut Reader, bones: &[Bone]) -> Result<Mesh> {
    let name = if r.flag()? { string(r)? } else { String::new() };
    let shader = r.u32()?;
    r.u32()?;
    r.bytes(3)?;
    if r.flag()? {
        r.u32()?;
    }
    let diffuse = material(r)?;
    let tail = |r: &mut Reader| -> Result<()> {
        for _ in 0..2 {
            if r.flag()? {
                r.f32()?;
            }
        }
        r.flag().map(drop)
    };
    tail(r)?;
    if r.flag()? {
        material(r)?;
        tail(r)?;
    }
    r.u32()?;
    if r.flag()? {
        r.bytes(32)?;
    }
    r.bytes(16)?; // (a ball around it)
    let textures = strings(r)?;
    strings(r)?;
    if r.flag()? {
        r.bytes(16)?;
    }
    let slots = palette(r)?;
    if r.flag()? {
        cloth(r)?;
    }
    let (stride, n) = (r.u32()? as usize, r.u32()? as usize);
    ensure!(stride >= 16, "vertices of {stride} bytes");
    let vertices = r.bytes(stride.saturating_mul(n))?;
    let strip = strip(r)?;
    if r.flag()? {
        r.u32()?;
        palette(r)?;
        let (stride, n) = (r.u32()? as usize, r.u32()? as usize);
        r.bytes(stride.saturating_mul(n))?;
        self::strip(r)?;
    }
    let index = triangles(&strip);
    ensure!(index.iter().all(|&i| (i as usize) < n), "{name}: a corner past the vertices");
    let mut m = Mesh {
        name,
        shader,
        diffuse,
        textures,
        index,
        pos: vec![],
        normal: vec![],
        uv: vec![],
        colour: vec![],
        skin: vec![],
    };
    for v in vertices.chunks_exact(stride) {
        let f = |o: usize| f32::from_bits(u32le(v, o));
        let short = |o: usize| [u16le(v, o), u16le(v, o + 2)].map(|x| f32::from(x as i16) / 32767.0);
        let bgra = |o: usize| [v[o + 2], v[o + 1], v[o], v[o + 3]];
        m.pos.push([f(0), f(4), f(8)]);
        // (normal, uv: where they are for each size of a skinned vertex)
        let skinned = match stride {
            48 => Some((32, Some(20))),
            44 | 40 => Some((20, Some(24))),
            36 => Some((20, None)),
            _ => None,
        };
        if let Some((normal, uv)) = skinned {
            m.normal.push(packed(u32le(v, normal)));
            if let Some(o) = uv {
                m.uv.push(short(o));
            }
            m.skin.push(skin(packed(u32le(v, 12)), &v[16..19], shader, &slots, bones));
        } else if stride == 24 && shader == 0x6a5 {
            m.normal.push(packed(u32le(v, 12)));
            m.colour.push(bgra(16));
            m.uv.push(short(20));
        } else if stride == 24 {
            m.colour.push(bgra(12));
            m.uv.push([f(16), f(20)]);
        } else if stride == 16 && shader == 0x1a99 {
            m.uv.push(short(12));
            // (a glow hangs on the first bone of its palette)
            let bone = slots.first().and_then(|s| bones.iter().position(|b| b.matrix == Some(s.0))).unwrap_or(0);
            m.skin.push(([bone as u16, 0, 0, 0], [1.0, 0.0, 0.0, 0.0]));
        } else if stride == 16 {
            m.normal.push(packed(u32le(v, 12)));
        }
    }
    Ok(m)
}

/// The points of a cloth simulation, passed over.
fn cloth(r: &mut Reader) -> Result<()> {
    let k = r.count(24)?;
    r.bytes(20)?;
    for _ in 0..k {
        let kind = r.u32()?;
        r.bytes(20)?;
        if kind & 1 != 0 {
            r.u32()?;
        }
        if kind & 16 != 0 {
            r.bytes(8)?;
        }
        for (bit, size) in [(2, 4), (4, 8), (8, 16)] {
            if kind & bit != 0 {
                let n = r.count(size)?;
                r.bytes(n * size)?;
            }
        }
        if kind & 32 != 0 {
            r.u32()?;
            let n = r.count(28)?;
            r.bytes(n * 28)?;
        }
    }
    Ok(())
}

fn strip(r: &mut Reader) -> Result<Vec<u16>> {
    let n = r.u32()? as usize;
    r.u32()?;
    Ok(r.bytes(n.saturating_mul(2))?.as_chunks::<2>().0.iter().map(|b| u16::from_le_bytes(*b)).collect())
}

/// A triangle strip as a list, without its flat joints.
pub fn triangles(strip: &[u16]) -> Vec<u32> {
    let mut out = Vec::new();
    for (i, t) in strip.windows(3).enumerate() {
        if t[0] != t[1] && t[1] != t[2] && t[0] != t[2] {
            let t = if i % 2 == 0 { [t[0], t[1], t[2]] } else { [t[1], t[0], t[2]] };
            out.extend(t.map(u32::from));
        }
    }
    out
}

/// Three signed fractions of 11, 11 and 10 bits.
fn packed(v: u32) -> V3 {
    let part = |shift: u32, bits: u32| {
        let x = (v << (32 - bits - shift)) as i32 >> (32 - bits);
        x as f32 / ((1 << (bits - 1)) - 1) as f32
    };
    [part(0, 11), part(11, 11), part(22, 10)]
}

/// The game's register numbers as bones: 3 registers a matrix (6 for the blurred limbs, which also hold the last frame's),
/// and register 57 to 59 hold something else.
fn skin(w: V3, registers: &[u8], shader: u32, slots: &[(u32, u32)], bones: &[Bone]) -> ([u16; 4], [f32; 4]) {
    let (mut joint, mut weight) = ([0; 4], [0.0; 4]);
    for i in 0..3 {
        let slot = match u32::from(registers[i]) / 3 {
            s if shader == 7 => s / 2,
            s if s > 18 => s - 1,
            s => s,
        };
        let matrix = slots.iter().find(|p| p.1 == slot).map(|p| p.0);
        if let Some(b) = matrix.and_then(|m| bones.iter().position(|b| b.matrix == Some(m))) {
            (joint[i], weight[i]) = (b as u16, w[i].max(0.0));
        }
    }
    let sum: f32 = weight.iter().sum();
    if sum > 0.0 { (joint, weight.map(|w| w / sum)) } else { ([0; 4], [1.0, 0.0, 0.0, 0.0]) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn packed_normals_and_strips() {
        assert_eq!(packed(0x3ff), [1.0, 0.0, 0.0]);
        assert_eq!(packed(0x401 << 11), [0.0, -1.0, 0.0]);
        assert_eq!(packed(511 << 22), [0.0, 0.0, 1.0]);
        assert_eq!(triangles(&[0, 1, 2, 3, 3, 4, 4, 5, 6]), [0, 1, 2, 2, 1, 3, 4, 5, 6]);
    }

    #[test]
    fn turns() {
        // a quarter about y takes z to x (left-handed)
        let v = mul(&turn([0.0, std::f32::consts::FRAC_PI_2, 0.0]), [0.0, 0.0, 1.0]);
        assert!((v[0] - 1.0).abs() < 1e-6 && v[2].abs() < 1e-6);
    }
}
