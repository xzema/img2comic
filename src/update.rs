//! Mise à jour de l'application à partir des « releases » GitHub.
//!
//! Source : `RELIURE_UPDATE_URL` (URL complète d'un JSON au format de l'API
//! GitHub, utile pour un hébergement personnel ou les tests), sinon le champ
//! `repository` du Cargo.toml (`https://github.com/<compte>/<dépôt>`).
//!
//! Remplacement de l'exécutable en cours : Windows interdit d'écraser un
//! `.exe` ouvert mais permet de le renommer. On télécharge `reliure.exe.new`,
//! on renomme l'exécutable courant en `reliure.exe.old`, puis le nouveau
//! prend sa place ; l'ancien est effacé au démarrage suivant.
//!
//! Appli installée par le MSI (dossier noté au registre par l'installeur) : on
//! télécharge le nouveau `Reliure-<version>.msi` et on le lance dans la même portée
//! (tous les utilisateurs / moi seulement) une fois Reliure fermé, puis on relance
//! l'appli. L'entrée « Applications installées » garde ainsi la bonne version.

use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use serde::Deserialize;
use sha2::{Digest, Sha256};

pub const CURRENT_VERSION: &str = env!("CARGO_PKG_VERSION");
const REPOSITORY: &str = env!("CARGO_PKG_REPOSITORY");

/// URL du flux de version, ou `None` si aucune source n'est configurée.
pub fn feed_url() -> Option<String> {
    if let Ok(u) = std::env::var("RELIURE_UPDATE_URL")
        && !u.trim().is_empty()
    {
        return Some(u.trim().to_string());
    }
    let repo = REPOSITORY
        .trim()
        .trim_end_matches('/')
        .trim_end_matches(".git");
    let path = repo.strip_prefix("https://github.com/")?;
    let mut parts = path.split('/');
    let (owner, name) = (parts.next()?, parts.next()?);
    if owner.is_empty() || name.is_empty() {
        return None;
    }
    Some(format!(
        "https://api.github.com/repos/{owner}/{name}/releases/latest"
    ))
}

#[derive(Debug, Deserialize)]
struct GhRelease {
    tag_name: String,
    #[serde(default)]
    body: Option<String>,
    #[serde(default)]
    html_url: Option<String>,
    #[serde(default)]
    assets: Vec<GhAsset>,
}

#[derive(Debug, Deserialize)]
struct GhAsset {
    name: String,
    browser_download_url: String,
    #[serde(default)]
    size: u64,
}

/// Dernière version publiée.
#[derive(Clone, Debug)]
pub struct Release {
    pub version: String,
    pub notes: String,
    pub page: Option<String>,
    /// Exécutable à télécharger (absent si la version n'en fournit pas).
    pub asset: Option<Asset>,
    /// Fichier `<exécutable>.sha256` publié à côté, s'il existe.
    pub checksum_url: Option<String>,
    /// Installeur `Reliure-<version>.msi` (absent si la version n'en fournit pas).
    pub msi: Option<Asset>,
    /// Fichier `<installeur>.sha256` publié à côté, s'il existe.
    pub msi_checksum_url: Option<String>,
}

#[derive(Clone, Debug)]
pub struct Asset {
    pub name: String,
    pub url: String,
    pub size: u64,
}

impl Release {
    pub fn is_newer(&self) -> bool {
        is_newer(&self.version, CURRENT_VERSION)
    }

    /// Fichier à télécharger pour ce mode d'installation, et l'URL de son empreinte.
    pub fn asset_for(&self, mode: &InstallMode) -> Option<(&Asset, Option<&str>)> {
        match mode {
            InstallMode::Exe => self.asset.as_ref().map(|a| (a, self.checksum_url.as_deref())),
            InstallMode::Msi { .. } => {
                self.msi.as_ref().map(|a| (a, self.msi_checksum_url.as_deref()))
            }
        }
    }

