//! glTF 2.0 binary (.glb) export with embedded textures.
//!
//! The standard export is lossless (float attributes, PNG). With [`ExportOptions::web`] set,
//! the same writer produces a three.js-ready file: quantized attributes
//! (`KHR_mesh_quantization`), meshoptimizer-compressed buffers (`EXT_meshopt_compression`),
//! resized WebP/JPEG textures, and hinge pivots plus animation clips for doors, bonnet, boot
//! and wheels. Geometry simplification runs beforehand in [`super::optimize`].

use std::collections::{BTreeMap, HashMap};
use std::io::Cursor;

use byteorder::{LittleEndian, WriteBytesExt};
use std::path::Path;

use gltf_json as json;
use json::validation::{Checked::Valid, USize64};
use serde_json::{json as js, Value};

use super::error::{CoreError, Result};
use super::optimize::{hinge_for_bone, Hinge, TexFormat, WebOptions};
use super::scene::{AlphaMode, Scene};

const GLB_MAGIC: u32 = 0x4654_6C67; // "glTF"
const CHUNK_JSON: u32 = 0x4E4F_534A; // "JSON"
const CHUNK_BIN: u32 = 0x004E_4942; // "BIN\0"

#[derive(Debug, Clone, Copy)]
pub struct ExportOptions {
    /// Export vertex colours as `COLOR_0`. Off by default: GTA uses them as masks
    /// (dirt/AO), and glTF viewers multiply them into the base colour.
    pub vertex_colors: bool,
    /// Web / three.js encoding. `None` = standard lossless export.
    pub web: Option<WebOptions>,
}

impl Default for ExportOptions {
    fn default() -> Self {
        Self { vertex_colors: false, web: None }
    }
}

/// Encode RGBA8 pixels as PNG.
pub fn encode_png(width: u32, height: u32, rgba: &[u8]) -> Result<Vec<u8>> {
    let img = image::RgbaImage::from_raw(width, height, rgba.to_vec())
        .ok_or_else(|| CoreError::Format(format!("RGBA buffer does not match {width}x{height}")))?;
    let mut out = Cursor::new(Vec::new());
    img.write_to(&mut out, image::ImageFormat::Png).map_err(|e| CoreError::Format(format!("PNG encode: {e}")))?;
    Ok(out.into_inner())
}

/// An encoded image ready to embed.
struct EncodedImage {
    bytes: Vec<u8>,
    mime: &'static str,
    webp: bool,
}

/// Encode a texture for export: PNG for the standard export; resized WebP / JPEG / PNG for web.
fn encode_texture(width: u32, height: u32, rgba: &[u8], has_alpha: bool, web: Option<&WebOptions>) -> Result<EncodedImage> {
    let Some(w) = web else {
        return Ok(EncodedImage { bytes: encode_png(width, height, rgba)?, mime: "image/png", webp: false });
    };
    // Halve until it fits, so power-of-two textures stay power-of-two (mipmaps on WebGL1).
    let (mut tw, mut th) = (width, height);
    if w.max_texture > 0 {
        while tw.max(th) > w.max_texture && tw > 1 && th > 1 {
            tw /= 2;
            th /= 2;
        }
    }
    let resized;
    let px: &[u8] = if (tw, th) != (width, height) {
        let img = image::RgbaImage::from_raw(width, height, rgba.to_vec())
            .ok_or_else(|| CoreError::Format(format!("RGBA buffer does not match {width}x{height}")))?;
        resized = image::imageops::resize(&img, tw, th, image::imageops::FilterType::Lanczos3).into_raw();
        &resized
    } else {
        rgba
    };
    let q = w.tex_quality.clamp(50, 100);
    match w.tex_format {
        TexFormat::WebP => {
            // Opaque materials: drop alpha entirely (GTA keeps masks there, not transparency).
            let rgb;
            let (data, layout) = if has_alpha {
                (px, webp::PixelLayout::Rgba)
            } else {
                rgb = px.chunks_exact(4).flat_map(|p| [p[0], p[1], p[2]]).collect::<Vec<u8>>();
                (&rgb[..], webp::PixelLayout::Rgb)
            };
            let mut cfg = webp::WebPConfig::new().map_err(|_| CoreError::Format("WebP config".into()))?;
            cfg.quality = q as f32;
            cfg.lossless = (q >= 100) as i32;
            cfg.alpha_quality = 100;
            // Keep RGB under alpha = 0: libwebp otherwise flattens it, and masked GTA textures
            // keep visible colour there.
            cfg.exact = 1;
            cfg.method = 5;
            let mem = webp::Encoder::new(data, layout, tw, th).encode_advanced(&cfg).map_err(|e| CoreError::Format(format!("WebP encode: {e:?}")))?;
            Ok(EncodedImage { bytes: mem.to_vec(), mime: "image/webp", webp: true })
        }
        TexFormat::JpegPng if !has_alpha => {
            let rgb: Vec<u8> = px.chunks_exact(4).flat_map(|p| [p[0], p[1], p[2]]).collect();
            let mut out = Vec::new();
            image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, q)
                .encode(&rgb, tw, th, image::ExtendedColorType::Rgb8)
                .map_err(|e| CoreError::Format(format!("JPEG encode: {e}")))?;
            Ok(EncodedImage { bytes: out, mime: "image/jpeg", webp: false })
        }
        _ => Ok(EncodedImage { bytes: encode_png(tw, th, px)?, mime: "image/png", webp: false }),
    }
}

