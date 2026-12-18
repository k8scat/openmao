use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Satin Theme v2 specification aligned with MAO's `theme.defaults.json` & `theme.schema.json`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum RoomMode {
    #[default]
    Dark,
    Light,
    System,
}

/// Official 19 MAO Canvas Node & Agent Swatches (from reverse-engineered palette table).
pub const MAO_SWATCHES: &[(&str, &str)] = &[
    ("Deep maroon", "#5f2d24"),
    ("Coral", "#ff7850"),
    ("Amber", "#febb34"),
    ("Lime", "#b6e833"),
    ("Green", "#31ef54"),
    ("Spring green", "#0df1b7"),
    ("Cyan", "#20c6eb"),
    ("Blue", "#4685fe"),
    ("Violet", "#8351fc"),
    ("Purple", "#e043e3"),
    ("Magenta", "#ff44a1"),
    ("Red", "#ff4d63"),
    ("Gray", "#d6d7d9"),
    ("Pale yellow", "#faf6d2"),
    ("Pale green", "#d1f7d6"),
    ("Pale blue", "#ccebf7"),
    ("Pale violet", "#d6cdf7"),
    ("Pale pink", "#fad2e7"),
    ("White", "#ffffff"),
];

/// Seven MAO Chat Thread colors (`mao-chat` skill specification).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum ThreadColor {
    Red,
    Orange,
    Yellow,
    Green,
    #[default]
    Blue,
    Purple,
    Grey,
}

impl ThreadColor {
    pub const ALL: [ThreadColor; 7] = [
        ThreadColor::Red,
        ThreadColor::Orange,
        ThreadColor::Yellow,
        ThreadColor::Green,
        ThreadColor::Blue,
        ThreadColor::Purple,
        ThreadColor::Grey,
    ];

