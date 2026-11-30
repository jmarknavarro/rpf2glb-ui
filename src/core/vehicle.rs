//! Vehicle detection (`.yft` + `.ytd` / `+hi.ytd` grouping) and scene building. Weapons and
//! peds share the entry type and scene builder; their specifics live in `assets`.

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use glam::{Mat3, Mat4, Vec3};

use super::error::{CoreError, Result};
use super::hash::joaat;
use super::rpf::RpfFileSystem;
use super::rsc7::Resource;
use super::modkit::{all_mod_models, kits_for_model, parse_carcols, slot_label, ModKit, ModPart};
use super::paint::{gta_color, parse_carvariations, Paint};
use super::scene::{rage_to_gltf, AlphaMode, AssetKind, Material, MeshPart, PaintSlot, PartCategory, Scene, SceneTexture, TextureSlot, TextureStatus};
use super::yft::{parse_ydr, parse_yft, Fragment, Lod, Model, Shader};
use super::ytd::{parse_ytd, DecodedTexture};

/// A model found in the archive (vehicle, weapon or ped). Values are indices into
/// `RpfFileSystem::files`. `yft`/`yft_hi` hold the model file: `.yft` for vehicles, `.ydr`
/// for weapons, and the skeleton `.yft` (if any) for peds.
#[derive(Debug, Clone, Default)]
pub struct VehicleEntry {
    pub name: String,
    pub kind: AssetKind,
    pub yft: Option<usize>,
    pub yft_hi: Option<usize>,
    pub ytd: Option<usize>,
    pub ytd_hi: Option<usize>,
}

impl VehicleEntry {
    pub fn has_textures(&self) -> bool {
        self.ytd.is_some() || self.ytd_hi.is_some()
    }
    pub fn files(&self) -> impl Iterator<Item = usize> + '_ {
        [self.yft, self.yft_hi, self.ytd, self.ytd_hi].into_iter().flatten()
    }
}

/// Every model in the archive: vehicles first, then weapons, then peds.
pub fn detect_vehicles(fs: &RpfFileSystem) -> Vec<VehicleEntry> {
    let peds = super::assets::detect_peds(fs);
    let skeletons: std::collections::BTreeSet<String> = peds.iter().map(|p| p.name.clone()).collect();
    let mut out: Vec<VehicleEntry> = detect_vehicle_models(fs).into_iter().filter(|v| !skeletons.contains(&v.name)).collect();
    out.extend(super::assets::detect_weapons(fs));
    out.extend(peds);
    out
}

/// Group `.yft`/`.ytd` files by base name: `name.yft`, `name_hi.yft`, `name.ytd`, `name+hi.ytd`.
fn detect_vehicle_models(fs: &RpfFileSystem) -> Vec<VehicleEntry> {
    let mut map: BTreeMap<String, VehicleEntry> = BTreeMap::new();
    for (i, f) in fs.files.iter().enumerate() {
        if !f.is_resource {
            continue;
        }
        let stem = f.stem().to_ascii_lowercase();
        match f.extension().as_str() {
            "yft" => {
                if let Some(base) = stem.strip_suffix("_hi") {
                    map.entry(base.to_string()).or_default().yft_hi = Some(i);
                } else {
                    map.entry(stem).or_default().yft = Some(i);
                }
            }
            "ytd" => {
                if let Some(base) = stem.strip_suffix("+hi") {
                    map.entry(base.to_string()).or_default().ytd_hi = Some(i);
                } else {
                    map.entry(stem).or_default().ytd = Some(i);
                }
            }
            _ => {}
        }
    }
    // Tuning parts (carcols.meta visibleMods) are fitted to a base car, not listed as vehicles.
    let mod_models = all_mod_models(&read_mod_kits(fs));
    map.into_iter()
        .filter(|(k, v)| (v.yft.is_some() || v.yft_hi.is_some()) && !mod_models.contains(k))
        .map(|(k, mut v)| {
            v.name = k;
            v
        })
        .collect()
}

#[derive(Debug, Clone, Copy)]
pub struct LoadOptions {
    pub lod: Lod,
    /// Use `name_hi.yft` for the High LOD when present.
    pub prefer_hi_model: bool,
    /// Instance the wheel mesh onto wheel bones that have no geometry of their own.
    pub instance_wheels: bool,
    /// Flip texture V (`1 - v`). glTF and D3D share a top-left UV origin, so this is off by
    /// default; enable it only for pipelines that expect bottom-left UVs.
    pub flip_v: bool,
    /// Optimize custom `.ydr` wheels on import: drop manual double-siding (reversed duplicate
    /// triangles) and simplify within a 0.3 mm surface budget. Add-on wheels are often 100k+
    /// triangles each, and they are placed four times.
    pub optimize_wheels: bool,
}

impl Default for LoadOptions {
    fn default() -> Self {
        Self { lod: Lod::High, prefer_hi_model: true, instance_wheels: true, flip_v: false, optimize_wheels: true }
    }
}

pub(crate) fn load_resource(fs: &RpfFileSystem, file: usize) -> Result<Resource> {
    let bytes = fs.extract(file)?;
    Resource::parse(&bytes)
}

/// A named source of textures, searched in order.
#[derive(Clone)]
pub struct TextureSource {
    pub label: String,
    pub textures: Vec<DecodedTexture>,
}

