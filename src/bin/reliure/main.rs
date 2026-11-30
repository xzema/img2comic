//! Reliure — application de bureau qui relie des dossiers d'images en CBZ ou PDF.
//!
//! La fenêtre est rendue par la WebView du système (WebView2 sous Windows) ;
//! toute la conversion se fait en Rust via la bibliothèque `img2comic`.

#![windows_subsystem = "windows"]

mod run;
mod settings;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use tao::dpi::LogicalSize;
use tao::event::{Event, WindowEvent};
use tao::event_loop::{ControlFlow, EventLoopBuilder, EventLoopProxy};
use tao::platform::windows::WindowExtWindows;
use tao::window::{Icon, Theme, Window, WindowBuilder};
use wry::{DragDropEvent, WebContext, WebView, WebViewBuilder, WebViewBuilderExtWindows};

use img2comic::engine::{self, Outcome, VolumeInfo, VolumeReport};
use img2comic::mark::{self, Style, Variant};
use img2comic::update::{self, InstallMode, Release};
use img2comic::{archive, image_proc};

use run::Run;
use settings::{Look, Settings};

const UI: &str = include_str!("ui.html");
const I18N_JS: &str = include_str!("i18n.js");
const INK: (u8, u8, u8, u8) = (11, 11, 13, 255);
const PAPER: (u8, u8, u8, u8) = (244, 241, 235, 255);

fn background(look: Look) -> (u8, u8, u8, u8) {
    match look {
        Look::Dark => INK,
        Look::Light => PAPER,
    }
}

/// Thème affiché : le choix de l'utilisateur, sinon celui de Windows.
fn resolve_look(window: &Window, settings: &Settings) -> Look {
    settings.forced_look().unwrap_or(match window.theme() {
        Theme::Light => Look::Light,
        _ => Look::Dark,
    })
}

/// Applique le thème à la fenêtre : barre de titre, fond et icônes.
fn apply_look(window: &Window, webview: Option<&WebView>, settings: &Settings) -> Look {
    window.set_theme(settings.forced_look().map(|l| match l {
        Look::Light => Theme::Light,
        Look::Dark => Theme::Dark,
    }));
    let look = resolve_look(window, settings);
    window.set_background_color(Some(background(look)));
    if let Some(w) = webview {
        let _ = w.set_background_color(background(look));
    }
    let (mark_style, tile_style) = match look {
        Look::Dark => (Style::ON_DARK, Style::APP_DARK),
        Look::Light => (Style::ON_LIGHT, Style::APP_LIGHT),
    };
    // Barre de titre : marque simplifiée (affichée sous 32 px) ;
    // barre des tâches : marque complète sur sa tuile.
    window.set_window_icon(icon(32, Variant::Simple, &mark_style));
    window.set_taskbar_icon(icon(64, Variant::Full, &tile_style));
    look
}

fn icon(size: u32, variant: Variant, style: &Style) -> Option<Icon> {
    Icon::from_rgba(mark::render(size, variant, style), size, size).ok()
}

pub enum UserEvent {
    Ipc(String),
    Drag(bool),
    Drop(Vec<PathBuf>),
    Scanned(u64, Vec<VolumeInfo>),
    Progress(Value),
    RunFinished,
    /// Résultat d'une recherche de mise à jour (`silent` : lancée au démarrage).
    UpdateChecked(Result<Release, String>, bool),
    UpdateProgress(u64, u64),
    /// Mise à jour prête : commande à lancer avant de quitter (nouvel exécutable, ou
    /// installeur MSI qui relance l'appli).
    UpdateInstalled(Result<std::process::Command, String>),
    /// Miniature de la première page d'un volume (clé, image en `data:` URL).
    Thumb(String, String),
}

/// Résultat de la dernière reliure, pour « Réessayer » et « Ouvrir ».
struct Last {
    out_dir: PathBuf,
    vols: Vec<VolumeInfo>,
    reports: Vec<VolumeReport>,
}