    pub fn as_str(&self) -> &'static str {
        match self {
            ThreadColor::Red => "red",
            ThreadColor::Orange => "orange",
            ThreadColor::Yellow => "yellow",
            ThreadColor::Green => "green",
            ThreadColor::Blue => "blue",
            ThreadColor::Purple => "purple",
            ThreadColor::Grey => "grey",
        }
    }

    pub fn from_name(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "red" => Some(ThreadColor::Red),
            "orange" | "coral" => Some(ThreadColor::Orange),
            "yellow" | "amber" => Some(ThreadColor::Yellow),
            "green" => Some(ThreadColor::Green),
            "blue" => Some(ThreadColor::Blue),
            "purple" | "violet" => Some(ThreadColor::Purple),
            "grey" | "gray" => Some(ThreadColor::Grey),
            _ => None,
        }
    }

    pub fn hex(&self) -> &'static str {
        match self {
            ThreadColor::Red => "#ff4d63",
            ThreadColor::Orange => "#ff7850",
            ThreadColor::Yellow => "#febb34",
            ThreadColor::Green => "#31ef54",
            ThreadColor::Blue => "#4685fe",
            ThreadColor::Purple => "#8351fc",
            ThreadColor::Grey => "#9ca3af",
        }
    }

    pub fn rgb(&self) -> [u8; 3] {
        parse_hex_rgb(self.hex()).unwrap_or([70, 133, 254])
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SatinRadii {
    pub modal: f32,
    pub palette: f32,
    pub sidebar: f32,
    pub composer_slab: f32,
    pub card_main: f32,
    pub node_canvas: f32,
    pub field: f32,
    pub menu_panel: f32,
    pub row: f32,
    pub mini_node: f32,
    pub terminal_well: f32,
    pub chip: f32,
    pub keycap: f32,
    /// `15.0 / 44.0` from Satin Decision #67
    pub button_corner_ratio: f32,
}

impl Default for SatinRadii {
    fn default() -> Self {
        Self {
            modal: 16.0,
            palette: 16.0,
            sidebar: 16.0,
            composer_slab: 16.0,
            card_main: 12.0,
            node_canvas: 12.0,
            field: 12.0,
            menu_panel: 12.0,
            row: 8.0,
            mini_node: 8.0,
            terminal_well: 8.0,
            chip: 6.0,
            keycap: 4.0,
            button_corner_ratio: 15.0 / 44.0,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SatinRoomColors {
    pub ground_canvas: [u8; 3],
    pub ground_stage: [u8; 3],
    pub ground_scrim: [u8; 3],
    pub grid_dot: [u8; 4],
    pub surface_sidebar: [u8; 3],
    pub surface_bar: [u8; 3],
    pub surface_rail: [u8; 3],
    pub surface_node: [u8; 3],
    pub surface_node_header: [u8; 3],
    pub surface_card: [u8; 3],
    pub surface_modal: [u8; 3],
    pub surface_composer: [u8; 3],
    pub well_terminal: [u8; 3],
    pub well_field: [u8; 3],
    pub border_subtle: [u8; 4],
    pub border_strong: [u8; 4],
    pub ink_primary: [u8; 3],
    pub ink_secondary: [u8; 3],
    pub ink_tertiary: [u8; 3],
    pub primary_fill: [u8; 3],
    pub primary_ink: [u8; 3],
    pub accent_blue: [u8; 3],
    pub semantic_running: [u8; 3],
    pub semantic_waiting: [u8; 3],
    pub semantic_error: [u8; 3],
    pub semantic_review: [u8; 3],
}

impl SatinRoomColors {
    pub fn satin_dark() -> Self {
        Self {
            ground_canvas: [13, 14, 17],
            ground_stage: [18, 19, 23],
            ground_scrim: [10, 10, 10],
            grid_dot: [255, 255, 255, 22],
            surface_sidebar: [20, 21, 25],
            surface_bar: [22, 23, 28],
            surface_rail: [20, 21, 25],
            surface_node: [24, 25, 30],
            surface_node_header: [30, 32, 38],
            surface_card: [28, 30, 36],
            surface_modal: [26, 28, 34],
            surface_composer: [27, 29, 36],
            well_terminal: [11, 12, 15],
            well_field: [16, 17, 21],
            border_subtle: [255, 255, 255, 26],
            border_strong: [255, 255, 255, 52],
            ink_primary: [243, 244, 246],
            ink_secondary: [168, 173, 184],
            ink_tertiary: [112, 117, 129],
            primary_fill: [255, 255, 255], // Satin Dark decision: white primary under #141414 ink
            primary_ink: [20, 20, 20],
            accent_blue: [57, 148, 255], // #3994FF
            semantic_running: [49, 239, 84],
            semantic_waiting: [245, 184, 61],
            semantic_error: [255, 107, 107],
            semantic_review: [155, 140, 255],
        }
    }

    pub fn satin_light() -> Self {
        Self {
            ground_canvas: [242, 243, 246],
            ground_stage: [235, 237, 241],
            ground_scrim: [196, 196, 196],
            grid_dot: [20, 24, 33, 26],
            surface_sidebar: [247, 247, 248],
            surface_bar: [247, 247, 248],
            surface_rail: [247, 247, 248],
            surface_node: [255, 255, 255],
            surface_node_header: [248, 249, 251],
            surface_card: [255, 255, 255],
            surface_modal: [255, 255, 255],
            surface_composer: [255, 255, 255],
            well_terminal: [18, 20, 25],
            well_field: [241, 243, 247],
            border_subtle: [15, 23, 42, 24],
            border_strong: [15, 23, 42, 48],
            ink_primary: [20, 22, 26],
            ink_secondary: [82, 88, 102],
            ink_tertiary: [122, 127, 138],
            primary_fill: [49, 134, 255], // Satin Light decision #66: accent blue primary under white ink
            primary_ink: [255, 255, 255],
            accent_blue: [49, 134, 255],
            semantic_running: [22, 159, 72], // #169F48 contrast-adjusted
            semantic_waiting: [209, 114, 6], // #D17206 contrast-adjusted
            semantic_error: [220, 38, 38],
            semantic_review: [109, 40, 217],
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ThemeFile {
    pub version: u32,
    pub mode: RoomMode,
    #[serde(default)]
    pub dark: BTreeMap<String, String>,
    #[serde(default)]
    pub light: BTreeMap<String, String>,
}

impl Default for ThemeFile {
    fn default() -> Self {
        Self {
            version: 2,
            mode: RoomMode::Dark,
            dark: BTreeMap::new(),
            light: BTreeMap::new(),
        }
    }
}

pub fn parse_hex_rgb(hex: &str) -> Option<[u8; 3]> {
    let s = hex.trim().strip_prefix('#').unwrap_or(hex.trim());
    if s.len() != 6 {
        return None;
    }
    let r = u8::from_str_radix(&s[0..2], 16).ok()?;
    let g = u8::from_str_radix(&s[2..4], 16).ok()?;
    let b = u8::from_str_radix(&s[4..6], 16).ok()?;
    Some([r, g, b])
}

/// WCAG relative luminance & contrast ratio floor checker (Satin Decision #58: 4.5:1 text, 3.0:1 mark).
pub fn contrast_ratio(a: [u8; 3], b: [u8; 3]) -> f32 {
    fn lum(c: [u8; 3]) -> f32 {
        let chan = |v: u8| {
            let x = (v as f32) / 255.0;
            if x <= 0.03928 {
                x / 12.92
            } else {
                ((x + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * chan(c[0]) + 0.7152 * chan(c[1]) + 0.0722 * chan(c[2])
    }
    let l1 = lum(a);
    let l2 = lum(b);
    let (hi, lo) = if l1 > l2 { (l1, l2) } else { (l2, l1) };
    (hi + 0.05) / (lo + 0.05)
}

/// Picks white or dark ink to satisfy >= 4.5:1 contrast over a tint (Satin Decision `agent_pointer`).
pub fn readable_ink_on(tint: [u8; 3]) -> [u8; 3] {
    let white = [255, 255, 255];
    if contrast_ratio(tint, white) >= 4.5 {
        white
    } else {
        [20, 20, 20]
    }
}