/// Load a vehicle and build a preview/export scene.
pub fn load_vehicle(fs: &RpfFileSystem, v: &VehicleEntry, opts: &LoadOptions) -> Result<Scene> {
    load_vehicle_with_mods(fs, v, opts, &[])
}

/// Text of every file with this name in the archive (e.g. `carcols.meta`; DLCs may have several).
fn read_meta_all(fs: &RpfFileSystem, name: &str) -> Vec<String> {
    fs.files
        .iter()
        .enumerate()
        .filter(|(_, f)| f.name.eq_ignore_ascii_case(name))
        .filter_map(|(i, _)| fs.extract(i).ok())
        .map(|b| String::from_utf8_lossy(&b).into_owned())
        .collect()
}

/// All mod kits defined in the archive's `carcols.meta` files.
pub fn read_mod_kits(fs: &RpfFileSystem) -> Vec<ModKit> {
    read_meta_all(fs, "carcols.meta").iter().flat_map(|x| parse_carcols(x)).collect()
}

/// Visual tuning parts available for a vehicle: the kits named in its carvariations entry,
/// falling back to parts whose model name starts with `<vehicle>_`.
pub fn mods_for_vehicle(fs: &RpfFileSystem, vehicle: &str) -> Vec<ModPart> {
    let kits = read_mod_kits(fs);
    let names: Vec<String> = read_meta_all(fs, "carvariations.meta").iter().flat_map(|x| kits_for_model(x, vehicle)).collect();
    let mut out: Vec<ModPart> = kits.iter().filter(|k| names.iter().any(|n| n.eq_ignore_ascii_case(&k.name))).flat_map(|k| k.mods.iter().cloned()).collect();
    if out.is_empty() {
        let prefix = format!("{}_", vehicle.to_ascii_lowercase());
        out = kits.iter().flat_map(|k| k.mods.iter()).filter(|m| m.model.to_ascii_lowercase().starts_with(&prefix)).cloned().collect();
    }
    // Only parts whose model actually exists in the archive.
    out.retain(|m| fs.find_by_name(&format!("{}.yft", m.model)).is_some() || fs.find_by_name(&format!("{}_hi.yft", m.model)).is_some());
    out
}

/// Loose files installed on top of the archive's vehicle.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Extras {
    /// Custom wheel drawable (`.ydr`) replacing the stock wheel on every wheel bone.
    pub wheel: Option<std::path::PathBuf>,
    /// Texture dictionaries (`.ytd`, e.g. vinyl packs) whose textures override same-named ones.
    pub texture_packs: Vec<std::path::PathBuf>,
}

/// Load a vehicle with tuning parts fitted. `mods` are `ModPart::model` names.
pub fn load_vehicle_with_mods(fs: &RpfFileSystem, v: &VehicleEntry, opts: &LoadOptions, mods: &[String]) -> Result<Scene> {
    load_vehicle_full(fs, v, opts, mods, &Extras::default())
}

/// Load a vehicle with tuning parts and loose extras (custom wheels, texture packs).
pub fn load_vehicle_full(fs: &RpfFileSystem, v: &VehicleEntry, opts: &LoadOptions, mods: &[String], extras: &Extras) -> Result<Scene> {
    match v.kind {
        AssetKind::Weapon => return super::assets::load_weapon(fs, v, opts, mods, extras),
        AssetKind::Ped => return super::assets::load_ped(fs, v, opts, mods, extras),
        AssetKind::Vehicle => {}
    }
    let mut log = Vec::new();
    let fname = |i: usize| fs.files[i].name.clone();

    // Pick the model file.
    let use_hi = opts.lod == Lod::High && opts.prefer_hi_model && v.yft_hi.is_some();
    let model_file = if use_hi { v.yft_hi } else { v.yft.or(v.yft_hi) }.ok_or_else(|| CoreError::Format("vehicle has no .yft".into()))?;
    log.push(format!("model: {}", fname(model_file)));
    let frag = parse_yft(&load_resource(fs, model_file)?)?;
    for w in &frag.warnings {
        log.push(format!("warn [{}]: {w}", fname(model_file)));
    }

    // Texture sources in priority order.
    let mut sources = vec![TextureSource { label: format!("embedded ({})", fname(model_file)), textures: frag.drawable.embedded_textures.clone() }];
    for f in [v.ytd_hi, v.ytd].into_iter().flatten() {
        match load_resource(fs, f).and_then(|r| parse_ytd(&r)) {
            Ok(td) => {
                log.push(format!("textures: {} ({} decoded)", fname(f), td.textures.len()));
                for w in td.warnings {
                    log.push(format!("warn [{}]: {w}", fname(f)));
                }
                sources.push(TextureSource { label: fname(f), textures: td.textures });
            }
            Err(e) => log.push(format!("error [{}]: {e}", fname(f))),
        }
    }
    // Shared vehicle texture dictionaries that happen to be in the same archive.
    for (i, f) in fs.files.iter().enumerate() {
        let n = f.name.to_ascii_lowercase();
        if n.ends_with(".ytd") && n.starts_with("vehshare") {
            if let Ok(td) = load_resource(fs, i).and_then(|r| parse_ytd(&r)) {
                sources.push(TextureSource { label: f.name.clone(), textures: td.textures });
            }
        }
    }

    let mut scene = build_scene(&v.name, &frag, sources.clone(), opts, &mut log);
    scene.mods = mods_for_vehicle(fs, &v.name);
    if !scene.mods.is_empty() {
        log.push(format!("tuning: {} visual part(s) available", scene.mods.len()));
    }
    for m in mods {
        let Some(part) = scene.mods.iter().find(|p| p.model.eq_ignore_ascii_case(m)).cloned() else {
            log.push(format!("warn: tuning part {m} is not in this vehicle's kit"));
            continue;
        };
        if let Err(e) = fit_mod(fs, &mut scene, &frag, &part, &sources, opts, &mut log) {
            log.push(format!("error: tuning part {}: {e}", part.model));
        }
    }

    if let Some(w) = &extras.wheel {
        if let Err(e) = fit_wheel(&mut scene, &frag, w, &sources, opts, &mut log) {
            log.push(format!("error: custom wheel {}: {e}", w.display()));
        }
    }
    apply_texture_packs(&mut scene, extras, &mut log);

    // Factory paint from carvariations.meta (first colour set), else silver.
    for (i, f) in fs.files.iter().enumerate() {
        if f.name.eq_ignore_ascii_case("carvariations.meta") {
            if let Ok(bytes) = fs.extract(i) {
                let sets = parse_carvariations(&String::from_utf8_lossy(&bytes), &v.name);
                if !sets.is_empty() {
                    scene.paint_sets = sets;
                    break;
                }
            }
        }
    }
    let (primary, secondary) = default_paint(&scene);
    if let Some(set) = scene.paint_sets.first() {
        log.push(format!("paint: {} colour set(s) in carvariations.meta, using #0: {} (indices {:?})", scene.paint_sets.len(), set.label(), set.indices));
    } else {
        log.push("paint: no carvariations.meta entry, using silver".into());
    }
    scene.apply_paint(primary, secondary);
    scene.log.splice(0..0, log);
    Ok(scene)
}