struct App {
    settings: Arc<RwLock<Settings>>,
    volumes: Vec<VolumeInfo>,
    scan_gen: u64,
    run: Option<Arc<Run>>,
    last: Option<Last>,
    proxy: EventLoopProxy<UserEvent>,
    /// Dernière version trouvée par la recherche de mise à jour.
    release: Option<Release>,
    /// Installée par le MSI (mise à jour par le nouveau MSI) ou exécutable autonome.
    install_mode: InstallMode,
    updating: bool,
    /// Demande de fermeture (redémarrage après une mise à jour).
    exit: bool,
    /// Miniatures déjà calculées, par `VolumeInfo::cover_key`.
    thumbs: Arc<Mutex<HashMap<String, String>>>,
    /// Génération de la liste dont les miniatures sont en cours de calcul.
    thumb_gen: Arc<AtomicU64>,
}

fn main() {
    image_proc::register_decoders();
    if let Ok(exe) = std::env::current_exe() {
        update::cleanup(&exe);
    }

    let event_loop = EventLoopBuilder::<UserEvent>::with_user_event().build();
    let proxy = event_loop.create_proxy();

    let install_mode = std::env::current_exe()
        .map(|exe| update::install_mode(&exe))
        .unwrap_or(InstallMode::Exe);
    let mut settings = Settings::load();
    // Appli installée par le MSI : les CBZ / PDF vont par défaut dans Documents\Reliure.
    if install_mode != InstallMode::Exe {
        settings.default_output = settings::installed_output_dir();
    }
    let window = WindowBuilder::new()
        .with_title("Reliure")
        .with_inner_size(LogicalSize::new(1180.0, 760.0))
        .with_min_inner_size(LogicalSize::new(640.0, 520.0))
        .with_visible(false)
        .build(&event_loop)
        .expect("création de la fenêtre impossible");
    let look = apply_look(&window, None, &settings);

    let mut web_context = WebContext::new(settings::data_dir().map(|d| d.join("WebView2")));
    let ipc_proxy = proxy.clone();
    let drop_proxy = proxy.clone();
    let webview = WebViewBuilder::new_with_web_context(&mut web_context)
        .with_html(UI.replace("/*__I18N__*/", I18N_JS))
        // Le thème est connu avant le premier rendu : pas de flash de la mauvaise couleur.
        .with_initialization_script(format!("window.__RELIURE_LOOK='{}';", look.as_str()))
        .with_background_color(background(look))
        .with_devtools(cfg!(debug_assertions))
        .with_browser_accelerator_keys(false)
        .with_default_context_menus(false)
        .with_theme(wry::Theme::Auto)
        .with_ipc_handler(move |req| {
            let _ = ipc_proxy.send_event(UserEvent::Ipc(req.body().clone()));
        })
        .with_drag_drop_handler(move |e| {
            match e {
                DragDropEvent::Enter { .. } => {
                    let _ = drop_proxy.send_event(UserEvent::Drag(true));
                }
                DragDropEvent::Leave => {
                    let _ = drop_proxy.send_event(UserEvent::Drag(false));
                }
                DragDropEvent::Drop { paths, .. } => {
                    let _ = drop_proxy.send_event(UserEvent::Drag(false));
                    let _ = drop_proxy.send_event(UserEvent::Drop(paths));
                }
                _ => {}
            }
            true
        })
        .build(&window)
        .expect("création de la WebView impossible (WebView2 est-il installé ?)");
    window.set_visible(true);

    let mut app = App {
        settings: Arc::new(RwLock::new(settings)),
        volumes: Vec::new(),
        scan_gen: 0,
        run: None,
        last: None,
        proxy,
        release: None,
        install_mode,
        updating: false,
        exit: false,
        thumbs: Arc::new(Mutex::new(HashMap::new())),
        thumb_gen: Arc::new(AtomicU64::new(0)),
    };

    event_loop.run(move |event, _, control_flow| {
        *control_flow = ControlFlow::Wait;
        // Garde le contexte WebView2 vivant aussi longtemps que la boucle.
        let _ = &web_context;
        match event {
            Event::UserEvent(e) => {
                app.on_event(e, &window, &webview);
                if app.exit {
                    app.shutdown();
                    *control_flow = ControlFlow::Exit;
                }
            }
            Event::WindowEvent {
                event: WindowEvent::CloseRequested,
                ..
            } => {
                app.shutdown();
                *control_flow = ControlFlow::Exit;
            }
            // Thème de Windows modifié : suivi si le réglage est « Système ».
            Event::WindowEvent {
                event: WindowEvent::ThemeChanged(_),
                ..
            } => app.apply_theme(&window, &webview),
            _ => {}
        }
    });
}

