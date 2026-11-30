//! Écriture d'un PDF où chaque page contient une image JPEG, insérée telle
//! quelle (filtre DCTDecode, sans ré-encodage) — comme le fait `img2pdf`.
//!
//! Taille de page : comme img2pdf sans information de résolution, l'image est
//! considérée à 96 dpi, soit 1 pixel = 0,75 point.

use std::fs::File;
use std::io::{self, BufWriter, Write};
use std::path::Path;

use anyhow::Result;

use crate::image_proc::{Page, PageKind};

const DPI: f64 = 96.0;

pub fn write_pdf(path: &Path, pages: &[&Page]) -> Result<()> {
    if pages.iter().any(|p| p.kind == PageKind::Jxl) {
        anyhow::bail!("le PDF n'accepte pas de page JPEG XL");
    }
    let file = BufWriter::new(File::create(path)?);
    let mut w = PdfWriter::new(file);

    // Objets : 1 = Catalog, 2 = Pages, puis pour chaque page i :
    // 3+3i = Page, 4+3i = contenu, 5+3i = image.
    let page_id = |i: usize| 3 + 3 * i;

    w.header()?;

    w.begin_obj(1)?;
    w.raw(b"<< /Type /Catalog /Pages 2 0 R >>")?;
    w.end_obj()?;

    w.begin_obj(2)?;
    let kids: Vec<String> = (0..pages.len())
        .map(|i| format!("{} 0 R", page_id(i)))
        .collect();
    w.raw(
        format!(
            "<< /Type /Pages /Count {} /Kids [{}] >>",
            pages.len(),
            kids.join(" ")
        )
        .as_bytes(),
    )?;
    w.end_obj()?;

    for (i, page) in pages.iter().enumerate() {
        let (pid, cid, iid) = (page_id(i), page_id(i) + 1, page_id(i) + 2);
        let pw = fmt_num(page.width as f64 * 72.0 / DPI);
        let ph = fmt_num(page.height as f64 * 72.0 / DPI);

        w.begin_obj(pid)?;
        w.raw(
            format!(
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {pw} {ph}] \
                 /Resources << /XObject << /Im0 {iid} 0 R >> >> /Contents {cid} 0 R >>"
            )
            .as_bytes(),
        )?;
        w.end_obj()?;

        let content = format!("q\n{pw} 0 0 {ph} 0 0 cm\n/Im0 Do\nQ\n");
        w.begin_obj(cid)?;
        w.stream(
            &format!("<< /Length {} >>", content.len()),
            content.as_bytes(),
        )?;
        w.end_obj()?;

        w.begin_obj(iid)?;
        w.stream(
            &format!(
                "<< /Type /XObject /Subtype /Image /Width {} /Height {} \
                 /ColorSpace /{} /BitsPerComponent 8 /Filter /DCTDecode /Length {} >>",
                page.width,
                page.height,
                if page.kind == PageKind::JpegGray {
                    "DeviceGray"
                } else {
                    "DeviceRGB"
                },
                page.data.len()
            ),
            &page.data,
        )?;
        w.end_obj()?;
    }

    w.finish()?;
    Ok(())
}

/// Vérifie le fichier écrit : en-tête, marque de fin et nombre de pages.
pub fn verify_pdf(path: &Path, pages: usize) -> Result<()> {
    let data = std::fs::read(path)?;
    let tail = &data[data.len().saturating_sub(32)..];
    if !data.starts_with(b"%PDF-") || !tail.windows(5).any(|w| w == b"%%EOF") {
        anyhow::bail!("PDF incomplet");
    }
    let count = |pat: &[u8]| data.windows(pat.len()).filter(|w| *w == pat).count();
    // « /Type /Page » trouve aussi « /Type /Pages » : on le retire.
    let found = count(b"/Type /Page ");
    if found != pages {
        anyhow::bail!("{found} pages dans le PDF au lieu de {pages}");
    }
    Ok(())
}

fn fmt_num(v: f64) -> String {
    let s = format!("{v:.4}");
    let s = s.trim_end_matches('0').trim_end_matches('.');
    s.to_string()
}

/// Écrivain PDF minimal qui mémorise la position de chaque objet pour la table xref.
struct PdfWriter<W: Write> {
    out: W,
    pos: u64,
    offsets: Vec<u64>, // index = numéro d'objet
}

impl<W: Write> PdfWriter<W> {
    fn new(out: W) -> Self {
        Self {
            out,
            pos: 0,
            offsets: vec![0],
        }
    }

    fn raw(&mut self, bytes: &[u8]) -> io::Result<()> {
        self.out.write_all(bytes)?;
        self.pos += bytes.len() as u64;
        Ok(())
    }

    fn header(&mut self) -> io::Result<()> {
        // La 2e ligne contient des octets > 127 pour signaler un fichier binaire.
        self.raw(b"%PDF-1.4\n%\xE2\xE3\xCF\xD3\n")
    }

    fn begin_obj(&mut self, id: usize) -> io::Result<()> {
        if self.offsets.len() <= id {
            self.offsets.resize(id + 1, 0);
        }
        self.offsets[id] = self.pos;
        self.raw(format!("{id} 0 obj\n").as_bytes())
    }

    fn end_obj(&mut self) -> io::Result<()> {
        self.raw(b"\nendobj\n")
    }

    fn stream(&mut self, dict: &str, data: &[u8]) -> io::Result<()> {
        self.raw(dict.as_bytes())?;
        self.raw(b"\nstream\n")?;
        self.raw(data)?;
        self.raw(b"\nendstream")
    }

    fn finish(mut self) -> io::Result<()> {
        let xref_pos = self.pos;
        let count = self.offsets.len();
        let mut xref = format!("xref\n0 {count}\n0000000000 65535 f \n");
        for off in &self.offsets[1..] {
            xref.push_str(&format!("{off:010} 00000 n \n"));
        }
        xref.push_str(&format!(
            "trailer\n<< /Size {count} /Root 1 0 R >>\nstartxref\n{xref_pos}\n%%EOF\n"
        ));
        self.raw(xref.as_bytes())?;
        self.out.flush()
    }
}