/// Swap in textures from user-dropped `.ytd` packs (matched by texture name).
pub(crate) fn apply_texture_packs(scene: &mut Scene, extras: &Extras, log: &mut Vec<String>) {
    for pack in &extras.texture_packs {
        match std::fs::read(pack).map_err(CoreError::from).and_then(|b| Resource::parse(&b)).and_then(|r| parse_ytd(&r)) {
            Ok(td) => {
                let label = pack.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                let mut n = 0;
                for t in td.textures {
                    if scene.replace_texture(&t.name, t.width, t.height, Arc::new(t.rgba), &label) {
                        n += 1;
                    }
                }
                log.push(format!("texture pack: {} replaced {n} texture(s)", pack.display()));
            }
            Err(e) => log.push(format!("error: texture pack {}: {e}", pack.display())),
        }
    }
}

/// Merge `ms` into `scene`: textures by name, then materials, then parts. Parts are moved by
/// `xform` (glTF space), put in toggle `group`, and optionally re-homed to `bone`. Material and
/// part names get `prefix` so they stay unique. Returns the number of parts added.
pub(crate) fn merge_scene(scene: &mut Scene, ms: Scene, xform: Option<Mat4>, group: &str, bone: Option<&str>, prefix: &str) -> usize {
    let tex_map: Vec<usize> = ms
        .textures
        .iter()
        .map(|t| match scene.textures.iter().position(|x| x.name.eq_ignore_ascii_case(&t.name)) {
            Some(i) => {
                scene.textures[i].used |= t.used;
                i
            }
            None => {
                scene.textures.push(t.clone());
                scene.textures.len() - 1
            }
        })
        .collect();
    let mat_offset = scene.materials.len();
    for mut mat in ms.materials {
        mat.base_color_texture = mat.base_color_texture.map(|t| tex_map[t]);
        mat.livery = mat.livery.map(|t| tex_map[t]);
        mat.name = format!("{prefix}_{}", mat.name);
        scene.materials.push(mat);
    }
    let nm = xform.map(|m| Mat3::from_mat4(m).inverse().transpose());
    let mut added = 0;
    for mut p in ms.parts {
        if let (Some(m), Some(nm)) = (xform, nm) {
            for pos in &mut p.positions {
                *pos = m.transform_point3(Vec3::from(*pos)).into();
            }
            for n in &mut p.normals {
                *n = (nm * Vec3::from(*n)).try_normalize().unwrap_or(Vec3::Y).into();
            }
        }
        p.material += mat_offset;
        if let Some(b) = bone {
            p.category = PartCategory::classify(b, &scene.materials[p.material].shader);
            p.bone = b.to_string();
        }
        p.name = format!("{prefix}__{}", p.name);
        p.group = group.to_string();
        scene.parts.push(p);
        added += 1;
    }
    added
}

