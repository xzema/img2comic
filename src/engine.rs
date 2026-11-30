//! Moteur commun à la ligne de commande et à l'application : repérage des
//! volumes, conversion d'un volume en CBZ / PDF, nommage des fichiers.

use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use rayon::prelude::*;

use crate::archive::{self, Kind as ArchiveKind};
use crate::image_proc::{self, Page, PageOptions, PageOrigin, Sniffed};
use crate::{cbz, pdf};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    Cbz,
    Pdf,
}

impl Format {
    pub fn ext(self) -> &'static str {
        match self {
            Format::Cbz => "cbz",
            Format::Pdf => "pdf",
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Format::Cbz => "CBZ",
            Format::Pdf => "PDF",
        }
    }
}

/// Fichier dont l'en-tête ne correspond à aucun format d'image.
#[derive(Clone, Debug)]
pub struct Suspect {
    pub file: String,
    pub why: String,
}

/// Un dossier d'images, ou une archive ZIP / RAR = un volume.
#[derive(Clone, Debug)]
pub struct VolumeInfo {
    pub name: String,
    /// Dossier du volume, ou chemin de l'archive.
    pub dir: PathBuf,
    /// Fichiers des pages ; pour une archive, chemins des entrées (« Chapitre 1/001.jpg »).
    pub pages: Vec<PathBuf>,
    /// Formats sources présents, dans un ordre stable (WebP, PNG, JPEG, TIFF, JXL).
    pub formats: Vec<&'static str>,
    pub bytes: u64,
    pub suspects: Vec<Suspect>,
    /// Nombre de dossiers d'où viennent les pages (plus de 1 : sous-dossiers regroupés).
    pub parts: usize,
    /// Les sous-dossiers ont été parcourus (faux pour un dossier source qui
    /// contient lui-même des images : ses sous-dossiers sont alors des volumes à part).
    pub deep: bool,
    /// Volume lu dans une archive.
    pub archive: Option<ArchiveKind>,
}

impl VolumeInfo {
    /// Les pages viennent de plusieurs dossiers : elles sont renumérotées dans le CBZ.
    pub fn is_merged(&self) -> bool {
        self.parts > 1
    }

    /// Identifiant de la miniature : change si la première page change.
    pub fn cover_key(&self) -> String {
        let first = self
            .pages
            .first()
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_default();
        format!("{}|{first}", self.dir.to_string_lossy())
    }

    /// Chemin d'une page relatif au volume (« Chapitre 2/005.png »), pour l'affichage.
    pub fn display_name(&self, page: &Path) -> String {
        if self.archive.is_some() {
            return page.to_string_lossy().replace('\\', "/");
        }
        page.strip_prefix(&self.dir)
            .map(|r| r.to_string_lossy().replace('\\', "/"))
            .unwrap_or_else(|_| file_name(page))
    }
}

const FORMAT_ORDER: &[&str] = &["WebP", "PNG", "JPEG", "TIFF", "JXL"];

fn sorted_formats<'a>(it: impl IntoIterator<Item = &'a str>) -> Vec<&'static str> {
    let set: Vec<&str> = it.into_iter().collect();
    FORMAT_ORDER
        .iter()
        .copied()
        .filter(|f| set.contains(f))
        .collect()
}

/// Comparaison « naturelle » : « Chapitre 2 » avant « Chapitre 10 », sans tenir compte de la casse.
pub fn natural_cmp(a: &str, b: &str) -> std::cmp::Ordering {
    use std::cmp::Ordering;
    let (mut a, mut b) = (a.chars().peekable(), b.chars().peekable());
    loop {
        match (a.peek().copied(), b.peek().copied()) {
            (None, None) => return Ordering::Equal,
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
            (Some(x), Some(y)) if x.is_ascii_digit() && y.is_ascii_digit() => {
                let mut na = String::new();
                while let Some(c) = a.peek().copied().filter(char::is_ascii_digit) {
                    na.push(c);
                    a.next();
                }
                let mut nb = String::new();
                while let Some(c) = b.peek().copied().filter(char::is_ascii_digit) {
                    nb.push(c);
                    b.next();
                }
                let (ta, tb) = (na.trim_start_matches('0'), nb.trim_start_matches('0'));
                let ord = ta.len().cmp(&tb.len()).then_with(|| ta.cmp(tb));
                if ord != Ordering::Equal {
                    return ord;
                }
            }
            (Some(x), Some(y)) => {
                let ord = x.to_lowercase().cmp(y.to_lowercase());
                if ord != Ordering::Equal {
                    return ord;
                }
                a.next();
                b.next();
            }
        }
    }
}

