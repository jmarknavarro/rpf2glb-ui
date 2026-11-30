//! Weapons and peds: detection and scene loading.
//!
//! * Weapons are `w_*.ydr` drawables (`_hi.ydr` for the high-detail model) with `.ytd` /
//!   `+hi.ytd` textures, like vehicles. Attachments (magazines, scopes, …) are separate
//!   drawables placed on the weapon's `WAP*` bones. Which ones exist and which are fitted by
//!   default comes from `weapons.meta` (`AttachPoints`) and `weaponcomponents.meta`.
//! * Peds (players and NPCs) are a skeleton `name.yft` plus one drawable per component
//!   variation (`head_000_r`, `uppr_001_u`, …). Components are stored either one `.ydd` per
//!   variation (`name/uppr_001_u.ydd` in a DLC, `name^uppr_001_u.ydd` when streamed) or all in
//!   one `name.ydd`. The game picks the diffuse texture per variation from
//!   `uppr_diff_001_a_uni.ytd`, not from the shader's texture name.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use super::error::{CoreError, Result};
use super::hash::joaat;
use super::modkit::{items, slot_label, tag, ModPart};
use super::rpf::RpfFileSystem;
use super::scene::{rage_to_gltf, AssetKind, Scene};
use super::vehicle::{apply_texture_packs, build_scene, fit_mod, load_resource, merge_scene, Extras, LoadOptions, TextureSource, VehicleEntry};
use super::yft::{parse_ydd, parse_ydr, parse_yft, Drawable, Fragment, Lod, ShaderTexture};
use super::ytd::{parse_ytd, DecodedTexture};

// ---------------------------------------------------------------------------------------------
// Weapons
// ---------------------------------------------------------------------------------------------

/// One `CWeaponInfo` from `weapons.meta`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct WeaponInfo {
    /// e.g. `WEAPON_VF73`.
    pub name: String,
    /// Drawable name, e.g. `w_sr_vf73`.
    pub model: String,
    /// Attach points: `(bone, [(component name, fitted by default)])`.
    pub attach_points: Vec<(String, Vec<(String, bool)>)>,
}