/// Find `model` as `.yft` or `.ydr` (preferring `_hi` for High LOD) and parse it.
fn load_model_by_name(fs: &RpfFileSystem, model: &str, opts: &LoadOptions) -> Result<Option<Fragment>> {
    let hi_first = opts.lod == Lod::High && opts.prefer_hi_model;
    let names: [String; 4] = if hi_first {
        [format!("{model}_hi.yft"), format!("{model}.yft"), format!("{model}_hi.ydr"), format!("{model}.ydr")]
    } else {
        [format!("{model}.yft"), format!("{model}_hi.yft"), format!("{model}.ydr"), format!("{model}_hi.ydr")]
    };
    for n in names {
        if let Some(f) = fs.find_by_name(&n) {
            let res = load_resource(fs, f)?;
            return Ok(Some(if n.ends_with(".ydr") { parse_ydr(&res)? } else { parse_yft(&res)? }));
        }
    }
    Ok(None)
}

/// Load a tuning part (or weapon attachment), place it at its attach bone, merge it into
/// `scene` and remove the stock geometry on its `turnOffBones`.
pub(crate) fn fit_mod(fs: &RpfFileSystem, scene: &mut Scene, base: &Fragment, part: &ModPart, sources: &[TextureSource], opts: &LoadOptions, log: &mut Vec<String>) -> Result<()> {
    let attach = base.drawable.bones.iter().find(|b| b.name.eq_ignore_ascii_case(&part.bone));
    if attach.is_none() {
        log.push(format!("warn: {} attaches to bone {} which the base model lacks; placing at origin", part.model, part.bone));
    }
    let m_rage = attach.map(|b| b.world).unwrap_or(Mat4::IDENTITY);
    // glTF <- RAGE basis change: [x, y, z] -> [x, z, -y].
    let c = Mat4::from_cols(glam::Vec4::X, -glam::Vec4::Z, glam::Vec4::Y, glam::Vec4::W);
    let m = c * m_rage * c.inverse();

    let mut fitted = 0;
    for model in std::iter::once(&part.model).chain(part.linked_models.iter()) {
        let Some(frag) = load_model_by_name(fs, model, opts)? else {
            log.push(format!("warn: model {model}.yft / .ydr not found"));
            continue;
        };
        let mut srcs = vec![TextureSource { label: format!("embedded ({model})"), textures: frag.drawable.embedded_textures.clone() }];
        // The part's own texture dictionaries (weapon attachments ship one each), then the base model's.
        for name in [format!("{model}+hi.ytd"), format!("{model}.ytd")] {
            if let Some(f) = fs.find_by_name(&name) {
                if let Ok(td) = load_resource(fs, f).and_then(|r| parse_ytd(&r)) {
                    srcs.push(TextureSource { label: name, textures: td.textures });
                }
            }
        }
        srcs.extend(sources.iter().cloned());
        let mut sub_log = Vec::new();
        let mod_opts = LoadOptions { instance_wheels: false, ..*opts };
        let ms = build_scene(model, &frag, srcs, &mod_opts, &mut sub_log);

        let group = format!("{}: {}", slot_label(&part.kind), part.display_name());
        fitted += merge_scene(scene, ms, Some(m), &group, Some(&part.bone), model);
    }

    // Hide the stock geometry this part replaces.
    let before = scene.parts.len();
    scene.parts.retain(|p| p.group.contains(": ") || !part.turn_off_bones.iter().any(|b| b.eq_ignore_ascii_case(&p.bone)));
    let hidden = before - scene.parts.len();
    scene.applied_mods.push(part.model.clone());
    log.push(format!(
        "tuning: fitted {} [{}] at bone {} ({fitted} part(s)), hid {hidden} stock part(s) on {:?}",
        part.display_name(),
        slot_label(&part.kind),
        part.bone,
        part.turn_off_bones
    ));
    Ok(())
}

