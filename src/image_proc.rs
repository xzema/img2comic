//! Préparation d'une page : lecture de l'image source (webp, png, jpg, tiff,
//! jxl), aplatissement sur fond blanc si elle a de la transparence, réduction
//! éventuelle, puis encodage JPEG. Selon les options, un JPEG déjà conforme
//! ou un JPEG XL peut être recopié tel quel, sans réencodage.

use std::io::Cursor;
use std::path::Path;
use std::sync::Once;

use anyhow::{Context, Result, bail};
use image::codecs::jpeg::JpegEncoder;
use image::imageops::FilterType;
use image::{DynamicImage, ImageReader, RgbImage};

/// Extensions acceptées (comparaison insensible à la casse).
pub const EXTENSIONS: &[&str] = &["webp", "png", "jpg", "jpeg", "tiff", "tif", "jxl"];

/// Réglages qui influencent la préparation d'une page.
#[derive(Clone, Debug)]
pub struct PageOptions {
    pub quality: u8,
    /// Recopie les JPEG RGB / niveaux de gris sans les réencoder.
    pub copy_jpeg: bool,
    /// Recopie les JPEG XL tels quels (CBZ uniquement).
    pub keep_jxl: bool,
    /// Largeur maximale en pixels ; au-delà l'image est réduite.
    pub max_width: Option<u32>,
}

impl Default for PageOptions {
    /// Comportement du script Python d'origine : tout est réencodé en JPEG 95.
    fn default() -> Self {
        Self {
            quality: 95,
            copy_jpeg: false,
            keep_jxl: false,
            max_width: None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PageKind {
    /// JPEG couleur (3 composantes).
    JpegRgb,
    /// JPEG en niveaux de gris (1 composante, uniquement en cas de recopie).
    JpegGray,
    /// JPEG XL recopié.
    Jxl,
}

/// Comment la page a été obtenue.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PageOrigin {
    Reencoded,
    CopiedJpeg,
    KeptJxl,
}

/// Une page prête à être insérée dans un CBZ ou un PDF.
pub struct Page {
    pub data: Vec<u8>,
    pub width: u32,
    pub height: u32,
    pub kind: PageKind,
    pub origin: PageOrigin,
}

impl Page {
    pub fn extension(&self) -> &'static str {
        match self.kind {
            PageKind::Jxl => "jxl",
            _ => "jpg",
        }
    }
}

static JXL_HOOK: Once = Once::new();

/// Active le décodage JPEG XL dans le crate `image` (équivalent de `import pillow_jxl`).
pub fn register_decoders() {
    JXL_HOOK.call_once(|| {
        jxl_oxide::integration::register_image_decoding_hook();
    });
}

pub fn is_supported_image(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .map(|e| EXTENSIONS.iter().any(|x| x.eq_ignore_ascii_case(e)))
        .unwrap_or(false)
}

/// Format reconnu d'après les premiers octets du fichier.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sniffed {
    Jpeg,
    Png,
    Webp,
    Tiff,
    Jxl,
    Unknown,
}

pub fn sniff(head: &[u8]) -> Sniffed {
    if head.starts_with(&[0xFF, 0xD8, 0xFF]) {
        Sniffed::Jpeg
    } else if head.starts_with(b"\x89PNG\r\n\x1a\n") {
        Sniffed::Png
    } else if head.len() >= 12 && &head[0..4] == b"RIFF" && &head[8..12] == b"WEBP" {
        Sniffed::Webp
    } else if head.starts_with(b"II*\0") || head.starts_with(b"MM\0*") {
        Sniffed::Tiff
    } else if head.starts_with(&[0xFF, 0x0A])
        || head.starts_with(&[0, 0, 0, 0x0C, b'J', b'X', b'L', b' '])
    {
        Sniffed::Jxl
    } else {
        Sniffed::Unknown
    }
}

/// Nom lisible du format d'après l'extension (pour l'affichage).
pub fn format_label(path: &Path) -> &'static str {
    match path
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase())
        .as_deref()
    {
        Some("webp") => "WebP",
        Some("png") => "PNG",
        Some("jpg" | "jpeg") => "JPEG",
        Some("tif" | "tiff") => "TIFF",
        Some("jxl") => "JXL",
        _ => "?",
    }
}

/// Prépare une page à partir du fichier source.
pub fn prepare_page(path: &Path, opts: &PageOptions) -> Result<Page> {
    let bytes = std::fs::read(path).context("lecture impossible")?;
    prepare_bytes(bytes, opts)
}

/// Décode une image en mémoire (page lue dans une archive, par exemple).
fn decode(bytes: Vec<u8>) -> Result<DynamicImage> {
    // Le JPEG XL n'a pas de variante `ImageFormat` : il est reconnu par le
    // crochet de détection enregistré dans `register_decoders`.
    let mut reader = ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .context("en-tête illisible")?;
    // Pillow accepte de très grandes images (pages webtoon) : on lève la limite.
    reader.no_limits();
    reader
        .decode()
        .map_err(|e| anyhow::anyhow!("image illisible ({e})"))
}

