//! GTA V paint colours.
//!
//! `carvariations.meta` (shipped in vehicle DLCs) lists colour *indices* per model; the
//! index → RGB palette itself lives in the base game's `carcols.ymt`, which is not in a mod
//! archive. The table below is an **approximation** of the stock palette (sRGB), good enough
//! for previews and exports; unknown indices fall back to silver.

/// `(index, name, 0xRRGGBB)`
const PALETTE: &[(u8, &str, u32)] = &[
    (0, "Metallic Black", 0x0d1116),
    (1, "Metallic Graphite Black", 0x1c1d21),
    (2, "Metallic Black Steel", 0x32383d),
    (3, "Metallic Dark Silver", 0x454b4f),
    (4, "Metallic Silver", 0x999da0),
    (5, "Metallic Blue Silver", 0xc2c4c6),
    (6, "Metallic Steel Gray", 0x979a97),
    (7, "Metallic Shadow Silver", 0x637380),
    (8, "Metallic Stone Silver", 0x63625c),
    (9, "Metallic Midnight Silver", 0x3c3f47),
    (10, "Metallic Gun Metal", 0x444e54),
    (11, "Metallic Anthracite Grey", 0x1d2129),
    (12, "Matte Black", 0x13181f),
    (13, "Matte Gray", 0x26282a),
    (14, "Matte Light Grey", 0x515554),
    (15, "Util Black", 0x151921),
    (16, "Util Black Poly", 0x1e2429),
    (17, "Util Dark Silver", 0x333a3c),
    (18, "Util Silver", 0x8c9095),
    (19, "Util Gun Metal", 0x39434d),
    (20, "Util Shadow Silver", 0x506272),
    (21, "Worn Black", 0x1e232f),
    (22, "Worn Graphite", 0x363a3f),
    (23, "Worn Silver Grey", 0xa0a199),
    (24, "Worn Silver", 0xd3d3d3),
    (25, "Worn Blue Silver", 0xb7bfca),
    (26, "Worn Shadow Silver", 0x778794),
    (27, "Metallic Red", 0xc00e1a),
    (28, "Metallic Torino Red", 0xda1918),
    (29, "Metallic Formula Red", 0xb6111b),
    (30, "Metallic Blaze Red", 0xa51e23),
    (31, "Metallic Graceful Red", 0x7b1a22),
    (32, "Metallic Garnet Red", 0x8e1b1f),
    (33, "Metallic Desert Red", 0x6f1818),
    (34, "Metallic Cabernet Red", 0x49111d),
    (35, "Metallic Candy Red", 0xb60f25),
    (36, "Metallic Sunrise Orange", 0xd44a17),
    (37, "Metallic Classic Gold", 0xc2944f),
    (38, "Metallic Orange", 0xf78616),
    (39, "Matte Red", 0xcf1f21),
    (40, "Matte Dark Red", 0x732021),
    (41, "Matte Orange", 0xf27d20),
    (42, "Matte Yellow", 0xffc91f),
    (43, "Util Red", 0x9c1016),
    (44, "Util Bright Red", 0xde0f18),
    (45, "Util Garnet Red", 0x8f1e17),
    (46, "Worn Red", 0xa94744),
    (47, "Worn Golden Red", 0xb16c51),
    (48, "Worn Dark Red", 0x371c25),
    (49, "Metallic Dark Green", 0x132428),
    (50, "Metallic Racing Green", 0x122e2b),
    (51, "Metallic Sea Green", 0x12383c),
    (52, "Metallic Olive Green", 0x31423f),
    (53, "Metallic Green", 0x155c2d),
    (54, "Metallic Gasoline Blue Green", 0x1b6770),
    (55, "Matte Lime Green", 0x66b81f),
    (56, "Util Dark Green", 0x22383e),
    (57, "Util Green", 0x1d5a3f),
    (58, "Worn Dark Green", 0x2d423f),
    (59, "Worn Green", 0x45594b),
    (60, "Worn Sea Wash", 0x65867f),
    (61, "Metallic Midnight Blue", 0x222e46),
    (62, "Metallic Dark Blue", 0x233155),
    (63, "Metallic Saxony Blue", 0x304c7e),
    (64, "Metallic Blue", 0x47578f),
    (65, "Metallic Mariner Blue", 0x637ba7),
    (66, "Metallic Harbor Blue", 0x394762),
    (67, "Metallic Diamond Blue", 0xd6e7f1),
    (68, "Metallic Surf Blue", 0x76afbe),
    (69, "Metallic Nautical Blue", 0x345e72),
    (70, "Metallic Bright Blue", 0x0b9cf1),
    (71, "Metallic Purple Blue", 0x2f2d52),
    (72, "Metallic Spinnaker Blue", 0x282c4d),
    (73, "Metallic Ultra Blue", 0x2354a1),
    (74, "Metallic Light Blue", 0x6ea3c6),
    (75, "Util Dark Blue", 0x112552),
    (76, "Util Midnight Blue", 0x1b203e),
    (77, "Util Blue", 0x275190),
    (78, "Util Sea Foam Blue", 0x608592),
    (79, "Util Lightning Blue", 0x2446a8),
    (80, "Util Maui Blue Poly", 0x4271e1),
    (81, "Util Bright Blue", 0x3b39e0),
    (82, "Matte Dark Blue", 0x1f2852),
    (83, "Matte Blue", 0x253aa7),
    (84, "Matte Midnight Blue", 0x1c3551),
    (85, "Worn Dark Blue", 0x4c5f81),
    (86, "Worn Blue", 0x58688e),
    (87, "Worn Light Blue", 0x74b5d8),
    (88, "Metallic Taxi Yellow", 0xffcf20),
    (89, "Metallic Race Yellow", 0xfbe212),
    (90, "Metallic Bronze", 0x916532),
    (91, "Metallic Yellow Bird", 0xe0e13d),
    (92, "Metallic Lime", 0x98d223),
    (93, "Metallic Champagne", 0x9b8c78),
    (94, "Metallic Pueblo Beige", 0x503218),
    (95, "Metallic Dark Ivory", 0x473f2b),
    (96, "Metallic Choco Brown", 0x221b19),
    (97, "Metallic Golden Brown", 0x653f23),
    (98, "Metallic Light Brown", 0x775c3e),
    (99, "Metallic Straw Beige", 0xac9975),
    (100, "Metallic Moss Brown", 0x6c6b4b),
    (101, "Metallic Biston Brown", 0x402e2b),
    (102, "Metallic Beechwood", 0xa4965f),
    (103, "Metallic Dark Beechwood", 0x46231a),
    (104, "Metallic Choco Orange", 0x752b19),
    (105, "Metallic Beach Sand", 0xbfae7b),
    (106, "Metallic Sun Bleached Sand", 0xdfd5b2),
    (107, "Metallic Cream", 0xf7edd5),
    (108, "Util Brown", 0x3a2a1b),
    (109, "Util Medium Brown", 0x785f33),
    (110, "Util Light Brown", 0xb5a079),
    (111, "Metallic White", 0xfffff6),
    (112, "Metallic Frost White", 0xeaeaea),
    (113, "Worn Honey Beige", 0xb0ab94),
    (114, "Worn Brown", 0x453831),
    (115, "Worn Dark Brown", 0x2a282b),
    (116, "Worn Straw Beige", 0x726c57),
    (117, "Brushed Steel", 0x6a747c),
    (118, "Brushed Black Steel", 0x354158),
    (119, "Brushed Aluminium", 0x9ba0a8),
    (120, "Chrome", 0x5870a1),
    (121, "Worn Off White", 0xeae6de),
    (122, "Util Off White", 0xdfddd0),
    (123, "Worn Orange", 0xf2ad2e),
    (124, "Worn Light Orange", 0xf9a458),
    (125, "Metallic Securicor Green", 0x83c566),
    (126, "Worn Taxi Yellow", 0xf1cc40),
    (127, "Police Car Blue", 0x4cc3da),
    (128, "Matte Green", 0x4e6443),
    (129, "Matte Brown", 0xbcac8f),
    (130, "Worn Orange", 0xf8b658),
    (131, "Matte White", 0xfcf9f1),
    (132, "Worn White", 0xfffffb),
    (133, "Worn Olive Army Green", 0x81844c),
    (134, "Pure White", 0xffffff),
    (135, "Hot Pink", 0xf21f99),
    (136, "Salmon Pink", 0xfdd6cd),
    (137, "Metallic Vermillion Pink", 0xdf5891),
    (138, "Orange", 0xf6ae20),
    (139, "Green", 0xb0ee6e),
    (140, "Blue", 0x08e9fa),
    (141, "Metallic Black Blue", 0x0a0c17),
    (142, "Metallic Black Purple", 0x0c0d18),
    (143, "Metallic Black Red", 0x0e0d14),
    (144, "Hunter Green", 0x9f9e8a),
    (145, "Metallic Purple", 0x621276),
    (146, "Metallic V Dark Blue", 0x0b1421),
    (147, "Modshop Black", 0x11141a),
    (148, "Matte Purple", 0x6b1f7b),
    (149, "Matte Dark Purple", 0x1e1d22),
    (150, "Metallic Lava Red", 0xbc1917),
    (151, "Matte Forest Green", 0x2d362a),
    (152, "Matte Olive Drab", 0x696748),
    (153, "Matte Desert Brown", 0x7a6c55),
    (154, "Matte Desert Tan", 0xc3b492),
    (155, "Matte Foliage Green", 0x5a6352),
    (156, "Default Alloy", 0x81827f),
    (157, "Epsilon Blue", 0xafd6e4),
    (158, "Pure Gold", 0x7a6440),
    (159, "Brushed Gold", 0x7f6a48),
];

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Paint {
    /// Linear base colour (glTF `baseColorFactor` is linear).
    pub rgb: [f32; 3],
    pub metallic: f32,
    pub roughness: f32,
}