struct BinBuilder {
    data: Vec<u8>,
    views: Vec<json::buffer::View>,
    /// Compress vertex/index views with `EXT_meshopt_compression`.
    meshopt: bool,
    /// Size of the uncompressed fallback buffer (buffer 1) that compressed views point into.
    fallback_len: usize,
    /// `EXT_meshopt_compression` objects, by buffer view index.
    view_ext: Vec<(usize, Value)>,
}

impl BinBuilder {
    fn align(&mut self) {
        while self.data.len() % 4 != 0 {
            self.data.push(0);
        }
    }

    fn push(&mut self, bytes: &[u8], target: Option<json::buffer::Target>) -> json::Index<json::buffer::View> {
        self.align();
        let offset = self.data.len();
        self.data.extend_from_slice(bytes);
        self.views.push(json::buffer::View {
            buffer: json::Index::new(0),
            byte_length: USize64::from(bytes.len()),
            byte_offset: Some(USize64::from(offset)),
            byte_stride: None,
            extensions: None,
            extras: Default::default(),
            name: None,
            target: target.map(Valid),
        });
        json::Index::new(self.views.len() as u32 - 1)
    }

    /// Push a compressed view: the payload goes into buffer 0, the view itself addresses the
    /// fallback buffer 1, as `EXT_meshopt_compression` requires.
    fn push_compressed(&mut self, encoded: &[u8], raw_len: usize, stride: usize, count: usize, mode: &str, vertex_stride: Option<usize>, target: json::buffer::Target) -> json::Index<json::buffer::View> {
        self.align();
        let off = self.data.len();
        self.data.extend_from_slice(encoded);
        let fb_off = self.fallback_len;
        self.fallback_len += raw_len.div_ceil(4) * 4;
        self.views.push(json::buffer::View {
            buffer: json::Index::new(1),
            byte_length: USize64::from(raw_len),
            byte_offset: Some(USize64::from(fb_off)),
            byte_stride: vertex_stride.map(json::buffer::Stride),
            extensions: None,
            extras: Default::default(),
            name: None,
            target: Some(Valid(target)),
        });
        let idx = self.views.len() - 1;
        self.view_ext.push((idx, js!({ "buffer": 0, "byteOffset": off, "byteLength": encoded.len(), "byteStride": stride, "mode": mode, "count": count })));
        json::Index::new(idx as u32)
    }

    /// Vertex attribute stream (`stride` bytes per vertex, a multiple of 4).
    fn push_vertex(&mut self, bytes: &[u8], stride: usize, explicit_stride: bool) -> json::Index<json::buffer::View> {
        let count = bytes.len() / stride;
        if self.meshopt {
            let encoded = match stride {
                4 => encode_vertices::<4>(bytes),
                8 => encode_vertices::<8>(bytes),
                12 => encode_vertices::<12>(bytes),
                16 => encode_vertices::<16>(bytes),
                _ => None,
            };
            if let Some(enc) = encoded {
                return self.push_compressed(&enc, bytes.len(), stride, count, "ATTRIBUTES", Some(stride), json::buffer::Target::ArrayBuffer);
            }
        }
        let v = self.push(bytes, Some(json::buffer::Target::ArrayBuffer));
        if explicit_stride {
            self.views[v.value()].byte_stride = Some(json::buffer::Stride(stride));
        }
        v
    }

