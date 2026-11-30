//! Per-vehicle tune memory and named presets, persisted as JSON in the user's config folder:
//! macOS `~/Library/Application Support/rpf2glb-ui/tunes.json`, Linux `~/.config/rpf2glb-ui/`,
//! Windows `%APPDATA%\rpf2glb-ui\`.

use std::collections::BTreeMap;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use rpf2glb::paint::Paint;

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct PaintCfg {
    pub rgb: [f32; 3],
    pub metallic: f32,
    pub roughness: f32,
}

impl From<Paint> for PaintCfg {
    fn from(p: Paint) -> Self {
        Self { rgb: p.rgb, metallic: p.metallic, roughness: p.roughness }
    }
}

impl From<PaintCfg> for Paint {
    fn from(p: PaintCfg) -> Self {
        Paint { rgb: p.rgb, metallic: p.metallic, roughness: p.roughness }
    }
}

/// A full vehicle setup: fitted tuning parts plus paint.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Tune {
    /// Slot (`VMT_*`) -> part model name.
    #[serde(default)]
    pub parts: BTreeMap<String, String>,
    /// Factory colour set index, if one is selected (takes precedence over `paint`).
    #[serde(default)]
    pub paint_set: Option<usize>,
    /// Custom `[primary, secondary]` paint.
    #[serde(default)]
    pub paint: Option<[PaintCfg; 2]>,
    /// Texture replacements: texture name (lower case) -> image file path.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub textures: BTreeMap<String, String>,
    /// Custom wheel drawable (.ydr) path.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wheel: Option<String>,
    /// Texture packs / vinyls (.ytd) paths.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub texture_packs: Vec<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct VehicleTunes {
    /// Last setup, restored when the vehicle is selected again.
    #[serde(default)]
    pub current: Option<Tune>,
    #[serde(default)]
    pub presets: BTreeMap<String, Tune>,
}

fn yes() -> bool {
    true
}

/// Viewer + loading preferences restored at launch.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ViewPrefs {
    pub render: crate::viewport::RenderSettings,
    /// 0 High, 1 Medium, 2 Low.
    pub lod: u8,
    pub prefer_hi_model: bool,
    pub instance_wheels: bool,
    pub flip_v: bool,
    /// Optimize custom .ydr wheels on import.
    pub optimize_wheels: bool,
    pub vertex_colors: bool,
    /// Main Export button writes an optimized (web / three.js) .glb.
    pub export_web: bool,
    /// Settings for optimized exports.
    pub web: rpf2glb::optimize::WebOptions,
    /// Inspector tab: 0 textures, 1 shaders, 2 stats, 3 log.
    pub tab: u8,
}

impl Default for ViewPrefs {
    fn default() -> Self {
        Self { render: Default::default(), lod: 0, prefer_hi_model: true, instance_wheels: true, flip_v: false, optimize_wheels: true, vertex_colors: false, export_web: false, web: Default::default(), tab: 0 }
    }
}

/// Layout preferences.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct UiPrefs {
    #[serde(default = "yes")]
    pub left_panel: bool,
    #[serde(default = "yes")]
    pub right_panel: bool,
    #[serde(default)]
    pub view: ViewPrefs,
}

impl Default for UiPrefs {
    fn default() -> Self {
        Self { left_panel: true, right_panel: true, view: ViewPrefs::default() }
    }
}

#[derive(Debug, Default, Serialize, Deserialize)]
pub struct TuneStore {
    #[serde(default)]
    pub vehicles: BTreeMap<String, VehicleTunes>,
    #[serde(default)]
    pub ui: UiPrefs,
    #[serde(skip)]
    dirty: bool,
}

fn config_dir() -> Option<PathBuf> {
    let env = |k: &str| std::env::var_os(k).filter(|v| !v.is_empty()).map(PathBuf::from);
    let base = if cfg!(target_os = "macos") {
        env("HOME").map(|h| h.join("Library/Application Support"))
    } else if cfg!(windows) {
        env("APPDATA")
    } else {
        env("XDG_CONFIG_HOME").or_else(|| env("HOME").map(|h| h.join(".config")))
    };
    base.map(|b| b.join("rpf2glb-ui"))
}

impl TuneStore {
    pub fn path() -> Option<PathBuf> {
        config_dir().map(|d| d.join("tunes.json"))
    }

    /// Load from disk; a missing or unreadable file gives an empty store.
    pub fn load() -> Self {
        Self::path()
            .and_then(|p| std::fs::read(p).ok())
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default()
    }

    pub fn save(&mut self) -> std::io::Result<()> {
        let Some(path) = Self::path() else { return Ok(()) };
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let json = serde_json::to_vec_pretty(self).map_err(std::io::Error::other)?;
        // Write-then-rename so a crash never leaves a half-written file.
        let tmp = path.with_extension("json.tmp");
        std::fs::write(&tmp, json)?;
        std::fs::rename(tmp, path)?;
        self.dirty = false;
        Ok(())
    }

    pub fn set_ui(&mut self, prefs: UiPrefs) {
        if self.ui != prefs {
            self.ui = prefs;
            self.dirty = true;
        }
    }

    pub fn is_dirty(&self) -> bool {
        self.dirty
    }

    fn key(vehicle: &str) -> String {
        vehicle.to_ascii_lowercase()
    }

    pub fn current(&self, vehicle: &str) -> Option<&Tune> {
        self.vehicles.get(&Self::key(vehicle)).and_then(|v| v.current.as_ref())
    }

    pub fn set_current(&mut self, vehicle: &str, tune: Tune) {
        let v = self.vehicles.entry(Self::key(vehicle)).or_default();
        if v.current.as_ref() != Some(&tune) {
            v.current = Some(tune);
            self.dirty = true;
        }
    }

    pub fn presets(&self, vehicle: &str) -> Vec<(String, Tune)> {
        self.vehicles.get(&Self::key(vehicle)).map(|v| v.presets.iter().map(|(k, t)| (k.clone(), t.clone())).collect()).unwrap_or_default()
    }

    pub fn save_preset(&mut self, vehicle: &str, name: &str, tune: Tune) {
        self.vehicles.entry(Self::key(vehicle)).or_default().presets.insert(name.trim().to_string(), tune);
        self.dirty = true;
    }

    pub fn delete_preset(&mut self, vehicle: &str, name: &str) {
        if let Some(v) = self.vehicles.get_mut(&Self::key(vehicle)) {
            if v.presets.remove(name).is_some() {
                self.dirty = true;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn json_roundtrip() {
        let mut s = TuneStore::default();
        let mut t = Tune::default();
        t.parts.insert("VMT_BONNET".into(), "skyline_bnt1".into());
        t.paint = Some([Paint::SILVER.into(), Paint::SILVER.into()]);
        s.set_current("Skyline", t.clone());
        s.save_preset("skyline", "Track", t.clone());
        assert!(s.is_dirty());
        let json = serde_json::to_string(&s).unwrap();
        let back: TuneStore = serde_json::from_str(&json).unwrap();
        assert_eq!(back.current("SKYLINE"), Some(&t));
        assert_eq!(back.presets("skyline")[0].0, "Track");
        // Older / partial files still load.
        let partial: TuneStore = serde_json::from_str(r#"{"vehicles":{"adder":{}}}"#).unwrap();
        assert!(partial.current("adder").is_none());
    }
}