/// Liste les images d'un dossier (non récursif), triées par nom comme `sorted()` en Python.
pub fn list_images(dir: &Path) -> std::io::Result<Vec<PathBuf>> {
    let mut images: Vec<PathBuf> = fs::read_dir(dir)?
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| p.is_file() && image_proc::is_supported_image(p))
        .collect();
    images.sort_by(|a, b| a.file_name().cmp(&b.file_name()));
    Ok(images)
}

/// Sous-dossiers d'un dossier, en ordre naturel (dossiers cachés et `__MACOSX` exclus).
fn list_subdirs(dir: &Path) -> Vec<PathBuf> {
    let Ok(rd) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut subs: Vec<PathBuf> = rd
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| p.is_dir())
        .filter(|p| {
            let n = file_name(p);
            !n.starts_with('.') && n != "__MACOSX"
        })
        .collect();
    subs.sort_by(|a, b| natural_cmp(&file_name(a), &file_name(b)));
    subs
}

/// Images d'un dossier puis, dans l'ordre, celles de ses sous-dossiers (à toute profondeur).
/// Renvoie aussi le nombre de dossiers qui ont fourni des pages.
fn collect_images(dir: &Path, deep: bool, out: &mut Vec<PathBuf>) -> usize {
    let own = list_images(dir).unwrap_or_default();
    let mut parts = usize::from(!own.is_empty());
    out.extend(own);
    if deep {
        for sub in list_subdirs(dir) {
            parts += collect_images(&sub, true, out);
        }
    }
    parts
}

/// Examine un volume, sous-dossiers compris : un seul sous-dossier est converti tel quel,
/// plusieurs sont regroupés dans l'ordre de leurs noms. `None` s'il n'y a aucune image.
pub fn scan_volume(dir: &Path) -> Option<VolumeInfo> {
    scan(dir, true)
}

/// Réexamine un volume avec les mêmes règles qu'à sa découverte (pour « Réessayer »).
pub fn rescan(vol: &VolumeInfo) -> Option<VolumeInfo> {
    if vol.archive.is_some() {
        return scan_archive(&vol.dir);
    }
    scan(&vol.dir, vol.deep)
}

/// Ordre des entrées d'une archive, comme pour un dossier : d'abord les images
/// d'un dossier (par nom), puis ses sous-dossiers (ordre naturel).
fn entry_cmp(a: &str, b: &str) -> std::cmp::Ordering {
    use std::cmp::Ordering;
    let (pa, pb): (Vec<&str>, Vec<&str>) = (a.split('/').collect(), b.split('/').collect());
    for i in 0..pa.len().min(pb.len()) {
        match (i + 1 == pa.len(), i + 1 == pb.len()) {
            (true, true) => return pa[i].cmp(pb[i]),
            (true, false) => return Ordering::Less,
            (false, true) => return Ordering::Greater,
            _ => match natural_cmp(pa[i], pb[i]) {
                Ordering::Equal => {}
                o => return o,
            },
        }
    }
    Ordering::Equal
}