    pub fn installable(&self, mode: &InstallMode) -> bool {
        self.asset_for(mode).is_some()
    }
}

/// Comment l'appli a été installée, donc comment la mettre à jour.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum InstallMode {
    /// Exécutable autonome : on remplace `reliure.exe`.
    Exe,
    /// Installée par le MSI dans `dir`, pour tous les utilisateurs ou pour l'utilisateur seul.
    Msi { per_machine: bool, dir: PathBuf },
}

/// Clé de registre écrite par l'installeur (HKLM pour tous, HKCU pour moi seulement).
pub const REGISTRY_KEY: &str = r"Software\KOUAME\Reliure";

/// Mode d'installation de l'exécutable `exe`, d'après le dossier noté par le MSI.
pub fn install_mode(exe: &Path) -> InstallMode {
    let Some(dir) = exe.parent() else {
        return InstallMode::Exe;
    };
    let (machine, user) = registered_dirs();
    let mode = |per_machine| InstallMode::Msi {
        per_machine,
        dir: dir.to_path_buf(),
    };
    if machine.as_deref().is_some_and(|d| same_dir(d, dir)) {
        mode(true)
    } else if user.as_deref().is_some_and(|d| same_dir(d, dir)) {
        mode(false)
    } else {
        InstallMode::Exe
    }
}

/// Dossiers d'installation notés au registre : (tous les utilisateurs, moi seulement).
#[cfg(windows)]
fn registered_dirs() -> (Option<PathBuf>, Option<PathBuf>) {
    use winreg::RegKey;
    use winreg::enums::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE};
    let read = |hive| {
        RegKey::predef(hive)
            .open_subkey(REGISTRY_KEY)
            .and_then(|k| k.get_value::<String, _>("InstallDir"))
            .ok()
            .filter(|s| !s.trim().is_empty())
            .map(PathBuf::from)
    };
    (read(HKEY_LOCAL_MACHINE), read(HKEY_CURRENT_USER))
}

#[cfg(not(windows))]
fn registered_dirs() -> (Option<PathBuf>, Option<PathBuf>) {
    (None, None)
}

/// Même dossier, sans tenir compte de la casse ni d'une barre finale.
fn same_dir(a: &Path, b: &Path) -> bool {
    let norm = |p: &Path| {
        let p = fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
        p.to_string_lossy().trim_end_matches(['\\', '/']).to_lowercase()
    };
    norm(a) == norm(b)
}

/// Arguments de `msiexec` pour installer `msi` dans la même portée et le même dossier.
/// `/passive` : barre de progression seule ; Windows demande l'UAC si nécessaire.
pub fn msiexec_args(msi: &Path, per_machine: bool, dir: &Path) -> String {
    let dir = dir.to_string_lossy();
    let dir = dir.trim_end_matches(['\\', '/']);
    let scope = if per_machine {
        r#"ALLUSERS=1 MSIINSTALLPERUSER="" WixAppFolder=WixPerMachineFolder"#
    } else {
        "ALLUSERS=2 MSIINSTALLPERUSER=1 WixAppFolder=WixPerUserFolder"
    };
    format!(
        r#"/i "{}" /passive {scope} APPLICATIONFOLDER="{dir}\""#,
        msi.display()
    )
}

/// Script PowerShell qui attend la fermeture de Reliure (`pid`), lance l'installeur,
/// puis relance `exe` (la nouvelle version, ou l'ancienne si l'installation a été annulée).
pub fn msi_relaunch_script(
    msi: &Path,
    per_machine: bool,
    dir: &Path,
    exe: &Path,
    pid: u32,
) -> String {
    let q = |s: &str| s.replace('\'', "''");
    format!(
        "Wait-Process -Id {pid} -ErrorAction SilentlyContinue; \
         Start-Process -FilePath 'msiexec.exe' -ArgumentList '{}' -Wait; \
         Start-Process -FilePath '{}'",
        q(&msiexec_args(msi, per_machine, dir)),
        q(&exe.to_string_lossy()),
    )
}

