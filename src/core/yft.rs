//! YFT (`gtaFragType`) and drawable parsing, in RAGE (Z-up) space.
//!
//! Offsets follow the GTA V PC (gen8) layouts:
//! * FragType: `+0x30` drawable ptr, `+0x58` name ptr
//! * Drawable: `+0x10` shader group, `+0x18` skeleton, `+0x50..0x68` LOD model lists (High..VeryLow)
//! * DrawableModel: `+0x08` geometry list, `+0x20` shader mapping (u16[]), `+0x28` skeleton binding
//! * DrawableGeometry: `+0x18` vertex buffer, `+0x38` index buffer, `+0x58` index count, `+0x60` vertex count,
//!   `+0x68` bone ids, `+0x70` stride, `+0x72` bone id count, `+0x78` vertex data
//! * VertexBuffer: `+0x08` stride, `+0x10` data, `+0x18` count, `+0x30` declaration
//! * IndexBuffer: `+0x08` count, `+0x10` data (u16)

use glam::{Mat4, Quat, Vec3};

use super::error::{CoreError, Result};
use super::hash::{joaat, name_or_hex};
use super::rsc7::{Resource, VirtualReader, SYSTEM_BASE};
use super::ytd::{read_texture_dictionary, DecodedTexture};

const MAX_VERTS: usize = 1 << 20;
const MAX_INDICES: usize = 1 << 22;
const MAX_BONES: usize = 2048;

#[derive(Debug, Clone)]
pub struct Bone {
    pub name: String,
    pub tag: u16,
    pub parent: i32,
    pub translation: [f32; 3],
    pub rotation: [f32; 4],
    pub scale: [f32; 3],
    /// Model-space transform (parent chain applied), RAGE space.
    pub world: Mat4,
}

#[derive(Debug, Clone)]
pub struct ShaderTexture {
    pub param: String,
    pub param_hash: u32,
    pub texture: String,
}

#[derive(Debug, Clone)]
pub struct Shader {
    pub name_hash: u32,
    pub name: String,
    pub render_bucket: u8,
    pub textures: Vec<ShaderTexture>,
}

impl Shader {
    /// The texture bound to the given sampler parameter (case-insensitive).
    pub fn texture_for(&self, param: &str) -> Option<&str> {
        let h = joaat(param);
        self.textures.iter().find(|t| t.param_hash == h).map(|t| t.texture.as_str())
    }
    /// Best guess at the base colour texture.
    pub fn diffuse(&self) -> Option<&str> {
        self.texture_for("DiffuseSampler")
            .or_else(|| self.texture_for("DiffuseTexSampler"))
            .or_else(|| self.texture_for("TextureSampler"))
            .or_else(|| {
                self.textures
                    .iter()
                    .find(|t| {
                        let p = t.param.to_ascii_lowercase();
                        !p.contains("bump") && !p.contains("spec") && !p.contains("normal") && !p.contains("dirt")
                    })
                    .map(|t| t.texture.as_str())
            })
    }
}

#[derive(Debug, Clone, Default)]
pub struct Geometry {
    pub shader_index: usize,
    pub positions: Vec<[f32; 3]>,
    pub normals: Vec<[f32; 3]>,
    pub uvs: Vec<[f32; 2]>,
    /// Second UV channel (TEXCOORD1), used by liveries / decals.
    pub uvs1: Vec<[f32; 2]>,
    pub colors: Option<Vec<[u8; 4]>>,
    /// Skeleton bone index that dominates each vertex (skinned geometry only).
    pub vertex_bones: Option<Vec<u16>>,
    pub indices: Vec<u32>,
}