/// Examine une archive ZIP / CBZ / RAR / CBR. Ses dossiers internes suivent la
/// même règle qu'un volume sur le disque : un seul est converti tel quel,
/// plusieurs sont regroupés dans l'ordre. `None` si elle ne contient aucune image.
pub fn scan_archive(path: &Path) -> Option<VolumeInfo> {
    let kind = archive::kind_of(path)?;
    let mut entries: Vec<archive::Entry> = archive::list(path, kind)
        .ok()?
        .into_iter()
        .filter(|e| image_proc::is_supported_image(Path::new(&e.name)))
        .collect();
    if entries.is_empty() {
        return None;
    }
    entries.sort_by(|a, b| entry_cmp(&a.name, &b.name));
    let mut dirs: Vec<&str> = entries
        .iter()
        .map(|e| e.name.rsplit_once('/').map_or("", |(d, _)| d))
        .collect();
    dirs.dedup();
    let parts = dirs.len();
    let suspects = entries
        .iter()
        .filter(|e| e.size == 0)
        .map(|e| Suspect {
            file: e.name.clone(),
            why: "fichier de 0 octet".into(),
        })
        .collect();
    let formats = sorted_formats(
        entries
            .iter()
            .map(|e| image_proc::format_label(Path::new(&e.name))),
    );
    Some(VolumeInfo {
        name: path
            .file_stem()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned(),
        dir: path.to_path_buf(),
        pages: entries.into_iter().map(|e| PathBuf::from(e.name)).collect(),
        formats,
        bytes: fs::metadata(path).map(|m| m.len()).unwrap_or(0),
        suspects,
        parts,
        deep: true,
        archive: Some(kind),
    })
}

/// Contenu d'une page, lue sur le disque ou dans l'archive.
pub fn read_page(vol: &VolumeInfo, page: &Path) -> anyhow::Result<Vec<u8>> {
    match vol.archive {
        Some(kind) => archive::read_one(&vol.dir, kind, &page.to_string_lossy()),
        None => Ok(fs::read(page)?),
    }
}

/// Miniature JPEG de la première page lisible (on essaie les trois premières).
pub fn cover(vol: &VolumeInfo, max_w: u32, max_h: u32) -> Option<Vec<u8>> {
    vol.pages.iter().take(3).find_map(|p| {
        read_page(vol, p)
            .ok()
            .and_then(|b| image_proc::thumbnail(b, max_w, max_h).ok())
    })
}

/// Lit les 16 premiers octets de chaque fichier pour repérer les fichiers vides ou illisibles.
fn scan(dir: &Path, deep: bool) -> Option<VolumeInfo> {
    let mut pages = Vec::new();
    let parts = collect_images(dir, deep, &mut pages);
    if pages.is_empty() {
        return None;
    }
    let mut bytes = 0;
    let mut suspects = Vec::new();
    let rel = |p: &Path| {
        p.strip_prefix(dir)
            .map(|r| r.to_string_lossy().replace('\\', "/"))
            .unwrap_or_else(|_| file_name(p))
    };
    for p in &pages {
        let len = fs::metadata(p).map(|m| m.len()).unwrap_or(0);
        bytes += len;
        if len == 0 {
            suspects.push(Suspect {
                file: rel(p),
                why: "fichier de 0 octet".into(),
            });
            continue;
        }
        let mut head = [0u8; 16];
        let n = fs::File::open(p)
            .and_then(|mut f| f.read(&mut head))
            .unwrap_or(0);
        if image_proc::sniff(&head[..n]) == Sniffed::Unknown {
            suspects.push(Suspect {
                file: rel(p),
                why: "en-tête illisible".into(),
            });
        }
    }
    let formats = sorted_formats(pages.iter().map(|p| image_proc::format_label(p)));
    Some(VolumeInfo {
        name: file_name(dir),
        dir: dir.to_path_buf(),
        pages,
        formats,
        bytes,
        suspects,
        parts,
        deep,
        archive: None,
    })
}

/// Archives ZIP / RAR posées directement dans un dossier.
fn list_archives(dir: &Path) -> Vec<PathBuf> {
    let Ok(rd) = fs::read_dir(dir) else {
        return Vec::new();
    };
    rd.filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| archive::is_archive(p))
        .collect()
}