fn send(webview: &WebView, msg: Value) {
    let _ = webview.evaluate_script(&format!("window.app&&window.app.recv({msg})"));
}

fn path_label(p: &Path) -> Value {
    json!({
        "parent": p.parent().and_then(|x| x.file_name()).map(|x| x.to_string_lossy()).unwrap_or_default(),
        "name": engine::file_name(p),
        "full": p.to_string_lossy(),
    })
}

impl App {
    fn on_event(&mut self, e: UserEvent, window: &Window, webview: &WebView) {
        match e {
            UserEvent::Ipc(body) => {
                if let Ok(msg) = serde_json::from_str::<Value>(&body) {
                    self.on_ipc(&msg, window, webview);
                }
            }
            UserEvent::Drag(over) => {
                if self.run.is_none() {
                    send(webview, json!({ "type": "drag", "over": over }));
                }
            }
            UserEvent::Drop(paths) => {
                if self.run.is_some() {
                    return;
                }
                let mut roots: Vec<PathBuf> = Vec::new();
                for p in paths {
                    let dir = if p.is_dir() || archive::is_archive(&p) {
                        Some(p)
                    } else {
                        p.parent().map(Path::to_path_buf)
                    };
                    if let Some(d) = dir.filter(|d| !roots.contains(d)) {
                        roots.push(d);
                    }
                }
                if !roots.is_empty() {
                    self.set_sources(roots, webview);
                }
            }
            UserEvent::Scanned(generation, vols) => {
                if generation == self.scan_gen {
                    self.spawn_thumbs(vols.clone(), generation);
                    self.volumes = vols;
                    send(
                        webview,
                        json!({ "type": "volumes", "volumes": self.volumes_json() }),
                    );
                    self.send_settings(webview);
                }
            }
            UserEvent::Progress(snap) => {
                if self.run.is_some() {
                    send(webview, json!({ "type": "progress", "snap": snap }));
                }
            }
            UserEvent::RunFinished => {
                let Some(run) = self.run.take() else { return };
                let cancelled = run.ctl.is_cancelled();
                let reports = run.reports();
                let secs = run.elapsed_secs();
                let report =
                    run::report_json(&run.vols, &reports, run.fmt, &run.out_dir, secs, cancelled);
                send(webview, json!({ "type": "finished", "report": report }));
                self.last = Some(Last {
                    out_dir: run.out_dir.clone(),
                    vols: run.vols.clone(),
                    reports,
                });
            }
            UserEvent::UpdateChecked(result, silent) => match result {
                Ok(rel) if rel.is_newer() => {
                    let installable = rel.installable(&self.install_mode);
                    let state = if installable { "available" } else { "noasset" };
                    let msg = json!({
                        "type": "update",
                        "notify": silent && installable,
                        "update": { "state": state, "version": rel.version, "page": rel.page },
                    });
                    self.release = Some(rel);
                    send(webview, msg);
                }
                Ok(_) => {
                    let state = if silent { "idle" } else { "uptodate" };
                    send(
                        webview,
                        json!({ "type": "update", "update": { "state": state } }),
                    );
                }
                Err(e) => {
                    // Au démarrage, un échec réseau ne mérite pas de message.
                    let update = if silent {
                        json!({ "state": "idle" })
                    } else {
                        json!({ "state": "error", "err": e })
                    };
                    send(webview, json!({ "type": "update", "update": update }));
                }
            },
            UserEvent::Thumb(key, src) => {
                send(webview, json!({ "type": "thumb", "key": key, "src": src }));
            }
            UserEvent::UpdateProgress(read, total) => {
                let pct = (read * 100).checked_div(total).unwrap_or(0);
                send(
                    webview,
                    json!({ "type": "update", "update": { "state": "downloading", "pct": pct } }),
                );
            }
            UserEvent::UpdateInstalled(result) => {
                self.updating = false;
                match result {
                    Ok(mut cmd) => {
                        send(
                            webview,
                            json!({ "type": "update", "update": { "state": "installing" } }),
                        );
                        match cmd.spawn() {
                            Ok(_) => self.exit = true,
                            Err(e) => send(
                                webview,
                                json!({ "type": "update", "update": { "state": "error", "err": e.to_string() } }),
                            ),
                        }
                    }
                    Err(e) => send(
                        webview,
                        json!({ "type": "update", "update": { "state": "error", "err": e } }),
                    ),
                }
            }
        }
    }