    /// Triangle index buffer, written as u16 when it fits.
    fn push_indices(&mut self, indices: &[u32], vertex_count: usize) -> (json::Index<json::buffer::View>, json::accessor::ComponentType) {
        use json::accessor::ComponentType as CT;
        let small = vertex_count <= u16::MAX as usize;
        let (raw, stride, ct): (Vec<u8>, usize, CT) = if small {
            let idx: Vec<u16> = indices.iter().map(|&i| i as u16).collect();
            (bytemuck::cast_slice(&idx).to_vec(), 2, CT::U16)
        } else {
            (bytemuck::cast_slice(indices).to_vec(), 4, CT::U32)
        };
        if self.meshopt && indices.len() % 3 == 0 && !indices.is_empty() {
            if let Ok(enc) = meshopt::encode_index_buffer(indices, vertex_count) {
                return (self.push_compressed(&enc, raw.len(), stride, indices.len(), "TRIANGLES", None, json::buffer::Target::ElementArrayBuffer), ct);
            }
        }
        (self.push(&raw, Some(json::buffer::Target::ElementArrayBuffer)), ct)
    }
}

/// meshopt vertex codec v0: decodable by every MeshoptDecoder, including older three.js builds.
fn encode_vertices<const N: usize>(bytes: &[u8]) -> Option<Vec<u8>> {
    let verts: &[[u8; N]] = bytemuck::try_cast_slice(bytes).ok()?;
    meshopt::encode_vertex_buffer_level(verts, 2, Some(0)).ok()
}

fn accessor(
    view: json::Index<json::buffer::View>,
    count: usize,
    ct: json::accessor::ComponentType,
    ty: json::accessor::Type,
    normalized: bool,
    minmax: Option<([f32; 3], [f32; 3])>,
) -> json::Accessor {
    json::Accessor {
        buffer_view: Some(view),
        byte_offset: Some(USize64(0)),
        count: USize64::from(count),
        component_type: Valid(json::accessor::GenericComponentType(ct)),
        extensions: None,
        extras: Default::default(),
        type_: Valid(ty),
        min: minmax.map(|(mn, _)| json::Value::from(mn.to_vec())),
        max: minmax.map(|(_, mx)| json::Value::from(mx.to_vec())),
        name: None,
        normalized,
        sparse: None,
    }
}

/// An animated group node (pivot at the bone origin).
struct Animated {
    node: u32,
    hinge: Hinge,
    pivot: [f32; 3],
    /// Centre of the group's geometry, to decide which way the part swings.
    center: [f32; 3],
}