/// Every `CWeaponInfo` in a `weapons.meta` document.
pub fn parse_weapon_infos(xml: &str) -> Vec<WeaponInfo> {
    let marker = "type=\"CWeaponInfo\"";
    let starts: Vec<usize> = xml.match_indices(marker).map(|(i, _)| i).collect();
    let mut out = Vec::new();
    for (k, &start) in starts.iter().enumerate() {
        let end = starts.get(k + 1).copied().unwrap_or(xml.len());
        let body = &xml[start..end];
        let (Some(name), Some(model)) = (tag(body, "Name"), tag(body, "Model")) else { continue };
        let mut info = WeaponInfo { name: name.trim().to_string(), model: model.trim().to_ascii_lowercase(), attach_points: Vec::new() };
        if let Some(ap) = tag(body, "AttachPoints") {
            for point in items(ap) {
                let Some(bone) = tag(point, "AttachBone") else { continue };
                let comps = tag(point, "Components")
                    .map(|c| {
                        items(c)
                            .into_iter()
                            .filter_map(|it| {
                                let n = tag(it, "Name")?.trim().to_string();
                                let default = it.contains("<Default value=\"true\"");
                                (!n.is_empty()).then_some((n, default))
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                info.attach_points.push((bone.trim().to_string(), comps));
            }
        }
        out.push(info);
    }
    out
}

/// Component name -> drawable model from a `weaponcomponents.meta` document (upper-case names,
/// lower-case models).
pub fn parse_weapon_components(xml: &str) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    let marker = "type=\"CWeaponComponent";
    let starts: Vec<usize> = xml.match_indices(marker).map(|(i, _)| i).collect();
    for (k, &start) in starts.iter().enumerate() {
        let end = starts.get(k + 1).copied().unwrap_or(xml.len());
        let body = &xml[start..end];
        if let (Some(n), Some(m)) = (tag(body, "Name"), tag(body, "Model")) {
            let m = m.trim().to_ascii_lowercase();
            if !m.is_empty() {
                out.insert(n.trim().to_ascii_uppercase(), m);
            }
        }
    }
    out
}

/// Text of every `.meta` file whose name contains `needle` (case-insensitive).
fn metas_named(fs: &RpfFileSystem, needle: &str) -> Vec<String> {
    fs.files
        .iter()
        .enumerate()
        .filter(|(_, f)| f.extension() == "meta" && f.name.to_ascii_lowercase().contains(needle))
        .filter_map(|(i, _)| fs.extract(i).ok())
        .map(|b| String::from_utf8_lossy(&b).into_owned())
        .collect()
}

fn read_weapon_metas(fs: &RpfFileSystem) -> (Vec<WeaponInfo>, BTreeMap<String, String>) {
    let mut infos = Vec::new();
    let mut comps = BTreeMap::new();
    for text in metas_named(fs, "weapon") {
        if text.contains("CWeaponInfo") {
            infos.extend(parse_weapon_infos(&text));
        }
        if text.contains("CWeaponComponent") {
            comps.extend(parse_weapon_components(&text));
        }
    }
    (infos, comps)
}

/// Attachment kinds by model-name suffix, for weapons without metadata.
const ATTACHMENT_WORDS: &[(&str, &str)] = &[
    ("mag", "WAPClip"),
    ("clip", "WAPClip"),
    ("scope", "WAPScop"),
    ("sight", "WAPScop"),
    ("supp", "WAPSupp"),
    ("muzzle", "WAPSupp"),
    ("comp", "WAPSupp"),
    ("flsh", "WAPFlshLasr"),
    ("grip", "WAPGrip"),
    ("barrel", "WAPBarrel"),
    ("stock", "WAPStck"),
];

/// The attach bone a component suffix suggests (`mag1` -> `WAPClip`).
fn guess_attach_bone(suffix: &str) -> Option<&'static str> {
    let s = suffix.to_ascii_lowercase();
    let s = s.strip_prefix("at_").unwrap_or(&s);
    ATTACHMENT_WORDS.iter().find(|(w, _)| s.starts_with(w)).map(|(_, b)| *b)
}

/// Group `w_*.ydr` drawables into weapons (`name.ydr`, `name_hi.ydr`, `name.ytd`, `name+hi.ytd`).
/// Attachment drawables are left out: they are listed under their weapon instead.
pub fn detect_weapons(fs: &RpfFileSystem) -> Vec<VehicleEntry> {
    let mut map: BTreeMap<String, VehicleEntry> = BTreeMap::new();
    for (i, f) in fs.files.iter().enumerate() {
        if !f.is_resource {
            continue;
        }
        let stem = f.stem().to_ascii_lowercase();
        if !stem.starts_with("w_") {
            continue;
        }
        match f.extension().as_str() {
            "ydr" => match stem.strip_suffix("_hi") {
                Some(base) => map.entry(base.to_string()).or_default().yft_hi = Some(i),
                None => map.entry(stem).or_default().yft = Some(i),
            },
            "ytd" => match stem.strip_suffix("+hi") {
                Some(base) => map.entry(base.to_string()).or_default().ytd_hi = Some(i),
                None => map.entry(stem).or_default().ytd = Some(i),
            },
            _ => {}
        }
    }
    let (_, comps) = read_weapon_metas(fs);
    let comp_models: BTreeSet<&str> = comps.values().map(|s| s.as_str()).collect();
    let bases: Vec<String> = map.iter().filter(|(_, v)| v.yft.is_some() || v.yft_hi.is_some()).map(|(k, _)| k.clone()).collect();
    let is_attachment = |name: &str| {
        comp_models.contains(name)
            || bases.iter().any(|b| b.len() < name.len() && name.starts_with(b.as_str()) && name.as_bytes()[b.len()] == b'_' && guess_attach_bone(&name[b.len() + 1..]).is_some())
    };
    map.into_iter()
        .filter(|(k, v)| (v.yft.is_some() || v.yft_hi.is_some()) && !is_attachment(k))
        .map(|(k, mut v)| {
            v.name = k;
            v.kind = AssetKind::Weapon;
            v
        })
        .collect()
}

/// Readable attachment name: `COMPONENT_VF73_CLIP_01` on `WEAPON_VF73` -> `Clip 01`.
fn pretty_component(name: &str, weapon: &str) -> String {
    let short = weapon.trim_start_matches("WEAPON_").to_ascii_uppercase();
    let words: Vec<&str> = name.trim_start_matches("COMPONENT_").split('_').filter(|w| !w.eq_ignore_ascii_case(&short)).collect();
    let words = if words.is_empty() { vec![name] } else { words };
    words
        .iter()
        .map(|w| {
            let w = w.to_ascii_lowercase();
            let mut c = w.chars();
            match c.next() {
                Some(f) => f.to_ascii_uppercase().to_string() + c.as_str(),
                None => String::new(),
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// Attachments for weapon `model` and the default model per attach bone.
fn weapon_attachments(fs: &RpfFileSystem, model: &str) -> (Vec<ModPart>, BTreeMap<String, String>) {
    let (infos, comps) = read_weapon_metas(fs);
    let mut parts = Vec::new();
    let mut defaults = BTreeMap::new();
    let has_drawable = |m: &str| fs.find_by_name(&format!("{m}.ydr")).or_else(|| fs.find_by_name(&format!("{m}_hi.ydr"))).is_some();
    if let Some(info) = infos.iter().find(|i| i.model == model) {
        for (bone, list) in &info.attach_points {
            for (cname, default) in list {
                let Some(m) = comps.get(&cname.to_ascii_uppercase()) else { continue };
                if !has_drawable(m) || parts.iter().any(|p: &ModPart| &p.model == m && &p.kind == bone) {
                    continue;
                }
                if *default {
                    defaults.entry(bone.clone()).or_insert_with(|| m.clone());
                }
                parts.push(ModPart {
                    model: m.clone(),
                    label: pretty_component(cname, &info.name),
                    kind: bone.clone(),
                    bone: bone.clone(),
                    turn_off_bones: Vec::new(),
                    linked_models: Vec::new(),
                });
            }
        }
        return (parts, defaults);
    }
    // No metadata: attachments named `<model>_<kind>…`; the first magazine is fitted.
    let prefix = format!("{model}_");
    let mut names: BTreeSet<String> = BTreeSet::new();
    for f in &fs.files {
        let stem = f.stem().to_ascii_lowercase();
        if f.extension() == "ydr" {
            if let Some(rest) = stem.strip_prefix(&prefix) {
                names.insert(rest.strip_suffix("_hi").unwrap_or(rest).to_string());
            }
        }
    }
    for rest in names {
        let Some(bone) = guess_attach_bone(&rest) else { continue };
        if bone == "WAPClip" {
            defaults.entry(bone.to_string()).or_insert_with(|| format!("{prefix}{rest}"));
        }
        parts.push(ModPart {
            model: format!("{prefix}{rest}"),
            label: rest.replace('_', " "),
            kind: bone.to_string(),
            bone: bone.to_string(),
            turn_off_bones: Vec::new(),
            linked_models: Vec::new(),
        });
    }
    (parts, defaults)
}

/// Load a weapon with its attachments. `mods` picks attachments (model names); slots without a
/// pick get their `weapons.meta` default.
pub fn load_weapon(fs: &RpfFileSystem, v: &VehicleEntry, opts: &LoadOptions, mods: &[String], extras: &Extras) -> Result<Scene> {
    let mut log = Vec::new();
    let fname = |i: usize| fs.files[i].name.clone();
    let use_hi = opts.lod == Lod::High && opts.prefer_hi_model && v.yft_hi.is_some();
    let model_file = if use_hi { v.yft_hi } else { v.yft.or(v.yft_hi) }.ok_or_else(|| CoreError::Format("weapon has no .ydr".into()))?;
    log.push(format!("model: {}", fname(model_file)));
    let frag = parse_ydr(&load_resource(fs, model_file)?)?;
    for w in &frag.warnings {
        log.push(format!("warn [{}]: {w}", fname(model_file)));
    }
    let mut sources = vec![TextureSource { label: format!("embedded ({})", fname(model_file)), textures: frag.drawable.embedded_textures.clone() }];
    for f in [v.ytd_hi, v.ytd].into_iter().flatten() {
        match load_resource(fs, f).and_then(|r| parse_ytd(&r)) {
            Ok(td) => {
                log.push(format!("textures: {} ({} decoded)", fname(f), td.textures.len()));
                sources.push(TextureSource { label: fname(f), textures: td.textures });
            }
            Err(e) => log.push(format!("error [{}]: {e}", fname(f))),
        }
    }
    let mut scene = build_scene(&v.name, &frag, sources.clone(), opts, &mut log);
    scene.kind = AssetKind::Weapon;
    let (parts, defaults) = weapon_attachments(fs, &v.name);
    if !parts.is_empty() {
        log.push(format!("attachments: {} available, {} fitted by default", parts.len(), defaults.len()));
    }
    // Fit one attachment per slot: the user's pick, else the default.
    let mut slots: Vec<&str> = Vec::new();
    for p in &parts {
        if !slots.contains(&p.kind.as_str()) {
            slots.push(&p.kind);
        }
    }
    for slot in slots {
        let pick = parts.iter().find(|p| p.kind == slot && mods.iter().any(|m| m.eq_ignore_ascii_case(&p.model)));
        let pick = pick.or_else(|| defaults.get(slot).and_then(|d| parts.iter().find(|p| p.kind == slot && &p.model == d)));
        if let Some(part) = pick {
            if let Err(e) = fit_mod(fs, &mut scene, &frag, part, &sources, opts, &mut log) {
                log.push(format!("error: attachment {}: {e}", part.model));
            }
        }
    }
    scene.mods = parts;
    let baked = bake_weapon_palettes(&mut scene, 0);
    if baked > 0 {
        log.push(format!("tint: baked palette row 0 (default tint) into {baked} material(s)"));
    }
    apply_texture_packs(&mut scene, extras, &mut log);
    scene.log.splice(0..0, log);
    Ok(scene)
}

/// Weapon `*_palette` shaders store a greyscale diffuse whose alpha indexes a tint palette
/// (`TextureSamplerDiffPal`, one row per weapon tint). Bake row `tint` into an opaque colour
/// texture so the export looks like the game. Returns the number of materials changed.
pub fn bake_weapon_palettes(scene: &mut Scene, tint: u32) -> usize {
    let mut changed = 0;
    for mi in 0..scene.materials.len() {
        let m = &scene.materials[mi];
        if !m.shader.to_ascii_lowercase().contains("palette") {
            continue;
        }
        let Some(di) = m.base_color_texture else { continue };
        let Some(pal_name) = m.slots.iter().find(|s| s.param.eq_ignore_ascii_case("TextureSamplerDiffPal")).map(|s| s.texture.clone()) else { continue };
        let Some(pi) = scene.textures.iter().position(|t| t.name.eq_ignore_ascii_case(&pal_name)) else { continue };
        let name = format!("{}_tint{tint}", scene.textures[di].name);
        let ti = match scene.textures.iter().position(|t| t.name == name) {
            Some(i) => i,
            None => {
                let (d, p) = (&scene.textures[di], &scene.textures[pi]);
                if p.width == 0 || p.height == 0 {
                    continue;
                }
                let row = tint.min(p.height - 1) as usize;
                let pw = p.width as usize;
                let mut rgba = Vec::with_capacity(d.rgba.len());
                for px in d.rgba.chunks_exact(4) {
                    let x = (px[3] as usize * (pw - 1) + 127) / 255;
                    let pc = &p.rgba[(row * pw + x) * 4..(row * pw + x) * 4 + 3];
                    // Greyscale diffuse carries the detail around mid-grey.
                    let k = px[0] as f32 / 128.0;
                    for c in pc {
                        rgba.push((*c as f32 * k).round().clamp(0.0, 255.0) as u8);
                    }
                    rgba.push(255);
                }
                let mut t = d.clone();
                t.name = name;
                t.has_alpha = false;
                t.rgba = std::sync::Arc::new(rgba);
                t.source = format!("{} + {}", d.source, p.name);
                scene.textures.push(t);
                scene.textures.len() - 1
            }
        };
        scene.textures[ti].used = true;
        scene.materials[mi].base_color_texture = Some(ti);
        changed += 1;
    }
    // The raw greyscale diffuse is no longer referenced if every user was baked.
    for t in 0..scene.textures.len() {
        if !scene.materials.iter().any(|m| m.base_color_texture == Some(t) || m.livery == Some(t)) {
            scene.textures[t].used = false;
        }
    }
    changed
}

// ---------------------------------------------------------------------------------------------
// Peds
// ---------------------------------------------------------------------------------------------

/// Ped component slots in game order (`ePedVarComp`).
pub const PED_COMPONENTS: [&str; 12] = ["head", "berd", "hair", "uppr", "lowr", "hand", "feet", "teef", "accs", "task", "decl", "jbib"];

/// Readable name of a ped component slot (`UPPR` / `uppr`).
pub fn ped_slot_label(c: &str) -> String {
    match c.to_ascii_lowercase().as_str() {
        "head" => "Head",
        "berd" => "Mask / beard",
        "hair" => "Hair",
        "uppr" => "Torso",
        "lowr" => "Legs",
        "hand" => "Hands / bag",
        "feet" => "Shoes",
        "teef" => "Neck / accessory",
        "accs" => "Undershirt",
        "task" => "Armour",
        "decl" => "Decals",
        "jbib" => "Top",
        other => return other.to_string(),
    }
    .into()
}

/// `uppr_001_u` -> (slot index, variation 1).
fn parse_component(stem: &str) -> Option<(usize, u32)> {
    let s = stem.to_ascii_lowercase();
    let mut it = s.split('_');
    let (t, n, k) = (it.next()?, it.next()?, it.next()?);
    if it.next().is_some() || n.len() != 3 || k.len() != 1 {
        return None;
    }
    let slot = PED_COMPONENTS.iter().position(|c| *c == t)?;
    Some((slot, n.parse().ok()?))
}

/// `uppr_diff_001_a_uni` -> (slot index, variation 1, texture letter 'a').
fn parse_diffuse_variant(stem: &str) -> Option<(usize, u32, char)> {
    let s = stem.to_ascii_lowercase();
    let mut it = s.split('_');
    let (t, d, n, k) = (it.next()?, it.next()?, it.next()?, it.next()?);
    if d != "diff" || n.len() != 3 || k.len() != 1 {
        return None;
    }
    let slot = PED_COMPONENTS.iter().position(|c| *c == t)?;
    Some((slot, n.parse().ok()?, k.chars().next()?))
}

/// Which ped a component/texture file belongs to: `sophia^uppr_000_r` (streamed) or
/// `…/sophia/uppr_000_r` (DLC folder). Returns `(owner, stem without owner)`.
fn ped_owner(path: &str, stem: &str) -> Option<(String, String)> {
    let stem = stem.to_ascii_lowercase();
    if let Some((owner, rest)) = stem.split_once('^') {
        return Some((owner.to_string(), rest.to_string()));
    }
    let mut segs = path.rsplit('/');
    segs.next();
    let parent = segs.next()?.to_ascii_lowercase();
    if parent.ends_with(".rpf") || parent.is_empty() {
        return None;
    }
    Some((parent, stem))
}

/// Files making up one ped.
#[derive(Debug, Default, Clone)]
struct PedFiles {
    skeleton: Option<usize>,
    /// Owner `name.ytd` (whole-dictionary peds keep every texture here).
    ytd: Option<usize>,
    /// Per-variation component drawables: (slot, variation, component name, file).
    components: Vec<(usize, u32, String, usize)>,
    /// Whole-dictionary `name.ydd` files.
    dictionaries: Vec<usize>,
    /// Diffuse variants: (slot, variation, letter, file).
    diffuse: Vec<(usize, u32, char, usize)>,
}

fn scan_peds(fs: &RpfFileSystem) -> BTreeMap<String, PedFiles> {
    let mut peds: BTreeMap<String, PedFiles> = BTreeMap::new();
    let mut whole_ytd: Vec<(String, usize)> = Vec::new();
    let mut yfts: Vec<(String, usize)> = Vec::new();
    for (i, f) in fs.files.iter().enumerate() {
        if !f.is_resource {
            continue;
        }
        let stem = f.stem();
        match f.extension().as_str() {
            "ydd" => match ped_owner(&f.path, &stem) {
                Some((owner, rest)) if parse_component(&rest).is_some() => {
                    let (slot, n) = parse_component(&rest).unwrap_or_default();
                    peds.entry(owner).or_default().components.push((slot, n, rest, i));
                }
                _ => peds.entry(stem.to_ascii_lowercase()).or_default().dictionaries.push(i),
            },
            "ytd" => match ped_owner(&f.path, &stem) {
                Some((owner, rest)) if parse_diffuse_variant(&rest).is_some() => {
                    let (slot, n, k) = parse_diffuse_variant(&rest).unwrap_or((0, 0, 'a'));
                    peds.entry(owner).or_default().diffuse.push((slot, n, k, i));
                }
                _ => whole_ytd.push((stem.to_ascii_lowercase(), i)),
            },
            "yft" => yfts.push((stem.to_ascii_lowercase(), i)),
            _ => {}
        }
    }
    peds.retain(|_, p| !p.components.is_empty() || !p.dictionaries.is_empty());
    for (stem, i) in yfts {
        if let Some(p) = peds.get_mut(&stem) {
            p.skeleton = Some(i);
        }
    }
    for (stem, i) in whole_ytd {
        if let Some(p) = peds.get_mut(&stem) {
            p.ytd = Some(i);
        }
    }
    for p in peds.values_mut() {
        p.components.sort();
        p.diffuse.sort();
    }
    peds
}

/// Peds in the archive: one entry per ped (its components are listed as variations).
pub fn detect_peds(fs: &RpfFileSystem) -> Vec<VehicleEntry> {
    scan_peds(fs)
        .into_iter()
        .map(|(name, p)| VehicleEntry { name, kind: AssetKind::Ped, yft: p.skeleton, ytd: p.ytd, ..Default::default() })
        .collect()
}

/// Every possible component name for a hash in a whole-dictionary `.ydd`.
fn component_names_by_hash() -> HashMap<u32, String> {
    let mut m = HashMap::new();
    for c in PED_COMPONENTS {
        for n in 0..128 {
            for k in ['r', 'u', 'm', 'b', 'l', 'w', 'a'] {
                let name = format!("{c}_{n:03}_{k}");
                m.insert(joaat(&name), name);
            }
        }
    }
    m
}

/// One loadable component variation.
struct Component {
    slot: usize,
    variation: u32,
    name: String,
    drawable: Option<Drawable>,
    file: Option<usize>,
}

/// Point every non-decal ped shader's diffuse at the variation texture (that is what the game
/// does at runtime; the shader's own texture name is often a leftover).
fn apply_variation_texture(d: &mut Drawable, texture: &str) {
    let h = joaat("DiffuseSampler");
    for s in &mut d.shaders {
        let n = s.name.to_ascii_lowercase();
        if n.contains("decal") {
            continue;
        }
        match s.textures.iter_mut().find(|t| t.param_hash == h) {
            Some(t) => t.texture = texture.to_string(),
            None => s.textures.insert(0, ShaderTexture { param: "DiffuseSampler".into(), param_hash: h, texture: texture.to_string() }),
        }
    }
}

/// Load a ped in its default outfit (variation 000 of each slot) or the variations in `mods`
/// (component names like `uppr_001_u`).
pub fn load_ped(fs: &RpfFileSystem, v: &VehicleEntry, opts: &LoadOptions, mods: &[String], extras: &Extras) -> Result<Scene> {
    let mut log = Vec::new();
    let files = scan_peds(fs).remove(&v.name).ok_or_else(|| CoreError::Format(format!("ped {} has no components", v.name)))?;

    // Skeleton (components are skinned to it; rigid ones are placed at its bones).
    let mut bones = Vec::new();
    if let Some(sk) = files.skeleton {
        match load_resource(fs, sk).and_then(|r| parse_yft(&r)) {
            Ok(f) => {
                log.push(format!("skeleton: {} ({} bones)", fs.files[sk].name, f.drawable.bones.len()));
                bones = f.drawable.bones;
            }
            Err(e) => log.push(format!("error [{}]: {e}", fs.files[sk].name)),
        }
    } else {
        log.push("warn: no skeleton .yft; rigid components are placed at the origin".into());
    }

    // All variations.
    let mut comps: Vec<Component> = files.components.iter().map(|(slot, n, name, f)| Component { slot: *slot, variation: *n, name: name.clone(), drawable: None, file: Some(*f) }).collect();
    if !files.dictionaries.is_empty() {
        let names = component_names_by_hash();
        for &f in &files.dictionaries {
            match load_resource(fs, f).and_then(|r| parse_ydd(&r)) {
                Ok((ds, _)) => {
                    for (k, (hash, d)) in ds.into_iter().enumerate() {
                        let name = names.get(&hash).cloned().unwrap_or_else(|| format!("drawable_{k:03}_u"));
                        let (slot, variation) = parse_component(&name).unwrap_or((0, k as u32));
                        comps.push(Component { slot, variation, name, drawable: Some(d), file: None });
                    }
                }
                Err(e) => log.push(format!("error [{}]: {e}", fs.files[f].name)),
            }
        }
    }
    comps.sort_by(|a, b| (a.slot, a.variation).cmp(&(b.slot, b.variation)));

    // Variations the user can pick (everything but each slot's default, the lowest number).
    let mut parts = Vec::new();
    let mut chosen: Vec<usize> = Vec::new();
    for slot in 0..PED_COMPONENTS.len() {
        let in_slot: Vec<usize> = (0..comps.len()).filter(|&i| comps[i].slot == slot).collect();
        let Some(&default) = in_slot.first() else { continue };
        let kind = format!("PED_{}", PED_COMPONENTS[slot].to_ascii_uppercase());
        for &i in &in_slot[1..] {
            parts.push(ModPart {
                model: comps[i].name.clone(),
                label: format!("Variation {}", comps[i].variation),
                kind: kind.clone(),
                bone: String::new(),
                turn_off_bones: Vec::new(),
                linked_models: Vec::new(),
            });
        }
        let pick = in_slot.iter().copied().find(|&i| mods.iter().any(|m| m.eq_ignore_ascii_case(&comps[i].name)));
        chosen.push(pick.unwrap_or(default));
    }

    let owner_textures: Vec<DecodedTexture> = match files.ytd.map(|f| load_resource(fs, f).and_then(|r| parse_ytd(&r))) {
        Some(Ok(td)) => td.textures,
        Some(Err(e)) => {
            log.push(format!("error: {}.ytd: {e}", v.name));
            Vec::new()
        }
        None => Vec::new(),
    };

    let mut scene = Scene {
        name: v.name.clone(),
        kind: AssetKind::Ped,
        bones: bones.iter().map(|b| b.name.clone()).collect(),
        bone_pivots: bones.iter().map(|b| rage_to_gltf(b.world.w_axis.truncate().into())).collect(),
        ..Default::default()
    };
    let mut missing_variation = Vec::new();
    let mut empty = Vec::new();
    for i in chosen {
        let c = &mut comps[i];
        let mut d = match (c.drawable.take(), c.file) {
            (Some(d), _) => d,
            (None, Some(f)) => match load_resource(fs, f).and_then(|r| parse_ydd(&r)) {
                Ok((ds, w)) => {
                    for w in w {
                        log.push(format!("warn [{}]: {w}", fs.files[f].name));
                    }
                    match ds.into_iter().next() {
                        Some((_, d)) => d,
                        None => continue,
                    }
                }
                Err(e) => {
                    log.push(format!("error [{}]: {e}", fs.files[f].name));
                    continue;
                }
            },
            (None, None) => continue,
        };
        if d.bones.is_empty() {
            d.bones = bones.clone();
        }

        // Diffuse for this variation: texture 'a' of `<slot>_diff_<nnn>_a_*.ytd`, or from the
        // owner dictionary for whole-dictionary peds.
        let mut sources = vec![TextureSource { label: format!("embedded ({})", c.name), textures: d.embedded_textures.clone() }];
        let variant_file = files.diffuse.iter().find(|(s, n, _, _)| *s == c.slot && *n == c.variation).map(|x| x.3);
        let mut variant_tex: Option<String> = None;
        if let Some(f) = variant_file {
            match load_resource(fs, f).and_then(|r| parse_ytd(&r)) {
                Ok(td) => {
                    variant_tex = td.textures.first().map(|t| t.name.clone());
                    sources.push(TextureSource { label: fs.files[f].name.clone(), textures: td.textures });
                }
                Err(e) => log.push(format!("error [{}]: {e}", fs.files[f].name)),
            }
        } else {
            let prefix = format!("{}_diff_{:03}_", PED_COMPONENTS[c.slot], c.variation);
            let mut cands: Vec<&DecodedTexture> = owner_textures.iter().filter(|t| t.name.to_ascii_lowercase().starts_with(&prefix)).collect();
            cands.sort_by(|a, b| a.name.cmp(&b.name));
            variant_tex = cands.first().map(|t| t.name.clone());
        }
        match &variant_tex {
            Some(t) => apply_variation_texture(&mut d, t),
            None => missing_variation.push(c.name.clone()),
        }
        if !owner_textures.is_empty() {
            sources.push(TextureSource { label: format!("{}.ytd", v.name), textures: owner_textures.clone() });
        }

        let frag = Fragment { name: c.name.clone(), drawable: d, warnings: Vec::new() };
        let mut sub_log = Vec::new();
        let ms = build_scene(&c.name, &frag, sources, opts, &mut sub_log);
        for l in sub_log.iter().filter(|l| l.starts_with("missing")) {
            log.push(format!("{}: {l}", c.name));
        }
        // Empty slots ship a placeholder mesh collapsed to a point: leave it out.
        let size = ms.bounds().map(|(a, b)| (0..3).map(|k| b[k] - a[k]).fold(0.0f32, f32::max)).unwrap_or(0.0);
        if size < 0.005 {
            empty.push(c.name.clone());
            continue;
        }
        let tris = ms.triangle_count();
        let group = format!("{}: {}", slot_label(&format!("PED_{}", PED_COMPONENTS[c.slot].to_ascii_uppercase())), c.name);
        let n = merge_scene(&mut scene, ms, None, &group, None, &c.name);
        log.push(format!("component {}: {n} part(s), {tris} triangles, diffuse {}", c.name, variant_tex.as_deref().unwrap_or("(shader default)")));
    }
    if !empty.is_empty() {
        log.push(format!("empty slot(s), placeholder skipped: {}", empty.join(", ")));
    }
    if !missing_variation.is_empty() {
        log.push(format!("no _diff_ texture for: {}", missing_variation.join(", ")));
    }
    log.push(format!("scene: {} part(s), {} vertices, {} triangles", scene.parts.len(), scene.vertex_count(), scene.triangle_count()));
    if !parts.is_empty() {
        log.push(format!("variations: {} available across {} slot(s)", parts.len(), parts.iter().map(|p| &p.kind).collect::<BTreeSet<_>>().len()));
    }
    scene.mods = parts;
    apply_texture_packs(&mut scene, extras, &mut log);
    scene.log.splice(0..0, log);
    Ok(scene)
}

#[cfg(test)]
mod tests {
    use super::*;

    const WEAPONS: &str = r#"<CWeaponInfoBlob><Infos><Item><Infos>
      <Item type="CWeaponInfo"><Name>WEAPON_VF73</Name><Model>w_sr_vf73</Model>
        <AttachPoints>
          <Item><AttachBone>WAPClip</AttachBone><Components>
            <Item><Name>COMPONENT_VF73_CLIP_01</Name><Default value="true"/></Item>
            <Item><Name>COMPONENT_VF73_CLIP_02</Name><Default value="false"/></Item>
          </Components></Item>
          <Item><AttachBone>WAPScop</AttachBone><Components>
            <Item><Name>COMPONENT_VF73_SCOPE_MAX</Name><Default value="false"/></Item>
          </Components></Item>
        </AttachPoints></Item>
      <Item type="CWeaponInfo"><Name>WEAPON_OTHER</Name><Model>w_pi_other</Model></Item>
    </Infos></Item></Infos></CWeaponInfoBlob>"#;

    #[test]
    fn parses_weapon_infos() {
        let infos = parse_weapon_infos(WEAPONS);
        assert_eq!(infos.len(), 2);
        assert_eq!(infos[0].model, "w_sr_vf73");
        assert_eq!(infos[0].attach_points.len(), 2);
        assert_eq!(infos[0].attach_points[0].0, "WAPClip");
        assert_eq!(infos[0].attach_points[0].1, vec![("COMPONENT_VF73_CLIP_01".into(), true), ("COMPONENT_VF73_CLIP_02".into(), false)]);
        assert!(infos[1].attach_points.is_empty());
    }

    #[test]
    fn parses_weapon_components() {
        let xml = r#"<Infos><Item type="CWeaponComponentClipInfo"><Name>COMPONENT_VF73_CLIP_01</Name><Model>w_sr_vf73_mag2</Model></Item>
          <Item type="CWeaponComponentScopeInfo"><Name>COMPONENT_VF73_SCOPE_MAX</Name><Model>W_SR_VF73_SCOPE_MAX</Model></Item></Infos>"#;
        let c = parse_weapon_components(xml);
        assert_eq!(c.get("COMPONENT_VF73_CLIP_01").map(String::as_str), Some("w_sr_vf73_mag2"));
        assert_eq!(c.get("COMPONENT_VF73_SCOPE_MAX").map(String::as_str), Some("w_sr_vf73_scope_max"));
    }

    #[test]
    fn names() {
        assert_eq!(pretty_component("COMPONENT_VF73_CLIP_01", "WEAPON_VF73"), "Clip 01");
        assert_eq!(pretty_component("COMPONENT_AT_SCOPE_MAX", "WEAPON_VF73"), "At Scope Max");
        assert_eq!(guess_attach_bone("mag1"), Some("WAPClip"));
        assert_eq!(guess_attach_bone("at_scope_max"), Some("WAPScop"));
        assert_eq!(guess_attach_bone("mk2"), None);
        assert_eq!(parse_component("uppr_001_u"), Some((3, 1)));
        assert_eq!(parse_component("uppr_001"), None);
        assert_eq!(parse_diffuse_variant("feet_diff_002_c_uni"), Some((6, 2, 'c')));
        assert_eq!(ped_owner("dlc.rpf/peds.rpf/sophia/head_000_r.ydd", "head_000_r"), Some(("sophia".into(), "head_000_r".into())));
        assert_eq!(ped_owner("stream/x.rpf/sophia^head_000_r.ydd", "sophia^head_000_r"), Some(("sophia".into(), "head_000_r".into())));
        assert_eq!(ped_owner("dlc.rpf/peds.rpf/sophia.ydd", "sophia"), None);
        assert_eq!(ped_slot_label("JBIB"), "Top");
        assert_eq!(slot_label("PED_HAIR"), "Hair");
        assert_eq!(slot_label("WAPClip"), "Magazine");
    }
}
