//! Web / three.js optimisation pass, built on meshoptimizer.
//!
//! GTA vehicles are dense (often 150k+ triangles at the hi LOD), so a web export wants fewer
//! triangles, but a car that looks melted is no use. The geometry pass is careful:
//!
//! * **Lossless steps always run:** exact-duplicate vertex welding, vertex-cache, overdraw and
//!   vertex-fetch reordering. These change nothing visually.
//! * **Simplification has an error budget per part category, in millimetres.** It stops once
//!   the next collapse would move the surface more than ~0.3–0.5 mm (High). That
//!   removes redundant triangles on flat areas and leaves curves, panel creases, the dashboard
//!   and the seats as they are. Body panels and interior parts get the smallest budgets.
//! * **Borders are locked** (`LockBorder`), so panel seams, gaps and window frames never crack
//!   or pull apart. Normals and UVs feed the error metric, so shading creases and texture
//!   seams are kept too.
//! * **Glass, small parts and alpha-blended parts are never simplified.**
//!
//! Encoding (quantisation, `EXT_meshopt_compression`, WebP textures, pivots and clips) happens
//! in [`super::glb`].

use serde::{Deserialize, Serialize};

use super::scene::{AlphaMode, MeshPart, PartCategory, Scene};

/// How much geometry the optimizer may remove.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Detail {
    /// No simplification: only lossless welding and reordering.
    Full,
    /// Removes only triangles that make no visible difference. The recommended setting.
    High,
    /// Lighter, for mobile or many cars on screen. Silhouettes and interiors are still protected.
    Balanced,
}

impl Detail {
    pub const ALL: [Detail; 3] = [Detail::Full, Detail::High, Detail::Balanced];
    pub fn label(self) -> &'static str {
        match self {
            Detail::Full => "Full (lossless)",
            Detail::High => "High",
            Detail::Balanced => "Balanced",
        }
    }
    pub fn hint(self) -> &'static str {
        match self {
            Detail::Full => "No triangles removed: only welding and GPU reordering",
            Detail::High => "Removes only triangles that move the surface < 0.5 mm. Panels, dashboard and seats look the same",
            Detail::Balanced => "Lighter mesh for mobile (≤ 1.5 mm). Borders, glass and small parts are still protected",
        }
    }

    /// `(error budget in metres, min fraction of triangles kept)` for a part category,
    /// or `None` to leave the part untouched.
    ///
    /// The budget is absolute, not relative to the part: GTA merges everything on the chassis
    /// bone into one part spanning the whole car, and a relative budget there would let small
    /// details (pedals, knobs, switches, stitching) melt. In millimetres, a pedal is held to the
    /// same tolerance whatever it was merged with.
    fn budget(self, cat: PartCategory) -> Option<(f32, f32)> {
        use PartCategory::*;
        let (body, interior, wheels) = match self {
            Detail::Full => return None,
            Detail::High => ((0.0005, 0.5), (0.0003, 0.5), (0.0005, 0.5)),
            Detail::Balanced => ((0.0015, 0.3), (0.001, 0.3), (0.0015, 0.3)),
        };
        match cat {
            Glass => None,
            Chassis | Doors | Hood | Trunk | Body => Some(body),
            Interior => Some(interior),
            Wheels => Some(wheels),
        }
    }
}

/// Texture encoding for optimized exports.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum TexFormat {
    /// Lossy WebP with alpha (`EXT_texture_webp`, supported by three.js). Smallest.
    WebP,
    /// JPEG for opaque textures and PNG for textures with alpha. No extension needed.
    JpegPng,
    /// PNG everywhere (lossless).
    Png,
}

impl TexFormat {
    pub const ALL: [TexFormat; 3] = [TexFormat::WebP, TexFormat::JpegPng, TexFormat::Png];
    pub fn label(self) -> &'static str {
        match self {
            TexFormat::WebP => "WebP",
            TexFormat::JpegPng => "JPEG / PNG",
            TexFormat::Png => "PNG (lossless)",
        }
    }
}

/// Settings for "Export optimized .glb".
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct WebOptions {
    pub detail: Detail,
    /// Largest texture side in pixels (0 keeps the original size). Textures are halved, so they stay powers of two.
    pub max_texture: u32,
    pub tex_format: TexFormat,
    /// Lossy quality, 50–100.
    pub tex_quality: u8,
    /// `KHR_mesh_quantization`: 16-bit positions, 8-bit normals.
    pub quantize: bool,
    /// `EXT_meshopt_compression` (decode in three.js with `MeshoptDecoder`).
    pub meshopt: bool,
    /// Hinge/axle pivots on doors, bonnet, boot and wheels, plus ready-made animation clips.
    pub animations: bool,
}