/// Repère les volumes à partir de dossiers ou d'archives choisis ou déposés :
/// une archive est un volume ; un dossier l'est s'il contient des images (sans
/// ses sous-dossiers), puis chacun de ses sous-dossiers (avec tout ce qu'ils
/// contiennent) et chacune de ses archives l'est aussi.
pub fn scan_roots(roots: &[PathBuf]) -> Vec<VolumeInfo> {
    let mut out = Vec::new();
    for root in roots {
        if root.is_file() {
            out.extend(scan_archive(root));
            continue;
        }
        if let Some(v) = scan(root, false) {
            out.push(v);
        }
        let mut kids = list_subdirs(root);
        kids.extend(list_archives(root));
        kids.sort_by(|a, b| natural_cmp(&file_name(a), &file_name(b)));
        let found: Vec<VolumeInfo> = kids
            .par_iter()
            .filter_map(|k| {
                if k.is_dir() {
                    scan_volume(k)
                } else {
                    scan_archive(k)
                }
            })
            .collect();
        out.extend(found);
    }
    out
}

pub fn file_name(p: &Path) -> String {
    p.file_name()
        .unwrap_or(p.as_os_str())
        .to_string_lossy()
        .into_owned()
}

// ---------------------------------------------------------------------------
// Nommage

/// Série : ce qui précède « — », « – » ou « - » ; sinon le nom entier.
pub fn series_of(name: &str) -> String {
    for sep in [" — ", " – ", " - "] {
        if let Some((left, _)) = name.split_once(sep) {
            return left.trim().to_string();
        }
    }
    name.trim().to_string()
}

/// Tome : le dernier nombre du nom.
pub fn tome_of(name: &str) -> String {
    let mut last = String::new();
    let mut cur = String::new();
    for c in name.chars() {
        if c.is_ascii_digit() {
            cur.push(c);
        } else if !cur.is_empty() {
            last = std::mem::take(&mut cur);
        }
    }
    if cur.is_empty() { last } else { cur }
}

/// Applique le modèle `{dossier} {serie} {tome} {pages} {ext}` (alias anglais :
/// `{folder} {series} {volume}`) et rend un nom de fichier valide.
pub fn render_template(template: &str, folder: &str, pages: usize, fmt: Format) -> String {
    let ext = fmt.ext();
    let template = if template.trim().is_empty() {
        "{dossier}.{ext}"
    } else {
        template
    };
    let mut s = template
        .replace("{dossier}", folder)
        .replace("{folder}", folder)
        .replace("{serie}", &series_of(folder))
        .replace("{series}", &series_of(folder))
        .replace("{tome}", &tome_of(folder))
        .replace("{volume}", &tome_of(folder))
        .replace("{pages}", &pages.to_string())
        .replace("{ext}", ext);
    s = s
        .chars()
        .map(|c| {
            if c.is_control() || r#"<>:"/\|?*"#.contains(c) {
                '_'
            } else {
                c
            }
        })
        .collect();
    let mut s = s.trim().trim_end_matches(['.', ' ']).to_string();
    if !s.to_ascii_lowercase().ends_with(&format!(".{ext}")) {
        if s.is_empty() {
            s = folder.to_string();
        }
        s = format!("{s}.{ext}");
    }
    s
}

// ---------------------------------------------------------------------------
// Conversion

#[derive(Clone, Debug)]
pub struct ConvertOptions {
    pub page: PageOptions,
    /// Relit le fichier écrit avant de déclarer le volume terminé.
    pub verify: bool,
    /// Ignore une page illisible au lieu d'abandonner le volume.
    pub continue_on_error: bool,
    pub template: String,
}

impl Default for ConvertOptions {
    /// Comportement du script Python d'origine.
    fn default() -> Self {
        Self {
            page: PageOptions::default(),
            verify: false,
            continue_on_error: true,
            template: "{dossier}.{ext}".into(),
        }
    }
}

/// Pause et annulation partagées avec les fils de conversion.
#[derive(Default)]
pub struct Control {
    pub paused: AtomicBool,
    pub cancelled: AtomicBool,
}

impl Control {
    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Relaxed)
    }
    /// Bloque tant que la pause est active. Renvoie `false` si annulé.
    pub fn checkpoint(&self) -> bool {
        while self.paused.load(Ordering::Relaxed) && !self.is_cancelled() {
            std::thread::sleep(Duration::from_millis(40));
        }
        !self.is_cancelled()
    }
}