/// Replace the stock wheel with a custom `.ydr` wheel on every wheel bone. The wheel is
/// scaled to the stock wheel's diameter and width, and mirrored so its outer face points
/// away from the car on both sides.
fn fit_wheel(scene: &mut Scene, base: &Fragment, path: &std::path::Path, sources: &[TextureSource], opts: &LoadOptions, log: &mut Vec<String>) -> Result<()> {
    let bytes = std::fs::read(path)?;
    let frag = super::yft::parse_ydr(&Resource::parse(&bytes)?)?;
    let name = path.file_stem().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "wheel".into());
    let mut srcs = vec![TextureSource { label: format!("embedded ({name})"), textures: frag.drawable.embedded_textures.clone() }];
    srcs.extend(sources.iter().cloned());
    let mut sub_log = Vec::new();
    let ws = build_scene(&name, &frag, srcs, &LoadOptions { instance_wheels: false, ..*opts }, &mut sub_log);
    let (wmn, wmx) = ws.bounds().ok_or_else(|| CoreError::Format("custom wheel has no geometry".into()))?;
    // glTF space: wheel axle is X; diameter spans Y/Z.
    let w_width = (wmx[0] - wmn[0]).max(1e-3);
    let w_diam = ((wmx[1] - wmn[1]).max(wmx[2] - wmn[2])).max(1e-3);
    let w_center = glam::Vec3::new((wmn[0] + wmx[0]) * 0.5, (wmn[1] + wmx[1]) * 0.5, (wmn[2] + wmx[2]) * 0.5);
    // Outer face side: the detailed rim face pulls the vertex centroid towards it.
    let (mut sum, mut n) = (0.0f64, 0usize);
    for p in &ws.parts {
        for v in &p.positions {
            sum += v[0] as f64;
            n += 1;
        }
    }
    let outer_neg_x = (sum / n.max(1) as f64) < w_center.x as f64;

    // Stock wheel size from the existing wheel_* parts.
    let is_wheel_bone = |b: &str| {
        let b = b.to_ascii_lowercase();
        b.starts_with("wheel_") && !b.contains("mesh")
    };
    let stock = super::scene::bounds_of(scene.parts.iter().filter(|p| is_wheel_bone(&p.bone) && p.bone.eq_ignore_ascii_case("wheel_lf")).flat_map(|p| p.positions.iter()))
        .or_else(|| super::scene::bounds_of(scene.parts.iter().filter(|p| is_wheel_bone(&p.bone)).flat_map(|p| p.positions.iter())));
    let (s_diam, s_width) = match stock {
        Some((mn, mx)) => (((mx[1] - mn[1]).max(mx[2] - mn[2])).max(1e-3), (mx[0] - mn[0]).max(1e-3)),
        None => (w_diam, w_width),
    };
    let sd = s_diam / w_diam;
    let sw = (s_width / w_width).clamp(0.5, 2.0);

    // Optimize the wheel once, before it is copied onto every wheel bone.
    let mut ws = ws;
    if opts.optimize_wheels {
        let before = ws.triangle_count();
        let mut deduped = 0;
        for p in &mut ws.parts {
            let removed = super::optimize::remove_reversed_duplicates(p);
            if removed > 0 {
                // The material now draws both sides itself, so the look is unchanged.
                ws.materials[p.material].double_sided = true;
                deduped += removed;
            }
        }
        // 0.3 mm on the fitted wheel, converted to the wheel model's own units.
        let err = 0.0003 / sd.max(sw).max(1e-3);
        for p in &mut ws.parts {
            let blend = matches!(ws.materials[p.material].alpha, AlphaMode::Blend);
            super::optimize::optimize_part_with(p, Some((err, 0.25)), blend);
        }
        ws.parts.retain(|p| !p.indices.is_empty());
        let after = ws.triangle_count();
        log.push(format!(
            "custom wheel {name} optimized: {before} → {after} triangles per wheel (−{:.0}%; {deduped} duplicate back faces, rest within 0.3 mm)",
            100.0 * (1.0 - after as f64 / before.max(1) as f64)
        ));
    }

    // Remove the stock wheels.
    let before = scene.parts.len();
    scene.parts.retain(|p| !is_wheel_bone(&p.bone));
    let removed = before - scene.parts.len();

    // Merge textures/materials once.
    let tex_map: Vec<usize> = ws
        .textures
        .iter()
        .map(|t| match scene.textures.iter().position(|x| x.name.eq_ignore_ascii_case(&t.name) && x.source.contains(&name)) {
            Some(i) => i,
            None => {
                scene.textures.push(t.clone());
                scene.textures.len() - 1
            }
        })
        .collect();
    let mat_offset = scene.materials.len();
    for mut m in ws.materials.clone() {
        m.base_color_texture = m.base_color_texture.map(|t| tex_map[t]);
        m.livery = m.livery.map(|t| tex_map[t]);
        m.name = format!("{name}_{}", m.name);
        scene.materials.push(m);
    }

    let c = Mat4::from_cols(glam::Vec4::X, -glam::Vec4::Z, glam::Vec4::Y, glam::Vec4::W);
    let mut placed = 0;
    for b in base.drawable.bones.iter().filter(|b| is_wheel_bone(&b.name)) {
        let right = b.name.to_ascii_lowercase().starts_with("wheel_r");
        // Outer face must point away from the car: -X on the left, +X on the right.
        let flip = right == outer_neg_x;
        let local = Mat4::from_scale(glam::Vec3::new(sw, sd, sd)) * Mat4::from_translation(-w_center);
        let local = if flip { Mat4::from_rotation_y(std::f32::consts::PI) * local } else { local };
        let m = c * b.world * c.inverse() * local;
        let nm = Mat3::from_mat4(m).inverse().transpose();
        for src in &ws.parts {
            let mut p = src.clone();
            for v in &mut p.positions {
                *v = m.transform_point3(glam::Vec3::from(*v)).into();
            }
            for nrm in &mut p.normals {
                *nrm = (nm * glam::Vec3::from(*nrm)).try_normalize().unwrap_or(glam::Vec3::Y).into();
            }
            p.material += mat_offset;
            p.bone = b.name.clone();
            p.group = format!("{} ({name})", b.name);
            p.category = PartCategory::Wheels;
            p.name = format!("{}__{}", b.name, p.name);
            scene.parts.push(p);
        }
        placed += 1;
    }
    log.push(format!(
        "custom wheel: {name} on {placed} wheel bone(s), scaled ×{sd:.2} (diameter) ×{sw:.2} (width), replaced {removed} stock wheel part(s)"
    ));
    Ok(())
}

/// Primary/secondary paint for colour set 0 (silver if unknown).
pub fn default_paint(scene: &Scene) -> (Paint, Paint) {
    paint_for_set(scene, 0)
}