    fn on_ipc(&mut self, msg: &Value, window: &Window, webview: &WebView) {
        let cmd = msg["cmd"].as_str().unwrap_or_default();
        match cmd {
            "ready" => {
                let has_source = {
                    let s = self.settings.read().unwrap();
                    !s.sources.is_empty() && s.sources.iter().any(|p| p.exists())
                };
                self.send_init(window, webview, has_source);
                if has_source {
                    self.rescan(webview);
                }
                if self.settings.read().unwrap().check_updates {
                    self.check_update(true);
                }
            }
            "checkUpdate" => {
                if update::feed_url().is_none() {
                    send(
                        webview,
                        json!({ "type": "update", "update": { "state": "unconfigured" } }),
                    );
                } else {
                    send(
                        webview,
                        json!({ "type": "update", "update": { "state": "checking" } }),
                    );
                    self.check_update(false);
                }
            }
            "installUpdate" => {
                if self.run.is_some() || self.updating {
                    return;
                }
                let (Some(rel), Ok(exe)) = (self.release.clone(), std::env::current_exe()) else {
                    return;
                };
                self.updating = true;
                let proxy = self.proxy.clone();
                let mode = self.install_mode.clone();
                std::thread::spawn(move || {
                    let last = std::sync::atomic::AtomicU64::new(u64::MAX);
                    let progress = |read: u64, total: u64| {
                        // Un message par point de pourcentage suffit.
                        let pct = (read * 100).checked_div(total).unwrap_or(0);
                        if last.swap(pct, std::sync::atomic::Ordering::Relaxed) != pct {
                            let _ = proxy.send_event(UserEvent::UpdateProgress(read, total));
                        }
                    };
                    let result = match &mode {
                        InstallMode::Exe => {
                            let new = update::new_path(&exe);
                            update::download(&rel, &new, &progress)
                                .and_then(|()| update::replace_exe(&new, &exe))
                                .map(|()| std::process::Command::new(&exe))
                        }
                        InstallMode::Msi { per_machine, dir } => {
                            install_msi(&rel, &mode, *per_machine, dir, &exe, &progress)
                        }
                    }
                    .map_err(|e| format!("{e:#}"));
                    let _ = proxy.send_event(UserEvent::UpdateInstalled(result));
                });
            }
            "openNotes" => {
                if let Some(page) = self.release.as_ref().and_then(|r| r.page.clone())
                    && page.starts_with("https://")
                {
                    let _ = std::process::Command::new("explorer").arg(page).spawn();
                }
            }
            "resetAll" => {
                if self.run.is_some() {
                    return;
                }
                self.scan_gen += 1;
                self.volumes.clear();
                self.last = None;
                self.update(|s| {
                    let default_output = s.default_output.take();
                    *s = Settings::default();
                    s.default_output = default_output;
                });
                self.apply_theme(window, webview);
                self.send_init(window, webview, false);
                toast_key(webview, "toast.resetDone", json!({}));
            }
            "pickSource" => {
                let start_dir = self.settings.read().unwrap().sources.first().cloned();
                let mut dlg = rfd::FileDialog::new()
                    .set_title(msg["title"].as_str().unwrap_or("Reliure"))
                    .set_parent(window);
                if let Some(d) = start_dir.as_deref().and_then(Path::parent) {
                    dlg = dlg.set_directory(d);
                }
                if let Some(dirs) = dlg.pick_folders()
                    && !dirs.is_empty()
                {
                    self.set_sources(dirs, webview);
                }
            }
            "pickArchives" => {
                let start_dir = self.settings.read().unwrap().sources.first().cloned();
                let mut dlg = rfd::FileDialog::new()
                    .set_title(msg["title"].as_str().unwrap_or("Reliure"))
                    .add_filter(
                        msg["filter"].as_str().unwrap_or("ZIP, CBZ, RAR, CBR"),
                        &["zip", "cbz", "rar", "cbr"],
                    )
                    .set_parent(window);
                if let Some(d) = start_dir.as_deref().and_then(Path::parent) {
                    dlg = dlg.set_directory(d);
                }
                if let Some(files) = dlg.pick_files()
                    && !files.is_empty()
                {
                    self.set_sources(files, webview);
                }
            }
            "pickOutput" => {
                let current = self.settings.read().unwrap().output_dir();
                let mut dlg = rfd::FileDialog::new()
                    .set_title(msg["title"].as_str().unwrap_or("Reliure"))
                    .set_parent(window);
                if let Some(d) = current.as_deref() {
                    dlg = dlg.set_directory(if d.is_dir() {
                        d
                    } else {
                        d.parent().unwrap_or(d)
                    });
                }
                if let Some(dir) = dlg.pick_folder() {
                    self.update(|s| s.output = Some(dir));
                    send(
                        webview,
                        json!({ "type": "paths", "paths": self.paths_json() }),
                    );
                }
            }
            "resetOutput" => {
                self.update(|s| s.output = None);
                send(
                    webview,
                    json!({ "type": "paths", "paths": self.paths_json() }),
                );
            }
            "setFormat" => {
                let f = if msg["format"] == "pdf" { "pdf" } else { "cbz" };
                self.update(|s| s.format = f.into());
                send(
                    webview,
                    json!({ "type": "paths", "paths": self.paths_json() }),
                );
                self.send_settings(webview);
            }
            "settings" => {
                self.update(|s| s.apply_patch(&msg["patch"]));
                self.send_settings(webview);
                if msg["patch"].get("theme").is_some() {
                    self.apply_theme(window, webview);
                }
            }
            "resetSettings" => {
                self.update(Settings::reset_options);
                self.send_settings(webview);
            }
            "start" => {
                if self.run.is_some() {
                    return;
                }
                let ids: Vec<usize> = msg["ids"]
                    .as_array()
                    .map(|a| {
                        a.iter()
                            .filter_map(|v| v.as_u64())
                            .map(|v| v as usize)
                            .collect()
                    })
                    .unwrap_or_default();
                let vols: Vec<VolumeInfo> = ids
                    .into_iter()
                    .filter_map(|i| self.volumes.get(i).cloned())
                    .collect();
                self.start(vols, webview);
            }
            "retry" => {
                if self.run.is_some() {
                    return;
                }
                let Some(last) = &self.last else { return };
                // Réexamen avec les mêmes règles (sous-dossiers regroupés ou non).
                let vols: Vec<VolumeInfo> = last
                    .vols
                    .iter()
                    .zip(&last.reports)
                    .filter(|(_, r)| {
                        !r.issues.is_empty()
                            || !matches!(r.outcome, Outcome::Written | Outcome::Cancelled)
                    })
                    .filter_map(|(v, _)| engine::rescan(v))
                    .collect();
                self.start(vols, webview);
            }
            "pause" => {
                if let Some(r) = &self.run {
                    r.set_paused(true);
                    send(webview, json!({ "type": "progress", "snap": r.snapshot() }));
                }
            }
            "resume" => {
                if let Some(r) = &self.run {
                    r.set_paused(false);
                    send(webview, json!({ "type": "progress", "snap": r.snapshot() }));
                }
            }
            "cancel" => {
                if let Some(r) = &self.run {
                    r.cancel();
                }
            }
            "openOutput" => {
                let dir = match &self.last {
                    Some(l) => Some(l.out_dir.clone()),
                    None => self.settings.read().unwrap().output_dir(),
                };
                match dir {
                    Some(d) if d.is_dir() => open_folder(&d),
                    _ => toast_key(webview, "toast.noOutput", json!({})),
                }
            }
            "locate" => {
                if let Some(p) = msg["path"].as_str() {
                    let p = PathBuf::from(p);
                    if p.exists() {
                        reveal(&p);
                    } else {
                        toast_key(webview, "toast.missing", json!({}));
                    }
                }
            }
            "exportLog" => {
                // Le texte est composé par l'interface, dans sa langue.
                let text = msg["text"].as_str().unwrap_or_default();
                let mut dlg = rfd::FileDialog::new()
                    .set_title(msg["title"].as_str().unwrap_or("Reliure"))
                    .set_parent(window)
                    .set_file_name(msg["fileName"].as_str().unwrap_or("Reliure.txt"))
                    .add_filter(msg["filter"].as_str().unwrap_or("Text"), &["txt"]);
                if let Some(last) = &self.last {
                    dlg = dlg.set_directory(&last.out_dir);
                }
                if let Some(path) = dlg.save_file() {
                    // BOM : le Bloc-notes reconnaît l'UTF-8 (japonais, coréen, chinois…).
                    match std::fs::write(&path, format!("\u{feff}{text}")) {
                        Ok(()) => toast_key(webview, "toast.logOk", json!({})),
                        Err(e) => {
                            toast_key(webview, "toast.logFail", json!({ "err": e.to_string() }))
                        }
                    }
                }
            }
            "newQueue" => {
                self.scan_gen += 1;
                self.volumes.clear();
                self.update(|s| s.sources.clear());
            }
            _ => {}
        }
    }

