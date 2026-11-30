//! glTF 2.0 import (`.glb` and `.gltf`) into a [`Scene`] for viewing and re-export.
//!
//! Reads the JSON directly so it handles what our own web export writes
//! (`EXT_meshopt_compression`, `KHR_mesh_quantization`, `EXT_texture_webp`) plus common
//! extras (`KHR_texture_transform`, data-URI and external buffers/images).
//! Node transforms are baked into the vertices; parent nodes become part groups.

use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;

use glam::{Mat3, Mat4, Quat, Vec3};
use serde_json::Value;

use super::error::{CoreError, Result};
use super::scene::{AlphaMode, Material, MeshPart, PartCategory, Scene, SceneTexture, TextureSlot, TextureStatus};

/// Largest single decoded allocation we accept (guards against hostile counts).
const MAX_BYTES: usize = 1 << 31;

fn err(msg: impl Into<String>) -> CoreError {
    CoreError::Format(msg.into())
}

/// Load a `.glb` or `.gltf` file.
pub fn read_gltf(path: &Path) -> Result<Scene> {
    let bytes = std::fs::read(path)?;
    let name = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| "model".into());
    let name = name.strip_suffix(".web").map(str::to_string).unwrap_or(name);
    parse_gltf(&bytes, path.parent(), &name)
}

/// Parse glTF bytes (binary `.glb` or JSON `.gltf`). `base_dir` resolves external URIs.
pub fn parse_gltf(bytes: &[u8], base_dir: Option<&Path>, name: &str) -> Result<Scene> {
    let (json_bytes, bin) = split_glb(bytes)?;
    let doc: Value = serde_json::from_slice(json_bytes).map_err(|e| err(format!("glTF JSON: {e}")))?;
    let mut imp = Importer::new(doc, bin, base_dir)?;
    imp.build(name)
}

/// Split a GLB container into JSON + BIN chunks; plain JSON passes through.
fn split_glb(bytes: &[u8]) -> Result<(&[u8], Option<&[u8]>)> {
    if bytes.len() < 12 || &bytes[0..4] != b"glTF" {
        return Ok((bytes, None));
    }
    let u32_at = |o: usize| -> Result<u32> {
        bytes.get(o..o + 4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]])).ok_or_else(|| err("truncated GLB"))
    };
    let version = u32_at(4)?;
    if version != 2 {
        return Err(CoreError::Unsupported(format!("glTF version {version} (only 2.0)")));
    }
    let total = (u32_at(8)? as usize).min(bytes.len());
    let (mut json, mut bin) = (None, None);
    let mut off = 12;
    while off + 8 <= total {
        let len = u32_at(off)? as usize;
        let kind = u32_at(off + 4)?;
        let data = bytes.get(off + 8..off + 8 + len).ok_or_else(|| err("GLB chunk out of bounds"))?;
        match kind {
            0x4E4F_534A => json = json.or(Some(data)),
            0x004E_4942 => bin = bin.or(Some(data)),
            _ => {}
        }
        off += 8 + len.div_ceil(4) * 4;
    }
    Ok((json.ok_or_else(|| err("GLB has no JSON chunk"))?, bin))
}

fn base64_decode(s: &str) -> Result<Vec<u8>> {
    let mut out = Vec::with_capacity(s.len() * 3 / 4);
    let (mut acc, mut bits) = (0u32, 0u32);
    for c in s.bytes() {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' | b'-' => 62,
            b'/' | b'_' => 63,
            b'=' | b'\r' | b'\n' | b' ' => continue,
            _ => return Err(err("invalid base64 in data URI")),
        } as u32;
        acc = (acc << 6) | v;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
        }
    }
    Ok(out)
}

fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            if let Ok(v) = u8::from_str_radix(&s[i + 1..i + 3], 16) {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Read a URI: `data:` (base64) or a file relative to the glTF.
fn load_uri(uri: &str, base_dir: Option<&Path>) -> Result<Vec<u8>> {
    if let Some(rest) = uri.strip_prefix("data:") {
        let (_, data) = rest.split_once(";base64,").ok_or_else(|| err("only base64 data URIs are supported"))?;
        return base64_decode(data);
    }
    if uri.contains("://") {
        return Err(CoreError::Unsupported(format!("remote URI {uri}")));
    }
    let rel = percent_decode(uri);
    let path = base_dir.map(|d| d.join(&rel)).unwrap_or_else(|| rel.clone().into());
    std::fs::read(&path).map_err(|e| err(format!("could not read {}: {e}", path.display())))
}

fn as_usize(v: &Value) -> Option<usize> {
    v.as_u64().map(|x| x as usize)
}

fn f32s<const N: usize>(v: Option<&Value>, default: [f32; N]) -> [f32; N] {
    let Some(a) = v.and_then(Value::as_array) else { return default };
    let mut out = default;
    for (o, x) in out.iter_mut().zip(a) {
        *o = x.as_f64().unwrap_or(0.0) as f32;
    }
    out
}

#[derive(Clone, Copy)]
struct UvTransform {
    offset: [f32; 2],
    rotation: f32,
    scale: [f32; 2],
    tex_coord: Option<usize>,
}

impl UvTransform {
    fn from_info(info: &Value) -> Option<Self> {
        let t = info.get("extensions")?.get("KHR_texture_transform")?;
        Some(Self {
            offset: f32s(t.get("offset"), [0.0, 0.0]),
            rotation: t.get("rotation").and_then(Value::as_f64).unwrap_or(0.0) as f32,
            scale: f32s(t.get("scale"), [1.0, 1.0]),
            tex_coord: t.get("texCoord").and_then(as_usize),
        })
    }
    fn apply(&self, uv: [f32; 2]) -> [f32; 2] {
        let (s, c) = self.rotation.sin_cos();
        let (u, v) = (uv[0] * self.scale[0], uv[1] * self.scale[1]);
        [c * u + s * v + self.offset[0], -s * u + c * v + self.offset[1]]
    }
}

struct Importer<'a> {
    doc: Value,
    buffers: Vec<Option<Vec<u8>>>,
    bin: Option<&'a [u8]>,
    base_dir: Option<&'a Path>,
    /// Decoded `EXT_meshopt_compression` views.
    decoded_views: HashMap<usize, Arc<Vec<u8>>>,
    /// glTF image index -> scene texture index (None = failed to decode).
    images: HashMap<usize, Option<usize>>,
    textures: Vec<SceneTexture>,
    /// glTF material index -> (scene material, base colour UV transform).
    materials: Vec<(Material, Option<UvTransform>, usize)>,
    log: Vec<String>,
}

impl<'a> Importer<'a> {
    fn new(doc: Value, bin: Option<&'a [u8]>, base_dir: Option<&'a Path>) -> Result<Self> {
        let required: Vec<String> = doc.get("extensionsRequired").and_then(Value::as_array).map(|a| a.iter().filter_map(|v| v.as_str().map(str::to_string)).collect()).unwrap_or_default();
        const SUPPORTED: [&str; 5] = ["EXT_meshopt_compression", "KHR_mesh_quantization", "EXT_texture_webp", "KHR_texture_transform", "KHR_materials_unlit"];
        if let Some(bad) = required.iter().find(|e| !SUPPORTED.contains(&e.as_str())) {
            let hint = if bad == "KHR_draco_mesh_compression" { " (re-export without Draco, or use meshopt compression)" } else { "" };
            return Err(CoreError::Unsupported(format!("required glTF extension {bad}{hint}")));
        }
        let n = doc.get("buffers").and_then(Value::as_array).map_or(0, Vec::len);
        Ok(Self { doc, buffers: vec![None; n], bin, base_dir, decoded_views: HashMap::new(), images: HashMap::new(), textures: Vec::new(), materials: Vec::new(), log: Vec::new() })
    }

    fn arr(&self, key: &str) -> &[Value] {
        self.doc.get(key).and_then(Value::as_array).map(Vec::as_slice).unwrap_or(&[])
    }

    fn item(&self, key: &str, i: usize) -> Result<&Value> {
        self.arr(key).get(i).ok_or_else(|| err(format!("{key}[{i}] does not exist")))
    }

    fn buffer(&mut self, i: usize) -> Result<&[u8]> {
        if self.buffers.get(i).is_some_and(Option::is_none) {
            let b = self.item("buffers", i)?;
            let data = match b.get("uri").and_then(Value::as_str) {
                Some(uri) => load_uri(uri, self.base_dir)?,
                None if i == 0 => self.bin.ok_or_else(|| err("buffer 0 has no data (missing GLB BIN chunk)"))?.to_vec(),
                // Meshopt fallback buffers have no data; reading one means a view was not decoded.
                None => return Err(err(format!("buffer {i} has no data"))),
            };
            self.buffers[i] = Some(data);
        }
        self.buffers.get(i).and_then(|b| b.as_deref()).ok_or_else(|| err(format!("buffer {i} does not exist")))
    }

