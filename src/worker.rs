//! Background worker thread: all archive parsing, decoding and exporting happens here so the
//! UI never blocks. Communication is through crossbeam channels.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Instant;

use crossbeam_channel::{Receiver, Sender};
use eframe::egui;

use rpf2glb::crypto::{Decryptor, GtaKeys, NoDecryptor};
use rpf2glb::glb::{write_glb, ExportOptions};
use rpf2glb::optimize::optimize_scene;
use rpf2glb::rpf::RpfFileSystem;
use rpf2glb::scene::Scene;
use rpf2glb::scene::AssetKind;
use rpf2glb::vehicle::{detect_vehicles, load_vehicle, load_vehicle_full, Extras, LoadOptions, VehicleEntry};

pub enum Command {
    OpenArchive(PathBuf),
    /// Open a standalone `.glb` / `.gltf` model for viewing (and re-export).
    OpenModel(PathBuf),
    LoadKeys(PathBuf),
    LoadVehicle { index: usize, opts: LoadOptions, mods: Vec<String>, extras: Extras },
    Export { path: PathBuf, scene: Arc<Scene>, visible: Vec<bool>, opts: ExportOptions },
    BatchExport { folder: PathBuf, load: LoadOptions, export: ExportOptions },
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Level {
    Info,
    Warn,
    Error,
    Ok,
}

pub struct FileInfo {
    pub path: String,
    pub size: u64,
    pub is_resource: bool,
}

pub struct ArchiveSummary {
    pub name: String,
    /// Archive file on disk (used to discover loose add-on files next to it).
    pub path: PathBuf,
    pub files: Vec<FileInfo>,
    pub archives: Vec<(String, String)>,
    pub vehicles: Vec<VehicleEntry>,
}

pub enum Event {
    Log(Level, String),
    Busy(Option<String>),
    ArchiveOpened(ArchiveSummary),
    KeysLoaded(String),
    VehicleLoaded { index: usize, scene: Arc<Scene> },
    ModelLoaded(Arc<Scene>),
    BatchProgress { done: usize, total: usize },
}

pub struct Worker {
    pub tx: Sender<Command>,
    pub rx: Receiver<Event>,
    pub cancel: Arc<AtomicBool>,
}

impl Worker {
    pub fn spawn(ctx: egui::Context) -> Self {
        let (cmd_tx, cmd_rx) = crossbeam_channel::unbounded::<Command>();
        let (ev_tx, ev_rx) = crossbeam_channel::unbounded::<Event>();
        let cancel = Arc::new(AtomicBool::new(false));
        let cancel2 = cancel.clone();
        std::thread::Builder::new()
            .name("rpf2glb-worker".into())
            .spawn(move || {
                let mut state = WorkerState { fs: None, vehicles: Vec::new(), decryptor: Arc::new(NoDecryptor), last_archive: None };
                let send = |e: Event| {
                    let _ = ev_tx.send(e);
                    ctx.request_repaint();
                };
                for cmd in cmd_rx {
                    // A panic inside a parser must never take the UI down with it.
                    let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| state.handle(cmd, &send, &cancel2)));
                    if let Err(p) = res {
                        let msg = p.downcast_ref::<String>().cloned().or_else(|| p.downcast_ref::<&str>().map(|s| s.to_string())).unwrap_or_default();
                        send(Event::Log(Level::Error, format!("internal error (recovered): {msg}")));
                    }
                    send(Event::Busy(None));
                }
            })
            .expect("spawn worker thread");
        Self { tx: cmd_tx, rx: ev_rx, cancel }
    }

    pub fn send(&self, cmd: Command) {
        self.cancel.store(false, Ordering::Relaxed);
        let _ = self.tx.send(cmd);
    }
}

/// Write a `.glb`, running the meshoptimizer pass first for optimized (web) exports.
fn export_with(path: &std::path::Path, scene: &Scene, visible: Option<&[bool]>, opts: &ExportOptions, send: &dyn Fn(Event)) -> rpf2glb::Result<usize> {
    let Some(web) = opts.web else { return write_glb(path, scene, visible, opts) };
    // Optimize only what is exported, so the report matches the file.
    let mut filtered = scene.clone();
    if let Some(v) = visible {
        let mut i = 0;
        filtered.parts.retain(|_| {
            let keep = v.get(i).copied().unwrap_or(true);
            i += 1;
            keep
        });
    }
    let t = Instant::now();
    let (optimized, report) = optimize_scene(&filtered, web.detail);
    send(Event::Log(Level::Info, format!("{}: optimized ({}) {} in {:.0} ms", scene.name, web.detail.label(), report.summary(), t.elapsed().as_secs_f64() * 1000.0)));
    write_glb(path, &optimized, None, opts)
}

struct WorkerState {
    fs: Option<RpfFileSystem>,
    vehicles: Vec<VehicleEntry>,
    decryptor: Arc<dyn Decryptor>,
    last_archive: Option<PathBuf>,
}

