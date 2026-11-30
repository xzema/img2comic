//! Une reliure en cours : plusieurs volumes convertis par des fils de travail,
//! avec pause, annulation et instantanés d'avancement pour l'interface.

use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use tao::event_loop::EventLoopProxy;

use img2comic::engine::{self, Control, Format, Outcome, VolumeInfo, VolumeReport};

use crate::UserEvent;
use crate::settings::Settings;

enum SlotState {
    Wait,
    Active,
    Finished(VolumeReport),
}

struct Slot {
    state: Mutex<SlotState>,
    done: AtomicUsize,
    current: Mutex<String>,
}

pub struct Run {
    pub fmt: Format,
    pub out_dir: PathBuf,
    pub vols: Vec<VolumeInfo>,
    pub ctl: Control,
    slots: Vec<Slot>,
    pages_done: AtomicUsize,
    written: AtomicU64,
    started: Instant,
    /// (durée totale passée en pause, début de la pause en cours)
    pause: Mutex<(Duration, Option<Instant>)>,
    workers: usize,
    workers_done: AtomicUsize,
}

impl Run {
    pub fn start(
        vols: Vec<VolumeInfo>,
        fmt: Format,
        out_dir: PathBuf,
        settings: Arc<RwLock<Settings>>,
        proxy: EventLoopProxy<UserEvent>,
    ) -> Arc<Run> {
        let workers = settings
            .read()
            .unwrap()
            .parallel
            .clamp(1, vols.len().max(1));
        let run = Arc::new(Run {
            fmt,
            out_dir,
            slots: vols
                .iter()
                .map(|_| Slot {
                    state: Mutex::new(SlotState::Wait),
                    done: AtomicUsize::new(0),
                    current: Mutex::new(String::new()),
                })
                .collect(),
            vols,
            ctl: Control::default(),
            pages_done: AtomicUsize::new(0),
            written: AtomicU64::new(0),
            started: Instant::now(),
            pause: Mutex::new((Duration::ZERO, None)),
            workers,
            workers_done: AtomicUsize::new(0),
        });

        let next = Arc::new(AtomicUsize::new(0));
        for _ in 0..workers {
            let run = run.clone();
            let next = next.clone();
            let settings = settings.clone();
            std::thread::spawn(move || {
                loop {
                    let i = next.fetch_add(1, Ordering::SeqCst);
                    if i >= run.vols.len() {
                        break;
                    }
                    run.convert_one(i, &settings);
                }
                run.workers_done.fetch_add(1, Ordering::SeqCst);
            });
        }

        let ticker = run.clone();
        std::thread::spawn(move || {
            loop {
                std::thread::sleep(Duration::from_millis(120));
                let finished = ticker.workers_done.load(Ordering::SeqCst) == ticker.workers;
                let _ = proxy.send_event(UserEvent::Progress(ticker.snapshot()));
                if finished {
                    let _ = proxy.send_event(UserEvent::RunFinished);
                    break;
                }
            }
        });

        run
    }

    fn convert_one(&self, i: usize, settings: &RwLock<Settings>) {
        let vol = &self.vols[i];
        let slot = &self.slots[i];
        if self.ctl.is_cancelled() {
            *slot.state.lock().unwrap() = SlotState::Finished(cancelled_report(vol));
            return;
        }
        // Les réglages sont lus au démarrage de chaque volume :
        // une modification s'applique aux volumes non encore reliés.
        let opts = settings.read().unwrap().convert_options();
        *slot.state.lock().unwrap() = SlotState::Active;
        let on_page = |p: &std::path::Path| {
            slot.done.fetch_add(1, Ordering::Relaxed);
            self.pages_done.fetch_add(1, Ordering::Relaxed);
            *slot.current.lock().unwrap() = engine::file_name(p);
        };
        let report =
            engine::convert_volume(vol, self.fmt, &opts, &self.out_dir, &self.ctl, &on_page);
        self.written.fetch_add(report.bytes, Ordering::Relaxed);
        *slot.state.lock().unwrap() = SlotState::Finished(report);
    }

    pub fn is_finished(&self) -> bool {
        self.workers_done.load(Ordering::SeqCst) == self.workers
    }

    pub fn set_paused(&self, paused: bool) {
        let mut p = self.pause.lock().unwrap();
        if paused && p.1.is_none() {
            p.1 = Some(Instant::now());
        } else if !paused && let Some(t) = p.1.take() {
            p.0 += t.elapsed();
        }
        self.ctl.paused.store(paused, Ordering::SeqCst);
    }

    pub fn cancel(&self) {
        self.ctl.cancelled.store(true, Ordering::SeqCst);
        self.set_paused(false);
    }

