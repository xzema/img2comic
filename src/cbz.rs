//! Écriture d'une archive CBZ (ZIP contenant les pages).

use std::collections::HashSet;
use std::fs::File;
use std::io::{BufWriter, Write};
use std::path::Path;

use anyhow::{Result, bail};
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipArchive, ZipWriter};

use crate::image_proc::Page;

/// `pages` : (nom d'origine sans extension, page), dans l'ordre de lecture.
pub fn write_cbz(path: &Path, pages: &[(String, Page)]) -> Result<()> {
    let file = BufWriter::new(File::create(path)?);
    let mut zip = ZipWriter::new(file);
    // Même compression que le script Python (zipfile.ZIP_DEFLATED).
    let options = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);

    let mut used = HashSet::new();
    for (stem, page) in pages {
        let name = unique_name(stem, page.extension(), &mut used);
        zip.start_file(name, options)?;
        zip.write_all(&page.data)?;
    }

    zip.finish()?.flush()?;
    Ok(())
}

/// Relit l'archive : nombre d'entrées et intégrité (CRC) de chacune.
pub fn verify_cbz(path: &Path, expected: usize) -> Result<()> {
    let mut zip = ZipArchive::new(File::open(path)?)?;
    if zip.len() != expected {
        bail!("{} pages dans l'archive au lieu de {expected}", zip.len());
    }
    for i in 0..zip.len() {
        let mut entry = zip.by_index(i)?;
        std::io::copy(&mut entry, &mut std::io::sink())?;
    }
    Ok(())
}

/// `page.png` et `page.webp` donneraient tous deux `page.jpg` : on suffixe le doublon.
fn unique_name(stem: &str, ext: &str, used: &mut HashSet<String>) -> String {
    let mut name = format!("{stem}.{ext}");
    let mut n = 2;
    while !used.insert(name.to_lowercase()) {
        name = format!("{stem}_{n}.{ext}");
        n += 1;
    }
    name
}