impl WorkerState {
    fn handle(&mut self, cmd: Command, send: &dyn Fn(Event), cancel: &AtomicBool) {
        match cmd {
            Command::OpenArchive(path) => self.open(path, send),
            Command::OpenModel(path) => {
                let label = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                send(Event::Busy(Some(format!("Loading {label}…"))));
                let t = Instant::now();
                match rpf2glb::import::read_gltf(&path) {
                    Ok(scene) => {
                        for line in &scene.log {
                            let lvl = if line.starts_with("warn") { Level::Warn } else { Level::Info };
                            send(Event::Log(lvl, line.clone()));
                        }
                        send(Event::Log(Level::Ok, format!("{label} loaded in {:.0} ms", t.elapsed().as_secs_f64() * 1000.0)));
                        send(Event::ModelLoaded(Arc::new(scene)));
                    }
                    Err(e) => send(Event::Log(Level::Error, format!("could not open {label}: {e}"))),
                }
            }
            Command::LoadKeys(dir) => match GtaKeys::load_dir(&dir) {
                Ok(k) => {
                    let d = k.describe();
                    self.decryptor = Arc::new(k);
                    send(Event::Log(Level::Ok, format!("loaded {d}")));
                    send(Event::KeysLoaded(d));
                    if let Some(p) = self.last_archive.clone() {
                        send(Event::Log(Level::Info, "re-opening archive with keys".into()));
                        self.open(p, send);
                    }
                }
                Err(e) => send(Event::Log(Level::Error, format!("keys: {e}"))),
            },
            Command::LoadVehicle { index, opts, mods, extras } => {
                let (Some(fs), Some(v)) = (&self.fs, self.vehicles.get(index)) else { return };
                send(Event::Busy(Some(format!("Loading {}…", v.name))));
                let t = Instant::now();
                match load_vehicle_full(fs, v, &opts, &mods, &extras) {
                    Ok(scene) => {
                        for line in &scene.log {
                            let lvl = if line.starts_with("error") {
                                Level::Error
                            } else if line.starts_with("warn") || line.starts_with("missing") {
                                Level::Warn
                            } else {
                                Level::Info
                            };
                            send(Event::Log(lvl, line.clone()));
                        }
                        send(Event::Log(Level::Ok, format!("{} loaded in {:.0} ms", v.name, t.elapsed().as_secs_f64() * 1000.0)));
                        send(Event::VehicleLoaded { index, scene: Arc::new(scene) });
                    }
                    Err(e) => send(Event::Log(Level::Error, format!("{}: {e}", v.name))),
                }
            }
            Command::Export { path, scene, visible, opts } => {
                let label = if opts.web.is_some() { "Optimizing" } else { "Exporting" };
                send(Event::Busy(Some(format!("{label} {}…", scene.name))));
                match export_with(&path, &scene, Some(&visible), &opts, send) {
                    Ok(n) => send(Event::Log(Level::Ok, format!("exported {} ({:.1} MB)", path.display(), n as f64 / 1e6))),
                    Err(e) => send(Event::Log(Level::Error, format!("export failed: {e}"))),
                }
            }
            Command::BatchExport { folder, load, export } => {
                let Some(fs) = &self.fs else { return };
                let total = self.vehicles.len();
                let (mut ok, mut failed) = (0, 0);
                for (i, v) in self.vehicles.iter().enumerate() {
                    if cancel.load(Ordering::Relaxed) {
                        send(Event::Log(Level::Warn, format!("batch export cancelled after {i} of {total}")));
                        break;
                    }
                    send(Event::Busy(Some(format!("Batch export {}/{}: {}", i + 1, total, v.name))));
                    send(Event::BatchProgress { done: i, total });
                    let out = folder.join(format!("{}.glb", v.name));
                    match load_vehicle(fs, v, &load).and_then(|s| export_with(&out, &s, None, &export, send)) {
                        Ok(n) => {
                            ok += 1;
                            send(Event::Log(Level::Ok, format!("{} -> {} ({:.1} MB)", v.name, out.display(), n as f64 / 1e6)));
                        }
                        Err(e) => {
                            failed += 1;
                            send(Event::Log(Level::Error, format!("{}: {e}", v.name)));
                        }
                    }
                }
                send(Event::BatchProgress { done: total, total });
                send(Event::Log(if failed == 0 { Level::Ok } else { Level::Warn }, format!("batch export finished: {ok} ok, {failed} failed")));
            }
        }
    }

    fn open(&mut self, path: PathBuf, send: &dyn Fn(Event)) {
        send(Event::Busy(Some(format!("Opening {}…", path.display()))));
        self.last_archive = Some(path.clone());
        let t = Instant::now();
        match RpfFileSystem::open(&path, self.decryptor.clone()) {
            Ok(fs) => {
                for w in &fs.warnings {
                    send(Event::Log(Level::Warn, w.clone()));
                }
                let vehicles = detect_vehicles(&fs);
                send(Event::Log(
                    Level::Ok,
                    format!(
                        "opened {}: {} archive(s), {} file(s), {} vehicle(s), {} weapon(s), {} ped(s) in {:.0} ms",
                        path.display(),
                        fs.archives.len(),
                        fs.files.len(),
                        vehicles.iter().filter(|v| v.kind == AssetKind::Vehicle).count(),
                        vehicles.iter().filter(|v| v.kind == AssetKind::Weapon).count(),
                        vehicles.iter().filter(|v| v.kind == AssetKind::Ped).count(),
                        t.elapsed().as_secs_f64() * 1000.0
                    ),
                ));
                let summary = ArchiveSummary {
                    name: path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
                    path: path.clone(),
                    files: fs.files.iter().map(|f| FileInfo { path: f.path.clone(), size: f.size, is_resource: f.is_resource }).collect(),
                    archives: fs.archives.iter().map(|a| (a.path.clone(), a.encryption.label())).collect(),
                    vehicles: vehicles.clone(),
                };
                self.vehicles = vehicles;
                self.fs = Some(fs);
                send(Event::ArchiveOpened(summary));
            }
            Err(e) => send(Event::Log(Level::Error, format!("could not open {}: {e}", path.display()))),
        }
    }
}