    fn active_secs(&self) -> f64 {
        let p = self.pause.lock().unwrap();
        let paused = p.0 + p.1.map(|t| t.elapsed()).unwrap_or_default();
        self.started.elapsed().saturating_sub(paused).as_secs_f64()
    }

    pub fn elapsed_secs(&self) -> f64 {
        self.started.elapsed().as_secs_f64()
    }

    pub fn snapshot(&self) -> Value {
        let pages_total: usize = self.vols.iter().map(|v| v.pages.len()).sum();
        let pages_done = self.pages_done.load(Ordering::Relaxed);
        let secs = self.active_secs();
        let rate = if secs > 0.5 {
            pages_done as f64 / secs
        } else {
            0.0
        };
        let remaining =
            (rate > 0.0).then(|| (pages_total - pages_done.min(pages_total)) as f64 / rate);

        let mut vols_done = 0;
        let mut current = Value::Null;
        let vols: Vec<Value> = self
            .slots
            .iter()
            .zip(&self.vols)
            .enumerate()
            .map(|(index, (slot, vol))| {
                let done = slot.done.load(Ordering::Relaxed);
                match &*slot.state.lock().unwrap() {
                    SlotState::Wait => json!({ "state": "wait", "done": 0 }),
                    SlotState::Active => {
                        if current.is_null() {
                            current = json!({
                                "index": index,
                                "vol": vol.name,
                                "page": done.min(vol.pages.len()),
                                "total": vol.pages.len(),
                                "file": *slot.current.lock().unwrap(),
                            });
                        }
                        json!({ "state": "active", "done": done })
                    }
                    SlotState::Finished(r) => {
                        let state = match r.outcome {
                            Outcome::Written if r.issues.is_empty() => "done",
                            Outcome::Written => "issues",
                            Outcome::Cancelled => "wait",
                            _ => "failed",
                        };
                        if matches!(r.outcome, Outcome::Written) {
                            vols_done += 1;
                        }
                        json!({ "state": state, "done": done, "bytes": r.bytes, "secs": r.secs })
                    }
                }
            })
            .collect();

        json!({
            "paused": self.ctl.paused.load(Ordering::Relaxed),
            "pagesDone": pages_done.min(pages_total),
            "pagesTotal": pages_total,
            "volsDone": vols_done,
            "written": self.written.load(Ordering::Relaxed),
            "rate": rate,
            "remaining": remaining,
            "current": current,
            "vols": vols,
        })
    }

    /// Rapports finaux, dans l'ordre des volumes.
    pub fn reports(&self) -> Vec<VolumeReport> {
        self.slots
            .iter()
            .zip(&self.vols)
            .map(|(slot, vol)| match &*slot.state.lock().unwrap() {
                SlotState::Finished(r) => r.clone(),
                _ => cancelled_report(vol),
            })
            .collect()
    }
}

fn cancelled_report(vol: &VolumeInfo) -> VolumeReport {
    VolumeReport {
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
        quality: 0,
        outcome: Outcome::Cancelled,
    }
}

/// Le rapport envoyé à l'écran « Terminé ».
pub fn report_json(
    vols: &[VolumeInfo],
    reports: &[VolumeReport],
    fmt: Format,
    out_dir: &std::path::Path,
    secs: f64,
    cancelled: bool,
) -> Value {
    let vols: Vec<Value> = reports
        .iter()
        .zip(vols)
        .map(|(r, vol)| {
            let (outcome, error) = match &r.outcome {
                Outcome::Written => ("written", String::new()),
                Outcome::Empty => ("empty", String::new()),
                Outcome::Abandoned => ("abandoned", String::new()),
                Outcome::Failed(e) => ("failed", e.clone()),
                Outcome::Cancelled => ("cancelled", String::new()),
            };
            json!({
                "key": vol.cover_key(),
                "title": r.name,
                "file": r.output.as_deref().map(engine::file_name).unwrap_or_default(),
                "pagesOk": r.pages_ok,
                "pagesTotal": r.pages_total,
                "bytes": r.bytes,
                "secs": r.secs,
                "copied": r.copied,
                "keptJxl": r.kept_jxl,
                "reencoded": r.reencoded,
                "reencFormats": r.reencoded_formats,
                "quality": r.quality,
                "outcome": outcome,
                "error": error,
                "issues": r.issues.iter().map(|i| json!({
                    "file": i.file,
                    "path": i.path.to_string_lossy(),
                    "why": i.why,
                })).collect::<Vec<_>>(),
            })
        })
        .collect();
    json!({
        "cancelled": cancelled,
        "secs": secs,
        "format": fmt.ext(),
        "outDir": out_dir.to_string_lossy(),
        "vols": vols,
    })
}