impl Default for WebOptions {
    fn default() -> Self {
        Self::WEB
    }
}

impl WebOptions {
    /// Desktop web / three.js: near-identical look, much smaller file.
    pub const WEB: Self = Self { detail: Detail::High, max_texture: 2048, tex_format: TexFormat::WebP, tex_quality: 90, quantize: true, meshopt: true, animations: true };
    /// Mobile web / many cars per scene.
    pub const LITE: Self = Self { detail: Detail::Balanced, max_texture: 1024, tex_format: TexFormat::WebP, tex_quality: 82, quantize: true, meshopt: true, animations: true };
}

#[derive(Debug, Clone, Copy, Default)]
pub struct OptimizeReport {
    pub tris_before: usize,
    pub tris_after: usize,
    pub verts_before: usize,
    pub verts_after: usize,
}

impl OptimizeReport {
    pub fn summary(&self) -> String {
        let pct = |a: usize, b: usize| if a == 0 { 0.0 } else { 100.0 * (1.0 - b as f64 / a as f64) };
        format!(
            "{} → {} triangles (−{:.0}%), {} → {} vertices (−{:.0}%)",
            self.tris_before,
            self.tris_after,
            pct(self.tris_before, self.tris_after),
            self.verts_before,
            self.verts_after,
            pct(self.verts_before, self.verts_after)
        )
    }
}

/// Parts with fewer triangles than this are never simplified (bolts, badges, dials, switches).
const MIN_TRIS_TO_SIMPLIFY: usize = 300;

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Vtx {
    p: [f32; 3],
    n: [f32; 3],
    uv: [f32; 2],
    uv1: [f32; 2],
    c: [u8; 4],
}

/// Optimize every part of a scene for real-time use. Materials, textures and grouping are unchanged.
pub fn optimize_scene(scene: &Scene, detail: Detail) -> (Scene, OptimizeReport) {
    let mut out = scene.clone();
    let mut rep = OptimizeReport::default();
    for part in &mut out.parts {
        rep.tris_before += part.triangle_count();
        rep.verts_before += part.positions.len();
        let blend = matches!(scene.materials.get(part.material).map(|m| m.alpha), Some(AlphaMode::Blend));
        optimize_part(part, detail, blend);
        rep.tris_after += part.triangle_count();
        rep.verts_after += part.positions.len();
    }
    out.parts.retain(|p| !p.indices.is_empty());
    (out, rep)
}

fn optimize_part(part: &mut MeshPart, detail: Detail, blend: bool) {
    optimize_part_with(part, detail.budget(part.category), blend);
}

