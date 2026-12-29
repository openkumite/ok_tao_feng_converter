use anyhow::Result;
use clap::{Parser, Subcommand};
use ok_converter_common::disc::Disc;
use ok_converter_common::io::{self, DiscFile, StdDisc};
use ok_tao_feng_converter::{convert::Game, export, serve};
use std::path::{Path, PathBuf};

#[derive(Parser)]
#[command(name = "taofengconv", about = "Converts Tao Feng: Fist of the Lotus (Xbox, Europe) into modern formats")]
struct Cli {
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// List the disc's files and what is in its archives
    Ls { disc: PathBuf },
    /// Convert the disc image (needs ffmpeg for sound and movies)
    Convert {
        disc: PathBuf,
        #[arg(short, long, default_value = "out")]
        out: PathBuf,
        #[arg(short, long, value_delimiter = ',', default_values_t = export::PHASES.map(|p| p.0.to_owned()))]
        phases: Vec<String>,
    },
    /// Serve the gallery on this computer
    Serve {
        #[arg(default_value = "out")]
        out: PathBuf,
        #[arg(short, long, default_value_t = 8080)]
        port: u16,
    },
}

fn main() -> Result<()> {
    match Cli::parse().cmd {
        Cmd::Convert { disc, out, phases } => export::run(&Game::open(&*open(&disc, &out)?)?, &out, &phases)?,
        Cmd::Serve { out, port } => serve::serve(&out, port)?,
        Cmd::Ls { disc } => {
            let g = Game::open(&*open(&disc, &std::env::temp_dir())?)?;
            for (path, (_, size)) in &g.disc.files {
                println!("{size:>10} {path}");
                if path.ends_with(".jwad") {
                    for (name, e) in g.disc.wad(path)? {
                        println!("{:>10}   {name}", e.size);
                    }
                }
            }
        }
    }
    Ok(())
}

/// The image at `path` in any format the common reader knows, an archive unpacked into a temporary file in `scratch`.
/// It needs an ISO 9660 part, which an image of the game partition alone lacks: that is read as it is.
fn open(path: &Path, scratch: &Path) -> Result<Box<dyn DiscFile>> {
    std::fs::create_dir_all(scratch)?;
    match Disc::open_path_in(path, scratch, &io::print_line) {
        Ok(d) => Ok(Box::new(d.data()?.clone())),
        Err(e) => {
            let plain = StdDisc(path.to_owned());
            if ok_tao_feng_converter::disc::Disc::open(&plain).is_ok() { Ok(Box::new(plain)) } else { Err(e) }
        }
    }
}