#[derive(Debug, Clone, Default)]
pub struct Model {
    pub geometries: Vec<Geometry>,
    pub bone_index: u16,
    pub has_skin: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Lod {
    High = 0,
    Medium = 1,
    Low = 2,
    VeryLow = 3,
}

impl Lod {
    pub const ALL: [Lod; 4] = [Lod::High, Lod::Medium, Lod::Low, Lod::VeryLow];
    pub fn label(self) -> &'static str {
        match self {
            Lod::High => "High",
            Lod::Medium => "Med",
            Lod::Low => "Low",
            Lod::VeryLow => "VLow",
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct Drawable {
    pub shaders: Vec<Shader>,
    pub bones: Vec<Bone>,
    pub lods: [Vec<Model>; 4],
    pub embedded_textures: Vec<DecodedTexture>,
}

impl Drawable {
    pub fn lod(&self, lod: Lod) -> &[Model] {
        &self.lods[lod as usize]
    }
    pub fn bone_name(&self, i: usize) -> Option<&str> {
        self.bones.get(i).map(|b| b.name.as_str())
    }
}

#[derive(Debug, Clone, Default)]
pub struct Fragment {
    pub name: String,
    pub drawable: Drawable,
    pub warnings: Vec<String>,
}

/// Parse a `.yft` resource.
pub fn parse_yft(res: &Resource) -> Result<Fragment> {
    let vr = res.reader();
    let mut warnings = res.warnings.clone();
    let root = SYSTEM_BASE;
    let name = match vr.ptr(root, 0x58) {
        Ok(Some(p)) => vr.cstring(p).unwrap_or_default(),
        _ => String::new(),
    };
    let dptr = vr.ptr(root, 0x30)?.ok_or(CoreError::NullPointer("fragment drawable"))?;
    let mut drawable = read_drawable(&vr, dptr, &mut warnings)?;
    if let Err(e) = merge_physics_children(&vr, &mut drawable, &mut warnings) {
        warnings.push(format!("physics children: {e}"));
    }
    Ok(Fragment { name, drawable, warnings })
}

/// Vehicle parts such as wheels live in physics child drawables rather than the main drawable:
/// FragType `+0xF0` -> physics LOD group `+0x10` -> physics LOD (`+0xD0` child pointers,
/// `+0x11E` child count) -> child (`+0x12` bone tag, `+0xA0` drawable).
/// Each child's models are re-bound to the bone with the matching tag and merged into the
/// main drawable's LOD lists.
fn merge_physics_children(vr: &VirtualReader, main: &mut Drawable, warnings: &mut Vec<String>) -> Result<()> {
    let Some(group) = vr.ptr(SYSTEM_BASE, 0xF0)? else { return Ok(()) };
    let Some(lod1) = vr.ptr(group, 0x10)? else { return Ok(()) };
    let Some(children) = vr.ptr(lod1, 0xD0)? else { return Ok(()) };
    let count = vr.u8(lod1, 0x11E)? as usize;
    for ci in 0..count {
        let Ok(child) = vr.u64(children, ci as u64 * 8) else { break };
        if !VirtualReader::is_ptr(child) {
            continue;
        }
        let tag = vr.u16(child, 0x12)?;
        let Some(dptr) = vr.ptr(child, 0xA0)? else { continue };
        let mut cw = Vec::new();
        let cd = match read_drawable(vr, dptr, &mut cw) {
            Ok(d) => d,
            Err(e) => {
                warnings.push(format!("child {ci} drawable: {e}"));
                continue;
            }
        };
        if cd.lods.iter().all(|l| l.is_empty()) {
            continue; // collision-only child
        }
        warnings.extend(cw.into_iter().map(|w| format!("child {ci}: {w}")));
        let Some(bone) = main.bones.iter().position(|b| b.tag == tag) else {
            warnings.push(format!("child {ci}: no bone with tag {tag}"));
            continue;
        };
        // Children with their own shader group get their shaders appended.
        let shader_offset = if cd.shaders.is_empty() {
            0
        } else {
            let o = main.shaders.len();
            main.shaders.extend(cd.shaders.iter().cloned());
            main.embedded_textures.extend(cd.embedded_textures.iter().cloned());
            o
        };
        for li in 0..4 {
            // Fall back to the child's nearest more-detailed LOD.
            let Some(src) = (0..=li).rev().map(|k| &cd.lods[k]).find(|l| !l.is_empty()) else { continue };
            for m in src {
                let mut m = m.clone();
                m.has_skin = false;
                m.bone_index = bone as u16;
                for g in &mut m.geometries {
                    g.shader_index += shader_offset;
                    g.vertex_bones = None;
                }
                main.lods[li].push(m);
            }
        }
    }
    Ok(())
}

/// Parse a standalone `.ydr` drawable resource (root block is the drawable).
pub fn parse_ydr(res: &Resource) -> Result<Fragment> {
    let vr = res.reader();
    let mut warnings = res.warnings.clone();
    let drawable = read_drawable(&vr, SYSTEM_BASE, &mut warnings)?;
    Ok(Fragment { name: String::new(), drawable, warnings })
}

/// Parse a `.ydd` drawable dictionary (ped components): `+0x20` hash list (u32[]),
/// `+0x30` drawable pointer list. Returns `(name hash, drawable)` pairs in file order.
pub fn parse_ydd(res: &Resource) -> Result<(Vec<(u32, Drawable)>, Vec<String>)> {
    let vr = res.reader();
    let mut warnings = res.warnings.clone();
    let (hashes, hcount) = vr.list(SYSTEM_BASE, 0x20)?;
    let (arr, count) = vr.list(SYSTEM_BASE, 0x30)?;
    let Some(arr) = arr else { return Err(CoreError::Format("drawable dictionary has no drawables".into())) };
    let mut out = Vec::new();
    for (i, dp) in vr.ptr_array(arr, count as usize)?.into_iter().enumerate() {
        if dp == 0 {
            continue;
        }
        let hash = match hashes {
            Some(h) if (i as u16) < hcount => vr.u32(h, i as u64 * 4).unwrap_or(0),
            _ => 0,
        };
        match read_drawable(&vr, dp, &mut warnings) {
            Ok(d) => out.push((hash, d)),
            Err(e) => warnings.push(format!("drawable {i}: {e}")),
        }
    }
    Ok((out, warnings))
}

/// Parse a drawable block at `ptr`. Sub-structures that fail are logged and skipped.
pub fn read_drawable(vr: &VirtualReader, ptr: u64, warnings: &mut Vec<String>) -> Result<Drawable> {
    let mut d = Drawable::default();

    if let Some(sg) = vr.ptr(ptr, 0x10)? {
        match read_shader_group(vr, sg, warnings) {
            Ok((shaders, tex)) => {
                d.shaders = shaders;
                d.embedded_textures = tex;
            }
            Err(e) => warnings.push(format!("shader group: {e}")),
        }
    }
    if let Some(sk) = vr.ptr(ptr, 0x18)? {
        match read_skeleton(vr, sk) {
            Ok(b) => d.bones = b,
            Err(e) => warnings.push(format!("skeleton: {e}")),
        }
    }
    for (i, lod) in Lod::ALL.iter().enumerate() {
        let Some(list_ptr) = vr.ptr(ptr, 0x50 + i as u64 * 8)? else { continue };
        match read_model_list(vr, list_ptr, warnings) {
            Ok(models) => d.lods[i] = models,
            Err(e) => warnings.push(format!("{} LOD model list: {e}", lod.label())),
        }
    }
    Ok(d)
}

fn read_model_list(vr: &VirtualReader, list_ptr: u64, warnings: &mut Vec<String>) -> Result<Vec<Model>> {
    let (arr, count) = vr.list(list_ptr, 0)?;
    let Some(arr) = arr else { return Ok(Vec::new()) };
    let mut models = Vec::new();
    for (i, mp) in vr.ptr_array(arr, count as usize)?.into_iter().enumerate() {
        if mp == 0 {
            continue;
        }
        match read_model(vr, mp, warnings) {
            Ok(m) => models.push(m),
            Err(e) => warnings.push(format!("model {i}: {e}")),
        }
    }
    Ok(models)
}

fn read_model(vr: &VirtualReader, ptr: u64, warnings: &mut Vec<String>) -> Result<Model> {
    let (geo_arr, count) = vr.list(ptr, 0x08)?;
    let mapping = vr.ptr(ptr, 0x20)?;
    let binding = vr.u32(ptr, 0x28)?;
    let mut model = Model {
        geometries: Vec::new(),
        has_skin: (binding >> 8) & 0xFF != 0,
        bone_index: ((binding >> 24) & 0xFF) as u16,
    };
    let Some(geo_arr) = geo_arr else { return Ok(model) };
    for (i, gp) in vr.ptr_array(geo_arr, count as usize)?.into_iter().enumerate() {
        if gp == 0 {
            continue;
        }
        let shader_index = match mapping {
            Some(m) => vr.u16(m, i as u64 * 2).unwrap_or(0) as usize,
            None => 0,
        };
        match read_geometry(vr, gp) {
            Ok(mut g) => {
                g.shader_index = shader_index;
                model.geometries.push(g);
            }
            Err(e) => warnings.push(format!("geometry {i}: {e}")),
        }
    }
    Ok(model)
}

/// Vertex declaration component semantic slots.
mod sem {
    pub const POSITION: usize = 0;
    pub const BLEND_WEIGHTS: usize = 1;
    pub const BLEND_INDICES: usize = 2;
    pub const NORMAL: usize = 3;
    pub const COLOUR0: usize = 4;
    pub const TEXCOORD0: usize = 6;
    pub const TEXCOORD1: usize = 7;
}

/// Vertex component types (4-bit codes in the declaration `types` word).
mod vct {
    pub const HALF: u8 = 0;
    pub const HALF2: u8 = 1;
    pub const FLOAT: u8 = 2;
    pub const HALF4: u8 = 3;
    pub const FLOAT_UNK: u8 = 4;
    pub const FLOAT2: u8 = 5;
    pub const FLOAT3: u8 = 6;
    pub const FLOAT4: u8 = 7;
    pub const UBYTE4: u8 = 8;
    pub const COLOUR: u8 = 9;
    pub const RGBA8_SNORM: u8 = 10;

    pub fn size(t: u8) -> Option<usize> {
        Some(match t {
            HALF => 2,
            HALF2 | FLOAT | FLOAT_UNK | UBYTE4 | COLOUR | RGBA8_SNORM => 4,
            HALF4 | FLOAT2 => 8,
            FLOAT3 => 12,
            FLOAT4 => 16,
            _ => return None,
        })
    }
}

/// Parsed vertex declaration: per-semantic (offset, type).
#[derive(Debug, Clone)]
pub struct VertexLayout {
    pub stride: usize,
    pub components: [Option<(usize, u8)>; 16],
}

impl VertexLayout {
    pub fn from_decl(flags: u32, types: u64, stride: usize) -> Result<Self> {
        let mut components = [None; 16];
        let mut off = 0usize;
        for (i, c) in components.iter_mut().enumerate() {
            if flags & (1 << i) == 0 {
                continue;
            }
            let t = ((types >> (i * 4)) & 0xF) as u8;
            let sz = vct::size(t).ok_or_else(|| CoreError::Unsupported(format!("vertex component type {t}")))?;
            *c = Some((off, t));
            off += sz;
        }
        if off > stride {
            return Err(CoreError::Format(format!("vertex declaration size {off} exceeds stride {stride}")));
        }
        Ok(Self { stride, components })
    }
}

fn f16_to_f32(h: u16) -> f32 {
    let sign = if h & 0x8000 != 0 { -1.0 } else { 1.0 };
    let exp = ((h >> 10) & 0x1F) as i32;
    let man = (h & 0x3FF) as f32;
    match exp {
        0 => sign * man * 2f32.powi(-24),
        31 => {
            if man == 0.0 {
                sign * f32::INFINITY
            } else {
                f32::NAN
            }
        }
        _ => sign * (1.0 + man / 1024.0) * 2f32.powi(exp - 15),
    }
}

fn rd_f32(v: &[u8], o: usize) -> f32 {
    f32::from_le_bytes(v[o..o + 4].try_into().unwrap())
}
fn rd_f16(v: &[u8], o: usize) -> f32 {
    f16_to_f32(u16::from_le_bytes([v[o], v[o + 1]]))
}

/// Read up to 4 float components of a vertex attribute.
fn read_vec(v: &[u8], off: usize, t: u8) -> [f32; 4] {
    match t {
        vct::FLOAT => [rd_f32(v, off), 0.0, 0.0, 1.0],
        vct::FLOAT2 => [rd_f32(v, off), rd_f32(v, off + 4), 0.0, 1.0],
        vct::FLOAT3 => [rd_f32(v, off), rd_f32(v, off + 4), rd_f32(v, off + 8), 1.0],
        vct::FLOAT4 => [rd_f32(v, off), rd_f32(v, off + 4), rd_f32(v, off + 8), rd_f32(v, off + 12)],
        vct::HALF => [rd_f16(v, off), 0.0, 0.0, 1.0],
        vct::HALF2 => [rd_f16(v, off), rd_f16(v, off + 2), 0.0, 1.0],
        vct::HALF4 => [rd_f16(v, off), rd_f16(v, off + 2), rd_f16(v, off + 4), rd_f16(v, off + 6)],
        vct::RGBA8_SNORM => {
            let s = |i: usize| (v[off + i] as i8 as f32 / 127.0).max(-1.0);
            [s(0), s(1), s(2), s(3)]
        }
        vct::COLOUR | vct::UBYTE4 => {
            let u = |i: usize| v[off + i] as f32 / 255.0;
            [u(0), u(1), u(2), u(3)]
        }
        _ => [0.0, 0.0, 0.0, 1.0],
    }
}

fn read_geometry(vr: &VirtualReader, ptr: u64) -> Result<Geometry> {
    let vb = vr.ptr(ptr, 0x18)?.ok_or(CoreError::NullPointer("vertex buffer"))?;
    let ib = vr.ptr(ptr, 0x38)?.ok_or(CoreError::NullPointer("index buffer"))?;
    let bone_ids: Vec<u16> = match (vr.ptr(ptr, 0x68)?, vr.u16(ptr, 0x72)?) {
        (Some(p), n) if n > 0 => (0..n as u64).map(|i| vr.u16(p, i * 2)).collect::<Result<_>>()?,
        _ => Vec::new(),
    };

    // Vertex buffer.
    let vb_stride = vr.u16(vb, 0x08)? as usize;
    let data_ptr = match vr.ptr(vb, 0x10)? {
        Some(p) => p,
        None => vr.ptr(vb, 0x20)?.ok_or(CoreError::NullPointer("vertex data"))?,
    };
    let vcount = vr.u32(vb, 0x18)? as usize;
    let decl = vr.ptr(vb, 0x30)?.ok_or(CoreError::NullPointer("vertex declaration"))?;
    let flags = vr.u32(decl, 0x00)?;
    let decl_stride = vr.u16(decl, 0x04)? as usize;
    let types = vr.u64(decl, 0x08)?;
    let stride = if vb_stride != 0 { vb_stride } else { decl_stride };
    if stride == 0 || vcount == 0 || vcount > MAX_VERTS {
        return Err(CoreError::Format(format!("implausible vertex buffer (stride {stride}, count {vcount})")));
    }
    let layout = VertexLayout::from_decl(flags, types, stride)?;
    let (pos_off, pos_t) = layout.components[sem::POSITION].ok_or_else(|| CoreError::Format("vertex declaration has no position".into()))?;
    let vdata = vr.slice(data_ptr, stride * vcount)?;

    let mut g = Geometry { positions: Vec::with_capacity(vcount), ..Default::default() };
    let normal = layout.components[sem::NORMAL];
    let uv = layout.components[sem::TEXCOORD0];
    let uv1 = layout.components[sem::TEXCOORD1];
    let col = layout.components[sem::COLOUR0];
    let bw = layout.components[sem::BLEND_WEIGHTS];
    let bi = layout.components[sem::BLEND_INDICES];
    let mut colors = col.map(|_| Vec::with_capacity(vcount));
    let mut vbones = bi.map(|_| Vec::with_capacity(vcount));

    for v in vdata.chunks_exact(stride) {
        let p = read_vec(v, pos_off, pos_t);
        g.positions.push([p[0], p[1], p[2]]);
        if let Some((o, t)) = normal {
            let n = read_vec(v, o, t);
            let n = if t == vct::COLOUR || t == vct::UBYTE4 { [n[0] * 2.0 - 1.0, n[1] * 2.0 - 1.0, n[2] * 2.0 - 1.0] } else { [n[0], n[1], n[2]] };
            g.normals.push(n);
        }
        if let Some((o, t)) = uv {
            let u = read_vec(v, o, t);
            g.uvs.push([u[0], u[1]]);
        }
        if let Some((o, t)) = uv1 {
            let u = read_vec(v, o, t);
            g.uvs1.push([u[0], u[1]]);
        }
        if let (Some(c), Some((o, _))) = (colors.as_mut(), col) {
            c.push([v[o], v[o + 1], v[o + 2], v[o + 3]]);
        }
        if let (Some(vb), Some((io, _))) = (vbones.as_mut(), bi) {
            // Dominant influence: index whose weight is largest.
            let k = match bw {
                Some((wo, _)) => (0..4).max_by_key(|&k| v[wo + k]).unwrap_or(0),
                None => 0,
            };
            let blend = v[io + k] as usize;
            let bone = bone_ids.get(blend).copied().unwrap_or(blend as u16);
            vb.push(bone);
        }
    }
    g.colors = colors;
    g.vertex_bones = vbones;

    // Index buffer.
    let icount = vr.u32(ib, 0x08)? as usize;
    if icount > MAX_INDICES {
        return Err(CoreError::Format(format!("implausible index count {icount}")));
    }
    let iptr = vr.ptr(ib, 0x10)?.ok_or(CoreError::NullPointer("index data"))?;
    let idata = vr.slice(iptr, icount * 2)?;
    let tri_count = icount / 3;
    g.indices.reserve(tri_count * 3);
    for t in idata.chunks_exact(6).take(tri_count) {
        let tri = [
            u16::from_le_bytes([t[0], t[1]]) as u32,
            u16::from_le_bytes([t[2], t[3]]) as u32,
            u16::from_le_bytes([t[4], t[5]]) as u32,
        ];
        // Drop triangles that reference missing vertices instead of failing the mesh.
        if tri.iter().all(|&i| (i as usize) < vcount) {
            g.indices.extend_from_slice(&tri);
        }
    }
    Ok(g)
}

fn read_shader_group(vr: &VirtualReader, ptr: u64, warnings: &mut Vec<String>) -> Result<(Vec<Shader>, Vec<DecodedTexture>)> {
    let mut textures = Vec::new();
    if let Some(td) = vr.ptr(ptr, 0x08)? {
        match read_texture_dictionary(vr, td, warnings) {
            Ok(t) => textures = t,
            Err(e) => warnings.push(format!("embedded texture dictionary: {e}")),
        }
    }
    let (arr, count) = vr.list(ptr, 0x10)?;
    let mut shaders = Vec::new();
    if let Some(arr) = arr {
        for (i, sp) in vr.ptr_array(arr, count as usize)?.into_iter().enumerate() {
            match read_shader(vr, sp) {
                Ok(s) => shaders.push(s),
                Err(e) => {
                    warnings.push(format!("shader {i}: {e}"));
                    shaders.push(Shader { name_hash: 0, name: format!("shader_{i}"), render_bucket: 0, textures: Vec::new() });
                }
            }
        }
    }
    Ok((shaders, textures))
}

fn read_shader(vr: &VirtualReader, ptr: u64) -> Result<Shader> {
    let params = vr.ptr(ptr, 0x00)?;
    let name_hash = vr.u32(ptr, 0x08)?;
    let count = vr.u8(ptr, 0x10)? as u64;
    let render_bucket = vr.u8(ptr, 0x11)?;
    let mut shader = Shader { name_hash, name: name_or_hex(name_hash), render_bucket, textures: Vec::new() };
    let Some(pp) = params else { return Ok(shader) };

    let mut kinds = Vec::with_capacity(count as usize);
    let mut data_size = 0u64;
    for i in 0..count {
        let dtype = vr.u8(pp, i * 16)?;
        let dptr = vr.u64(pp, i * 16 + 8)?;
        data_size += 16 * dtype as u64;
        kinds.push((dtype, dptr));
    }
    let hashes_at = pp + count * 16 + data_size;
    for (i, (dtype, dptr)) in kinds.into_iter().enumerate() {
        if dtype != 0 || dptr == 0 {
            continue;
        }
        let param_hash = vr.u32(hashes_at, i as u64 * 4).unwrap_or(0);
        let texture = match vr.ptr(dptr, 0x28) {
            Ok(Some(np)) => vr.cstring(np).unwrap_or_default(),
            _ => String::new(),
        };
        if texture.is_empty() {
            continue;
        }
        shader.textures.push(ShaderTexture { param: name_or_hex(param_hash), param_hash, texture });
    }
    Ok(shader)
}

fn read_skeleton(vr: &VirtualReader, ptr: u64) -> Result<Vec<Bone>> {
    let bones_ptr = vr.ptr(ptr, 0x20)?.ok_or(CoreError::NullPointer("bones"))?;
    let count = vr.u16(ptr, 0x5E)? as usize;
    if count > MAX_BONES {
        return Err(CoreError::Format(format!("implausible bone count {count}")));
    }
    let mut bones = Vec::with_capacity(count);
    for i in 0..count as u64 {
        let b = bones_ptr + i * 0x50;
        let name = match vr.ptr(b, 0x38)? {
            Some(p) => vr.cstring(p)?,
            None => format!("bone_{i}"),
        };
        bones.push(Bone {
            name,
            rotation: vr.vec4(b, 0x00)?,
            translation: vr.vec3(b, 0x10)?,
            scale: vr.vec3(b, 0x20)?,
            parent: vr.i16(b, 0x32)? as i32,
            tag: vr.u16(b, 0x44)?,
            world: Mat4::IDENTITY,
        });
    }
    compute_world_transforms(&mut bones);
    Ok(bones)
}

/// Fill `Bone::world` by composing parents; cycles / bad parents are treated as roots.
pub fn compute_world_transforms(bones: &mut [Bone]) {
    let n = bones.len();
    let local: Vec<Mat4> = bones
        .iter()
        .map(|b| {
            let mut s = Vec3::from(b.scale);
            if !s.is_finite() || s.abs().min_element() < 1e-6 {
                s = Vec3::ONE;
            }
            let q = Quat::from_array(b.rotation);
            let q = if q.is_finite() && q.length_squared() > 1e-6 { q.normalize() } else { Quat::IDENTITY };
            let t = Vec3::from(b.translation);
            let t = if t.is_finite() { t } else { Vec3::ZERO };
            Mat4::from_scale_rotation_translation(s, q, t)
        })
        .collect();
    let mut world: Vec<Option<Mat4>> = vec![None; n];
    for i in 0..n {
        // Walk up to the first resolved ancestor, guarding against cycles.
        let mut chain = vec![i];
        let mut cur = i;
        while world[cur].is_none() {
            let p = bones[cur].parent;
            if p < 0 || p as usize >= n || chain.contains(&(p as usize)) {
                break;
            }
            cur = p as usize;
            chain.push(cur);
        }
        for &c in chain.iter().rev() {
            if world[c].is_some() {
                continue;
            }
            let p = bones[c].parent;
            let pw = if p >= 0 && (p as usize) < n { world[p as usize] } else { None };
            world[c] = Some(pw.map_or(local[c], |pw| pw * local[c]));
        }
    }
    for (b, w) in bones.iter_mut().zip(world) {
        b.world = w.unwrap_or(Mat4::IDENTITY);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn half_floats() {
        assert_eq!(f16_to_f32(0x3C00), 1.0);
        assert_eq!(f16_to_f32(0xC000), -2.0);
        assert_eq!(f16_to_f32(0x0000), 0.0);
        assert!((f16_to_f32(0x3555) - 0.333).abs() < 1e-3);
    }

    #[test]
    fn default_gen8_layout() {
        // pos, blendw, blendi, normal, col0, tex0 with the standard type word.
        let flags = 0b0101_1111;
        let l = VertexLayout::from_decl(flags, 0x7755_5555_5599_6996, 52).unwrap();
        assert_eq!(l.components[0], Some((0, vct::FLOAT3)));
        assert_eq!(l.components[3], Some((20, vct::FLOAT3)));
        assert_eq!(l.components[6], Some((36, vct::FLOAT2)));
    }

    #[test]
    fn bone_chain_world() {
        let mk = |p: i32, t: [f32; 3]| Bone {
            name: String::new(),
            tag: 0,
            parent: p,
            translation: t,
            rotation: [0.0, 0.0, 0.0, 1.0],
            scale: [1.0; 3],
            world: Mat4::IDENTITY,
        };
        let mut b = vec![mk(-1, [1.0, 0.0, 0.0]), mk(0, [0.0, 2.0, 0.0]), mk(2, [0.0, 0.0, 3.0])];
        compute_world_transforms(&mut b);
        assert_eq!(b[1].world.w_axis.truncate(), Vec3::new(1.0, 2.0, 0.0));
        // self-parented bone must not hang
        assert_eq!(b[2].world.w_axis.truncate(), Vec3::new(0.0, 0.0, 3.0));
    }
}