/// Weld + simplify + GPU-reorder one part with an explicit budget:
/// `(max surface error in the part's own units, min fraction of triangles kept)`.
/// `None` only welds and reorders (lossless). Borders stay locked; blended parts are never
/// simplified.
pub fn optimize_part_with(part: &mut MeshPart, budget: Option<(f32, f32)>, blend: bool) {
    let n = part.positions.len();
    if n == 0 || part.indices.len() < 3 || part.indices.iter().any(|&i| i as usize >= n) {
        return;
    }
    let has_n = part.normals.len() == n;
    let has_uv = part.uvs.len() == n;
    let has_uv1 = part.uvs1.as_ref().is_some_and(|u| u.len() == n);
    let has_c = part.colors.as_ref().is_some_and(|c| c.len() == n);

    // Interleave everything so welding compares full vertices (no attribute is ever merged away).
    let verts: Vec<Vtx> = (0..n)
        .map(|i| Vtx {
            p: part.positions[i],
            n: if has_n { part.normals[i] } else { [0.0; 3] },
            uv: if has_uv { part.uvs[i] } else { [0.0; 2] },
            uv1: if has_uv1 { part.uvs1.as_ref().unwrap()[i] } else { [0.0; 2] },
            c: if has_c { part.colors.as_ref().unwrap()[i] } else { [0; 4] },
        })
        .collect();
    let mut indices: Vec<u32> = part.indices[..part.indices.len() / 3 * 3].to_vec();

    // 1. Weld exact duplicates.
    let (count, remap) = meshopt::generate_vertex_remap(&verts, Some(&indices));
    let mut verts = meshopt::remap_vertex_buffer(&verts, count, &remap);
    indices = meshopt::remap_index_buffer(Some(&indices), count, &remap);

    // 2. Simplify, within the category's error budget.
    let tris = indices.len() / 3;
    if let Some((err, min_keep)) = budget.filter(|_| !blend && tris >= MIN_TRIS_TO_SIMPLIFY) {
        let bytes = meshopt::typed_to_bytes(&verts);
        if let Ok(adapter) = meshopt::VertexDataAdapter::new(bytes, std::mem::size_of::<Vtx>(), 0) {
            // Normals and UVs count towards the error, so creases and texture seams stay put.
            let mut attrs: Vec<f32> = Vec::with_capacity(verts.len() * 5);
            for v in &verts {
                attrs.extend_from_slice(&[v.n[0], v.n[1], v.n[2], v.uv[0], v.uv[1]]);
            }
            let weights = [0.6f32, 0.6, 0.6, if has_uv { 0.4 } else { 0.0 }, if has_uv { 0.4 } else { 0.0 }];
            let locks = vec![false; verts.len()];
            let target = (((tris as f32 * min_keep) as usize).max(1)) * 3;
            let mut result_err = 0.0f32;
            let simplified = meshopt::simplify_with_attributes_and_locks(
                &indices,
                &adapter,
                &attrs,
                &weights,
                5 * std::mem::size_of::<f32>(),
                &locks,
                target,
                err,
                meshopt::SimplifyOptions::LockBorder | meshopt::SimplifyOptions::ErrorAbsolute,
                Some(&mut result_err),
            );
            // Belt and braces: only accept a result that stayed within budget and kept geometry.
            if !simplified.is_empty() && result_err <= err * 1.01 && simplified.len() < indices.len() {
                indices = simplified;
            }
        }
    }

    // 3. Reorder for the GPU: vertex cache, then overdraw (not for blended parts, whose
    //    triangle order affects how they composite), then vertex fetch.
    let vcount = verts.len();
    meshopt::optimize_vertex_cache_in_place(&mut indices, vcount);
    if !blend {
        let bytes = meshopt::typed_to_bytes(&verts);
        if let Ok(adapter) = meshopt::VertexDataAdapter::new(bytes, std::mem::size_of::<Vtx>(), 0) {
            meshopt::optimize_overdraw_in_place(&mut indices, &adapter, 1.05);
        }
    }
    verts = meshopt::optimize_vertex_fetch(&mut indices, &verts);

    // Unpack back into the part.
    part.positions = verts.iter().map(|v| v.p).collect();
    part.normals = if has_n { verts.iter().map(|v| v.n).collect() } else { Vec::new() };
    part.uvs = if has_uv { verts.iter().map(|v| v.uv).collect() } else { Vec::new() };
    part.uvs1 = has_uv1.then(|| verts.iter().map(|v| v.uv1).collect());
    part.colors = has_c.then(|| verts.iter().map(|v| v.c).collect());
    part.indices = indices;
}

/// Remove manual "double-siding": triangles duplicated with reversed winding so a
/// single-sided material renders from both sides. Of each pair, the copy whose winding agrees
/// with its vertex normals is kept. Returns how many triangles were removed; the caller should
/// then make the material double-sided, which draws the back face with correctly flipped
/// lighting, so the result looks the same with fewer triangles.
pub fn remove_reversed_duplicates(part: &mut MeshPart) -> usize {
    use std::collections::HashMap;
    let n = part.positions.len();
    if part.indices.len() < 6 || part.indices.iter().any(|&i| i as usize >= n) {
        return 0;
    }
    // Weld by exact position so copies with different normals/UVs still match.
    let mut pos_id: HashMap<[u32; 3], u32> = HashMap::with_capacity(n);
    let ids: Vec<u32> = part
        .positions
        .iter()
        .map(|p| {
            let key = p.map(f32::to_bits);
            let next = pos_id.len() as u32;
            *pos_id.entry(key).or_insert(next)
        })
        .collect();
    let canon = |a: u32, b: u32, c: u32| if a <= b && a <= c { [a, b, c] } else if b <= a && b <= c { [b, c, a] } else { [c, a, b] };
    // How well a triangle's winding agrees with its vertex normals (> 0 = outward).
    let facing = |t: &[u32]| -> f32 {
        let p = |i: u32| glam::Vec3::from(part.positions[i as usize]);
        let g = (p(t[1]) - p(t[0])).cross(p(t[2]) - p(t[0]));
        if part.normals.len() != n {
            return 0.0;
        }
        let vn = t.iter().map(|&i| glam::Vec3::from(part.normals[i as usize])).sum::<glam::Vec3>();
        g.dot(vn)
    };
    let tris: Vec<&[u32]> = part.indices.chunks_exact(3).collect();
    let mut by_key: HashMap<[u32; 3], usize> = HashMap::with_capacity(tris.len());
    for (ti, t) in tris.iter().enumerate() {
        by_key.entry(canon(ids[t[0] as usize], ids[t[1] as usize], ids[t[2] as usize])).or_insert(ti);
    }
    let mut drop = vec![false; tris.len()];
    for (ti, t) in tris.iter().enumerate() {
        if drop[ti] {
            continue;
        }
        let (a, b, c) = (ids[t[0] as usize], ids[t[1] as usize], ids[t[2] as usize]);
        if a == b || b == c || a == c {
            continue;
        }
        // The reversed copy has the opposite cyclic order.
        if let Some(&tj) = by_key.get(&canon(a, c, b)) {
            if tj != ti && !drop[tj] {
                // Keep the outward-facing one.
                if facing(t) >= facing(tris[tj]) {
                    drop[tj] = true;
                } else {
                    drop[ti] = true;
                }
            }
        }
    }
    let removed = drop.iter().filter(|d| **d).count();
    if removed > 0 {
        part.indices = tris.iter().zip(&drop).filter(|(_, d)| !**d).flat_map(|(t, _)| t.iter().copied()).collect();
    }
    removed
}