impl Default for Paint {
    fn default() -> Self {
        Paint::SILVER
    }
}

impl Paint {
    pub const SILVER: Paint = Paint { rgb: [0.6, 0.61, 0.63], metallic: 0.5, roughness: 0.3 };

    pub fn from_srgb8(r: u8, g: u8, b: u8, metallic: f32, roughness: f32) -> Self {
        // glTF baseColorFactor is linear; convert from sRGB.
        let lin = |c: u8| {
            let c = c as f32 / 255.0;
            if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
        };
        Paint { rgb: [lin(r), lin(g), lin(b)], metallic, roughness }
    }

    pub fn to_srgb8(self) -> [u8; 3] {
        let enc = |c: f32| {
            let c = c.clamp(0.0, 1.0);
            let s = if c <= 0.003_130_8 { c * 12.92 } else { 1.055 * c.powf(1.0 / 2.4) - 0.055 };
            (s * 255.0).round() as u8
        };
        [enc(self.rgb[0]), enc(self.rgb[1]), enc(self.rgb[2])]
    }
}

/// Name and paint for a stock colour index.
pub fn gta_color(index: u8) -> Option<(&'static str, Paint)> {
    PALETTE.iter().find(|(i, _, _)| *i == index).map(|(_, name, hex)| {
        let (r, g, b) = ((hex >> 16) as u8, (hex >> 8) as u8, *hex as u8);
        let lower = name.to_ascii_lowercase();
        let (metallic, roughness) = if lower.contains("chrome") {
            (1.0, 0.05)
        } else if lower.contains("brushed") {
            (0.9, 0.35)
        } else if lower.starts_with("matte") {
            (0.0, 0.75)
        } else if lower.starts_with("worn") || lower.starts_with("util") {
            (0.1, 0.55)
        } else {
            (0.5, 0.28)
        };
        (*name, Paint::from_srgb8(r, g, b, metallic, roughness))
    })
}

