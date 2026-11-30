//! Renderer/exporter-neutral scene in glTF conventions (Y-up, metres, UV origin top-left).

use std::sync::Arc;

use super::modkit::ModPart;
use super::paint::{Paint, PaintSet};

/// Convert a RAGE (Z-up) vector to glTF (Y-up): `[x, y, z] -> [x, z, -y]`.
#[inline]
pub fn rage_to_gltf(v: [f32; 3]) -> [f32; 3] {
    [v[0], v[2], -v[1]]
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum PartCategory {
    Chassis,
    Doors,
    Hood,
    Trunk,
    Wheels,
    Glass,
    Interior,
    Body,
}

impl PartCategory {
    pub const ALL: [PartCategory; 8] = [
        PartCategory::Chassis,
        PartCategory::Doors,
        PartCategory::Hood,
        PartCategory::Trunk,
        PartCategory::Wheels,
        PartCategory::Glass,
        PartCategory::Interior,
        PartCategory::Body,
    ];

    pub fn label(self) -> &'static str {
        match self {
            PartCategory::Chassis => "Chassis",
            PartCategory::Doors => "Doors",
            PartCategory::Hood => "Hood",
            PartCategory::Trunk => "Trunk",
            PartCategory::Wheels => "Wheels",
            PartCategory::Glass => "Glass",
            PartCategory::Interior => "Interior",
            PartCategory::Body => "Body parts",
        }
    }

    /// Classify by bone name, with glass decided by the shader.
    pub fn classify(bone: &str, shader: &str) -> Self {
        let b = bone.to_ascii_lowercase();
        let s = shader.to_ascii_lowercase();
        if s.contains("glass") || b.starts_with("window") || b.starts_with("windscreen") {
            PartCategory::Glass
        } else if b.starts_with("door") {
            PartCategory::Doors
        } else if b.starts_with("bonnet") || b.starts_with("hood") {
            PartCategory::Hood
        } else if b.starts_with("boot") || b.starts_with("trunk") {
            PartCategory::Trunk
        } else if b.starts_with("wheel") || b.starts_with("hub_") || b.starts_with("suspension") || b.starts_with("brakedisc") {
            PartCategory::Wheels
        } else if b.starts_with("seat") || b.starts_with("steering") || b.contains("dial") || b.starts_with("interior") || s.contains("interior") || s.contains("dash") {
            PartCategory::Interior
        } else if b.is_empty() || b.starts_with("chassis") || b == "bodyshell" || b.starts_with("root") {
            PartCategory::Chassis
        } else {
            PartCategory::Body
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AlphaMode {
    Opaque,
    Mask(u8),
    Blend,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TextureStatus {
    /// Found; the string names the source (e.g. `adder+hi.ytd`, `embedded`).
    Found(String),
    Missing,
}

#[derive(Debug, Clone)]
pub struct TextureSlot {
    pub param: String,
    pub texture: String,
    pub status: TextureStatus,
}

#[derive(Debug, Clone)]
pub struct Material {
    pub name: String,
    pub shader: String,
    pub base_color: [f32; 4],
    /// Index into [`Scene::textures`].
    pub base_color_texture: Option<usize>,
    pub metallic: f32,
    pub roughness: f32,
    pub alpha: AlphaMode,
    pub double_sided: bool,
    pub slots: Vec<TextureSlot>,
    /// Body paint slot for `vehicle_paint*` shaders (colour chosen at runtime by the game).
    pub paint: Option<PaintSlot>,
    /// Livery / vinyl overlay (`DiffuseSampler2`, mapped with the second UV channel):
    /// index into [`Scene::textures`], composited over the paint colour.
    pub livery: Option<usize>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PaintSlot {
    Primary,
    Secondary,
}

impl PaintSlot {
    /// GTA convention: `vehicle_paint2` (and 6/9 variants) take the secondary colour.
    pub fn for_shader(shader: &str) -> Option<Self> {
        let s = shader.to_ascii_lowercase();
        let rest = s.strip_prefix("vehicle_paint")?;
        Some(if rest.starts_with('2') || rest.starts_with('6') || rest.starts_with('9') { PaintSlot::Secondary } else { PaintSlot::Primary })
    }
}

#[derive(Debug, Clone)]
pub struct SceneTexture {
    pub name: String,
    pub width: u32,
    pub height: u32,
    pub format: String,
    pub source: String,
    pub has_alpha: bool,
    /// RGBA8, rows top-to-bottom.
    pub rgba: Arc<Vec<u8>>,
    /// True if at least one material references it.
    pub used: bool,
    /// File name of a user image that replaced the original pixels.
    pub replaced: Option<String>,
}

#[derive(Debug, Clone)]
pub struct MeshPart {
    /// Unique, readable part name (bone + material).
    pub name: String,
    /// Toggle group (usually the bone name, `+glass` for glass on that bone).
    pub group: String,
    /// Skeleton bone the geometry belongs to (used for mod `turnOffBones`).
    pub bone: String,
    pub category: PartCategory,
    pub material: usize,
    pub positions: Vec<[f32; 3]>,
    pub normals: Vec<[f32; 3]>,
    pub uvs: Vec<[f32; 2]>,
    /// Second UV channel (livery / decal mapping), if the mesh has one.
    pub uvs1: Option<Vec<[f32; 2]>>,
    pub colors: Option<Vec<[u8; 4]>>,
    pub indices: Vec<u32>,
}

impl MeshPart {
    pub fn triangle_count(&self) -> usize {
        self.indices.len() / 3
    }
    pub fn bounds(&self) -> Option<([f32; 3], [f32; 3])> {
        bounds_of(self.positions.iter())
    }
}

pub fn bounds_of<'a>(it: impl Iterator<Item = &'a [f32; 3]>) -> Option<([f32; 3], [f32; 3])> {
    let mut min = [f32::INFINITY; 3];
    let mut max = [f32::NEG_INFINITY; 3];
    let mut any = false;
    for p in it {
        any = true;
        for k in 0..3 {
            min[k] = min[k].min(p[k]);
            max[k] = max[k].max(p[k]);
        }
    }
    any.then_some((min, max))
}

/// What an archive model is. Decides how it is loaded and which sidebar options apply.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Hash)]
pub enum AssetKind {
    #[default]
    Vehicle,
    /// A weapon drawable (`w_*.ydr`) with optional attachments from `weapons.meta`.
    Weapon,
    /// A ped (player / NPC): `.ydd` components on a `.yft` skeleton.
    Ped,
}

impl AssetKind {
    pub fn label(self) -> &'static str {
        match self {
            AssetKind::Vehicle => "vehicle",
            AssetKind::Weapon => "weapon",
            AssetKind::Ped => "ped",
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct Scene {
    pub name: String,
    pub kind: AssetKind,
    pub parts: Vec<MeshPart>,
    pub materials: Vec<Material>,
    pub textures: Vec<SceneTexture>,
    pub bones: Vec<String>,
    /// Model-space bone origins (glTF space), parallel to `bones`. Used as hinge/axle pivots
    /// for animation-ready exports (doors, bonnet, boot, wheels).
    pub bone_pivots: Vec<[f32; 3]>,
    pub log: Vec<String>,
    /// Factory colour sets from `carvariations.meta`, if the archive has one for this model.
    pub paint_sets: Vec<PaintSet>,
    /// Paint currently applied to `paint` materials: `[primary, secondary]`.
    pub paint: [Paint; 2],
    /// Tuning parts available for this vehicle (from its carcols.meta mod kits). Weapons list
    /// their attachments here and peds their component variations, one slot per `kind`.
    pub mods: Vec<ModPart>,
    /// Model names of the tuning parts fitted in this scene.
    pub applied_mods: Vec<String>,
}

/// Composite a livery (straight alpha, sRGB) over a solid linear paint colour.
/// `max_size` downsamples very large liveries (e.g. 4096²) for cheap live previews.
pub fn composite_livery(paint_linear: [f32; 3], tex: &SceneTexture, max_size: u32) -> (u32, u32, Vec<u8>) {
    let enc = |c: f32| {
        let c = c.clamp(0.0, 1.0);
        let s = if c <= 0.003_130_8 { c * 12.92 } else { 1.055 * c.powf(1.0 / 2.4) - 0.055 };
        s * 255.0
    };
    let base = [enc(paint_linear[0]), enc(paint_linear[1]), enc(paint_linear[2])];
    let step = (tex.width.max(tex.height) / max_size.max(1)).max(1);
    let (w, h) = (tex.width / step, tex.height / step);
    let mut out = Vec::with_capacity((w * h * 4) as usize);
    for y in 0..h {
        let row = (y * step * tex.width) as usize;
        for x in 0..w {
            let i = (row + (x * step) as usize) * 4;
            let px = &tex.rgba[i..i + 4];
            let a = px[3] as f32 / 255.0;
            for k in 0..3 {
                out.push((base[k] + (px[k] as f32 - base[k]) * a).round() as u8);
            }
            out.push(255);
        }
    }
    (w, h, out)
}

impl Scene {
    /// Paint colour currently applied to a material's paint slot.
    pub fn paint_for(&self, m: &Material) -> Option<super::paint::Paint> {
        m.paint.map(|s| if s == PaintSlot::Primary { self.paint[0] } else { self.paint[1] })
    }

    /// Swap a texture's pixels for a user image (any size; UVs are normalised).
    /// Returns false if no texture has that name.
    pub fn replace_texture(&mut self, name: &str, width: u32, height: u32, rgba: Arc<Vec<u8>>, label: &str) -> bool {
        let Some(t) = self.textures.iter_mut().find(|t| t.name.eq_ignore_ascii_case(name)) else { return false };
        t.has_alpha = rgba.chunks_exact(4).any(|p| p[3] < 250);
        t.width = width;
        t.height = height;
        t.rgba = rgba;
        t.format = "RGBA8".into();
        t.replaced = Some(label.to_string());
        true
    }

    /// Set the body paint on every `vehicle_paint*` material. If a paint material has a diffuse
    /// texture, the texture is multiplied by the paint colour.
    pub fn apply_paint(&mut self, primary: Paint, secondary: Paint) {
        self.paint = [primary, secondary];
        for m in &mut self.materials {
            let Some(slot) = m.paint else { continue };
            let p = if slot == PaintSlot::Primary { primary } else { secondary };
            m.base_color = [p.rgb[0], p.rgb[1], p.rgb[2], m.base_color[3]];
            m.metallic = p.metallic;
            m.roughness = p.roughness;
        }
    }

    /// Origin of a bone by name (case-insensitive), in glTF space.
    pub fn bone_pivot(&self, bone: &str) -> Option<[f32; 3]> {
        let i = self.bones.iter().position(|b| b.eq_ignore_ascii_case(bone))?;
        self.bone_pivots.get(i).copied()
    }

    pub fn vertex_count(&self) -> usize {
        self.parts.iter().map(|p| p.positions.len()).sum()
    }
    pub fn triangle_count(&self) -> usize {
        self.parts.iter().map(|p| p.triangle_count()).sum()
    }
    pub fn bounds(&self) -> Option<([f32; 3], [f32; 3])> {
        bounds_of(self.parts.iter().flat_map(|p| p.positions.iter()))
    }
    /// Distinct toggle groups in first-seen order with their category.
    pub fn groups(&self) -> Vec<(String, PartCategory)> {
        let mut out: Vec<(String, PartCategory)> = Vec::new();
        for p in &self.parts {
            if !out.iter().any(|(g, _)| g == &p.group) {
                out.push((p.group.clone(), p.category));
            }
        }
        out
    }
}