/// Build a `.glb` from a scene. `visible[i]` filters parts (all parts if `None`).
pub fn export_glb(scene: &Scene, visible: Option<&[bool]>, opts: &ExportOptions) -> Result<Vec<u8>> {
    let parts: Vec<_> = scene
        .parts
        .iter()
        .enumerate()
        .filter(|(i, p)| visible.is_none_or(|v| v.get(*i).copied().unwrap_or(true)) && !p.indices.is_empty())
        .map(|(_, p)| p)
        .collect();
    if parts.is_empty() {
        return Err(CoreError::Format("nothing to export (no visible geometry)".into()));
    }
    let web = opts.web.as_ref();
    let quantize = web.is_some_and(|w| w.quantize);
    let animate = web.is_some_and(|w| w.animations);

    let mut root = json::Root {
        asset: json::Asset {
            generator: Some(concat!("RPF2GLB ", env!("CARGO_PKG_VERSION")).into()),
            version: "2.0".into(),
            ..Default::default()
        },
        ..Default::default()
    };
    let mut bin = BinBuilder { data: Vec::new(), views: Vec::new(), meshopt: web.is_some_and(|w| w.meshopt), fallback_len: 0, view_ext: Vec::new() };
    let mut webp_textures: Vec<u32> = Vec::new();
    let livery_max = web.map(|w| if w.max_texture == 0 { 4096 } else { w.max_texture.min(4096) }).unwrap_or(4096);

    // Materials and textures actually referenced by exported parts.
    let mut mat_map: HashMap<usize, json::Index<json::Material>> = HashMap::new();
    let mut tex_map: HashMap<usize, json::Index<json::Texture>> = HashMap::new();
    let sampler = root.push(json::texture::Sampler {
        mag_filter: Some(Valid(json::texture::MagFilter::Linear)),
        min_filter: Some(Valid(json::texture::MinFilter::LinearMipmapLinear)),
        wrap_s: Valid(json::texture::WrappingMode::Repeat),
        wrap_t: Valid(json::texture::WrappingMode::Repeat),
        ..Default::default()
    });
    let mut push_texture = |root: &mut json::Root, bin: &mut BinBuilder, name: String, img: EncodedImage| -> json::Index<json::Texture> {
        let view = bin.push(&img.bytes, None);
        let image = root.push(json::Image {
            buffer_view: Some(view),
            mime_type: Some(json::image::MimeType(img.mime.into())),
            name: Some(name.clone()),
            uri: None,
            extensions: None,
            extras: Default::default(),
        });
        let tex = root.push(json::Texture { name: Some(name), sampler: Some(sampler), source: image, extensions: None, extras: Default::default() });
        if img.webp {
            webp_textures.push(tex.value() as u32);
        }
        tex
    };

    // Textures whose alpha some exported material really uses (mask / blend). Elsewhere GTA's
    // alpha channel holds masks, and web encoders would destroy the colour under alpha = 0.
    let alpha_used: std::collections::HashSet<usize> = parts
        .iter()
        .map(|p| &scene.materials[p.material])
        .filter(|m| m.alpha != AlphaMode::Opaque)
        .filter_map(|m| m.base_color_texture)
        .collect();

    for p in &parts {
        if mat_map.contains_key(&p.material) {
            continue;
        }
        let m = &scene.materials[p.material];
        // Livery: bake paint colour + vinyl into one texture (mapped with the second UV set).
        if let (Some(li), Some(paint)) = (m.livery, scene.paint_for(m)) {
            let (w, h, rgba) = super::scene::composite_livery(paint.rgb, &scene.textures[li], livery_max);
            let img = encode_texture(w, h, &rgba, false, web)?;
            let tex = push_texture(&mut root, &mut bin, format!("{}_livery", m.name), img);
            let mi = root.push(json::Material {
                name: Some(m.name.clone()),
                alpha_mode: Valid(json::material::AlphaMode::Opaque),
                double_sided: m.double_sided,
                pbr_metallic_roughness: json::material::PbrMetallicRoughness {
                    base_color_factor: json::material::PbrBaseColorFactor([1.0, 1.0, 1.0, 1.0]),
                    base_color_texture: Some(json::texture::Info { index: tex, tex_coord: 0, extensions: None, extras: Default::default() }),
                    metallic_factor: json::material::StrengthFactor(m.metallic),
                    roughness_factor: json::material::StrengthFactor(m.roughness),
                    metallic_roughness_texture: None,
                    extensions: None,
                    extras: Default::default(),
                },
                ..Default::default()
            });
            mat_map.insert(p.material, mi);
            continue;
        }
        let base_tex = match m.base_color_texture {
            Some(ti) => {
                let idx = match tex_map.get(&ti) {
                    Some(i) => *i,
                    None => {
                        let t = &scene.textures[ti];
                        let img = encode_texture(t.width, t.height, &t.rgba, t.has_alpha && (web.is_none() || alpha_used.contains(&ti)), web)?;
                        let tex = push_texture(&mut root, &mut bin, t.name.clone(), img);
                        tex_map.insert(ti, tex);
                        tex
                    }
                };
                Some(json::texture::Info { index: idx, tex_coord: 0, extensions: None, extras: Default::default() })
            }
            None => None,
        };
        let (alpha_mode, alpha_cutoff) = match m.alpha {
            AlphaMode::Opaque => (json::material::AlphaMode::Opaque, None),
            AlphaMode::Mask(c) => (json::material::AlphaMode::Mask, Some(json::material::AlphaCutoff(c as f32 / 255.0))),
            AlphaMode::Blend => (json::material::AlphaMode::Blend, None),
        };
        let mi = root.push(json::Material {
            name: Some(m.name.clone()),
            alpha_mode: Valid(alpha_mode),
            alpha_cutoff,
            double_sided: m.double_sided,
            pbr_metallic_roughness: json::material::PbrMetallicRoughness {
                base_color_factor: json::material::PbrBaseColorFactor(m.base_color),
                base_color_texture: base_tex,
                metallic_factor: json::material::StrengthFactor(m.metallic),
                roughness_factor: json::material::StrengthFactor(m.roughness),
                metallic_roughness_texture: None,
                extensions: None,
                extras: Default::default(),
            },
            ..Default::default()
        });
        mat_map.insert(p.material, mi);
    }

    // Hinge pivots: one per animatable group (all parts of a group share a bone). The group
    // node sits at the bone origin, so rotating it in three.js swings the part on its hinge.
    let mut group_pivot: HashMap<String, [f32; 3]> = HashMap::new();
    let mut group_bounds: HashMap<String, ([f32; 3], [f32; 3])> = HashMap::new();
    if animate {
        for p in &parts {
            if !group_pivot.contains_key(&p.group) {
                if let (Some(_), Some(pv)) = (hinge_for_bone(&p.bone), scene.bone_pivot(&p.bone)) {
                    group_pivot.insert(p.group.clone(), pv);
                }
            }
            if let Some((mn, mx)) = p.bounds() {
                let e = group_bounds.entry(p.group.clone()).or_insert((mn, mx));
                for k in 0..3 {
                    e.0[k] = e.0[k].min(mn[k]);
                    e.1[k] = e.1[k].max(mx[k]);
                }
            }
        }
    }

    // Meshes: one node per part, grouped under one node per toggle group.
    use json::accessor::{ComponentType as CT, Type as Ty};
    let mut group_nodes: BTreeMap<String, Vec<json::Index<json::Node>>> = BTreeMap::new();
    let mut group_order: Vec<String> = Vec::new();
    for p in &parts {
        let n = p.positions.len();
        let pivot = group_pivot.get(&p.group).copied().unwrap_or([0.0; 3]);
        let mut attributes = BTreeMap::new();
        let mut node_translation = [-pivot[0], -pivot[1], -pivot[2]];
        let mut node_scale: Option<[f32; 3]> = None;

        if quantize {
            // 16-bit positions in the part's own box; the node transform restores metres.
            let (mn, mx) = p.bounds().unwrap_or(([0.0; 3], [0.0; 3]));
            let extent = (0..3).map(|k| mx[k] - mn[k]).fold(0.0f32, f32::max).max(1e-6);
            let s = extent / 65535.0;
            let mut qmin = [u16::MAX; 3];
            let mut qmax = [0u16; 3];
            let q: Vec<[u16; 4]> = p
                .positions
                .iter()
                .map(|v| {
                    let mut o = [0u16; 4];
                    for k in 0..3 {
                        o[k] = ((v[k] - mn[k]) / s).round().clamp(0.0, 65535.0) as u16;
                        qmin[k] = qmin[k].min(o[k]);
                        qmax[k] = qmax[k].max(o[k]);
                    }
                    o
                })
                .collect();
            let v = bin.push_vertex(bytemuck::cast_slice(&q), 8, true);
            let mm = (qmin.map(|x| x as f32), qmax.map(|x| x as f32));
            attributes.insert(Valid(json::mesh::Semantic::Positions), root.push(accessor(v, n, CT::U16, Ty::Vec3, false, Some(mm))));
            node_translation = [mn[0] - pivot[0], mn[1] - pivot[1], mn[2] - pivot[2]];
            node_scale = Some([s; 3]);
        } else {
            let v = bin.push_vertex(bytemuck::cast_slice(&p.positions), 12, false);
            attributes.insert(Valid(json::mesh::Semantic::Positions), root.push(accessor(v, n, CT::F32, Ty::Vec3, false, p.bounds())));
        }

        if p.normals.len() == n {
            if quantize {
                let q: Vec<[i8; 4]> = p.normals.iter().map(|v| [(v[0] * 127.0).round() as i8, (v[1] * 127.0).round() as i8, (v[2] * 127.0).round() as i8, 0]).collect();
                let v = bin.push_vertex(bytemuck::cast_slice(&q), 4, true);
                attributes.insert(Valid(json::mesh::Semantic::Normals), root.push(accessor(v, n, CT::I8, Ty::Vec3, true, None)));
            } else {
                let v = bin.push_vertex(bytemuck::cast_slice(&p.normals), 12, false);
                attributes.insert(Valid(json::mesh::Semantic::Normals), root.push(accessor(v, n, CT::F32, Ty::Vec3, false, None)));
            }
        }
        // Liveried paint parts sample their baked texture with the second UV set.
        // UVs stay float: GTA tiles textures well outside 0..1.
        let livery_uv = scene.materials[p.material].livery.is_some() && scene.materials[p.material].paint.is_some();
        let uvs: &Vec<[f32; 2]> = match (&p.uvs1, livery_uv) {
            (Some(u1), true) if u1.len() == n => u1,
            _ => &p.uvs,
        };
        if uvs.len() == n {
            let v = bin.push_vertex(bytemuck::cast_slice(uvs), 8, false);
            attributes.insert(Valid(json::mesh::Semantic::TexCoords(0)), root.push(accessor(v, n, CT::F32, Ty::Vec2, false, None)));
        }
        if opts.vertex_colors {
            if let Some(c) = p.colors.as_ref().filter(|c| c.len() == n) {
                let v = bin.push_vertex(bytemuck::cast_slice(c), 4, false);
                attributes.insert(Valid(json::mesh::Semantic::Colors(0)), root.push(accessor(v, n, CT::U8, Ty::Vec4, true, None)));
            }
        }

        let (iv, ict) = bin.push_indices(&p.indices, n);
        let indices = root.push(accessor(iv, p.indices.len(), ict, Ty::Scalar, false, None));

        let mesh = root.push(json::Mesh {
            name: Some(p.name.clone()),
            primitives: vec![json::mesh::Primitive {
                attributes,
                indices: Some(indices),
                material: mat_map.get(&p.material).copied(),
                mode: Valid(json::mesh::Mode::Triangles),
                targets: None,
                extensions: None,
                extras: Default::default(),
            }],
            weights: None,
            extensions: None,
            extras: Default::default(),
        });
        let translation = (node_translation != [0.0; 3]).then_some(node_translation);
        let node = root.push(json::Node { name: Some(p.name.clone()), mesh: Some(mesh), translation, scale: node_scale, ..Default::default() });
        if !group_nodes.contains_key(&p.group) {
            group_order.push(p.group.clone());
        }
        group_nodes.entry(p.group.clone()).or_default().push(node);
    }

    let mut children = Vec::new();
    let mut animated: Vec<Animated> = Vec::new();
    for g in group_order {
        let kids = group_nodes.remove(&g).unwrap_or_default();
        let pivot = group_pivot.get(&g).copied();
        let node = root.push(json::Node { name: Some(g.clone()), children: Some(kids), translation: pivot, ..Default::default() });
        if let Some(pv) = pivot {
            let bone = parts.iter().find(|p| p.group == g).map(|p| p.bone.as_str()).unwrap_or("");
            if let Some(hinge) = hinge_for_bone(bone) {
                let (mn, mx) = group_bounds.get(&g).copied().unwrap_or((pv, pv));
                let center = [(mn[0] + mx[0]) * 0.5, (mn[1] + mx[1]) * 0.5, (mn[2] + mx[2]) * 0.5];
                animated.push(Animated { node: node.value() as u32, hinge, pivot: pv, center });
            }
        }
        children.push(node);
    }
    let top = root.push(json::Node {
        name: Some(if scene.name.is_empty() { "vehicle".into() } else { scene.name.clone() }),
        children: Some(children),
        ..Default::default()
    });
    let sc = root.push(json::Scene { name: Some(scene.name.clone()), nodes: vec![top], extensions: None, extras: Default::default() });
    root.scene = Some(sc);

    let animations = build_animations(&mut root, &mut bin, &animated);

    bin.align();
    root.buffer_views = std::mem::take(&mut bin.views);
    root.buffers = vec![json::Buffer {
        byte_length: USize64::from(bin.data.len()),
        name: None,
        uri: None,
        extensions: None,
        extras: Default::default(),
    }];

    // Extensions gltf-json has no types for are patched into the JSON tree.
    let mut doc = serde_json::to_value(&root).map_err(|e| CoreError::Format(format!("glTF JSON: {e}")))?;
    let mut required: Vec<&str> = Vec::new();
    if quantize {
        required.push("KHR_mesh_quantization");
    }
    if !bin.view_ext.is_empty() {
        required.push("EXT_meshopt_compression");
        if let Some(b) = doc["buffers"].as_array_mut() {
            b.push(js!({ "byteLength": bin.fallback_len, "extensions": { "EXT_meshopt_compression": { "fallback": true } } }));
        }
        for (i, ext) in &bin.view_ext {
            doc["bufferViews"][*i]["extensions"] = js!({ "EXT_meshopt_compression": ext });
        }
    }
    if !webp_textures.is_empty() {
        required.push("EXT_texture_webp");
        for &t in &webp_textures {
            let tex = &mut doc["textures"][t as usize];
            let src = tex.as_object_mut().and_then(|o| o.remove("source")).unwrap_or(Value::Null);
            tex["extensions"] = js!({ "EXT_texture_webp": { "source": src } });
        }
    }
    if !animations.is_empty() {
        doc["animations"] = Value::Array(animations);
    }
    if !required.is_empty() {
        doc["extensionsUsed"] = js!(required);
        doc["extensionsRequired"] = js!(required);
    }

    let json_bytes = serde_json::to_vec(&doc).map_err(|e| CoreError::Format(format!("glTF JSON: {e}")))?;
    Ok(write_glb_container(json_bytes, &bin.data))
}