pub fn paint_for_set(scene: &Scene, set: usize) -> (Paint, Paint) {
    let get = |i: Option<u8>| i.and_then(gta_color).map(|(_, p)| p).unwrap_or(Paint::SILVER);
    match scene.paint_sets.get(set) {
        Some(s) => (get(s.primary()), get(s.secondary())),
        None => (Paint::SILVER, Paint::SILVER),
    }
}

/// Pick the requested LOD, falling back to the nearest populated one.
fn choose_lod(frag: &Fragment, lod: Lod, log: &mut Vec<String>) -> Lod {
    if !frag.drawable.lod(lod).is_empty() {
        return lod;
    }
    let order: Vec<Lod> = match lod {
        Lod::High => vec![Lod::Medium, Lod::Low, Lod::VeryLow],
        Lod::Medium => vec![Lod::High, Lod::Low, Lod::VeryLow],
        Lod::Low => vec![Lod::Medium, Lod::VeryLow, Lod::High],
        Lod::VeryLow => vec![Lod::Low, Lod::Medium, Lod::High],
    };
    for l in order {
        if !frag.drawable.lod(l).is_empty() {
            log.push(format!("LOD {} is empty, using {}", lod.label(), l.label()));
            return l;
        }
    }
    lod
}

/// Stand-in look for GTA's shared textures (vehshare.ytd) that are referenced by name but not
/// shipped in mod archives: `(linear rgba, metallic, roughness)`.
fn shared_texture_fallback(name: &str) -> Option<([f32; 4], f32, f32)> {
    let n = name.to_ascii_lowercase();
    Some(if n.contains("glass") {
        ([0.02, 0.025, 0.03, 0.45], 0.0, 0.05)
    } else if n.contains("tyrewall") || n.contains("tyre") || n.contains("tire") {
        ([0.018, 0.018, 0.018, 1.0], 0.0, 0.85)
    } else if n.contains("black") || n == "dinghyblack" {
        ([0.012, 0.012, 0.013, 1.0], 0.0, 0.55)
    } else if n.contains("carbon") {
        ([0.025, 0.025, 0.028, 1.0], 0.2, 0.35)
    } else if n.contains("chrome") {
        ([0.8, 0.8, 0.82, 1.0], 1.0, 0.05)
    } else if n.contains("alloy") || n.contains("silver") {
        ([0.55, 0.56, 0.57, 1.0], 0.9, 0.3)
    } else if n.contains("leather") {
        ([0.03, 0.028, 0.026, 1.0], 0.0, 0.6)
    } else if n.contains("detail") || n.contains("grille") || n.contains("mesh") {
        ([0.06, 0.06, 0.065, 1.0], 0.1, 0.5)
    } else if n.starts_with("plate") {
        ([0.85, 0.85, 0.82, 1.0], 0.0, 0.4)
    } else if n == "white" {
        ([0.9, 0.9, 0.9, 1.0], 0.0, 0.5)
    } else {
        return None;
    })
}

fn material_for(shader: &Shader, idx: usize, tex_index: &HashMap<u32, usize>, scene_tex: &mut [SceneTexture], label_of: &HashMap<u32, String>) -> Material {
    let sname = shader.name.to_ascii_lowercase();
    let slots: Vec<TextureSlot> = shader
        .textures
        .iter()
        .map(|t| TextureSlot {
            param: t.param.clone(),
            texture: t.texture.clone(),
            status: match label_of.get(&joaat(&t.texture)) {
                Some(src) => TextureStatus::Found(src.clone()),
                None => TextureStatus::Missing,
            },
        })
        .collect();
    let diffuse = shader.diffuse().and_then(|n| tex_index.get(&joaat(n)).copied());
    if let Some(d) = diffuse {
        scene_tex[d].used = true;
    }
    let is_paint = sname.starts_with("vehicle_paint");
    let has_alpha = diffuse.is_some_and(|d| scene_tex[d].has_alpha);
    let alpha = if sname.contains("glass") {
        AlphaMode::Blend
    } else if sname.contains("decal") || sname.contains("badges") || sname.contains("cutout") || sname.contains("licenseplate") {
        if has_alpha { AlphaMode::Mask(128) } else { AlphaMode::Opaque }
    } else if sname.contains("emissive_alpha") {
        AlphaMode::Blend
    } else {
        AlphaMode::Opaque
    };
    let paint = PaintSlot::for_shader(&shader.name);
    // Livery overlay on paint shaders without their own base texture.
    let livery = if paint.is_some() && diffuse.is_none() {
        shader.texture_for("DiffuseSampler2").and_then(|n| tex_index.get(&joaat(n)).copied())
    } else {
        None
    };
    if let Some(l) = livery {
        scene_tex[l].used = true;
    }
    let (mut metallic, mut roughness) = if is_paint {
        (0.4, 0.3)
    } else if sname.contains("tire") {
        (0.0, 0.9)
    } else if sname.contains("glass") {
        (0.0, 0.05)
    } else {
        (0.0, 0.6)
    };
    let mut alpha = alpha;
    let base_color = if diffuse.is_some() {
        [1.0, 1.0, 1.0, 1.0]
    } else if is_paint {
        // Replaced by Scene::apply_paint.
        [0.6, 0.61, 0.63, 1.0]
    } else if sname.contains("decal") || sname.contains("badges") {
        // A decal whose texture is missing would paint a solid patch: hide it instead.
        alpha = AlphaMode::Blend;
        [0.0, 0.0, 0.0, 0.0]
    } else if let Some((c, m, r)) = shader.diffuse().and_then(shared_texture_fallback) {
        metallic = m;
        roughness = r;
        if c[3] < 1.0 {
            alpha = AlphaMode::Blend;
        }
        c
    } else if sname.contains("glass") {
        [0.02, 0.025, 0.03, 0.45]
    } else {
        [0.45, 0.45, 0.46, 1.0]
    };
    Material {
        name: format!("{}_{}", idx, shader.name),
        shader: shader.name.clone(),
        base_color,
        base_color_texture: diffuse,
        metallic,
        roughness,
        alpha,
        double_sided: sname.contains("glass") || sname.contains("decal"),
        slots,
        paint,
        livery,
    }
}

