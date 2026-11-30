//! Vehicle tuning parts ("mod kits") from `carcols.meta`, linked to models via the `<kits>` list
//! in `carvariations.meta`. Each visible mod is its own `.yft`, authored in the local space of
//! the base vehicle bone it attaches to, and may hide stock bones (`turnOffBones`).

use std::collections::BTreeSet;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModPart {
    /// Model name of the part's `.yft` (e.g. `skyline_bnt1`).
    pub model: String,
    /// `modShopLabel` (often a text key like `SKYLINE_SKIRT1`).
    pub label: String,
    /// `VMT_*` slot, e.g. `VMT_BONNET`.
    pub kind: String,
    /// Base vehicle bone the part attaches to.
    pub bone: String,
    /// Stock bones whose geometry is hidden while this part is fitted.
    pub turn_off_bones: Vec<String>,
    /// Extra models fitted together with this one.
    pub linked_models: Vec<String>,
}

impl ModPart {
    /// Readable name for UI: the shop label unless it is just the model name in caps.
    pub fn display_name(&self) -> String {
        if self.label.is_empty() || self.label.eq_ignore_ascii_case(&self.model) {
            self.model.clone()
        } else {
            self.label.clone()
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModKit {
    pub name: String,
    pub mods: Vec<ModPart>,
}

/// Human-readable name of a `VMT_*` slot.
pub fn slot_label(kind: &str) -> String {
    // Weapon attach points (`weapons.meta` AttachBone) and ped component slots.
    match kind {
        "WAPClip" | "WAPClip_2" => return "Magazine".into(),
        "WAPScop" | "WAPScop_2" | "WAPScop_3" => return "Scope".into(),
        "WAPSupp" | "WAPSupp_2" => return "Muzzle".into(),
        "WAPFlshLasr" | "WAPFlshLasr_2" | "WAPFlsh" => return "Flashlight".into(),
        "WAPGrip" | "WAPGrip_2" | "WAPGrip_3" => return "Grip".into(),
        "WAPBarrel" => return "Barrel".into(),
        "WAPStck" => return "Stock".into(),
        "gun_root" | "Gun_Root" => return "Finish".into(),
        _ => {}
    }
    if let Some(c) = kind.strip_prefix("PED_") {
        return super::assets::ped_slot_label(c);
    }
    let k = kind.trim_start_matches("VMT_");
    match k {
        "SPOILER" => "Spoiler".into(),
        "BUMPER_F" => "Front bumper".into(),
        "BUMPER_R" => "Rear bumper".into(),
        "SKIRT" => "Side skirts".into(),
        "EXHAUST" => "Exhaust".into(),
        "CHASSIS" => "Chassis".into(),
        "GRILL" => "Grille".into(),
        "BONNET" => "Bonnet".into(),
        "WING_L" => "Left fender".into(),
        "WING_R" => "Right fender".into(),
        "ROOF" => "Roof".into(),
        "PLTHOLDER" => "Plate holder".into(),
        "INTERIOR1" | "INTERIOR2" | "INTERIOR3" | "INTERIOR4" | "INTERIOR5" => format!("Interior {}", &k[8..]),
        "SEATS" => "Seats".into(),
        "STEERING" => "Steering".into(),
        "KNOB" => "Gear knob".into(),
        "ENGINEBAY1" | "ENGINEBAY2" | "ENGINEBAY3" => format!("Engine bay {}", &k[9..]),
        "TRUNK" => "Trunk".into(),
        "HYDRO" => "Hydraulics".into(),
        "DOOR_L" => "Left door".into(),
        "DOOR_R" => "Right door".into(),
        "LIVERY_MOD" => "Livery".into(),
        other => {
            let mut s = other.replace('_', " ").to_ascii_lowercase();
            if let Some(f) = s.get_mut(0..1) {
                f.make_ascii_uppercase();
            }
            s
        }
    }
}

/// Slots that change geometry (others such as engine/brakes/horn are performance-only).
fn is_visual(kind: &str) -> bool {
    !matches!(
        kind,
        "VMT_ENGINE" | "VMT_BRAKES" | "VMT_GEARBOX" | "VMT_HORN" | "VMT_SUSPENSION" | "VMT_ARMOUR" | "VMT_NITROUS" | "VMT_TURBO" | "VMT_SUBWOOFER" | "VMT_WHEELS" | "VMT_WHEELS_REAR_OR_HYDRAULICS"
    )
}

/// Text of the first `<tag ...>…</tag>` in `s` (case-sensitive tag, attributes allowed).
pub(crate) fn tag<'a>(s: &'a str, name: &str) -> Option<&'a str> {
    let open = format!("<{name}");
    let mut from = 0;
    while let Some(i) = s[from..].find(&open) {
        let start = from + i;
        let after = &s[start + open.len()..];
        // Make sure we matched the whole tag name.
        if after.starts_with('>') || after.starts_with(' ') || after.starts_with('/') {
            if after.trim_start().starts_with("/>") {
                return Some("");
            }
            let gt = after.find('>')?;
            let body = &after[gt + 1..];
            let end = body.find(&format!("</{name}>"))?;
            return Some(&body[..end]);
        }
        from = start + open.len();
    }
    None
}

/// Split `s` into the bodies of its top-level `<Item>…</Item>` children (handles nesting).
pub(crate) fn items(s: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut depth = 0usize;
    let mut start = 0usize;
    let mut i = 0usize;
    let b = s.as_bytes();
    while i < b.len() {
        if s[i..].starts_with("<Item") {
            let rest = &s[i..];
            let gt = rest.find('>').unwrap_or(rest.len() - 1);
            let self_closing = rest[..gt].ends_with('/');
            if !self_closing {
                if depth == 0 {
                    start = i + gt + 1;
                }
                depth += 1;
            }
            i += gt + 1;
        } else if s[i..].starts_with("</Item>") {
            if depth == 1 {
                out.push(&s[start..i]);
            }
            depth = depth.saturating_sub(1);
            i += 7;
        } else {
            i += 1;
        }
    }
    out
}

fn text_items(s: Option<&str>) -> Vec<String> {
    s.map(|s| items(s).into_iter().map(|t| t.trim().to_string()).filter(|t| !t.is_empty()).collect()).unwrap_or_default()
}

/// Parse all mod kits (visible mods only) from a `carcols.meta` document.
pub fn parse_carcols(xml: &str) -> Vec<ModKit> {
    let Some(kits) = tag(xml, "Kits") else { return Vec::new() };
    items(kits)
        .into_iter()
        .filter_map(|kit| {
            let name = tag(kit, "kitName")?.trim().to_string();
            let mods = tag(kit, "visibleMods")
                .map(|vm| {
                    items(vm)
                        .into_iter()
                        .filter_map(|m| {
                            let model = tag(m, "modelName")?.trim().to_string();
                            let kind = tag(m, "type").unwrap_or("").trim().to_string();
                            if model.is_empty() || !is_visual(&kind) {
                                return None;
                            }
                            Some(ModPart {
                                label: tag(m, "modShopLabel").unwrap_or("").trim().to_string(),
                                bone: tag(m, "bone").unwrap_or("chassis").trim().to_string(),
                                turn_off_bones: text_items(tag(m, "turnOffBones")),
                                linked_models: text_items(tag(m, "linkedModels")),
                                model,
                                kind,
                            })
                        })
                        .collect()
                })
                .unwrap_or_default();
            Some(ModKit { name, mods })
        })
        .collect()
}

/// Kit names listed for `model` in a `carvariations.meta` document.
pub fn kits_for_model(carvariations: &str, model: &str) -> Vec<String> {
    let Some(vd) = tag(carvariations, "variationData") else { return Vec::new() };
    for item in items(vd) {
        if tag(item, "modelName").is_some_and(|n| n.trim().eq_ignore_ascii_case(model)) {
            return text_items(tag(item, "kits"));
        }
    }
    Vec::new()
}

/// All mod model names across kits (used to keep tuning parts out of the vehicle list).
pub fn all_mod_models(kits: &[ModKit]) -> BTreeSet<String> {
    kits.iter().flat_map(|k| k.mods.iter().flat_map(|m| std::iter::once(m.model.to_ascii_lowercase()).chain(m.linked_models.iter().map(|l| l.to_ascii_lowercase())))).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const CARCOLS: &str = r#"<CVehicleModelInfoVarGlobal><Kits>
      <Item><kitName>998_skyline_modkit</kitName><id value="998" />
        <visibleMods>
          <Item><modelName>skyline_spoil_1</modelName><modShopLabel>Top Secret</modShopLabel><linkedModels />
            <turnOffBones><Item>misc_c</Item></turnOffBones><type>VMT_SPOILER</type><bone>boot</bone></Item>
          <Item><modelName>skyline_bnt1</modelName><modShopLabel>SKYLINE_BNT1</modShopLabel>
            <linkedModels><Item>skyline_bnt1_pins</Item></linkedModels>
            <turnOffBones><Item>bonnet</Item><Item>misc_a</Item></turnOffBones><type>VMT_BONNET</type><bone>bonnet</bone></Item>
          <Item><modelName>skyline_eng</modelName><type>VMT_ENGINE</type><bone>chassis</bone></Item>
        </visibleMods>
        <statMods><Item><identifier /><modifier value="25" /><type>VMT_ENGINE</type></Item></statMods>
      </Item></Kits></CVehicleModelInfoVarGlobal>"#;

    #[test]
    fn parses_kits() {
        let kits = parse_carcols(CARCOLS);
        assert_eq!(kits.len(), 1);
        assert_eq!(kits[0].name, "998_skyline_modkit");
        let m = &kits[0].mods;
        assert_eq!(m.len(), 2, "performance-only mods are skipped");
        assert_eq!(m[0].model, "skyline_spoil_1");
        assert_eq!(m[0].display_name(), "Top Secret");
        assert_eq!(m[0].bone, "boot");
        assert_eq!(m[0].turn_off_bones, vec!["misc_c"]);
        assert!(m[0].linked_models.is_empty());
        assert_eq!(m[1].turn_off_bones, vec!["bonnet", "misc_a"]);
        assert_eq!(m[1].linked_models, vec!["skyline_bnt1_pins"]);
        assert_eq!(m[1].display_name(), "skyline_bnt1");
        assert!(all_mod_models(&kits).contains("skyline_bnt1_pins"));
        assert_eq!(slot_label("VMT_BUMPER_R"), "Rear bumper");
    }

    #[test]
    fn kits_link() {
        let cv = r#"<CVehicleModelInfoVariation><variationData><Item><modelName>skyline</modelName>
          <colors /><kits><Item>998_skyline_modkit</Item></kits></Item></variationData></CVehicleModelInfoVariation>"#;
        assert_eq!(kits_for_model(cv, "SKYLINE"), vec!["998_skyline_modkit"]);
        assert!(kits_for_model(cv, "other").is_empty());
    }
}
