//! La marque Reliure (piste A, « la tranche ») : une tranche vermillon et trois
//! feuilles qui s'en écartent. Rendu en pixels, sans dépendance, pour l'icône
//! de l'exécutable (build.rs) et les icônes de fenêtre.
//!
//! Géométrie en unités de la viewBox 48 × 48 du design. Sous 32 px, la marque
//! simplifiée à deux blocs remplace l'éventail de feuilles.

pub type Rgba = [u8; 4];

pub const VERMILLON: Rgba = [0xE8, 0x50, 0x2C, 0xFF];
pub const PAPIER: Rgba = [0xF4, 0xF1, 0xEB, 0xFF];
pub const ENCRE: Rgba = [0x17, 0x11, 0x0E, 0xFF];
pub const SURFACE_SOMBRE: Rgba = [0x17, 0x17, 0x1A, 0xFF];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Variant {
    /// Tranche + trois feuilles en éventail (32 px et plus).
    Full,
    /// Tranche + un bloc (moins de 32 px).
    Simple,
}

impl Variant {
    pub fn for_size(px: u32) -> Self {
        if px < 32 {
            Variant::Simple
        } else {
            Variant::Full
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Style {
    /// Fond en carré arrondi (icône d'application), ou transparent.
    pub tile: Option<Rgba>,
    pub spine: Rgba,
    pub page: Rgba,
}

impl Style {
    /// Icône d'application, thème sombre : surface sombre, feuilles papier.
    pub const APP_DARK: Style = Style {
        tile: Some(SURFACE_SOMBRE),
        spine: VERMILLON,
        page: PAPIER,
    };
    /// Icône d'application, thème clair : fond papier, feuilles encre.
    pub const APP_LIGHT: Style = Style {
        tile: Some(PAPIER),
        spine: VERMILLON,
        page: ENCRE,
    };
    /// Marque seule sur fond sombre.
    pub const ON_DARK: Style = Style {
        tile: None,
        spine: VERMILLON,
        page: PAPIER,
    };
    /// Marque seule sur fond clair.
    pub const ON_LIGHT: Style = Style {
        tile: None,
        spine: VERMILLON,
        page: ENCRE,
    };
}

/// Rectangle arrondi, éventuellement tourné de `angle` degrés autour de `pivot`
/// (même sens que `rotate()` en SVG : horaire, axe y vers le bas).
struct Shape {
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    r: f32,
    angle: f32,
    pivot: (f32, f32),
    color: Rgba,
    opacity: f32,
}

impl Shape {
    fn contains(&self, px: f32, py: f32) -> bool {
        let (mut x, mut y) = (px, py);
        if self.angle != 0.0 {
            let (s, c) = (-self.angle).to_radians().sin_cos();
            let (dx, dy) = (x - self.pivot.0, y - self.pivot.1);
            x = self.pivot.0 + dx * c - dy * s;
            y = self.pivot.1 + dx * s + dy * c;
        }
        rounded_rect(x, y, self.x, self.y, self.w, self.h, self.r)
    }
}

fn rounded_rect(px: f32, py: f32, x: f32, y: f32, w: f32, h: f32, r: f32) -> bool {
    if px < x || py < y || px > x + w || py > y + h {
        return false;
    }
    let cx = px.clamp(x + r, x + w - r);
    let cy = py.clamp(y + r, y + h - r);
    let (dx, dy) = (px - cx, py - cy);
    dx * dx + dy * dy <= r * r
}

fn shapes(variant: Variant, style: &Style) -> Vec<Shape> {
    let rect = |x, y, w, h, r, color| Shape {
        x,
        y,
        w,
        h,
        r,
        angle: 0.0,
        pivot: (0.0, 0.0),
        color,
        opacity: 1.0,
    };
    match variant {
        Variant::Simple => vec![
            rect(10.0, 9.0, 8.0, 30.0, 2.4, style.spine),
            rect(21.0, 9.0, 17.0, 30.0, 2.4, style.page),
        ],
        Variant::Full => {
            // Le design décale tout de 4 unités vers la droite (translate(4,0)).
            let mut v = vec![rect(12.0, 8.0, 7.0, 32.0, 2.2, style.spine)];
            for (angle, opacity) in [(0.0, 1.0), (10.0, 0.7), (20.0, 0.45)] {
                v.push(Shape {
                    x: 21.0,
                    y: 10.0,
                    w: 4.6,
                    h: 30.0,
                    r: 1.6,
                    angle,
                    pivot: (19.0, 40.0),
                    color: style.page,
                    opacity,
                });
            }
            v
        }
    }
}

/// Rend la marque en `size` × `size` pixels RGBA (alpha non prémultiplié).
pub fn render(size: u32, variant: Variant, style: &Style) -> Vec<u8> {
    const SS: u32 = 4; // sur-échantillonnage 4 × 4
    let n = size as f32;
    // Avec un fond, la marque occupe 62/104 du carré (proportions du design) ;
    // en version simplifiée (petites tailles), elle remplit davantage le carré.
    let (scale, offset) = match style.tile {
        Some(_) => {
            let ratio = if variant == Variant::Simple {
                0.84
            } else {
                62.0 / 104.0
            };
            let inner = n * ratio;
            (inner / 48.0, (n - inner) / 2.0)
        }
        None => (n / 48.0, 0.0),
    };
    let tile_r = n * 24.0 / 104.0;
    let marks = shapes(variant, style);

    let mut out = vec![0u8; (size * size * 4) as usize];
    for py in 0..size {
        for px in 0..size {
            // Accumulation en couleur prémultipliée, moyennée sur les sous-échantillons.
            let mut acc = [0f32; 4];
            for sy in 0..SS {
                for sx in 0..SS {
                    let fx = px as f32 + (sx as f32 + 0.5) / SS as f32;
                    let fy = py as f32 + (sy as f32 + 0.5) / SS as f32;
                    let mut c = [0f32; 4];
                    if let Some(bg) = style.tile {
                        if rounded_rect(fx, fy, 0.0, 0.0, n, n, tile_r) {
                            c = premul(bg, 1.0);
                        } else {
                            continue;
                        }
                    }
                    let (ux, uy) = ((fx - offset) / scale, (fy - offset) / scale);
                    for s in &marks {
                        if s.contains(ux, uy) {
                            let src = premul(s.color, s.opacity);
                            let a = src[3];
                            for k in 0..4 {
                                c[k] = src[k] + c[k] * (1.0 - a);
                            }
                        }
                    }
                    for k in 0..4 {
                        acc[k] += c[k];
                    }
                }
            }
            let samples = (SS * SS) as f32;
            let a = acc[3] / samples;
            let i = ((py * size + px) * 4) as usize;
            if a > 0.0 {
                for k in 0..3 {
                    out[i + k] = ((acc[k] / samples / a) * 255.0).round().clamp(0.0, 255.0) as u8;
                }
            }
            out[i + 3] = (a * 255.0).round().clamp(0.0, 255.0) as u8;
        }
    }
    out
}

fn premul(c: Rgba, opacity: f32) -> [f32; 4] {
    let a = c[3] as f32 / 255.0 * opacity;
    [
        c[0] as f32 / 255.0 * a,
        c[1] as f32 / 255.0 * a,
        c[2] as f32 / 255.0 * a,
        a,
    ]
}

/// Fichier .ico (entrées DIB 32 bits) contenant la marque aux tailles données.
pub fn ico(sizes: &[u32], style: &Style) -> Vec<u8> {
    let images: Vec<(u32, Vec<u8>)> = sizes
        .iter()
        .map(|&s| {
            let rgba = render(s, Variant::for_size(s), style);
            let mut dib = Vec::new();
            let mask_row = (s.div_ceil(32) * 4) as usize;
            let size_image = s * s * 4 + (mask_row as u32) * s;
            // BITMAPINFOHEADER : hauteur doublée (image + masque).
            for v in [40u32, s, s * 2] {
                dib.extend_from_slice(&v.to_le_bytes());
            }
            dib.extend_from_slice(&1u16.to_le_bytes());
            dib.extend_from_slice(&32u16.to_le_bytes());
            for v in [0u32, size_image, 0, 0, 0, 0] {
                dib.extend_from_slice(&v.to_le_bytes());
            }
            // Pixels BGRA, de bas en haut.
            for y in (0..s).rev() {
                for x in 0..s {
                    let i = ((y * s + x) * 4) as usize;
                    dib.extend_from_slice(&[rgba[i + 2], rgba[i + 1], rgba[i], rgba[i + 3]]);
                }
            }
            dib.extend(std::iter::repeat_n(0u8, mask_row * s as usize));
            (s, dib)
        })
        .collect();

    let mut out = Vec::new();
    out.extend_from_slice(&[0, 0, 1, 0]);
    out.extend_from_slice(&(images.len() as u16).to_le_bytes());
    let mut offset = 6 + 16 * images.len() as u32;
    for (s, dib) in &images {
        let dim = if *s >= 256 { 0 } else { *s as u8 };
        out.extend_from_slice(&[dim, dim, 0, 0]);
        out.extend_from_slice(&1u16.to_le_bytes());
        out.extend_from_slice(&32u16.to_le_bytes());
        out.extend_from_slice(&(dib.len() as u32).to_le_bytes());
        out.extend_from_slice(&offset.to_le_bytes());
        offset += dib.len() as u32;
    }
    for (_, dib) in images {
        out.extend_from_slice(&dib);
    }
    out
}
