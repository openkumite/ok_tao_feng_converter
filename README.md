# ok_tao_feng_converter

Converts your own *Tao Feng: Fist of the Lotus* disc (Xbox, Europe) into standard files: fighters with their motions and
damage, throws, arenas, breakable objects, chi effects, pictures, music, voices, sounds and movies, in all five
languages, with an HTML5 gallery to look through them. It is one of the converters of
[OpenKumite](https://github.com/openkumite/openkumite), an open-source 3D fighting game engine, and reads discs through
[ok_converter_common](https://github.com/openkumite/ok_converter_common).

> **Unofficial.** ok_tao_feng_converter is not affiliated with, endorsed or sponsored by Microsoft or Studio Gigante.
> Tao Feng and Xbox are trademarks of their owners. This repository contains no game data: you need your own legally
> obtained disc, which the converter reads on your computer. Do not ask for, or share, disc images or converted files.

## Usage

    cargo build --release
    target/release/taofengconv convert "game.iso" -o out     # or a .zip or .7z with one
    target/release/taofengconv serve out                     # then open http://127.0.0.1:8080/
    target/release/taofengconv ls "game.iso"                 # the disc's files and what is in its archives

`-p model,arena,prop,effect,image,audio,video` converts some kinds and keeps the rest. Sound, movies and effects need
`ffmpeg`. The gallery loads three.js from the network. An archive is unpacked into a temporary file of about 8 GB first.

| Folder | What |
|---|---|
| `models/fighter/XX_N.glb` | A costume: skeleton and skin; a fighter's first costume also holds the motions |
| `models/throw/XX.glb` | What happens to a fighter in everybody's throws: motions for the skeleton of `XX_0` |
| `models/arena/ID.glb` | An arena, a node for each object; the broken ones are in a second scene, `extras.replaces` names the nodes each stands for |
| `models/prop/` | Each object that breaks, whole and (second scene) broken; loose pieces, some with their path |
| `models/effect/` | The meshes and pictures of the chi attacks; `extras` name the pictures or movie they play |
| `images/` | PNG, in the disc's own texture files; the `damage` ones replace a fighter's textures of the same name |
| `audio/`, `video/` | Ogg Opus; MP4 (H.264) with WebVTT subtitles; `all` is what the languages share |
| `manifest.json` | All of it, with names, lengths, sizes, damage stages and how throws fit together |

## How it reads the disc

| File | What |
|---|---|
| `src/disc.rs` | The Xbox file system and JWAD archives |
| `src/xpr.rs` | Textures (XPR0) |
| `src/model.rs` | Skeletons and skins (`.ptmf`) |
| `src/motion.rs` | Motions (`.mn`) and what the fighters' scripts (`.ss`) say of them: names, throws |
| `src/moves.rs` | A script as steps: motions, speeds, blows, slides. The pak builder plays them |
| `src/cues.rs` | Which sounds the events in the scripts are, for each fighter |
| `src/sound.rs` | Sounds without ffmpeg: Xbox ADPCM and PCM |
| `src/arena.rs` | Arenas (`.cbk`), their solid walls (`.bsp`), and the meshes of effects (`.act`, `.bst`) |
| `src/text.rs` | Names of textures, texts, subtitles |
| `src/convert.rs`, `src/export.rs` | glTF, and the gallery's files |

Without the feature `cli` (on by default) the library has no threads, ffmpeg or command line.

## Not converted

- Particles, and the way chi attacks move and grow (`.cps`, `.psc`): the effects are the bare meshes and pictures. A few
  name a picture that is not on the disc, and four are matched to theirs by name (`SHOWN` in `src/export.rs`).
- Moving parts and animated screens of the arenas; reflections and glow are as near as standard materials get.
- Faces' expressions, bump maps, and the swing of hair and clothes, which the game computes.
- Fonts. The texts of the fight talk (177 `.sub` files, whose sounds have other names).
- Discs of other regions are untested.

## Checks

`sh check.sh` runs formatting, clippy, the tests and `cargo deny`; the git hooks (cargo-husky) and CI run it.

## License

MIT ([LICENSE](LICENSE)).