    /// Bytes of a buffer view (decompressed if needed) and its byte stride (0 if unset).
    fn view(&mut self, i: usize) -> Result<(Arc<Vec<u8>>, usize)> {
        let v = self.item("bufferViews", i)?.clone();
        let stride = v.get("byteStride").and_then(as_usize).unwrap_or(0);
        if let Some(d) = self.decoded_views.get(&i) {
            return Ok((d.clone(), stride));
        }
        let data = if let Some(m) = v.get("extensions").and_then(|e| e.get("EXT_meshopt_compression")) {
            self.decode_meshopt(m)?
        } else {
            let off = v.get("byteOffset").and_then(as_usize).unwrap_or(0);
            let len = v.get("byteLength").and_then(as_usize).ok_or_else(|| err("bufferView without byteLength"))?;
            let b = self.buffer(v.get("buffer").and_then(as_usize).unwrap_or(0))?;
            b.get(off..off.saturating_add(len)).ok_or_else(|| err(format!("bufferView {i} is out of bounds")))?.to_vec()
        };
        let data = Arc::new(data);
        self.decoded_views.insert(i, data.clone());
        Ok((data, stride))
    }

    fn decode_meshopt(&mut self, m: &Value) -> Result<Vec<u8>> {
        use meshopt::ffi;
        let off = m.get("byteOffset").and_then(as_usize).unwrap_or(0);
        let len = m.get("byteLength").and_then(as_usize).ok_or_else(|| err("meshopt view without byteLength"))?;
        let stride = m.get("byteStride").and_then(as_usize).filter(|s| (1..=256).contains(s)).ok_or_else(|| err("meshopt view with bad byteStride"))?;
        let count = m.get("count").and_then(as_usize).ok_or_else(|| err("meshopt view without count"))?;
        let mode = m.get("mode").and_then(Value::as_str).unwrap_or("ATTRIBUTES").to_string();
        let filter = m.get("filter").and_then(Value::as_str).unwrap_or("NONE").to_string();
        let size = count.checked_mul(stride).filter(|&s| s <= MAX_BYTES).ok_or_else(|| err("meshopt view too large"))?;
        let src = self.buffer(m.get("buffer").and_then(as_usize).unwrap_or(0))?;
        let src = src.get(off..off.saturating_add(len)).ok_or_else(|| err("meshopt view out of bounds"))?;
        let mut out = vec![0u8; size];
        // SAFETY: `out` holds exactly count * stride bytes; the decoders validate the input.
        let rc = unsafe {
            match mode.as_str() {
                "ATTRIBUTES" => ffi::meshopt_decodeVertexBuffer(out.as_mut_ptr().cast(), count, stride, src.as_ptr(), src.len()),
                "TRIANGLES" => ffi::meshopt_decodeIndexBuffer(out.as_mut_ptr().cast(), count, stride, src.as_ptr(), src.len()),
                "INDICES" => ffi::meshopt_decodeIndexSequence(out.as_mut_ptr().cast(), count, stride, src.as_ptr(), src.len()),
                other => return Err(CoreError::Unsupported(format!("meshopt mode {other}"))),
            }
        };
        if rc != 0 {
            return Err(err(format!("meshopt decode failed ({mode}, code {rc})")));
        }
        unsafe {
            match filter.as_str() {
                "NONE" => {}
                "OCTAHEDRAL" if stride == 4 || stride == 8 => ffi::meshopt_decodeFilterOct(out.as_mut_ptr().cast(), count, stride),
                "QUATERNION" if stride == 8 => ffi::meshopt_decodeFilterQuat(out.as_mut_ptr().cast(), count, stride),
                "EXPONENTIAL" if stride % 4 == 0 => ffi::meshopt_decodeFilterExp(out.as_mut_ptr().cast(), count, stride),
                "COLOR" if stride == 4 || stride == 8 => ffi::meshopt_decodeFilterColor(out.as_mut_ptr().cast(), count, stride),
                other => return Err(CoreError::Unsupported(format!("meshopt filter {other} with stride {stride}"))),
            }
        }
        Ok(out)
    }