#[derive(Clone, Debug)]
pub struct Issue {
    pub file: String,
    pub path: PathBuf,
    pub why: String,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Outcome {
    /// Fichier écrit (éventuellement avec des pages ignorées).
    Written,
    /// Aucune page n'a pu être convertie.
    Empty,
    /// Abandonné à la première page illisible (option « continuer » désactivée).
    Abandoned,
    /// Échec à l'écriture ou à la vérification.
    Failed(String),
    Cancelled,
}

#[derive(Clone, Debug)]
pub struct VolumeReport {
    pub name: String,
    pub output: Option<PathBuf>,
    pub pages_total: usize,
    pub pages_ok: usize,
    pub issues: Vec<Issue>,
    pub bytes: u64,
    pub secs: f64,
    pub copied: usize,
    pub kept_jxl: usize,
    pub reencoded: usize,
    /// Formats sources des pages réencodées.
    pub reencoded_formats: Vec<&'static str>,
    pub quality: u8,
    pub outcome: Outcome,
}

/// Convertit un volume. `on_page` est appelé après chaque page traitée (réussie ou non).
pub fn convert_volume(
    vol: &VolumeInfo,
    fmt: Format,
    opts: &ConvertOptions,
    out_dir: &Path,
    ctl: &Control,
    on_page: &(dyn Fn(&Path) + Sync),
) -> VolumeReport {
    let start = Instant::now();
    let mut page_opts = opts.page.clone();
    if fmt == Format::Pdf {
        page_opts.keep_jxl = false;
    }
    let abort = AtomicBool::new(false);

    // Archive : toutes les pages sont lues en un passage (le RAR se lit dans l'ordre),
    // puis converties en parallèle comme celles d'un dossier.
    let mut loaded: Vec<Option<Result<Vec<u8>, String>>> = vec![None; vol.pages.len()];
    if let Some(kind) = vol.archive {
        let names: Vec<String> = vol
            .pages
            .iter()
            .map(|p| p.to_string_lossy().into_owned())
            .collect();
        match archive::read_many(&vol.dir, kind, &names, &|| ctl.checkpoint()) {
            Ok(mut map) => {
                for (slot, name) in loaded.iter_mut().zip(&names) {
                    *slot = Some(
                        map.remove(name)
                            .unwrap_or_else(|| Err("lecture impossible".into())),
                    );
                }
            }
            Err(e) => {
                let msg = format!("{e:#}");
                for slot in &mut loaded {
                    *slot = Some(Err(msg.clone()));
                }
            }
        }
    }

    let results: Vec<Option<Result<Page, String>>> = vol
        .pages
        .par_iter()
        .zip(loaded.into_par_iter())
        .map(|(path, data)| {
            if !ctl.checkpoint() || abort.load(Ordering::Relaxed) {
                return None;
            }
            let r = match data {
                Some(Ok(bytes)) => image_proc::prepare_bytes(bytes, &page_opts),
                Some(Err(e)) => Err(anyhow::anyhow!(e)),
                None => image_proc::prepare_page(path, &page_opts),
            }
            .map_err(|e| format!("{e:#}"));
            if r.is_err() && !opts.continue_on_error {
                abort.store(true, Ordering::Relaxed);
            }
            on_page(path);
            Some(r)
        })
        .collect();

    let mut report = VolumeReport {
        name: vol.name.clone(),
        output: None,
        pages_total: vol.pages.len(),
        pages_ok: 0,
        issues: Vec::new(),
        bytes: 0,
        secs: 0.0,
        copied: 0,
        kept_jxl: 0,
        reencoded: 0,
        reencoded_formats: Vec::new(),
        quality: page_opts.quality,
        outcome: Outcome::Written,
    };

    let mut pages: Vec<(String, Page)> = Vec::with_capacity(results.len());
    let mut reenc_fmts = Vec::new();
    // Sous-dossiers regroupés : chaque chapitre a son « 001 », et les liseuses trient
    // les pages par nom. On renumérote donc les pages dans l'ordre du volume.
    let width = vol.pages.len().to_string().len().max(3);
    for (index, (path, r)) in vol.pages.iter().zip(results).enumerate() {
        match r {
            Some(Ok(page)) => {
                match page.origin {
                    PageOrigin::CopiedJpeg => report.copied += 1,
                    PageOrigin::KeptJxl => report.kept_jxl += 1,
                    PageOrigin::Reencoded => {
                        report.reencoded += 1;
                        reenc_fmts.push(image_proc::format_label(path));
                    }
                }
                let stem = if vol.is_merged() {
                    format!("{:0width$}", index + 1)
                } else {
                    path.file_stem()
                        .unwrap_or_default()
                        .to_string_lossy()
                        .into_owned()
                };
                pages.push((stem, page));
            }
            Some(Err(why)) => report.issues.push(Issue {
                file: vol.display_name(path),
                // « Localiser » montre l'archive quand la page est dedans.
                path: if vol.archive.is_some() {
                    vol.dir.clone()
                } else {
                    path.clone()
                },
                why,
            }),
            None => {}
        }
    }
    report.reencoded_formats = sorted_formats(reenc_fmts);
    report.pages_ok = pages.len();

    let finish = |mut r: VolumeReport, outcome: Outcome| {
        r.outcome = outcome;
        r.secs = start.elapsed().as_secs_f64();
        r
    };

    if ctl.is_cancelled() {
        return finish(report, Outcome::Cancelled);
    }
    if !opts.continue_on_error && !report.issues.is_empty() {
        report.pages_ok = 0;
        return finish(report, Outcome::Abandoned);
    }
    if pages.is_empty() {
        return finish(report, Outcome::Empty);
    }

    let mut name = render_template(&opts.template, &vol.name, pages.len(), fmt);
    // Ne jamais écraser l'archive source (CBZ relu puis réécrit dans le même dossier).
    let same_file = |a: &Path, b: &Path| match (fs::canonicalize(a), fs::canonicalize(b)) {
        (Ok(x), Ok(y)) => x == y,
        _ => false,
    };
    if vol.archive.is_some() && same_file(&out_dir.join(&name), &vol.dir) {
        let stem = name
            .rsplit_once('.')
            .map_or(name.as_str(), |(s, _)| s)
            .to_string();
        name = format!("{stem} (Reliure).{}", fmt.ext());
    }
    let out_path = out_dir.join(&name);
    let part = out_dir.join(format!("{name}.part"));

    let written = (|| -> anyhow::Result<u64> {
        fs::create_dir_all(out_dir)?;
        match fmt {
            Format::Cbz => cbz::write_cbz(&part, &pages)?,
            Format::Pdf => {
                let refs: Vec<&Page> = pages.iter().map(|(_, p)| p).collect();
                pdf::write_pdf(&part, &refs)?
            }
        }
        if opts.verify {
            match fmt {
                Format::Cbz => cbz::verify_cbz(&part, pages.len())?,
                Format::Pdf => pdf::verify_pdf(&part, pages.len())?,
            }
        }
        fs::rename(&part, &out_path)?;
        Ok(fs::metadata(&out_path)?.len())
    })();

    match written {
        Ok(bytes) => {
            report.bytes = bytes;
            report.output = Some(out_path);
            finish(report, Outcome::Written)
        }
        Err(e) => {
            let _ = fs::remove_file(&part);
            finish(report, Outcome::Failed(format!("{e:#}")))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn natural_order() {
        let mut v = vec!["Chapitre 10", "chapitre 2", "Chapitre 1", "Bonus"];
        v.sort_by(|a, b| natural_cmp(a, b));
        assert_eq!(v, ["Bonus", "Chapitre 1", "chapitre 2", "Chapitre 10"]);
        assert_eq!(natural_cmp("v02", "v2"), std::cmp::Ordering::Equal);
    }

    /// base/A : images directes ; base/B : un seul sous-dossier ;
    /// base/C : deux chapitres regroupés dans l'ordre naturel ; base/vide : ignoré.
    #[test]
    fn subfolders_are_converted_or_merged() {
        let base = std::env::temp_dir().join(format!("reliure-sub-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        let png = |p: PathBuf, shade: u8| {
            fs::create_dir_all(p.parent().unwrap()).unwrap();
            image::RgbImage::from_pixel(8, 8, image::Rgb([shade, 0, 0]))
                .save(&p)
                .unwrap();
        };
        png(base.join("A/001.png"), 1);
        png(base.join("B/scans/001.png"), 2);
        png(base.join("B/scans/002.png"), 3);
        png(base.join("C/Chapitre 10/001.png"), 4);
        png(base.join("C/Chapitre 2/001.png"), 5);
        png(base.join("C/Chapitre 2/002.png"), 6);
        fs::create_dir_all(base.join("vide/rien")).unwrap();

        let vols = scan_roots(std::slice::from_ref(&base));
        let names: Vec<&str> = vols.iter().map(|v| v.name.as_str()).collect();
        assert_eq!(names, ["A", "B", "C"]);
        assert_eq!((vols[0].pages.len(), vols[0].parts), (1, 1));
        assert_eq!((vols[1].pages.len(), vols[1].parts), (2, 1));
        assert_eq!((vols[2].pages.len(), vols[2].parts), (3, 2));
        let order: Vec<String> = vols[2]
            .pages
            .iter()
            .map(|p| vols[2].display_name(p))
            .collect();
        assert_eq!(
            order,
            [
                "Chapitre 2/001.png",
                "Chapitre 2/002.png",
                "Chapitre 10/001.png"
            ]
        );

        // Volume regroupé : pages renumérotées dans l'archive, dans l'ordre des chapitres.
        let out = base.join("out");
        let report = convert_volume(
            &vols[2],
            Format::Cbz,
            &ConvertOptions::default(),
            &out,
            &Control::default(),
            &|_| {},
        );
        assert_eq!(report.outcome, Outcome::Written);
        let mut zip = zip::ZipArchive::new(fs::File::open(out.join("C.cbz")).unwrap()).unwrap();
        let entries: Vec<String> = (0..zip.len())
            .map(|i| zip.by_index(i).unwrap().name().unwrap().to_string())
            .collect();
        assert_eq!(entries, ["001.jpg", "002.jpg", "003.jpg"]);
        let first = image::load_from_memory(&{
            let mut buf = Vec::new();
            std::io::Read::read_to_end(&mut zip.by_name("001.jpg").unwrap(), &mut buf).unwrap();
            buf
        })
        .unwrap()
        .to_rgb8();
        assert!(
            first.get_pixel(4, 4).0[0] <= 8,
            "la première page doit venir de « Chapitre 2 »"
        );

        // Un seul sous-dossier : les noms d'origine sont gardés.
        convert_volume(
            &vols[1],
            Format::Cbz,
            &ConvertOptions::default(),
            &out,
            &Control::default(),
            &|_| {},
        );
        let zip = zip::ZipArchive::new(fs::File::open(out.join("B.cbz")).unwrap()).unwrap();
        assert_eq!(zip.len(), 2);
        assert!(zip.index_for_name("001.jpg").is_some());
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn template_tokens() {
        let n = "Vagabond — Tome 01";
        assert_eq!(
            render_template("{dossier}.{ext}", n, 214, Format::Cbz),
            "Vagabond — Tome 01.cbz"
        );
        assert_eq!(
            render_template("{serie} T{tome}", n, 214, Format::Pdf),
            "Vagabond T01.pdf"
        );
        assert_eq!(
            render_template("{serie}/{pages}p.{ext}", n, 9, Format::Cbz),
            "Vagabond_9p.cbz"
        );
        assert_eq!(render_template("", "x", 1, Format::Cbz), "x.cbz");
        assert_eq!(tome_of("One Piece 1042 v2"), "2");
        assert_eq!(series_of("Monster - Tome 3"), "Monster");
    }
}