    fn update(&self, f: impl FnOnce(&mut Settings)) {
        let mut s = self.settings.write().unwrap();
        f(&mut s);
        s.save();
    }

    fn set_sources(&mut self, dirs: Vec<PathBuf>, webview: &WebView) {
        self.update(|s| s.sources = dirs);
        send(
            webview,
            json!({ "type": "paths", "paths": self.paths_json() }),
        );
        self.rescan(webview);
    }

    fn rescan(&mut self, webview: &WebView) {
        self.scan_gen += 1;
        let generation = self.scan_gen;
        let roots = self.settings.read().unwrap().sources.clone();
        let proxy = self.proxy.clone();
        send(webview, json!({ "type": "scanning" }));
        std::thread::spawn(move || {
            let vols = engine::scan_roots(&roots);
            let _ = proxy.send_event(UserEvent::Scanned(generation, vols));
        });
    }

    fn start(&mut self, vols: Vec<VolumeInfo>, webview: &WebView) {
        if vols.is_empty() {
            toast_key(webview, "toast.noVolumes", json!({}));
            return;
        }
        let (fmt, out_dir) = {
            let s = self.settings.read().unwrap();
            (s.fmt(), s.output_dir())
        };
        let Some(out_dir) = out_dir else {
            toast_key(webview, "toast.pickOutputFirst", json!({}));
            return;
        };
        if let Err(e) = std::fs::create_dir_all(&out_dir) {
            toast_key(
                webview,
                "toast.mkdirFail",
                json!({ "path": out_dir.to_string_lossy(), "err": e.to_string() }),
            );
            return;
        }
        let list: Vec<Value> = vols
            .iter()
            .map(|v| json!({ "title": v.name, "pages": v.pages.len(), "key": v.cover_key() }))
            .collect();
        send(webview, json!({ "type": "runStarted", "vols": list }));
        // Miniatures des volumes relancés (déjà en cache le plus souvent).
        self.spawn_thumbs(vols.clone(), self.scan_gen);
        self.run = Some(Run::start(
            vols,
            fmt,
            out_dir,
            self.settings.clone(),
            self.proxy.clone(),
        ));
    }

