//! Lecture des archives de scans : ZIP / CBZ et RAR / CBR.
//!
//! Les archives ne sont jamais extraites sur le disque : les pages sont lues en
//! mémoire. Le RAR est décodé par la bibliothèque officielle UnRAR (crate
//! `unrar`), qui sait lire mais pas créer d'archive RAR.

use std::collections::HashMap;
use std::fs::File;
use std::io::{BufReader, Read};
use std::path::Path;

use anyhow::{Context, Result, anyhow};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Zip,
    Rar,
}

impl Kind {
    pub fn label(self) -> &'static str {
        match self {
            Kind::Zip => "ZIP",
            Kind::Rar => "RAR",
        }
    }
}

/// Type d'archive d'après l'extension (`.zip`, `.cbz`, `.rar`, `.cbr`).
pub fn kind_of(path: &Path) -> Option<Kind> {
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    match ext.as_str() {
        "zip" | "cbz" => Some(Kind::Zip),
        "rar" | "cbr" => Some(Kind::Rar),
        _ => None,
    }
}

pub fn is_archive(path: &Path) -> bool {
    path.is_file() && kind_of(path).is_some()
}

/// Un fichier de l'archive.
#[derive(Clone, Debug)]
pub struct Entry {
    /// Chemin dans l'archive, séparateur `/`.
    pub name: String,
    pub size: u64,
}

/// Entrées à ignorer : métadonnées macOS et fichiers cachés.
fn ignored(name: &str) -> bool {
    name.split('/')
        .any(|part| part == "__MACOSX" || part.starts_with('.'))
}

fn normalize(name: &str) -> String {
    name.replace('\\', "/").trim_start_matches('/').to_string()
}

/// Liste les fichiers de l'archive (dossiers exclus).
pub fn list(path: &Path, kind: Kind) -> Result<Vec<Entry>> {
    let mut out = Vec::new();
    match kind {
        Kind::Zip => {
            let mut zip = zip::ZipArchive::new(BufReader::new(File::open(path)?))
                .context("archive ZIP illisible")?;
            for i in 0..zip.len() {
                let f = zip.by_index_raw(i)?;
                if f.is_dir() {
                    continue;
                }
                let name = normalize(&f.name().map_err(|e| anyhow!("{e}"))?);
                if !ignored(&name) {
                    out.push(Entry {
                        name,
                        size: f.size(),
                    });
                }
            }
        }
        Kind::Rar => {
            let archive = unrar::Archive::new(path)
                .open_for_listing()
                .map_err(|e| anyhow!("archive RAR illisible ({e})"))?;
            for header in archive {
                let h = header.map_err(|e| anyhow!("archive RAR endommagée ({e})"))?;
                if !h.is_file() {
                    continue;
                }
                let name = normalize(&h.filename.to_string_lossy());
                if !ignored(&name) {
                    out.push(Entry {
                        name,
                        size: h.unpacked_size,
                    });
                }
            }
        }
    }
    Ok(out)
}

/// Lit en un seul passage les entrées demandées. Une entrée illisible donne
/// une erreur à sa place ; `keep_going` est consulté entre deux entrées
/// (pause / annulation).
pub fn read_many(
    path: &Path,
    kind: Kind,
    wanted: &[String],
    keep_going: &dyn Fn() -> bool,
) -> Result<HashMap<String, Result<Vec<u8>, String>>> {
    let mut out = HashMap::new();
    match kind {
        Kind::Zip => {
            let mut zip = zip::ZipArchive::new(BufReader::new(File::open(path)?))
                .context("archive ZIP illisible")?;
            let mut index: HashMap<String, usize> = HashMap::new();
            for i in 0..zip.len() {
                if let Ok(f) = zip.by_index_raw(i)
                    && let Ok(n) = f.name()
                {
                    index.insert(normalize(&n), i);
                }
            }
            for name in wanted {
                if !keep_going() {
                    break;
                }
                let r = match index.get(name) {
                    Some(&i) => zip
                        .by_index(i)
                        .map_err(|e| e.to_string())
                        .and_then(|mut f| {
                            let mut buf = Vec::with_capacity(f.size() as usize);
                            f.read_to_end(&mut buf)
                                .map(|_| buf)
                                .map_err(|e| e.to_string())
                        })
                        .map_err(|e| format!("lecture impossible ({e})")),
                    None => Err("lecture impossible (entrée absente)".into()),
                };
                out.insert(name.clone(), r);
            }
        }
        Kind::Rar => {
            // Le RAR se lit dans l'ordre (archives « solides ») : un seul passage.
            let mut remaining: std::collections::HashSet<&str> =
                wanted.iter().map(String::as_str).collect();
            let mut archive = unrar::Archive::new(path)
                .open_for_processing()
                .map_err(|e| anyhow!("archive RAR illisible ({e})"))?;
            while !remaining.is_empty() && keep_going() {
                let Some(header) = archive
                    .read_header()
                    .map_err(|e| anyhow!("archive RAR endommagée ({e})"))?
                else {
                    break;
                };
                let name = normalize(&header.entry().filename.to_string_lossy());
                if header.entry().is_file() && remaining.remove(name.as_str()) {
                    match header.read() {
                        Ok((data, rest)) => {
                            out.insert(name, Ok(data));
                            archive = rest;
                        }
                        Err(e) => {
                            // Le flux est perdu après une erreur : les pages suivantes manqueront aussi.
                            out.insert(name, Err(format!("lecture impossible ({e})")));
                            break;
                        }
                    }
                } else {
                    archive = header
                        .skip()
                        .map_err(|e| anyhow!("archive RAR endommagée ({e})"))?;
                }
            }
            for name in remaining {
                out.entry(name.to_string())
                    .or_insert_with(|| Err("lecture impossible".into()));
            }
        }
    }
    Ok(out)
}

/// Lit une seule entrée (miniature de la première page).
pub fn read_one(path: &Path, kind: Kind, name: &str) -> Result<Vec<u8>> {
    let wanted = [name.to_string()];
    read_many(path, kind, &wanted, &|| true)?
        .remove(name)
        .unwrap_or_else(|| Err("lecture impossible".into()))
        .map_err(|e| anyhow!(e))
}
