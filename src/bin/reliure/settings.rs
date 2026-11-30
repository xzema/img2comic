//! Réglages de l'application, enregistrés dans `%APPDATA%\Reliure\settings.json`.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use img2comic::engine::{ConvertOptions, Format};
use img2comic::image_proc::PageOptions;

pub const MAX_WIDTH: u32 = 2048;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Settings {
    pub quality: u8,
    pub copy_jpeg: bool,
    pub keep_jxl: bool,
    pub cap_width: bool,
    pub parallel: usize,
    pub verify: bool,
    pub continue_on_error: bool,
    pub template: String,
    /// "cbz" ou "pdf".
    pub format: String,
    /// Dossiers choisis ou déposés.
    pub sources: Vec<PathBuf>,
    /// Dossier de sortie choisi ; sinon `default_output`, sinon `<parent de la source>/CBZ` (ou `PDF`).
    pub output: Option<PathBuf>,
    /// Dossier de sortie par défaut de l'appli installée (`Documents\Reliure`) ;
    /// fixé au démarrage, jamais enregistré.
    #[serde(skip)]
    pub default_output: Option<PathBuf>,
    /// "system", "light" ou "dark".
    pub theme: String,
    /// "auto" (langue de Windows) ou un code de `LANGUAGES`.
    pub language: String,
    /// Recherche une nouvelle version à l'ouverture.
    pub check_updates: bool,
}

/// Langues de l'interface (voir `i18n.js`).
pub const LANGUAGES: &[&str] = &[
    "ja", "ko", "zh", "en", "fr", "id", "pt-BR", "es", "de", "it",
];

/// Thème effectivement affiché.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Look {
    Light,
    Dark,
}

impl Look {
    pub fn as_str(self) -> &'static str {
        match self {
            Look::Light => "light",
            Look::Dark => "dark",
        }
    }
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            quality: 95,
            copy_jpeg: true,
            keep_jxl: false,
            cap_width: false,
            parallel: 2,
            verify: true,
            continue_on_error: true,
            template: "{dossier}.{ext}".into(),
            format: "cbz".into(),
            sources: Vec::new(),
            output: None,
            default_output: None,
            theme: "system".into(),
            language: "auto".into(),
            check_updates: true,
        }
    }
}

/// Clés que l'interface peut modifier.
const PATCHABLE: &[&str] = &[
    "quality",
    "copyJpeg",
    "keepJxl",
    "capWidth",
    "parallel",
    "verify",
    "continueOnError",
    "template",
    "theme",
    "language",
    "checkUpdates",
];

fn config_path() -> Option<PathBuf> {
    std::env::var_os("APPDATA").map(|d| PathBuf::from(d).join("Reliure").join("settings.json"))
}

/// Dossier d'enregistrement par défaut de l'appli installée : `Documents\Reliure`
/// (le vrai dossier Documents, même redirigé, par exemple vers OneDrive).
pub fn installed_output_dir() -> Option<PathBuf> {
    dirs::document_dir().map(|d| d.join("Reliure"))
}

pub fn data_dir() -> Option<PathBuf> {
    std::env::var_os("LOCALAPPDATA")
        .or_else(|| std::env::var_os("APPDATA"))
        .map(|d| PathBuf::from(d).join("Reliure"))
}

impl Settings {
    pub fn load() -> Self {
        config_path()
            .and_then(|p| std::fs::read_to_string(p).ok())
            .and_then(|s| serde_json::from_str::<Settings>(&s).ok())
            .map(Settings::sanitized)
            .unwrap_or_default()
    }

    pub fn save(&self) {
        if let Some(p) = config_path() {
            if let Some(dir) = p.parent() {
                let _ = std::fs::create_dir_all(dir);
            }
            if let Ok(s) = serde_json::to_string_pretty(self) {
                let _ = std::fs::write(p, s);
            }
        }
    }