/// Commande à lancer juste avant de quitter Reliure pour installer le MSI téléchargé.
#[cfg(windows)]
pub fn msi_relaunch_command(
    msi: &Path,
    per_machine: bool,
    dir: &Path,
    exe: &Path,
) -> std::process::Command {
    use base64::Engine;
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let script = msi_relaunch_script(msi, per_machine, dir, exe, std::process::id());
    let utf16: Vec<u8> = script.encode_utf16().flat_map(u16::to_le_bytes).collect();
    let mut cmd = std::process::Command::new("powershell.exe");
    cmd.args(["-NoProfile", "-NonInteractive", "-WindowStyle", "Hidden", "-EncodedCommand"])
        .arg(base64::engine::general_purpose::STANDARD.encode(utf16))
        .creation_flags(CREATE_NO_WINDOW);
    cmd
}

/// Compare deux versions « 1.2.3 » (préfixe `v` et suffixe `-beta` ignorés).
pub fn is_newer(candidate: &str, current: &str) -> bool {
    parse_version(candidate) > parse_version(current)
}

fn parse_version(v: &str) -> Vec<u64> {
    let v = v.trim().trim_start_matches(['v', 'V']);
    let core = v.split(['-', '+']).next().unwrap_or("");
    let mut parts: Vec<u64> = core.split('.').map(|p| p.parse().unwrap_or(0)).collect();
    while parts.len() < 3 {
        parts.push(0);
    }
    parts
}

fn agent() -> ureq::Agent {
    ureq::Agent::config_builder()
        .timeout_global(Some(std::time::Duration::from_secs(30)))
        .build()
        .into()
}

fn user_agent() -> String {
    // Client générique : aucune information sur l'utilisateur.
    format!("Reliure-updater/{CURRENT_VERSION}")
}

/// Les téléchargements passent en HTTPS, sauf flux local (tests, hébergement sur la machine).
fn allowed(url: &str, feed: &str) -> bool {
    let local = |u: &str| u.starts_with("http://127.0.0.1") || u.starts_with("http://localhost");
    url.starts_with("https://") || (local(feed) && local(url))
}

/// Interroge le flux et renvoie la dernière version publiée.
pub fn check(feed: &str) -> Result<Release> {
    let mut resp = agent()
        .get(feed)
        .header("User-Agent", &user_agent())
        .header("Accept", "application/vnd.github+json")
        .call()
        .context("server unreachable")?;
    let rel: GhRelease = resp.body_mut().read_json().context("unreadable response")?;
    parse_release(rel, feed)
}

fn parse_release(rel: GhRelease, feed: &str) -> Result<Release> {
    let exe = rel
        .assets
        .iter()
        .find(|a| a.name.eq_ignore_ascii_case("reliure.exe"))
        .or_else(|| {
            rel.assets.iter().find(|a| {
                let n = a.name.to_ascii_lowercase();
                n.ends_with(".exe") && n.contains("reliure")
            })
        });
    let asset = exe
        .filter(|a| allowed(&a.browser_download_url, feed))
        .map(|a| Asset {
            name: a.name.clone(),
            url: a.browser_download_url.clone(),
            size: a.size,
        });
    let checksum_url = asset.as_ref().and_then(|a| {
        let want = format!("{}.sha256", a.name).to_ascii_lowercase();
        rel.assets
            .iter()
            .find(|x| x.name.to_ascii_lowercase() == want && allowed(&x.browser_download_url, feed))
            .map(|x| x.browser_download_url.clone())
    });
    let msi = rel
        .assets
        .iter()
        .find(|a| {
            let n = a.name.to_ascii_lowercase();
            n.ends_with(".msi") && n.contains("reliure")
        })
        .filter(|a| allowed(&a.browser_download_url, feed))
        .map(|a| Asset {
            name: a.name.clone(),
            url: a.browser_download_url.clone(),
            size: a.size,
        });
    let msi_checksum_url = msi.as_ref().and_then(|a| {
        let want = format!("{}.sha256", a.name).to_ascii_lowercase();
        rel.assets
            .iter()
            .find(|x| x.name.to_ascii_lowercase() == want && allowed(&x.browser_download_url, feed))
            .map(|x| x.browser_download_url.clone())
    });
    let version = rel
        .tag_name
        .trim()
        .trim_start_matches(['v', 'V'])
        .to_string();
    if version.is_empty() {
        bail!("release without a version number");
    }
    let notes: String = rel.body.unwrap_or_default().chars().take(600).collect();
    Ok(Release {
        version,
        notes,
        page: rel.html_url,
        asset,
        checksum_url,
        msi,
        msi_checksum_url,
    })
}

