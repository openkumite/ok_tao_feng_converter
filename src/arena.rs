//! Arenas (`.cbk`) and the meshes of the chi attacks (`.act`, `.bst`).

use crate::disc::{Reader, u32le};
use crate::model::{V3, triangles};
use anyhow::{Result, ensure};

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct Corner {
    /// Bits of three f32, so that equal corners can be found.
    pos: [u32; 3],
    /// Red, green, blue, alpha.
    pub colour: [u8; 4],
    uv: [u32; 2],
}

impl Corner {
    pub fn pos(&self) -> V3 {
        self.pos.map(f32::from_bits)
    }
    pub fn uv(&self) -> [f32; 2] {
        self.uv.map(f32::from_bits)
    }
    /// {3 f32, then `colour` at 12 and `uv` at 16, or the other way round}
    fn read(b: &[u8], colour: usize, uv: usize) -> Corner {
        Corner {
            pos: [u32le(b, 0), u32le(b, 4), u32le(b, 8)],
            colour: [b[colour + 2], b[colour + 1], b[colour], b[colour + 3]],
            uv: [u32le(b, uv), u32le(b, uv + 4)],
        }
    }
}

/// Triangles with one texture, and the object they belong to.
pub struct Batch {
    pub texture: usize,
    pub object: usize,
    pub corners: Vec<Corner>,
}

pub struct Arena {
    pub textures: Vec<String>,
    pub objects: Vec<String>,
    pub batches: Vec<Batch>,
}

/// u32 n and n names (u8 length) of textures, the same of objects, u32 triangles; then batches until that many are read:
/// {u32 texture, u32 has a material? 32 bytes, u32 has normals? u32, u32 triangles, their corners {3 f32, BGRA, 2 f32,
/// 2 f32 of a light map, with normals 3 f32}, 6 f32 a box, u32 flags, u32, u32 object}.
pub fn parse(data: &[u8]) -> Result<Arena> {
    let mut r = Reader::new(data);
    let names = |r: &mut Reader| -> Result<Vec<String>> {
        let one = |r: &mut Reader| {
            let n = usize::from(r.u8()?);
            r.text(n)
        };
        (0..r.count(1)?).map(|_| one(r)).collect()
    };
    let (textures, objects) = (names(&mut r)?, names(&mut r)?);
    let total = r.u32()? as usize;
    let (mut batches, mut done) = (Vec::new(), 0);
    while done < total {
        let texture = r.u32()? as usize;
        if r.u32()? != 0 {
            r.bytes(32)?;
        }
        let size = if r.u32()? != 0 {
            r.u32()?;
            44
        } else {
            32
        };
        let n = r.count(3 * size)?;
        let corners = r.bytes(n * 3 * size)?.chunks_exact(size).map(|b| Corner::read(b, 12, 16)).collect();
        r.bytes(32)?;
        let object = r.u32()? as usize;
        ensure!(texture < textures.len() && object < objects.len(), "a batch without a texture or an object");
        batches.push(Batch { texture, object, corners });
        done += n;
    }
    ensure!(done == total, "{done} triangles of {total}");
    Ok(Arena { textures, objects, batches })
}

/// Corners of triangles, and the texture's name: u32 vertices, u32 indices, u32, vertices {3 f32, BGRA, 2 f32}, a u16
/// strip, u32 length and name.
pub fn act(data: &[u8]) -> Result<(Vec<Corner>, String)> {
    let mut r = Reader::new(data);
    let (n, k) = (r.count(24)?, r.u32()? as usize);
    r.u32()?;
    let v: Vec<Corner> = r.bytes(n * 24)?.as_chunks::<24>().0.iter().map(|b| Corner::read(b, 12, 16)).collect();
    let strip: Vec<u16> =
        r.bytes(k.saturating_mul(2))?.as_chunks::<2>().0.iter().map(|b| u16::from_le_bytes(*b)).collect();
    let index = triangles(&strip);
    ensure!(index.iter().all(|&i| (i as usize) < n), "a corner past the vertices");
    let len = r.count(1)?;
    Ok((index.iter().map(|&i| v[i as usize]).collect(), r.text(len)?))
}

/// A tree that sorts triangles by depth: u32, u32 nodes, each {u32 number, u8 is empty?, u8}, and unless empty {u32, 3
/// corners {3 f32, 2 f32, BGRA}, normal, 2 u32 children}.
pub fn bst(data: &[u8]) -> Result<Vec<Corner>> {
    let mut r = Reader::new(data);
    r.u32()?;
    let mut out = Vec::new();
    for _ in 0..r.count(6)? {
        r.u32()?;
        let empty = r.u8()? != 0;
        r.u8()?;
        if !empty {
            r.u32()?;
            out.extend(r.bytes(72)?.as_chunks::<24>().0.iter().map(|b| Corner::read(b, 20, 12)));
            r.bytes(20)?;
        }
    }
    ensure!(r.at == data.len(), "{} bytes left", data.len() - r.at);
    Ok(out)
}

/// A name in small letters without what follows `__` (the game's flags) and what says that it is broken; and whether it is.
pub fn intact(object: &str) -> (String, bool) {
    let name = object.to_ascii_lowercase();
    let name = name.split("__").next().unwrap_or_default();
    let words = ["broken", "smashed", "damaged", "damage", "dmg", "dead"];
    let whole = words.iter().fold(name.to_owned(), |n, w| n.replace(w, ""));
    let whole = whole.strip_suffix("_dam").unwrap_or(&whole).replace("_dam_", "_");
    // (`bkd` is "baked", which says nothing: the two of a pair differ in it)
    let key = ["baked", "bkd", "trans", "single", "_"].iter().fold(whole.clone(), |n, w| n.replace(w, ""));
    (key, whole != name)
}

/// What the game never draws: its collision and light shapes.
pub fn hidden(object: &str, texture: &str) -> bool {
    let o = object.to_ascii_lowercase();
    texture.eq_ignore_ascii_case("red.tga")
        || ["trigger", "collis", "loader", "_ldr", "banner_target", "blackbox"].iter().any(|w| o.contains(w))
        || o.split("__").next().is_some_and(|n| n.ends_with("lum"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn broken_objects_find_their_whole() {
        assert_eq!(intact("pier_trashcanAbroken__X"), ("piertrashcana".into(), true));
        assert_eq!(intact("pier_trashcanA__CB"), ("piertrashcana".into(), false));
        assert_eq!(intact("mu_z02_kiosk01_dmg__X").0, intact("mu_z02_kiosk01_bkd__X").0);
        assert_eq!(intact("MS_poleA_dam__X"), ("mspolea".into(), true));
        assert!(!intact("yl_z01_main_floor_01_bkd__X").1);
        assert!(hidden("pier_windowsAlum__X", "a.tga") && !hidden("aluminium__X", "a.tga"));
    }

    #[test]
    fn trees_of_triangles() {
        let mut d = [1u32, 2, 0].map(u32::to_le_bytes).concat();
        d.extend([0, 0]);
        d.extend([0; 96]);
        d.extend([9, 0, 0, 0, 1, 0]);
        assert_eq!(bst(&d).unwrap().len(), 3);
        d.push(0);
        assert!(bst(&d).is_err());
    }
}