    /// Read an accessor as `f32` components (normalized integers mapped to 0..1 / -1..1).
    /// Returns (flat data, component count).
    fn read_floats(&mut self, acc_i: usize) -> Result<(Vec<f32>, usize)> {
        let acc = self.item("accessors", acc_i)?.clone();
        let count = acc.get("count").and_then(as_usize).ok_or_else(|| err("accessor without count"))?;
        let comps = match acc.get("type").and_then(Value::as_str).unwrap_or("") {
            "SCALAR" => 1,
            "VEC2" => 2,
            "VEC3" => 3,
            "VEC4" => 4,
            "MAT4" => 16,
            t => return Err(CoreError::Unsupported(format!("accessor type {t}"))),
        };
        let ct = acc.get("componentType").and_then(as_usize).unwrap_or(5126);
        let norm = acc.get("normalized").and_then(Value::as_bool).unwrap_or(false);
        let csize = match ct {
            5120 | 5121 => 1,
            5122 | 5123 => 2,
            5125 | 5126 => 4,
            _ => return Err(err(format!("bad componentType {ct}"))),
        };
        let total = count.checked_mul(comps).filter(|&n| n * 4 <= MAX_BYTES).ok_or_else(|| err("accessor too large"))?;
        let mut out = vec![0f32; total];
        if let Some(vi) = acc.get("bufferView").and_then(as_usize) {
            let (data, stride) = self.view(vi)?;
            let elem = comps * csize;
            // glTF aligns matrix columns of 1/2-byte types to 4 bytes; ignored here (no MAT2/3).
            let stride = if stride == 0 { elem } else { stride };
            let base = acc.get("byteOffset").and_then(as_usize).unwrap_or(0);
            if count > 0 {
                let last = base + (count - 1) * stride + elem;
                if last > data.len() {
                    return Err(err(format!("accessor {acc_i} reads past its bufferView")));
                }
            }
            for i in 0..count {
                let e = base + i * stride;
                for c in 0..comps {
                    let o = e + c * csize;
                    let b = &data[o..o + csize];
                    out[i * comps + c] = match (ct, norm) {
                        (5126, _) => f32::from_le_bytes([b[0], b[1], b[2], b[3]]),
                        (5120, true) => (b[0] as i8 as f32 / 127.0).max(-1.0),
                        (5120, false) => b[0] as i8 as f32,
                        (5121, true) => b[0] as f32 / 255.0,
                        (5121, false) => b[0] as f32,
                        (5122, true) => (i16::from_le_bytes([b[0], b[1]]) as f32 / 32767.0).max(-1.0),
                        (5122, false) => i16::from_le_bytes([b[0], b[1]]) as f32,
                        (5123, true) => u16::from_le_bytes([b[0], b[1]]) as f32 / 65535.0,
                        (5123, false) => u16::from_le_bytes([b[0], b[1]]) as f32,
                        (_, true) => u32::from_le_bytes([b[0], b[1], b[2], b[3]]) as f32 / u32::MAX as f32,
                        (_, false) => u32::from_le_bytes([b[0], b[1], b[2], b[3]]) as f32,
                    };
                }
            }
        }
        if acc.get("sparse").is_some() {
            self.log.push(format!("warn: accessor {acc_i} uses sparse storage (not applied)"));
        }
        Ok((out, comps))
    }

    fn read_indices(&mut self, acc_i: usize) -> Result<Vec<u32>> {
        let acc = self.item("accessors", acc_i)?.clone();
        let count = acc.get("count").and_then(as_usize).ok_or_else(|| err("accessor without count"))?;
        let ct = acc.get("componentType").and_then(as_usize).unwrap_or(5125);
        let csize = match ct {
            5121 => 1,
            5123 => 2,
            5125 => 4,
            _ => return Err(err(format!("bad index componentType {ct}"))),
        };
        let vi = acc.get("bufferView").and_then(as_usize).ok_or_else(|| err("index accessor without bufferView"))?;
        let (data, stride) = self.view(vi)?;
        let stride = if stride == 0 { csize } else { stride };
        let base = acc.get("byteOffset").and_then(as_usize).unwrap_or(0);
        if count > 0 && base + (count - 1) * stride + csize > data.len() {
            return Err(err(format!("index accessor {acc_i} reads past its bufferView")));
        }
        Ok((0..count)
            .map(|i| {
                let o = base + i * stride;
                match csize {
                    1 => data[o] as u32,
                    2 => u16::from_le_bytes([data[o], data[o + 1]]) as u32,
                    _ => u32::from_le_bytes([data[o], data[o + 1], data[o + 2], data[o + 3]]),
                }
            })
            .collect())
    }