    /// À la fermeture : annule et laisse quelques secondes aux fils pour
    /// effacer leurs fichiers partiels.
    fn shutdown(&mut self) {
        if let Some(run) = &self.run {
            run.cancel();
            let t = Instant::now();
            while !run.is_finished() && t.elapsed() < Duration::from_secs(5) {
                std::thread::sleep(Duration::from_millis(30));
            }
        }
    }

    /// État initial de l'interface (au chargement et après une réinitialisation complète).
    fn send_init(&self, window: &Window, webview: &WebView, has_source: bool) {
        let configured = update::feed_url().is_some();
        let state = match &self.release {
            Some(r) if r.installable(&self.install_mode) => "available",
            Some(_) => "noasset",
            None if configured => "idle",
            None => "unconfigured",
        };
        send(
            webview,
            json!({
                "type": "init",
                "settings": self.settings_json(),
                "look": resolve_look(window, &self.settings.read().unwrap()).as_str(),
                "cores": std::thread::available_parallelism().map(|n| n.get()).unwrap_or(1),
                "preview": self.preview(),
                "paths": self.paths_json(),
                "hasSource": has_source,
                "update": {
                    "state": state,
                    "configured": configured,
                    "current": update::CURRENT_VERSION,
                    "version": self.release.as_ref().map(|r| r.version.clone()),
                    "page": self.release.as_ref().and_then(|r| r.page.clone()),
                },
            }),
        );
    }

