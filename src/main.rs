//! Ligne de commande : convertit chaque sous-dossier d'images en un fichier CBZ ou PDF.
//!
//! Portage Rust des scripts « Convertir en CBR.py » et « Convertir en PDF - 2.py ».
//! L'application graphique est le binaire `reliure`.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::Instant;

use anyhow::{Context, Result};
use clap::{Parser, Subcommand};

use img2comic::engine::{self, Control, ConvertOptions, Format, Outcome};
use img2comic::{archive, image_proc};

const DEFAULT_CBZ_INPUT: &str = r"C:/Users/WILFRIED KOUAME/Videos/Scan mangas/base";
const DEFAULT_CBZ_OUTPUT: &str = r"C:/Users/WILFRIED KOUAME/Videos/Scan mangas/CBZ";
const DEFAULT_PDF_INPUT: &str = r"G:/Nouveau dossier/in2";
const DEFAULT_PDF_OUTPUT: &str = r"G:/Nouveau dossier/Out";

#[derive(Parser)]
#[command(
    version,
    about = "Convertit chaque sous-dossier d'images (webp, png, jpg, tiff, jxl) en CBZ ou PDF"
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Crée un fichier .cbz par sous-dossier (alias : cbr)
    #[command(alias = "cbr")]
    Cbz(Dirs),
    /// Crée un fichier .pdf par sous-dossier
    Pdf(Dirs),
}

#[derive(clap::Args)]
struct Dirs {
    /// Dossier contenant un sous-dossier par BD / chapitre
    #[arg(short, long)]
    input: Option<PathBuf>,
    /// Dossier où écrire les fichiers générés
    #[arg(short, long)]
    output: Option<PathBuf>,
}

fn main() -> Result<()> {
    let cli = Cli::parse();
    image_proc::register_decoders();

    let (format, dirs, def_in, def_out) = match cli.command {
        Command::Cbz(d) => (Format::Cbz, d, DEFAULT_CBZ_INPUT, DEFAULT_CBZ_OUTPUT),
        Command::Pdf(d) => (Format::Pdf, d, DEFAULT_PDF_INPUT, DEFAULT_PDF_OUTPUT),
    };
    let input = dirs.input.unwrap_or_else(|| def_in.into());
    let output = dirs.output.unwrap_or_else(|| def_out.into());

    run(format, &input, &output)
}

fn run(format: Format, input: &Path, output: &Path) -> Result<()> {
    fs::create_dir_all(output)
        .with_context(|| format!("impossible de créer {}", output.display()))?;

    // Un volume par sous-dossier et par archive ZIP / CBZ / RAR / CBR.
    let mut folders: Vec<PathBuf> = fs::read_dir(input)
        .with_context(|| format!("impossible de lire {}", input.display()))?
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| p.is_dir() || archive::is_archive(p))
        .collect();
    folders.sort_by(|a, b| engine::natural_cmp(&engine::file_name(a), &engine::file_name(b)));

    let opts = ConvertOptions::default();
    let ctl = Control::default();
    let start = Instant::now();
    let mut generated = 0usize;

    for folder in &folders {
        let vol = if folder.is_dir() {
            engine::scan_volume(folder)
        } else {
            engine::scan_archive(folder)
        };
        let Some(vol) = vol else {
            println!("⚠️ Aucune image trouvée dans {}", engine::file_name(folder));
            continue;
        };
        let report = engine::convert_volume(&vol, format, &opts, output, &ctl, &|_| {});
        for issue in &report.issues {
            println!(
                "❌ Erreur lors de la conversion de {}: {}",
                issue.path.display(),
                issue.why
            );
        }
        match &report.outcome {
            Outcome::Written => {
                generated += 1;
                let path = report.output.as_deref().unwrap_or(output);
                println!("✅ {} généré : {}", format.label(), path.display());
            }
            Outcome::Empty => println!("⚠️ Aucune image n'a pu être convertie dans {}", vol.name),
            Outcome::Failed(e) => {
                println!(
                    "❌ Erreur lors de la création du {} pour {}: {e}",
                    format.label(),
                    vol.name
                )
            }
            Outcome::Abandoned | Outcome::Cancelled => {}
        }
    }

    println!(
        "\n{generated}/{} fichier(s) {} généré(s) en {:.1} s",
        folders.len(),
        format.label(),
        start.elapsed().as_secs_f64()
    );
    Ok(())
}