pub fn color_name(index: u8) -> String {
    gta_color(index).map(|(n, _)| n.to_string()).unwrap_or_else(|| format!("colour {index}"))
}

/// One `<colors><Item>` entry: primary, secondary, pearlescent, wheel (+ optional extras).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PaintSet {
    pub indices: Vec<u8>,
}

impl PaintSet {
    pub fn primary(&self) -> Option<u8> {
        self.indices.first().copied()
    }
    pub fn secondary(&self) -> Option<u8> {
        self.indices.get(1).copied()
    }
    pub fn label(&self) -> String {
        let p = self.primary().map(color_name).unwrap_or_default();
        let s = self.secondary().map(color_name).unwrap_or_default();
        if p == s { p } else { format!("{p} / {s}") }
    }
}

fn tag_text<'a>(s: &'a str, tag: &str) -> Option<&'a str> {
    let open = format!("<{tag}");
    let start = s.find(&open)?;
    let after = &s[start..];
    let gt = after.find('>')?;
    let close = format!("</{tag}>");
    let end = after.find(&close)?;
    (gt < end).then(|| &after[gt + 1..end])
}

/// Extract the colour sets for `model` from a `carvariations.meta` XML document.
/// Plain string scanning (no XML dependency); tolerant of formatting differences.
pub fn parse_carvariations(xml: &str, model: &str) -> Vec<PaintSet> {
    let lower = xml.to_ascii_lowercase();
    let model = model.to_ascii_lowercase();
    let mut out = Vec::new();
    let mut pos = 0;
    while let Some(i) = lower[pos..].find("<modelname>") {
        let start = pos + i;
        let next = lower[start + 11..].find("<modelname>").map(|n| start + 11 + n).unwrap_or(lower.len());
        let block = &lower[start..next];
        pos = start + 11;
        let Some(name) = tag_text(block, "modelname") else { continue };
        if name.trim() != model {
            continue;
        }
        let Some(colors) = tag_text_balanced(block, "colors") else { break };
        let mut rest = colors;
        while let Some(ii) = rest.find("<indices") {
            let r = &rest[ii..];
            if let Some(t) = tag_text(r, "indices") {
                let indices: Vec<u8> = t.split(|c: char| !c.is_ascii_digit()).filter(|x| !x.is_empty()).filter_map(|x| x.parse().ok()).collect();
                if !indices.is_empty() {
                    out.push(PaintSet { indices });
                }
            }
            rest = &r[8..];
        }
        break;
    }
    out
}