    /// Decode a glTF image into a scene texture (cached).
    fn image(&mut self, img_i: usize) -> Option<usize> {
        if let Some(r) = self.images.get(&img_i) {
            return *r;
        }
        let r = match self.decode_image(img_i) {
            Ok(t) => {
                self.textures.push(t);
                Some(self.textures.len() - 1)
            }
            Err(e) => {
                self.log.push(format!("warn: image {img_i}: {e}"));
                None
            }
        };
        self.images.insert(img_i, r);
        r
    }

    fn decode_image(&mut self, img_i: usize) -> Result<SceneTexture> {
        let img = self.item("images", img_i)?.clone();
        let uri = img.get("uri").and_then(Value::as_str);
        let bytes: Vec<u8> = match (img.get("bufferView").and_then(as_usize), uri) {
            (Some(v), _) => self.view(v)?.0.to_vec(),
            (None, Some(u)) => load_uri(u, self.base_dir)?,
            _ => return Err(err("image has no data")),
        };
        let name = img
            .get("name")
            .and_then(Value::as_str)
            .map(str::to_string)
            .or_else(|| uri.filter(|u| !u.starts_with("data:")).map(|u| Path::new(&percent_decode(u)).file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default()))
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| format!("image_{img_i}"));
        let is_webp = bytes.len() > 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP";
        let (w, h, rgba, format) = if is_webp {
            let d = webp::Decoder::new(&bytes).decode().ok_or_else(|| err("WebP decode failed"))?;
            let (w, h) = (d.width(), d.height());
            let px: &[u8] = &d;
            let rgba = if d.is_alpha() { px.to_vec() } else { px.chunks_exact(3).flat_map(|p| [p[0], p[1], p[2], 255]).collect() };
            (w, h, rgba, "WebP")
        } else {
            let fmt = image::guess_format(&bytes).map_err(|e| err(format!("unknown image format: {e}")))?;
            let label = match fmt {
                image::ImageFormat::Png => "PNG",
                image::ImageFormat::Jpeg => "JPEG",
                _ => "image",
            };
            let im = image::load_from_memory_with_format(&bytes, fmt).map_err(|e| err(e.to_string()))?.to_rgba8();
            let (w, h) = im.dimensions();
            (w, h, im.into_raw(), label)
        };
        if rgba.len() != (w as usize) * (h as usize) * 4 {
            return Err(err("decoded image size mismatch"));
        }
        Ok(SceneTexture {
            has_alpha: rgba.chunks_exact(4).any(|p| p[3] < 250),
            name,
            width: w,
            height: h,
            format: format.into(),
            source: "embedded".into(),
            rgba: Arc::new(rgba),
            used: true,
            replaced: None,
        })
    }

    /// Resolve a texture info (`{ index, texCoord, extensions }`) to a scene texture.
    fn texture(&mut self, info: &Value) -> Option<usize> {
        let tex = self.arr("textures").get(as_usize(info.get("index")?)?)?.clone();
        let src = tex
            .get("extensions")
            .and_then(|e| e.get("EXT_texture_webp"))
            .and_then(|e| e.get("source"))
            .and_then(as_usize)
            .or_else(|| tex.get("source").and_then(as_usize))?;
        self.image(src)
    }

    fn load_materials(&mut self) {
        let mats = self.arr("materials").to_vec();
        for (i, m) in mats.iter().enumerate() {
            let name = m.get("name").and_then(Value::as_str).map(str::to_string).unwrap_or_else(|| format!("material_{i}"));
            let pbr = m.get("pbrMetallicRoughness");
            let base_color = f32s(pbr.and_then(|p| p.get("baseColorFactor")), [1.0; 4]);
            let metallic = pbr.and_then(|p| p.get("metallicFactor")).and_then(Value::as_f64).unwrap_or(1.0) as f32;
            let roughness = pbr.and_then(|p| p.get("roughnessFactor")).and_then(Value::as_f64).unwrap_or(1.0) as f32;
            let info = pbr.and_then(|p| p.get("baseColorTexture")).cloned();
            let tex = info.as_ref().and_then(|t| self.texture(t));
            let uv_set = info.as_ref().and_then(|t| t.get("texCoord")).and_then(as_usize).unwrap_or(0);
            let xf = info.as_ref().and_then(UvTransform::from_info);
            let alpha = match m.get("alphaMode").and_then(Value::as_str).unwrap_or("OPAQUE") {
                "MASK" => AlphaMode::Mask((m.get("alphaCutoff").and_then(Value::as_f64).unwrap_or(0.5).clamp(0.0, 1.0) * 255.0).round() as u8),
                "BLEND" => AlphaMode::Blend,
                _ => AlphaMode::Opaque,
            };
            let mut slots = Vec::new();
            if let Some(t) = tex {
                slots.push(TextureSlot { param: "baseColorTexture".into(), texture: self.textures[t].name.clone(), status: TextureStatus::Found("embedded".into()) });
            }
            let unlit = m.get("extensions").and_then(|e| e.get("KHR_materials_unlit")).is_some();
            let material = Material {
                name,
                shader: if unlit { "glTF unlit".into() } else { "glTF PBR".into() },
                base_color,
                base_color_texture: tex,
                metallic: metallic.clamp(0.0, 1.0),
                roughness: roughness.clamp(0.0, 1.0),
                alpha,
                double_sided: m.get("doubleSided").and_then(Value::as_bool).unwrap_or(false),
                slots,
                paint: None,
                livery: None,
            };
            self.materials.push((material, xf, uv_set));
        }
    }

    fn build(&mut self, name: &str) -> Result<Scene> {
        self.load_materials();
        let mut scene = Scene { name: name.to_string(), ..Default::default() };
        // Primitives without a material share one default (added lazily).
        let mut default_mat: Option<usize> = None;
        scene.materials = self.materials.iter().map(|(m, _, _)| m.clone()).collect();

        let roots: Vec<usize> = {
            let scenes = self.arr("scenes");
            let si = self.doc.get("scene").and_then(as_usize).unwrap_or(0);
            match scenes.get(si).and_then(|s| s.get("nodes")).and_then(Value::as_array) {
                Some(n) => n.iter().filter_map(as_usize).collect(),
                None => {
                    // No scene: use every node that is nobody's child.
                    let nodes = self.arr("nodes");
                    let mut is_child = vec![false; nodes.len()];
                    for n in nodes {
                        for c in n.get("children").and_then(Value::as_array).into_iter().flatten().filter_map(as_usize) {
                            if let Some(f) = is_child.get_mut(c) {
                                *f = true;
                            }
                        }
                    }
                    (0..nodes.len()).filter(|&i| !is_child[i]).collect()
                }
            }
        };

        // Walk the node tree: (node, world matrix, parent name, depth).
        let mut stack: Vec<(usize, Mat4, Option<String>, usize)> = roots.into_iter().rev().map(|n| (n, Mat4::IDENTITY, None, 0)).collect();
        let mut visited = vec![false; self.arr("nodes").len()];
        let mut used_names: HashMap<String, usize> = HashMap::new();
        let mut skipped_modes = 0usize;
        while let Some((ni, parent, parent_name, depth)) = stack.pop() {
            if visited.get(ni).copied().unwrap_or(true) {
                continue; // out of range or a cycle
            }
            visited[ni] = true;
            let node = self.item("nodes", ni)?.clone();
            let local = if let Some(m) = node.get("matrix") {
                Mat4::from_cols_array(&f32s(Some(m), Mat4::IDENTITY.to_cols_array()))
            } else {
                let t = f32s(node.get("translation"), [0.0; 3]);
                let r = f32s(node.get("rotation"), [0.0, 0.0, 0.0, 1.0]);
                let s = f32s(node.get("scale"), [1.0; 3]);
                Mat4::from_scale_rotation_translation(Vec3::from(s), Quat::from_array(r).normalize(), Vec3::from(t))
            };
            let world = parent * local;
            let node_name = node.get("name").and_then(Value::as_str).map(str::to_string).unwrap_or_else(|| format!("node_{ni}"));

            for c in node.get("children").and_then(Value::as_array).into_iter().flatten().rev().filter_map(as_usize) {
                stack.push((c, world, Some(node_name.clone()), depth + 1));
            }
            // Group nodes (children, no mesh) keep their origin as a pivot, so re-exports animate.
            if node.get("mesh").is_none() && depth >= 1 && !scene.bones.contains(&node_name) {
                let o = world.transform_point3(Vec3::ZERO);
                scene.bones.push(node_name.clone());
                scene.bone_pivots.push(o.to_array());
            }
            let Some(mi) = node.get("mesh").and_then(as_usize) else { continue };
            let mesh = self.item("meshes", mi)?.clone();
            let group = if depth >= 2 { parent_name.clone().unwrap_or_else(|| node_name.clone()) } else { node_name.clone() };
            let normal_m = Mat3::from_mat4(world).inverse().transpose();
            let flip = world.determinant() < 0.0;
            let prims = mesh.get("primitives").and_then(Value::as_array).cloned().unwrap_or_default();
            let multi = prims.len() > 1;
            for (pi, prim) in prims.iter().enumerate() {
                let mode = prim.get("mode").and_then(as_usize).unwrap_or(4);
                if !(4..=6).contains(&mode) {
                    skipped_modes += 1;
                    continue;
                }
                let attrs = prim.get("attributes").cloned().unwrap_or(Value::Null);
                let Some(pos_i) = attrs.get("POSITION").and_then(as_usize) else { continue };
                let (pos, pc) = self.read_floats(pos_i)?;
                if pc != 3 {
                    return Err(err("POSITION must be VEC3"));
                }
                let n = pos.len() / 3;
                let positions: Vec<[f32; 3]> = pos.chunks_exact(3).map(|p| world.transform_point3(Vec3::new(p[0], p[1], p[2])).to_array()).collect();

                let mut indices = match prim.get("indices").and_then(as_usize) {
                    Some(i) => self.read_indices(i)?,
                    None => (0..n as u32).collect(),
                };
                indices = match mode {
                    5 => (2..indices.len()).flat_map(|i| if i % 2 == 0 { [indices[i - 2], indices[i - 1], indices[i]] } else { [indices[i - 1], indices[i - 2], indices[i]] }).collect(),
                    6 => (2..indices.len()).flat_map(|i| [indices[0], indices[i - 1], indices[i]]).collect(),
                    _ => indices,
                };
                indices.truncate(indices.len() / 3 * 3);
                if indices.iter().any(|&i| i as usize >= n) {
                    self.log.push(format!("warn: {node_name}: out-of-range indices dropped"));
                    indices = indices.chunks_exact(3).filter(|t| t.iter().all(|&i| (i as usize) < n)).flatten().copied().collect();
                }
                if flip {
                    for t in indices.chunks_exact_mut(3) {
                        t.swap(1, 2);
                    }
                }

                let normals = match attrs.get("NORMAL").and_then(as_usize) {
                    Some(i) => {
                        let (v, _) = self.read_floats(i)?;
                        v.chunks_exact(3).map(|p| (normal_m * Vec3::new(p[0], p[1], p[2])).normalize_or_zero().to_array()).collect()
                    }
                    None => smooth_normals(&positions, &indices),
                };

                let gl_mat = prim.get("material").and_then(as_usize).filter(|&m| m < self.materials.len());
                let (xf, uv_set) = gl_mat.map(|m| (self.materials[m].1, self.materials[m].2)).unwrap_or((None, 0));
                let read_uv = |me: &mut Self, set: usize| -> Result<Option<Vec<[f32; 2]>>> {
                    let Some(i) = attrs.get(format!("TEXCOORD_{set}")).and_then(as_usize) else { return Ok(None) };
                    let (v, _) = me.read_floats(i)?;
                    Ok(Some(v.chunks_exact(2).map(|p| [p[0], p[1]]).collect()))
                };
                let base_set = xf.and_then(|x| x.tex_coord).unwrap_or(uv_set);
                let mut uvs = read_uv(self, base_set)?.unwrap_or_else(|| vec![[0.0, 0.0]; n]);
                if let Some(x) = xf {
                    for uv in &mut uvs {
                        *uv = x.apply(*uv);
                    }
                }
                let uvs1 = if base_set == 0 { read_uv(self, 1)? } else { read_uv(self, 0)? };
                let colors = match attrs.get("COLOR_0").and_then(as_usize) {
                    Some(i) => {
                        let (v, c) = self.read_floats(i)?;
                        let q = |x: f32| (x.clamp(0.0, 1.0) * 255.0).round() as u8;
                        Some(v.chunks_exact(c.max(1)).map(|p| [q(p[0]), q(*p.get(1).unwrap_or(&1.0)), q(*p.get(2).unwrap_or(&1.0)), if c == 4 { q(p[3]) } else { 255 }]).collect())
                    }
                    None => None,
                };

                let material = match gl_mat {
                    Some(m) => m,
                    None => *default_mat.get_or_insert_with(|| {
                        scene.materials.push(default_material());
                        scene.materials.len() - 1
                    }),
                };
                let base = if multi { format!("{node_name}_{pi}") } else { node_name.clone() };
                let k = used_names.entry(base.clone()).or_insert(0);
                *k += 1;
                let part_name = if *k == 1 { base } else { format!("{base}_{k}") };
                let category = PartCategory::classify(&group, &scene.materials[material].name);
                scene.parts.push(MeshPart {
                    name: part_name,
                    group: group.clone(),
                    bone: group.clone(),
                    category,
                    material,
                    positions,
                    normals,
                    uvs,
                    uvs1: uvs1.filter(|u| u.len() == n),
                    colors: colors.filter(|c: &Vec<[u8; 4]>| c.len() == n),
                    indices,
                });
            }
        }
        if skipped_modes > 0 {
            self.log.push(format!("warn: skipped {skipped_modes} point/line primitive(s)"));
        }
        if scene.parts.is_empty() {
            return Err(err("the file has no triangle meshes"));
        }
        // Only keep pivots for groups that actually hold geometry.
        let keep: Vec<bool> = scene.bones.iter().map(|b| scene.parts.iter().any(|p| &p.group == b)).collect();
        let mut k = keep.iter();
        scene.bones.retain(|_| *k.next().unwrap());
        let mut k = keep.iter();
        scene.bone_pivots.retain(|_| *k.next().unwrap());

        scene.textures = std::mem::take(&mut self.textures);
        scene.log = std::mem::take(&mut self.log);
        scene.log.insert(
            0,
            format!(
                "imported {name}: {} part(s), {} material(s), {} texture(s), {} triangles",
                scene.parts.len(),
                scene.materials.len(),
                scene.textures.len(),
                scene.triangle_count()
            ),
        );
        Ok(scene)
    }
}