/// Convert a parsed fragment + textures into a glTF-space scene.
pub fn build_scene(name: &str, frag: &Fragment, sources: Vec<TextureSource>, opts: &LoadOptions, log: &mut Vec<String>) -> Scene {
    let d = &frag.drawable;
    let mut scene = Scene {
        name: name.to_string(),
        bones: d.bones.iter().map(|b| b.name.clone()).collect(),
        bone_pivots: d.bones.iter().map(|b| rage_to_gltf(b.world.w_axis.truncate().into())).collect(),
        ..Default::default()
    };

    // Textures: first source wins for a given name.
    let mut tex_index: HashMap<u32, usize> = HashMap::new();
    let mut label_of: HashMap<u32, String> = HashMap::new();
    for src in sources {
        for t in src.textures {
            if tex_index.contains_key(&t.hash) {
                continue;
            }
            let has_alpha = t.rgba.chunks_exact(4).any(|p| p[3] < 250);
            tex_index.insert(t.hash, scene.textures.len());
            label_of.insert(t.hash, src.label.clone());
            scene.textures.push(SceneTexture {
                name: t.name,
                width: t.width,
                height: t.height,
                format: t.format.label(),
                source: src.label.clone(),
                has_alpha,
                rgba: Arc::new(t.rgba),
                used: false,
                replaced: None,
            });
        }
    }

    scene.materials = d.shaders.iter().enumerate().map(|(i, s)| material_for(s, i, &tex_index, &mut scene.textures, &label_of)).collect();
    if scene.materials.is_empty() {
        scene.materials.push(Material {
            name: "default".into(),
            shader: "default".into(),
            base_color: [0.6, 0.6, 0.6, 1.0],
            base_color_texture: None,
            metallic: 0.0,
            roughness: 0.6,
            alpha: AlphaMode::Opaque,
            double_sided: false,
            slots: Vec::new(),
            paint: None,
            livery: None,
        });
    }
    let mut missing: BTreeMap<String, usize> = BTreeMap::new();
    for m in &scene.materials {
        for s in &m.slots {
            if s.status == TextureStatus::Missing && !s.texture.eq_ignore_ascii_case("none") && !s.texture.is_empty() {
                *missing.entry(s.texture.to_ascii_lowercase()).or_default() += 1;
            }
        }
    }
    if !missing.is_empty() {
        let list: Vec<String> = missing.iter().map(|(t, n)| if *n > 1 { format!("{t} ×{n}") } else { t.clone() }).collect();
        log.push(format!("missing texture(s) ({}, usually in the game's shared texture dictionaries): {}", missing.len(), list.join(", ")));
    }

    let lod = choose_lod(frag, opts.lod, log);
    let models = d.lod(lod);
    log.push(format!("LOD {}: {} model(s), {} shader(s), {} bone(s)", lod.label(), models.len(), d.shaders.len(), d.bones.len()));

    // Accumulate geometry per (bone, material).
    let mut parts: BTreeMap<(usize, usize), MeshPart> = BTreeMap::new();
    let bone_world = |i: usize| d.bones.get(i).map(|b| b.world).unwrap_or(Mat4::IDENTITY);
    let mut bound_bones: Vec<usize> = Vec::new();

    let emit = |model: &Model, xform: Option<Mat4>, bone_override: Option<usize>, parts: &mut BTreeMap<(usize, usize), MeshPart>| {
        for g in &model.geometries {
            let mat = g.shader_index.min(scene.materials.len() - 1);
            let shader = &scene.materials[mat].shader;
            let nmat = xform.map(|m| Mat3::from_mat4(m).inverse().transpose());
            let vert_bone = |vi: usize| -> usize {
                if let Some(b) = bone_override {
                    return b;
                }
                if model.has_skin {
                    if let Some(vb) = &g.vertex_bones {
                        return vb.get(vi).copied().unwrap_or(0) as usize;
                    }
                }
                model.bone_index as usize
            };
            // Map per-part vertex remapping so each part only keeps the vertices it uses.
            let mut remap: HashMap<(usize, u32), u32> = HashMap::new();
            for tri in g.indices.chunks_exact(3) {
                let bone = vert_bone(tri[0] as usize);
                let key = (bone, mat);
                let part = parts.entry(key).or_insert_with(|| {
                    let bname = d.bone_name(bone).unwrap_or("root").to_string();
                    let category = PartCategory::classify(&bname, shader);
                    let group = if category == PartCategory::Glass { format!("{bname} (glass)") } else { bname.clone() };
                    MeshPart {
                        name: format!("{bname}__{}", scene.materials[mat].name),
                        group,
                        bone: bname.clone(),
                        category,
                        material: mat,
                        positions: Vec::new(),
                        normals: Vec::new(),
                        uvs: Vec::new(),
                        uvs1: (!g.uvs1.is_empty()).then(Vec::new),
                        colors: g.colors.as_ref().map(|_| Vec::new()),
                        indices: Vec::new(),
                    }
                });
                for &vi in tri {
                    let new = *remap.entry((bone, vi)).or_insert_with(|| {
                        let i = vi as usize;
                        let mut p = Vec3::from(g.positions[i]);
                        let mut n = g.normals.get(i).map(|n| Vec3::from(*n)).unwrap_or(Vec3::Z);
                        if let (Some(m), Some(nm)) = (xform, nmat) {
                            p = m.transform_point3(p);
                            n = nm * n;
                        }
                        let n = n.try_normalize().unwrap_or(Vec3::Z);
                        part.positions.push(rage_to_gltf(p.into()));
                        part.normals.push(rage_to_gltf(n.into()));
                        let uv = g.uvs.get(i).copied().unwrap_or([0.0, 0.0]);
                        part.uvs.push(if opts.flip_v { [uv[0], 1.0 - uv[1]] } else { uv });
                        if let (Some(dst), Some(uv1)) = (part.uvs1.as_mut(), g.uvs1.get(i)) {
                            dst.push(if opts.flip_v { [uv1[0], 1.0 - uv1[1]] } else { *uv1 });
                        }
                        if let (Some(dst), Some(src)) = (part.colors.as_mut(), g.colors.as_ref()) {
                            dst.push(src[i]);
                        }
                        (part.positions.len() - 1) as u32
                    });
                    part.indices.push(new);
                }
            }
        }
    };

    for model in models {
        if model.has_skin {
            emit(model, None, None, &mut parts);
        } else {
            let b = model.bone_index as usize;
            bound_bones.push(b);
            let x = (b != 0 || d.bones.get(b).is_some()).then(|| bone_world(b));
            emit(model, x, Some(b), &mut parts);
        }
    }

    // Wheel instancing: GTA stores one wheel mesh and instances it on the other wheel bones.
    if opts.instance_wheels {
        let is_wheel = |n: &str| {
            let n = n.to_ascii_lowercase();
            n.starts_with("wheel_") && !n.contains("mesh")
        };
        let source = models.iter().find(|m| !m.has_skin && d.bone_name(m.bone_index as usize).is_some_and(is_wheel));
        if let Some(src) = source {
            let src_bone = src.bone_index as usize;
            let mut instanced = 0;
            for (bi, b) in d.bones.iter().enumerate() {
                if bi == src_bone || !is_wheel(&b.name) || bound_bones.contains(&bi) {
                    continue;
                }
                let right = b.name.to_ascii_lowercase().starts_with("wheel_r");
                let src_right = d.bones[src_bone].name.to_ascii_lowercase().starts_with("wheel_r");
                let flip = if right != src_right { Mat4::from_rotation_z(std::f32::consts::PI) } else { Mat4::IDENTITY };
                emit(src, Some(b.world * flip), Some(bi), &mut parts);
                instanced += 1;
            }
            if instanced > 0 {
                log.push(format!("instanced wheel mesh from {} onto {instanced} wheel bone(s)", d.bones[src_bone].name));
            }
        }
    }

    scene.parts = parts.into_values().filter(|p| !p.indices.is_empty()).collect();
    let flipped = scene.parts.iter_mut().map(fix_winding).filter(|f| *f).count();
    if flipped > 0 {
        log.push(format!("re-oriented triangle winding on {flipped} part(s) to match vertex normals (glTF CCW)"));
    }
    scene.parts.sort_by(|a, b| a.category.cmp(&b.category).then(a.name.cmp(&b.name)));
    log.push(format!(
        "scene: {} part(s), {} vertices, {} triangles, {} texture(s) ({} used)",
        scene.parts.len(),
        scene.vertex_count(),
        scene.triangle_count(),
        scene.textures.len(),
        scene.textures.iter().filter(|t| t.used).count()
    ));
    scene
}

/// Make triangle winding counter-clockwise relative to the stored vertex normals (glTF
/// convention). Returns true if the part was flipped.
pub fn fix_winding(part: &mut MeshPart) -> bool {
    if part.normals.len() != part.positions.len() {
        return false;
    }
    let mut score = 0.0f64;
    for t in part.indices.chunks_exact(3) {
        let [a, b, c] = [t[0] as usize, t[1] as usize, t[2] as usize];
        let (pa, pb, pc) = (Vec3::from(part.positions[a]), Vec3::from(part.positions[b]), Vec3::from(part.positions[c]));
        let face = (pb - pa).cross(pc - pa);
        let n = Vec3::from(part.normals[a]) + Vec3::from(part.normals[b]) + Vec3::from(part.normals[c]);
        score += face.dot(n) as f64;
    }
    if score < 0.0 {
        for t in part.indices.chunks_exact_mut(3) {
            t.swap(1, 2);
        }
        true
    } else {
        false
    }
}
