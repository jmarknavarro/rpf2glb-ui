//! Jenkins one-at-a-time hash ("joaat"), used throughout RAGE for names.

/// Case-insensitive joaat hash, as used by GTA V for texture, shader and file names.
pub fn joaat(s: &str) -> u32 {
    let mut h: u32 = 0;
    for b in s.bytes() {
        h = h.wrapping_add(b.to_ascii_lowercase() as u32);
        h = h.wrapping_add(h << 10);
        h ^= h >> 6;
    }
    h = h.wrapping_add(h << 3);
    h ^= h >> 11;
    h = h.wrapping_add(h << 15);
    h
}

/// Known shader / parameter names used to turn hashes back into readable names.
pub const KNOWN_NAMES: &[&str] = &[
    // shader parameters
    "DiffuseSampler", "DiffuseSampler2", "DiffuseSampler3", "BumpSampler", "SpecSampler",
    "DetailSampler", "DirtSampler", "TintPaletteSampler", "platebgSampler", "PlateBgSampler",
    "PlateBgBumpSampler", "FontSampler", "FontNormalSampler", "EnvironmentSampler",
    "DiffuseTexSampler", "NormalSampler", "DamageSampler", "DiffuseExtraSampler",
    "DiffuseHfSampler", "DistanceMapSampler", "TextureSampler", "SnowSampler",
    "TextureSamplerDiffPal", "anisoNoiseSpecSampler", "VolumeSampler",
    // vehicle shaders
    "vehicle_basic", "vehicle_badges", "vehicle_blurredrotor", "vehicle_blurredrotor_emissive",
    "vehicle_cloth", "vehicle_cloth2", "vehicle_cutout", "vehicle_dash_emissive",
    "vehicle_dash_emissive_opaque", "vehicle_decal", "vehicle_decal2", "vehicle_detail",
    "vehicle_detail2", "vehicle_emissive_alpha", "vehicle_emissive_opaque", "vehicle_generic",
    "vehicle_interior", "vehicle_interior2", "vehicle_licenseplate", "vehicle_lights",
    "vehicle_lightsemissive", "vehicle_lightsemissive_siren", "vehicle_mesh", "vehicle_mesh2_enveff",
    "vehicle_mesh_enveff", "vehicle_nosplash", "vehicle_nowater", "vehicle_paint1",
    "vehicle_paint1_enveff", "vehicle_paint2", "vehicle_paint2_enveff", "vehicle_paint3",
    "vehicle_paint3_enveff", "vehicle_paint3_lvr", "vehicle_paint4", "vehicle_paint4_emissive",
    "vehicle_paint4_enveff", "vehicle_paint5_enveff", "vehicle_paint6", "vehicle_paint6_enveff",
    "vehicle_paint7", "vehicle_paint7_enveff", "vehicle_paint8", "vehicle_paint9",
    "vehicle_shuts", "vehicle_tire", "vehicle_tire_emissive", "vehicle_track", "vehicle_track2",
    "vehicle_track_ammo", "vehicle_track_cutout", "vehicle_track_emissive", "vehicle_track_siren",
    "vehicle_vehglass", "vehicle_vehglass_inner",
    // generic shaders
    "default", "normal", "spec", "normal_spec", "normal_spec_decal", "emissive", "emissivenight",
    "cutout", "decal", "glass", "glass_pv", "glass_env", "normal_decal", "normal_spec_cutout",
    "trees", "cloth_default", "normal_spec_alpha", "normal_spec_reflect", "normal_spec_detail",
    // ped shaders
    "ped", "ped_default", "ped_alpha", "ped_cloth", "ped_cloth_enveff", "ped_decal", "ped_decal_decoration",
    "ped_decal_expensive", "ped_decal_nodiff", "ped_default_cloth", "ped_default_cutout", "ped_default_enveff",
    "ped_default_mp", "ped_default_palette", "ped_emissive", "ped_enveff", "ped_fur", "ped_hair_cutout_alpha",
    "ped_hair_spiked", "ped_nopeddamagedecals", "ped_palette", "ped_wrinkle", "ped_wrinkle_cloth",
    "ped_wrinkle_cs", "ped_wrinkle_enveff",
    // weapon shaders
    "weapon_normal_spec_alpha", "weapon_normal_spec_cutout_palette", "weapon_normal_spec_detail_palette",
    "weapon_normal_spec_detail_tnt", "weapon_normal_spec_palette", "weapon_normal_spec_tnt",
    "weapon_emissive_tnt", "weapon_emissivestrong_alpha",
];

/// Resolve a hash to a readable name if it is a known shader/parameter name.
pub fn lookup_name(hash: u32) -> Option<&'static str> {
    KNOWN_NAMES.iter().copied().find(|n| joaat(n) == hash)
}

/// Readable name for a hash, falling back to `hash_XXXXXXXX`.
pub fn name_or_hex(hash: u32) -> String {
    lookup_name(hash)
        .map(|s| s.to_string())
        .unwrap_or_else(|| format!("hash_{hash:08X}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn joaat_known_values() {
        // Well-known GTA V hashes.
        assert_eq!(joaat("adder"), 0xB779A091);
        assert_eq!(joaat("ADDER"), 0xB779A091);
        assert_eq!(joaat(""), 0);
    }
}