/// Miniature JPEG de la page, pour l'aperçu de la première page dans l'interface.
/// Une page très haute (webtoon) est recadrée sur son haut.
pub fn thumbnail(bytes: Vec<u8>, max_w: u32, max_h: u32) -> Result<Vec<u8>> {
    if bytes.is_empty() {
        bail!("fichier de 0 octet");
    }
    if sniff(&bytes[..bytes.len().min(16)]) == Sniffed::Unknown {
        bail!("en-tête illisible");
    }
    let mut img = decode(bytes)?;
    let (w, h) = (img.width(), img.height());
    if h > w.saturating_mul(2) {
        img = img.crop_imm(0, 0, w, w * 3 / 2);
    }
    let rgb = flatten_to_rgb(img.thumbnail(max_w, max_h));
    let mut data = Vec::new();
    JpegEncoder::new_with_quality(&mut data, 82)
        .encode_image(&rgb)
        .context("encodage JPEG impossible")?;
    Ok(data)
}

/// Prépare une page à partir de son contenu.
pub fn prepare_bytes(bytes: Vec<u8>, opts: &PageOptions) -> Result<Page> {
    if bytes.is_empty() {
        bail!("fichier de 0 octet");
    }
    let sniffed = sniff(&bytes[..bytes.len().min(16)]);

    if opts.copy_jpeg
        && sniffed == Sniffed::Jpeg
        && let Some(info) = jpeg_info(&bytes)
    {
        let fits = opts.max_width.is_none_or(|m| info.width <= m);
        if fits && (info.components == 1 || info.components == 3) {
            let kind = if info.components == 1 {
                PageKind::JpegGray
            } else {
                PageKind::JpegRgb
            };
            return Ok(Page {
                data: bytes,
                width: info.width,
                height: info.height,
                kind,
                origin: PageOrigin::CopiedJpeg,
            });
        }
    }

    if opts.keep_jxl && sniffed == Sniffed::Jxl {
        let img = jxl_oxide::JxlImage::builder()
            .read(Cursor::new(&bytes))
            .map_err(|e| anyhow::anyhow!("en-tête JPEG XL illisible : {e}"))?;
        let (width, height) = (img.width(), img.height());
        if opts.max_width.is_none_or(|m| width <= m) {
            return Ok(Page {
                data: bytes,
                width,
                height,
                kind: PageKind::Jxl,
                origin: PageOrigin::KeptJxl,
            });
        }
    }

    if sniffed == Sniffed::Unknown {
        bail!("en-tête illisible");
    }
    reencode(bytes, opts)
}

fn reencode(bytes: Vec<u8>, opts: &PageOptions) -> Result<Page> {
    let mut rgb = flatten_to_rgb(decode(bytes)?);
    if let Some(max) = opts.max_width {
        let (w, h) = rgb.dimensions();
        if w > max {
            let nh = ((h as u64 * max as u64 + w as u64 / 2) / w as u64).max(1) as u32;
            rgb = image::imageops::resize(&rgb, max, nh, FilterType::Lanczos3);
        }
    }
    let (width, height) = rgb.dimensions();

    let mut data = Vec::with_capacity((width as usize * height as usize) / 4);
    JpegEncoder::new_with_quality(&mut data, opts.quality.clamp(1, 100))
        .encode_image(&rgb)
        .context("encodage JPEG impossible")?;

    Ok(Page {
        data,
        width,
        height,
        kind: PageKind::JpegRgb,
        origin: PageOrigin::Reencoded,
    })
}

/// Si l'image a un canal alpha, elle est composée sur un fond blanc ;
/// sinon elle est simplement convertie en RGB 8 bits.
fn flatten_to_rgb(img: DynamicImage) -> RgbImage {
    if !img.color().has_alpha() {
        return img.into_rgb8();
    }

    let rgba = img.into_rgba8();
    let (w, h) = rgba.dimensions();
    let mut out = RgbImage::new(w, h);
    for (dst, src) in out.pixels_mut().zip(rgba.pixels()) {
        let [r, g, b, a] = src.0;
        let a = a as u32;
        let blend = |c: u8| ((c as u32 * a + 255 * (255 - a) + 127) / 255) as u8;
        dst.0 = [blend(r), blend(g), blend(b)];
    }
    out
}

struct JpegInfo {
    width: u32,
    height: u32,
    components: u8,
}

/// Lit l'en-tête SOF d'un JPEG. Ne retient que les JPEG 8 bits en Huffman
/// (baseline, étendu ou progressif), lisibles par tous les lecteurs et en PDF.
fn jpeg_info(b: &[u8]) -> Option<JpegInfo> {
    let mut i = 2;
    while i + 4 <= b.len() {
        if b[i] != 0xFF {
            return None;
        }
        let marker = b[i + 1];
        if marker == 0xFF {
            i += 1;
            continue;
        }
        if marker == 0xD8 || (0xD0..=0xD7).contains(&marker) || marker == 0x01 {
            i += 2;
            continue;
        }
        let len = u16::from_be_bytes([b[i + 2], b[i + 3]]) as usize;
        if len < 2 {
            return None;
        }
        match marker {
            0xC0..=0xC2 => {
                let s = b.get(i + 4..i + 10)?;
                if s[0] != 8 {
                    return None;
                }
                let height = u16::from_be_bytes([s[1], s[2]]) as u32;
                let width = u16::from_be_bytes([s[3], s[4]]) as u32;
                if width == 0 || height == 0 {
                    return None;
                }
                return Some(JpegInfo {
                    width,
                    height,
                    components: s[5],
                });
            }
            // Autres SOF (arithmétique, sans perte, hiérarchique) : on réencode.
            0xC3 | 0xC5..=0xC7 | 0xC9..=0xCB | 0xCD..=0xCF => return None,
            0xDA | 0xD9 => return None,
            _ => i += 2 + len,
        }
    }
    None
}