/// Ready-made clips for three.js `AnimationMixer`: `WheelsSpin` (1 s loop), `DoorsOpen`,
/// `HoodOpen`, `TrunkOpen` (1 s, play once and clamp). Angles are in vehicle space
/// (glTF: +Y up, −Z forward), so every hinge swings the right way on both sides.
fn build_animations(root: &mut json::Root, bin: &mut BinBuilder, animated: &[Animated]) -> Vec<Value> {
    use json::accessor::{ComponentType as CT, Type as Ty};
    if animated.is_empty() {
        return Vec::new();
    }
    let mut push_f32 = |root: &mut json::Root, data: &[f32], ty: Ty, scalar_range: bool| -> u32 {
        let comps = if ty == Ty::Scalar { 1 } else { 4 };
        let v = bin.push(bytemuck::cast_slice(data), None);
        let mut a = accessor(v, data.len() / comps, CT::F32, ty, false, None);
        if scalar_range {
            let mn = data.iter().copied().fold(f32::INFINITY, f32::min);
            let mx = data.iter().copied().fold(f32::NEG_INFINITY, f32::max);
            a.min = Some(js!([mn]));
            a.max = Some(js!([mx]));
        }
        root.push(a).value() as u32
    };
    let quat = |axis: [f32; 3], angle: f32| {
        let (s, c) = (angle * 0.5).sin_cos();
        [axis[0] * s, axis[1] * s, axis[2] * s, c]
    };

    let mut clips = Vec::new();
    let mut clip = |name: &str, hinge: Hinge, curve: &mut dyn FnMut(&Animated) -> (Vec<f32>, Vec<f32>)| {
        let mut samplers: Vec<Value> = Vec::new();
        let mut channels: Vec<Value> = Vec::new();
        let mut cache: Vec<(Vec<u32>, usize)> = Vec::new();
        for a in animated.iter().filter(|a| a.hinge == hinge) {
            let (times, rots) = curve(a);
            let key: Vec<u32> = rots.iter().map(|f| f.to_bits()).collect();
            let si = match cache.iter().find(|(k, _)| *k == key) {
                Some((_, i)) => *i,
                None => {
                    let input = push_f32(root, &times, Ty::Scalar, true);
                    let output = push_f32(root, &rots, Ty::Vec4, false);
                    samplers.push(js!({ "input": input, "output": output, "interpolation": "LINEAR" }));
                    cache.push((key, samplers.len() - 1));
                    samplers.len() - 1
                }
            };
            channels.push(js!({ "sampler": si, "target": { "node": a.node, "path": "rotation" } }));
        }
        if !channels.is_empty() {
            clips.push(js!({ "name": name, "samplers": samplers, "channels": channels }));
        }
    };
    let sign = |x: f32| if x < 0.0 { -1.0 } else { 1.0 };
    let deg = std::f32::consts::PI / 180.0;

    // Rolling forward (−Z) is a negative rotation about +X.
    clip("WheelsSpin", Hinge::Wheel, &mut |_| {
        let times = vec![0.0, 0.25, 0.5, 0.75, 1.0];
        let rots = (0..5).flat_map(|i| quat([1.0, 0.0, 0.0], -(i as f32) * 90.0 * deg)).collect();
        (times, rots)
    });
    // Doors swing outward about +Y. The door's side (pivot x) and which way it extends from
    // the hinge (centre z) give the direction, so front, rear and suicide doors all work.
    clip("DoorsOpen", Hinge::Door, &mut |a| {
        let ang = sign(a.pivot[0]) * sign(a.center[2] - a.pivot[2]) * 65.0 * deg;
        (vec![0.0, 1.0], [quat([0.0, 1.0, 0.0], 0.0), quat([0.0, 1.0, 0.0], ang)].concat())
    });
    // Bonnet / boot lift about +X; the panel's side of the hinge sets the direction.
    for (name, hinge, angle) in [("HoodOpen", Hinge::Hood, 45.0), ("TrunkOpen", Hinge::Trunk, 55.0)] {
        clip(name, hinge, &mut |a| {
            let ang = -sign(a.center[2] - a.pivot[2]) * angle * deg;
            (vec![0.0, 1.0], [quat([1.0, 0.0, 0.0], 0.0), quat([1.0, 0.0, 0.0], ang)].concat())
        });
    }
    clips
}