/// Kind of animated part, from its bone name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Hinge {
    Wheel,
    Door,
    Hood,
    Trunk,
}

pub fn hinge_for_bone(bone: &str) -> Option<Hinge> {
    let b = bone.to_ascii_lowercase();
    if b.starts_with("wheel_") && !b.contains("mesh") {
        Some(Hinge::Wheel)
    } else if b.starts_with("door_") {
        Some(Hinge::Door)
    } else if b == "bonnet" || b.starts_with("bonnet_") || b == "hood" {
        Some(Hinge::Hood)
    } else if b == "boot" || b.starts_with("boot_") || b == "trunk" {
        Some(Hinge::Trunk)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn grid(n: usize, cat: PartCategory) -> MeshPart {
        // A flat (n x n) grid: perfectly redundant, so the simplifier may remove interior tris.
        let mut positions = Vec::new();
        let mut uvs = Vec::new();
        for y in 0..=n {
            for x in 0..=n {
                positions.push([x as f32 / n as f32, 0.0, y as f32 / n as f32]);
                uvs.push([x as f32 / n as f32, y as f32 / n as f32]);
            }
        }
        let mut indices = Vec::new();
        let w = (n + 1) as u32;
        for y in 0..n as u32 {
            for x in 0..n as u32 {
                let i = y * w + x;
                indices.extend_from_slice(&[i, i + w, i + 1, i + 1, i + w, i + w + 1]);
            }
        }
        let normals = vec![[0.0, 1.0, 0.0]; positions.len()];
        MeshPart { name: "t".into(), group: "g".into(), bone: "chassis".into(), category: cat, material: 0, positions, normals, uvs, uvs1: None, colors: None, indices }
    }

    #[test]
    fn flat_body_panel_is_reduced_but_border_kept() {
        let mut p = grid(30, PartCategory::Chassis);
        let before = p.triangle_count();
        optimize_part(&mut p, Detail::High, false);
        assert!(p.triangle_count() < before);
        // LockBorder: all four corners must survive.
        for c in [[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 0.0, 1.0], [1.0, 0.0, 1.0]] {
            assert!(p.positions.iter().any(|q| *q == c), "corner {c:?} lost");
        }
    }

    #[test]
    fn reversed_duplicates_removed_keeping_outward_copy() {
        let mut p = grid(4, PartCategory::Wheels);
        let tris = p.triangle_count();
        // Manually double-side it: append every triangle with reversed winding.
        let rev: Vec<u32> = p.indices.chunks_exact(3).flat_map(|t| [t[0], t[2], t[1]]).collect();
        p.indices.extend(rev);
        assert_eq!(remove_reversed_duplicates(&mut p), tris);
        assert_eq!(p.triangle_count(), tris);
        // Normals point +Y; the kept triangles must face +Y too.
        for t in p.indices.chunks_exact(3) {
            let v = |i: u32| glam::Vec3::from(p.positions[i as usize]);
            assert!((v(t[1]) - v(t[0])).cross(v(t[2]) - v(t[0])).y > 0.0);
        }
        // Nothing left to remove.
        assert_eq!(remove_reversed_duplicates(&mut p), 0);
    }

    #[test]
    fn glass_and_full_detail_untouched() {
        for (cat, d) in [(PartCategory::Glass, Detail::Balanced), (PartCategory::Chassis, Detail::Full)] {
            let mut p = grid(30, cat);
            let before = p.triangle_count();
            optimize_part(&mut p, d, false);
            assert_eq!(p.triangle_count(), before);
        }
    }
}