    /// Calcule en arrière-plan la miniature de la première page de chaque volume,
    /// une à la fois pour ne pas ralentir une reliure, et l'envoie dès qu'elle est prête.
    fn spawn_thumbs(&self, vols: Vec<VolumeInfo>, generation: u64) {
        self.thumb_gen.store(generation, Ordering::SeqCst);
        let (current, cache, proxy) = (
            self.thumb_gen.clone(),
            self.thumbs.clone(),
            self.proxy.clone(),
        );
        std::thread::spawn(move || {
            use base64::Engine;
            for vol in vols {
                if current.load(Ordering::SeqCst) != generation {
                    return; // liste remplacée entre-temps
                }
                let key = vol.cover_key();
                let cached = cache.lock().unwrap().get(&key).cloned();
                let src = match cached {
                    Some(src) => src,
                    None => {
                        let Some(jpeg) = engine::cover(&vol, 240, 340) else {
                            continue;
                        };
                        let src = format!(
                            "data:image/jpeg;base64,{}",
                            base64::engine::general_purpose::STANDARD.encode(jpeg)
                        );
                        cache.lock().unwrap().insert(key.clone(), src.clone());
                        src
                    }
                };
                let _ = proxy.send_event(UserEvent::Thumb(key, src));
            }
        });
    }

    /// Recherche une nouvelle version en arrière-plan.
    fn check_update(&self, silent: bool) {
        let Some(feed) = update::feed_url() else {
            return;
        };
        let proxy = self.proxy.clone();
        std::thread::spawn(move || {
            let result = update::check(&feed).map_err(|e| format!("{e:#}"));
            let _ = proxy.send_event(UserEvent::UpdateChecked(result, silent));
        });
    }

    fn settings_json(&self) -> Value {
        serde_json::to_value(&*self.settings.read().unwrap()).unwrap_or(Value::Null)
    }

    /// Réapplique le thème (choix de l'utilisateur ou changement de Windows) et prévient l'interface.
    fn apply_theme(&self, window: &Window, webview: &WebView) {
        let look = apply_look(window, Some(webview), &self.settings.read().unwrap());
        send(webview, json!({ "type": "look", "look": look.as_str() }));
    }