/// Télécharge l'exécutable de `release` dans `dest`, en vérifiant sa taille
/// et son empreinte SHA-256 quand elle est publiée. `progress(lu, total)`.
pub fn download(release: &Release, dest: &Path, progress: &dyn Fn(u64, u64)) -> Result<()> {
    let asset = release
        .asset
        .as_ref()
        .context("this release has no executable")?;
    download_asset(asset, release.checksum_url.as_deref(), dest, progress)
}

/// Télécharge `asset` dans `dest`, vérifié par l'empreinte de `checksum_url` si elle existe.
pub fn download_asset(
    asset: &Asset,
    checksum_url: Option<&str>,
    dest: &Path,
    progress: &dyn Fn(u64, u64),
) -> Result<()> {
    let expected_sha = match checksum_url {
        Some(u) => {
            let mut r = agent().get(u).header("User-Agent", &user_agent()).call()?;
            let text = r.body_mut().read_to_string()?;
            let hex = text
                .split_whitespace()
                .next()
                .unwrap_or("")
                .to_ascii_lowercase();
            if hex.len() != 64 {
                bail!("invalid SHA-256 checksum file");
            }
            Some(hex)
        }
        None => None,
    };

    let mut resp = agent()
        .get(&asset.url)
        .header("User-Agent", &user_agent())
        .header("Accept", "application/octet-stream")
        .call()
        .context("download failed")?;
    let total = if asset.size > 0 { asset.size } else { 0 };
    let mut reader = resp
        .body_mut()
        .with_config()
        .limit(512 * 1024 * 1024)
        .reader();

    let result = (|| -> Result<()> {
        let mut file = File::create(dest)?;
        let mut hasher = Sha256::new();
        let mut buf = vec![0u8; 64 * 1024];
        let mut read = 0u64;
        loop {
            let n = reader.read(&mut buf)?;
            if n == 0 {
                break;
            }
            file.write_all(&buf[..n])?;
            hasher.update(&buf[..n]);
            read += n as u64;
            progress(read, total.max(read));
        }
        file.flush()?;
        if total > 0 && read != total {
            bail!("incomplete file ({read} of {total} bytes)");
        }
        if read < 1024 {
            bail!("file too small to be an executable");
        }
        if let Some(want) = &expected_sha {
            let got: String = hasher
                .finalize()
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect();
            if &got != want {
                bail!("SHA-256 mismatch: the file was altered");
            }
        }
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(dest);
    }
    result
}

/// Met `new_exe` à la place de `target` (l'exécutable en cours d'exécution).
pub fn replace_exe(new_exe: &Path, target: &Path) -> Result<()> {
    let old = old_path(target);
    let _ = fs::remove_file(&old);
    fs::rename(target, &old)
        .context("cannot move the current executable (insufficient rights?)")?;
    if let Err(e) = fs::rename(new_exe, target) {
        // Remet l'ancien en place pour ne pas laisser l'application sans exécutable.
        let _ = fs::rename(&old, target);
        return Err(e).context("cannot install the new version");
    }
    Ok(())
}

pub fn new_path(target: &Path) -> PathBuf {
    target.with_extension("exe.new")
}

pub fn old_path(target: &Path) -> PathBuf {
    target.with_extension("exe.old")
}

/// Au démarrage : efface les restes d'une mise à jour précédente.
pub fn cleanup(target: &Path) {
    let _ = fs::remove_file(old_path(target));
    let _ = fs::remove_file(new_path(target));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions() {
        assert!(is_newer("v0.2.0", "0.1.9"));
        assert!(is_newer("1.0", "0.9.9"));
        assert!(!is_newer("0.1.0", "0.1.0"));
        assert!(!is_newer("v0.1.0-beta", "0.1.0"));
        assert!(is_newer("0.10.0", "0.9.0"));
    }

    #[test]
    fn msiexec_keeps_scope_and_folder() {
        let msi = Path::new(r"C:\Temp\Reliure-0.2.0.msi");
        let a = msiexec_args(msi, true, Path::new(r"C:\Program Files\Reliure\"));
        assert!(a.starts_with(r#"/i "C:\Temp\Reliure-0.2.0.msi" /passive ALLUSERS=1 "#));
        assert!(a.contains("WixAppFolder=WixPerMachineFolder"));
        assert!(a.ends_with(r#"APPLICATIONFOLDER="C:\Program Files\Reliure\""#));
        let u = msiexec_args(msi, false, Path::new(r"C:\Users\a b\AppData\Local\Programs\Reliure"));
        assert!(u.contains("ALLUSERS=2 MSIINSTALLPERUSER=1 WixAppFolder=WixPerUserFolder"));
        assert!(u.ends_with(r#"APPLICATIONFOLDER="C:\Users\a b\AppData\Local\Programs\Reliure\""#));
    }

    #[test]
    fn relaunch_script_quotes_paths() {
        let s = msi_relaunch_script(
            Path::new(r"C:\Temp\R.msi"),
            true,
            Path::new(r"C:\Program Files\Reliure"),
            Path::new(r"C:\Program Files\O'Brien\reliure.exe"),
            42,
        );
        assert!(s.starts_with("Wait-Process -Id 42 "));
        assert!(s.contains(r#"-ArgumentList '/i "C:\Temp\R.msi" /passive"#));
        assert!(s.ends_with(r"Start-Process -FilePath 'C:\Program Files\O''Brien\reliure.exe'"));
    }

    #[test]
    fn asset_depends_on_install_mode() {
        let gh: GhRelease = serde_json::from_str(
            r#"{"tag_name":"v9.0.0","assets":[
            {"name":"reliure.exe","browser_download_url":"https://x/reliure.exe","size":5},
            {"name":"Reliure-9.0.0.msi","browser_download_url":"https://x/Reliure-9.0.0.msi","size":7},
            {"name":"Reliure-9.0.0.msi.sha256","browser_download_url":"https://x/m.sha256","size":1}]}"#,
        )
        .unwrap();
        let rel = parse_release(gh, "https://api.github.com/y").unwrap();
        let msi_mode = InstallMode::Msi {
            per_machine: true,
            dir: PathBuf::from(r"C:\P"),
        };
        let (a, sum) = rel.asset_for(&msi_mode).unwrap();
        assert_eq!(a.name, "Reliure-9.0.0.msi");
        assert_eq!(sum, Some("https://x/m.sha256"));
        let (a, sum) = rel.asset_for(&InstallMode::Exe).unwrap();
        assert_eq!(a.name, "reliure.exe");
        assert_eq!(sum, None);
    }

    #[test]
    fn https_only_unless_local() {
        assert!(allowed("https://github.com/x", "https://api.github.com/y"));
        assert!(!allowed(
            "http://evil.example/x",
            "https://api.github.com/y"
        ));
        assert!(allowed("http://127.0.0.1:9/x", "http://127.0.0.1:9/feed"));
        assert!(!allowed("http://127.0.0.1:9/x", "https://api.github.com/y"));
    }
}