fn tag_text_balanced<'a>(s: &'a str, tag: &str) -> Option<&'a str> {
    let start = s.find(&format!("<{tag}>"))?;
    let end = s[start..].find(&format!("</{tag}>"))? + start;
    Some(&s[start + tag.len() + 2..end])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_carvariations() {
        let xml = r#"<CVehicleModelInfoVariation><variationData>
          <Item><modelName>other</modelName><colors><Item><indices content="char_array">5 5 5 5</indices></Item></colors></Item>
          <Item><modelName>skyline</modelName>
            <colors>
              <Item><indices content="char_array">
                0
                0
                6
                156
              </indices><liveries><Item value="false" /></liveries></Item>
              <Item><indices content="char_array">2 2 134 156</indices></Item>
            </colors>
          </Item></variationData></CVehicleModelInfoVariation>"#;
        let sets = parse_carvariations(xml, "Skyline");
        assert_eq!(sets.len(), 2);
        assert_eq!(sets[0].indices, vec![0, 0, 6, 156]);
        assert_eq!(sets[1].primary(), Some(2));
        assert_eq!(sets[0].label(), "Metallic Black");
        assert!(parse_carvariations(xml, "missing").is_empty());
    }

    #[test]
    fn palette_lookup() {
        let (n, p) = gta_color(134).unwrap();
        assert_eq!(n, "Pure White");
        assert_eq!(p.to_srgb8(), [255, 255, 255]);
        assert!(gta_color(250).is_none());
    }
}