    fn sanitized(mut self) -> Self {
        self.quality = self.quality.clamp(60, 100);
        self.parallel = self.parallel.clamp(1, 64);
        if self.format != "pdf" {
            self.format = "cbz".into();
        }
        if !matches!(self.theme.as_str(), "system" | "light" | "dark") {
            self.theme = "system".into();
        }
        if self.language != "auto" && !LANGUAGES.contains(&self.language.as_str()) {
            self.language = "auto".into();
        }
        self
    }

    /// Préférence forcée par l'utilisateur, `None` pour suivre Windows.
    pub fn forced_look(&self) -> Option<Look> {
        match self.theme.as_str() {
            "light" => Some(Look::Light),
            "dark" => Some(Look::Dark),
            _ => None,
        }
    }

    /// Fusionne les clés modifiables envoyées par l'interface.
    pub fn apply_patch(&mut self, patch: &Value) {
        let Some(obj) = patch.as_object() else { return };
        let Ok(mut current) = serde_json::to_value(&*self) else {
            return;
        };
        for (k, v) in obj {
            if PATCHABLE.contains(&k.as_str()) {
                current[k] = v.clone();
            }
        }
        if let Ok(s) = serde_json::from_value::<Settings>(current) {
            *self = s.sanitized();
        }
    }

    /// « Par défaut » : réinitialise les options de conversion ; garde les dossiers,
    /// le format, le thème, la langue et le choix des mises à jour.
    pub fn reset_options(&mut self) {
        *self = Settings {
            format: std::mem::take(&mut self.format),
            sources: std::mem::take(&mut self.sources),
            output: self.output.take(),
            default_output: self.default_output.take(),
            theme: std::mem::take(&mut self.theme),
            language: std::mem::take(&mut self.language),
            check_updates: self.check_updates,
            ..Settings::default()
        };
    }

    pub fn fmt(&self) -> Format {
        if self.format == "pdf" {
            Format::Pdf
        } else {
            Format::Cbz
        }
    }

    pub fn convert_options(&self) -> ConvertOptions {
        ConvertOptions {
            page: PageOptions {
                quality: self.quality,
                copy_jpeg: self.copy_jpeg,
                keep_jxl: self.keep_jxl,
                max_width: self.cap_width.then_some(MAX_WIDTH),
            },
            verify: self.verify,
            continue_on_error: self.continue_on_error,
            template: self.template.clone(),
        }
    }

    pub fn output_dir(&self) -> Option<PathBuf> {
        if let Some(o) = self.output.as_ref().or(self.default_output.as_ref()) {
            return Some(o.clone());
        }
        let first = self.sources.first()?;
        let base = first.parent().unwrap_or(first);
        Some(base.join(self.fmt().label()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn output_dir_priority() {
        let mut s = Settings {
            sources: vec![PathBuf::from(r"C:\Scans\Tome 1")],
            ..Settings::default()
        };
        // Exécutable autonome : à côté de la source.
        assert_eq!(s.output_dir(), Some(PathBuf::from(r"C:\Scans\CBZ")));
        // Appli installée : Documents\Reliure, même sans source.
        s.default_output = Some(PathBuf::from(r"C:\Users\a\Documents\Reliure"));
        assert_eq!(s.output_dir(), s.default_output);
        s.sources.clear();
        assert_eq!(s.output_dir(), s.default_output);
        // Dossier choisi dans les réglages : prioritaire.
        s.output = Some(PathBuf::from(r"D:\Mangas"));
        assert_eq!(s.output_dir(), Some(PathBuf::from(r"D:\Mangas")));
        // « Par défaut » des options garde les dossiers ; le dossier par défaut n'est pas enregistré.
        s.reset_options();
        assert_eq!(s.output_dir(), Some(PathBuf::from(r"D:\Mangas")));
        assert!(s.default_output.is_some());
        assert!(!serde_json::to_string(&s).unwrap().contains("defaultOutput"));
    }
}