fn default_material() -> Material {
    Material {
        name: "default".into(),
        shader: "glTF PBR".into(),
        base_color: [0.8, 0.8, 0.8, 1.0],
        base_color_texture: None,
        metallic: 0.0,
        roughness: 0.6,
        alpha: AlphaMode::Opaque,
        double_sided: false,
        slots: Vec::new(),
        paint: None,
        livery: None,
    }
}

fn smooth_normals(positions: &[[f32; 3]], indices: &[u32]) -> Vec<[f32; 3]> {
    let mut acc = vec![Vec3::ZERO; positions.len()];
    for t in indices.chunks_exact(3) {
        let [a, b, c] = [t[0] as usize, t[1] as usize, t[2] as usize];
        let (pa, pb, pc) = (Vec3::from(positions[a]), Vec3::from(positions[b]), Vec3::from(positions[c]));
        let n = (pb - pa).cross(pc - pa);
        acc[a] += n;
        acc[b] += n;
        acc[c] += n;
    }
    acc.into_iter().map(|n| n.normalize_or(Vec3::Y).to_array()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_roundtrip() {
        assert_eq!(base64_decode("aGVsbG8=").unwrap(), b"hello");
        assert_eq!(base64_decode("aGk").unwrap(), b"hi");
    }

    #[test]
    fn minimal_gltf_triangle() {
        // One triangle, float positions in a data URI, node translated by +1 on X.
        let mut bin = Vec::new();
        for v in [[0f32, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]] {
            for c in v {
                bin.extend_from_slice(&c.to_le_bytes());
            }
        }
        let b64: String = {
            const T: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
            bin.chunks(3)
                .flat_map(|c| {
                    let n = (c[0] as u32) << 16 | (*c.get(1).unwrap_or(&0) as u32) << 8 | *c.get(2).unwrap_or(&0) as u32;
                    let s: Vec<char> = (0..4).map(|i| T[(n >> (18 - 6 * i) & 63) as usize] as char).collect();
                    let keep = c.len() + 1;
                    s.into_iter().enumerate().map(move |(i, ch)| if i < keep { ch } else { '=' })
                })
                .collect()
        };
        let json = format!(
            r#"{{"asset":{{"version":"2.0"}},"scene":0,"scenes":[{{"nodes":[0]}}],
            "nodes":[{{"name":"tri","mesh":0,"translation":[1,0,0]}}],
            "meshes":[{{"primitives":[{{"attributes":{{"POSITION":0}}}}]}}],
            "accessors":[{{"bufferView":0,"componentType":5126,"count":3,"type":"VEC3"}}],
            "bufferViews":[{{"buffer":0,"byteLength":36}}],
            "buffers":[{{"byteLength":36,"uri":"data:application/octet-stream;base64,{b64}"}}]}}"#
        );
        let s = parse_gltf(json.as_bytes(), None, "t").unwrap();
        assert_eq!(s.parts.len(), 1);
        assert_eq!(s.triangle_count(), 1);
        assert_eq!(s.parts[0].positions[1], [2.0, 0.0, 0.0]);
        assert!((s.parts[0].normals[0][2] - 1.0).abs() < 1e-5);
    }
}