/// Assemble the GLB container: 12-byte header + JSON chunk (space padded) + BIN chunk (zero padded).
pub fn write_glb_container(mut json_bytes: Vec<u8>, bin: &[u8]) -> Vec<u8> {
    while json_bytes.len() % 4 != 0 {
        json_bytes.push(b' ');
    }
    let bin_len = bin.len().div_ceil(4) * 4;
    let total = 12 + 8 + json_bytes.len() + 8 + bin_len;
    let mut out = Vec::with_capacity(total);
    // Writes into a Vec cannot fail.
    for word in [GLB_MAGIC, 2, total as u32, json_bytes.len() as u32, CHUNK_JSON] {
        out.write_u32::<LittleEndian>(word).unwrap();
    }
    out.extend_from_slice(&json_bytes);
    out.write_u32::<LittleEndian>(bin_len as u32).unwrap();
    out.write_u32::<LittleEndian>(CHUNK_BIN).unwrap();
    out.extend_from_slice(bin);
    out.resize(total, 0);
    out
}

/// Split a `.glb` into its JSON and BIN chunks (validates header and chunk sizes).
pub fn read_glb_chunks(glb: &[u8]) -> Result<(Vec<u8>, Vec<u8>)> {
    let u = |o: usize| -> Result<u32> {
        glb.get(o..o + 4)
            .map(|b| u32::from_le_bytes(b.try_into().unwrap()))
            .ok_or(CoreError::OutOfBounds { offset: o as u64, len: 4, size: glb.len() as u64 })
    };
    if u(0)? != GLB_MAGIC || u(4)? != 2 {
        return Err(CoreError::Format("not a glTF 2.0 binary".into()));
    }
    if u(8)? as usize != glb.len() {
        return Err(CoreError::Format("GLB length field mismatch".into()));
    }
    let jlen = u(12)? as usize;
    if u(16)? != CHUNK_JSON {
        return Err(CoreError::Format("first chunk is not JSON".into()));
    }
    let json = glb.get(20..20 + jlen).ok_or_else(|| CoreError::Format("JSON chunk truncated".into()))?.to_vec();
    let bo = 20 + jlen;
    let blen = u(bo)? as usize;
    if u(bo + 4)? != CHUNK_BIN {
        return Err(CoreError::Format("second chunk is not BIN".into()));
    }
    let bin = glb.get(bo + 8..bo + 8 + blen).ok_or_else(|| CoreError::Format("BIN chunk truncated".into()))?.to_vec();
    Ok((json, bin))
}

/// Export and write to disk.
pub fn write_glb(path: &Path, scene: &Scene, visible: Option<&[bool]>, opts: &ExportOptions) -> Result<usize> {
    let bytes = export_glb(scene, visible, opts)?;
    std::fs::write(path, &bytes)?;
    Ok(bytes.len())
}