    fn send_settings(&self, webview: &WebView) {
        send(
            webview,
            json!({ "type": "settings", "settings": self.settings_json(), "preview": self.preview() }),
        );
    }

    fn preview(&self) -> String {
        let s = self.settings.read().unwrap();
        let (name, pages) = self
            .volumes
            .first()
            .map(|v| (v.name.as_str(), v.pages.len()))
            .unwrap_or(("Vagabond — Tome 01", 214));
        engine::render_template(&s.template, name, pages, s.fmt())
    }

    fn paths_json(&self) -> Value {
        let s = self.settings.read().unwrap();
        let source = match s.sources.as_slice() {
            [] => Value::Null,
            [one] => path_label(one),
            many => json!({
                "parent": "",
                "name": format!("{} dossiers", many.len()),
                "full": many.iter().map(|p| p.to_string_lossy().into_owned()).collect::<Vec<_>>().join(" ; "),
            }),
        };
        let output = s
            .output_dir()
            .map(|p| path_label(&p))
            .unwrap_or(Value::Null);
        let output_default = s
            .default_output
            .as_deref()
            .map(path_label)
            .unwrap_or(Value::Null);
        json!({
            "source": source,
            "output": output,
            "outputCustom": s.output.is_some(),
            "outputDefault": output_default,
        })
    }

    fn volumes_json(&self) -> Value {
        Value::Array(
            self.volumes
                .iter()
                .map(|v| {
                    json!({
                        "title": v.name,
                        "pages": v.pages.len(),
                        "formats": v.formats,
                        "bytes": v.bytes,
                        "parts": v.parts,
                        "key": v.cover_key(),
                        "archive": v.archive.map(|k| k.label()),
                        "suspects": v.suspects.iter().map(|s| json!({ "file": s.file, "why": s.why })).collect::<Vec<_>>(),
                    })
                })
                .collect(),
        )
    }
}

/// Message éphémère, traduit par l'interface (`key` dans `i18n.js`).
fn toast_key(webview: &WebView, key: &str, vars: Value) {
    send(
        webview,
        json!({ "type": "toast", "key": key, "vars": vars }),
    );
}

/// Télécharge le MSI de `rel` dans le dossier temporaire et prépare la commande qui
/// l'installera dans la même portée après la fermeture de Reliure, puis relancera l'appli.
fn install_msi(
    rel: &Release,
    mode: &InstallMode,
    per_machine: bool,
    dir: &Path,
    exe: &Path,
    progress: &dyn Fn(u64, u64),
) -> anyhow::Result<std::process::Command> {
    let (asset, checksum) = rel
        .asset_for(mode)
        .ok_or_else(|| anyhow::anyhow!("this release has no installer"))?;
    // Nom réduit à des caractères sûrs : il finit dans une ligne de commande.
    let name: String = asset
        .name
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || ".-_".contains(c) { c } else { '_' })
        .collect();
    let msi = std::env::temp_dir().join(name);
    update::download_asset(asset, checksum, &msi, progress)?;
    #[cfg(windows)]
    return Ok(update::msi_relaunch_command(&msi, per_machine, dir, exe));
    #[cfg(not(windows))]
    {
        let _ = (per_machine, dir, exe);
        anyhow::bail!("MSI updates are only available on Windows")
    }
}

/// Ouvre un dossier dans l'explorateur.
fn open_folder(dir: &Path) {
    #[cfg(windows)]
    let _ = std::process::Command::new("explorer").arg(dir).spawn();
    #[cfg(target_os = "macos")]
    let _ = std::process::Command::new("open").arg(dir).spawn();
    #[cfg(all(unix, not(target_os = "macos")))]
    let _ = std::process::Command::new("xdg-open").arg(dir).spawn();
}

/// Ouvre l'explorateur en sélectionnant le fichier.
fn reveal(path: &Path) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        let _ = std::process::Command::new("explorer")
            .raw_arg(format!("/select,\"{}\"", path.display()))
            .spawn();
    }
    #[cfg(not(windows))]
    open_folder(path.parent().unwrap_or(path));
}
