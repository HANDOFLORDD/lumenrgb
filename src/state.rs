//! Persistent application state, curated profiles and shared runtime state (LumenRGB v2).

use serde::{Deserialize, Serialize};
use std::ffi::c_void;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU32, AtomicU64, Ordering};
use std::sync::{Condvar, Mutex};
use std::time::{Duration, Instant};

use crate::effects::Frame;
use windows::core::{w, PWSTR};
use windows::Win32::Foundation::{
    CloseHandle, LocalFree, ERROR_FILE_NOT_FOUND, ERROR_SUCCESS, HANDLE, HLOCAL,
};
use windows::Win32::Security::Authorization::ConvertSidToStringSidW;
use windows::Win32::Security::{
    GetTokenInformation, TokenElevation, TokenUser, TOKEN_ELEVATION, TOKEN_QUERY, TOKEN_USER,
};
use windows::Win32::System::Registry::{
    RegCloseKey, RegDeleteValueW, RegGetValueW, RegOpenKeyExW, RegSetValueExW, HKEY,
    HKEY_CURRENT_USER, KEY_SET_VALUE, REG_SZ, RRF_RT_REG_SZ,
};
use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

pub const DEFAULT_PROFILE_ID: &str = "jade-obsidian";
pub const DEFAULT_GAMMA: f32 = 2.2;
pub const IDENTIFY_DURATION: Duration = Duration::from_millis(1500);

#[allow(dead_code)]
pub const ZONE_KEYS: [&str; 7] = ["mobo", "argb1", "argb2", "argb3", "ram1", "ram2", "keyboard"];

/// All 18 v2 2D spatial shaders.
#[allow(dead_code)]
pub const EFFECT_IDS: [&str; 18] = [
    "nebula",
    "jade_flow",
    "ripples",
    "aurora",
    "storm",
    "visor",
    "liquid",
    "ember",
    "starfield",
    "prism",
    "multizone",
    "breathe",
    "meteor",
    "static",
    "audio_horizon",
    "ambient",
    "thermal",
    "lights_out",
];

#[allow(dead_code)]
pub const DIRECTION_IDS: [&str; 5] = [
    "forward",
    "reverse",
    "diagonal",
    "radial_out",
    "radial_in",
];

pub const CATEGORY_IDS: [&str; 7] = [
    "curated",
    "cosmic",
    "nature",
    "cinema",
    "architectural",
    "reactive",
    "saved",
];

/// Canonicalize a shader id, including legacy aliases from v1 config files.
pub fn canonical_effect(effect: &str) -> &'static str {
    match effect.trim().to_ascii_lowercase().as_str() {
        "ocean" => "ripples",
        "cyberpunk" => "storm",
        "plasma" => "liquid",
        "starlight" => "starfield",
        "rainbow" | "spectrum" => "prism",
        "gradient" => "multizone",
        "breathing" | "heartbeat" => "breathe",
        "audio" => "audio_horizon",
        "nebula" => "nebula",
        "jade_flow" => "jade_flow",
        "ripples" => "ripples",
        "aurora" => "aurora",
        "storm" => "storm",
        "visor" => "visor",
        "liquid" => "liquid",
        "ember" => "ember",
        "starfield" => "starfield",
        "prism" => "prism",
        "multizone" => "multizone",
        "breathe" => "breathe",
        "meteor" => "meteor",
        "static" => "static",
        "audio_horizon" => "audio_horizon",
        "ambient" => "ambient",
        "thermal" => "thermal",
        "lights_out" => "lights_out",
        _ => "static",
    }
}

pub fn canonical_direction(direction: &str) -> &'static str {
    match direction.trim().to_ascii_lowercase().as_str() {
        "reverse" => "reverse",
        "diagonal" => "diagonal",
        "radial_out" | "outward" => "radial_out",
        "radial_in" | "inward" => "radial_in",
        _ => "forward",
    }
}

/// Engine frame-rate cap chosen in Hardware settings.
pub const DEFAULT_FPS_LIMIT: u32 = 60;

pub fn normalize_fps(fps: u32) -> u32 {
    fps.clamp(15, 60)
}

pub fn normalize_gamma(gamma: f32) -> f32 {
    if gamma.is_finite() {
        gamma.clamp(1.0, 3.0)
    } else {
        DEFAULT_GAMMA
    }
}

/// Strict ASCII `#RRGGBB` validator/normalizer. Also expands legacy `#RGB`.
/// Never slices UTF-8 by byte offsets and never panics on arbitrary input.
pub fn normalize_hex_color(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    let hex = trimmed.strip_prefix('#').unwrap_or(trimmed);
    if !hex.is_ascii() {
        return None;
    }
    let bytes = hex.as_bytes();
    match bytes.len() {
        6 if bytes.iter().all(|b| b.is_ascii_hexdigit()) => {
            Some(format!("#{}", hex.to_ascii_uppercase()))
        }
        3 if bytes.iter().all(|b| b.is_ascii_hexdigit()) => {
            let mut out = String::with_capacity(7);
            out.push('#');
            for &b in bytes {
                let ch = (b as char).to_ascii_uppercase();
                out.push(ch);
                out.push(ch);
            }
            Some(out)
        }
        _ => None,
    }
}

// ---------------------------------------------------------------------------
// Effects / profiles
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct EffectConfig {
    pub effect: String,
    pub colors: Vec<String>,
    pub brightness: u8,
    pub speed: u8,
    pub scale: u8,
    pub contrast: u8,
    pub direction: String,
    pub reactivity: u8,
}

fn d_effect() -> String {
    "static".into()
}

fn d_colors() -> Vec<String> {
    vec!["#00E5FF".into()]
}

fn d_brightness() -> u8 {
    85
}

fn d_speed() -> u8 {
    50
}

fn d_scale() -> u8 {
    50
}

fn d_contrast() -> u8 {
    65
}

fn d_direction() -> String {
    "forward".into()
}

fn d_reactivity() -> u8 {
    50
}

impl Default for EffectConfig {
    fn default() -> Self {
        Self {
            effect: d_effect(),
            colors: d_colors(),
            brightness: d_brightness(),
            speed: d_speed(),
            scale: d_scale(),
            contrast: d_contrast(),
            direction: d_direction(),
            reactivity: d_reactivity(),
        }
    }
}

impl EffectConfig {
    pub fn normalize(&mut self) {
        self.effect = canonical_effect(&self.effect).to_string();

        let mut colors = Vec::with_capacity(5);
        for raw in &self.colors {
            if let Some(hex) = normalize_hex_color(raw) {
                colors.push(hex);
                if colors.len() == 5 {
                    break;
                }
            }
        }
        if colors.is_empty() {
            colors.push("#00E5FF".into());
        }
        self.colors = colors;

        self.brightness = self.brightness.min(100);
        self.speed = self.speed.min(100);
        self.scale = self.scale.clamp(10, 100);
        self.contrast = self.contrast.min(100);
        self.reactivity = self.reactivity.min(100);
        self.direction = canonical_direction(&self.direction).to_string();
    }

    #[allow(dead_code)]
    pub fn static_solid(effect: &str, color: &str, brightness: u8) -> Self {
        let mut out = Self {
            effect: effect.into(),
            colors: vec![color.into()],
            brightness,
            speed: 40,
            scale: 50,
            contrast: 50,
            direction: "forward".into(),
            reactivity: 50,
        };
        out.normalize();
        out
    }
}

// ---------------------------------------------------------------------------
// Zones & spatial layout
// ---------------------------------------------------------------------------

/// Maximum LED count for each zone key.
pub fn zone_led_cap(zone_key: &str) -> u32 {
    match zone_key {
        "argb1" | "argb2" | "argb3" => 120,
        "mobo" => 12,
        "ram1" | "ram2" => 16,
        "keyboard" => 85,
        _ => 120,
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct ZoneConfig {
    #[serde(skip)]
    pub matrix_6x22: bool,
    pub label: String,
    pub enabled: bool,
    pub brightness: u32,
    pub led_count: u32,
    pub max_leds: u32,
    pub connected: bool,
    pub detail: String,
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
    pub angle: f32,
}

impl Default for ZoneConfig {
    fn default() -> Self {
        // Neutral sentinel defaults: missing fields in legacy/partial configs are
        // restored from the per-zone defaults in `ZonesState::normalize`.
        Self {
            matrix_6x22: false,
            label: String::new(),
            enabled: true,
            brightness: 100,
            led_count: 1,
            max_leds: 0,
            connected: false,
            detail: String::new(),
            x: 0.0,
            y: 0.0,
            width: 0.0,
            height: 0.0,
            angle: 0.0,
        }
    }
}

impl ZoneConfig {
    /// Clamp/normalize this zone using its key and the canonical per-zone layout.
    pub fn normalize_for(&mut self, key: &str, default: &ZoneConfig) {
        if self.label.trim().is_empty() {
            self.label = default.label.clone();
        }
        if self.detail.trim().is_empty() {
            self.detail = default.detail.clone();
        }
        self.brightness = self.brightness.min(100);
        let cap = if self.matrix_6x22 {
            132
        } else {
            zone_led_cap(key)
        };
        self.max_leds = cap;
        self.led_count = self.led_count.clamp(1, cap);

        let layout_valid = self.x.is_finite()
            && self.y.is_finite()
            && self.width.is_finite()
            && self.height.is_finite()
            && self.angle.is_finite()
            && self.width > 0.0
            && self.height > 0.0;
        if layout_valid {
            self.x = self.x.clamp(0.0, 1.0);
            self.y = self.y.clamp(0.0, 1.0);
            self.width = self.width.clamp(0.01, 1.0);
            self.height = self.height.clamp(0.01, 1.0);
            self.angle = self.angle.rem_euclid(360.0);
        } else {
            self.x = default.x;
            self.y = default.y;
            self.width = default.width;
            self.height = default.height;
            self.angle = default.angle;
        }
    }

    pub fn set_led_count(&mut self, key: &str, count: u32) {
        let cap = if self.matrix_6x22 {
            132
        } else {
            zone_led_cap(key)
        };
        self.max_leds = cap;
        self.led_count = count.clamp(1, cap);
    }

    pub fn set_brightness(&mut self, brightness: u32) {
        self.brightness = brightness.min(100);
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct ZonesState {
    pub mobo: ZoneConfig,
    pub argb1: ZoneConfig,
    pub argb2: ZoneConfig,
    pub argb3: ZoneConfig,
    pub ram1: ZoneConfig,
    pub ram2: ZoneConfig,
    pub keyboard: ZoneConfig,
}

/// Backwards-compatible alias used by the hardware layer.
#[allow(dead_code)]
pub type Zones = ZonesState;

#[allow(clippy::too_many_arguments)]
fn default_zone(
    label: &str,
    detail: &str,
    led_count: u32,
    max_leds: u32,
    x: f32,
    y: f32,
    width: f32,
    height: f32,
    angle: f32,
) -> ZoneConfig {
    ZoneConfig {
        matrix_6x22: false,
        label: label.into(),
        enabled: true,
        brightness: 100,
        led_count,
        max_leds,
        connected: false,
        detail: detail.into(),
        x,
        y,
        width,
        height,
        angle,
    }
}

impl Default for ZonesState {
    fn default() -> Self {
        Self {
            mobo: default_zone(
                "Motherboard & 12V RGB",
                "Auto-detecting USB HID controller",
                3,
                12,
                0.42,
                0.44,
                0.16,
                0.18,
                0.0,
            ),
            argb1: default_zone(
                "ARGB Header 1",
                "Addressable Gen2 Ch 1",
                24,
                120,
                0.16,
                0.44,
                0.16,
                0.56,
                90.0,
            ),
            argb2: default_zone(
                "ARGB Header 2",
                "Addressable Gen2 Ch 2",
                24,
                120,
                0.46,
                0.16,
                0.54,
                0.14,
                0.0,
            ),
            argb3: default_zone(
                "ARGB Header 3",
                "Addressable Gen2 Ch 3",
                24,
                120,
                0.80,
                0.44,
                0.16,
                0.56,
                90.0,
            ),
            ram1: default_zone(
                "RGB Memory Slot 1",
                "SMBus (PawnIO)",
                8,
                16,
                0.58,
                0.42,
                0.04,
                0.28,
                90.0,
            ),
            ram2: default_zone(
                "RGB Memory Slot 2",
                "SMBus (PawnIO)",
                8,
                16,
                0.64,
                0.42,
                0.04,
                0.28,
                90.0,
            ),
            keyboard: default_zone(
                "Primary Keyboard",
                "Auto-detecting USB HID keyboard",
                85,
                120,
                0.50,
                0.84,
                0.78,
                0.16,
                0.0,
            ),
        }
    }
}

impl ZonesState {
    #[allow(dead_code)]
    pub fn get(&self, key: &str) -> Option<&ZoneConfig> {
        match key {
            "mobo" => Some(&self.mobo),
            "argb1" => Some(&self.argb1),
            "argb2" => Some(&self.argb2),
            "argb3" => Some(&self.argb3),
            "ram1" => Some(&self.ram1),
            "ram2" => Some(&self.ram2),
            "keyboard" => Some(&self.keyboard),
            _ => None,
        }
    }

    pub fn get_mut(&mut self, key: &str) -> Option<&mut ZoneConfig> {
        match key {
            "mobo" => Some(&mut self.mobo),
            "argb1" => Some(&mut self.argb1),
            "argb2" => Some(&mut self.argb2),
            "argb3" => Some(&mut self.argb3),
            "ram1" => Some(&mut self.ram1),
            "ram2" => Some(&mut self.ram2),
            "keyboard" => Some(&mut self.keyboard),
            _ => None,
        }
    }

    pub fn iter(&self) -> [(&'static str, &ZoneConfig); 7] {
        [
            ("mobo", &self.mobo),
            ("argb1", &self.argb1),
            ("argb2", &self.argb2),
            ("argb3", &self.argb3),
            ("ram1", &self.ram1),
            ("ram2", &self.ram2),
            ("keyboard", &self.keyboard),
        ]
    }

    pub fn iter_mut(&mut self) -> [(&'static str, &mut ZoneConfig); 7] {
        [
            ("mobo", &mut self.mobo),
            ("argb1", &mut self.argb1),
            ("argb2", &mut self.argb2),
            ("argb3", &mut self.argb3),
            ("ram1", &mut self.ram1),
            ("ram2", &mut self.ram2),
            ("keyboard", &mut self.keyboard),
        ]
    }

    /// Enforce all per-zone caps, labels, spatial defaults and brightness bounds.
    pub fn normalize(&mut self) {
        let defaults = ZonesState::default();
        for (key, zone) in self.iter_mut() {
            if let Some(def) = defaults.get(key) {
                zone.normalize_for(key, def);
            }
        }
    }

    #[allow(dead_code)]
    pub fn set_led_count(&mut self, key: &str, count: u32) -> bool {
        if let Some(zone) = self.get_mut(key) {
            zone.set_led_count(key, count);
            true
        } else {
            false
        }
    }

    #[allow(dead_code)]
    pub fn set_brightness(&mut self, key: &str, brightness: u32) -> bool {
        if let Some(zone) = self.get_mut(key) {
            zone.set_brightness(brightness);
            true
        } else {
            false
        }
    }

    #[allow(dead_code)]
    pub fn set_enabled(&mut self, key: &str, enabled: bool) -> bool {
        if let Some(zone) = self.get_mut(key) {
            zone.enabled = enabled;
            true
        } else {
            false
        }
    }

    #[allow(dead_code)]
    pub fn set_position(
        &mut self,
        key: &str,
        x: Option<f32>,
        y: Option<f32>,
        angle: Option<f32>,
    ) -> bool {
        if let Some(zone) = self.get_mut(key) {
            if let Some(v) = x {
                if v.is_finite() {
                    zone.x = v.clamp(0.0, 1.0);
                }
            }
            if let Some(v) = y {
                if v.is_finite() {
                    zone.y = v.clamp(0.0, 1.0);
                }
            }
            if let Some(v) = angle {
                if v.is_finite() {
                    zone.angle = v.rem_euclid(360.0);
                }
            }
            true
        } else {
            false
        }
    }
}

// ---------------------------------------------------------------------------
// Profiles (24 curated built-in scenes)
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct Profile {
    pub id: String,
    pub name: String,
    pub subtitle: String,
    pub category: String,
    pub builtin: bool,
    pub sync_keyboard_with_pc: bool,
    pub pc_effect: EffectConfig,
    pub keyboard_effect: EffectConfig,
}

impl Default for Profile {
    fn default() -> Self {
        Self {
            id: String::new(),
            name: String::new(),
            subtitle: String::new(),
            category: "saved".into(),
            builtin: false,
            sync_keyboard_with_pc: true,
            pc_effect: EffectConfig::default(),
            keyboard_effect: EffectConfig::default(),
        }
    }
}

impl Profile {
    pub fn normalize(&mut self) {
        if !self.builtin {
            self.category = "saved".into();
        } else {
            let cat = self.category.trim().to_ascii_lowercase();
            self.category = if CATEGORY_IDS.contains(&cat.as_str()) {
                cat
            } else {
                "curated".into()
            };
        }
        self.pc_effect.normalize();
        self.keyboard_effect.normalize();
    }
}

#[allow(clippy::too_many_arguments)]
fn scene(
    id: &str,
    name: &str,
    subtitle: &str,
    category: &str,
    effect: &str,
    colors: &[&str],
    brightness: u8,
    speed: u8,
    scale: u8,
    contrast: u8,
    direction: &str,
    reactivity: u8,
    keyboard_color: &str,
) -> Profile {
    let pc_effect = EffectConfig {
        effect: effect.into(),
        colors: colors.iter().map(|s| s.to_string()).collect(),
        brightness,
        speed,
        scale,
        contrast,
        direction: direction.into(),
        reactivity,
    };
    let keyboard_effect = EffectConfig {
        effect: "static".into(),
        colors: vec![keyboard_color.into()],
        brightness: 75,
        speed: 40,
        scale: 50,
        contrast: 50,
        direction: "forward".into(),
        reactivity: 50,
    };
    Profile {
        id: id.into(),
        name: name.into(),
        subtitle: subtitle.into(),
        category: category.into(),
        builtin: true,
        sync_keyboard_with_pc: true,
        pc_effect,
        keyboard_effect,
    }
}

/// All 24 curated built-in scene profiles.
pub fn builtin_profiles() -> Vec<Profile> {
    vec![
        scene(
            "jade-obsidian",
            "Jade Obsidian",
            "Deep obsidian shadows with luminous emerald & amethyst veins",
            "curated",
            "jade_flow",
            &["#000807", "#00352F", "#00CC84", "#1A0038", "#78FFD6"],
            88,
            46,
            55,
            68,
            "forward",
            60,
            "#00CC84",
        ),
        scene(
            "neon-nebula",
            "Neon Nebula",
            "Domain-warped cosmic clouds with cyan & magenta star glints",
            "cosmic",
            "nebula",
            &["#120024", "#002B36", "#00BAFF", "#F500FF", "#E8F8FF"],
            90,
            44,
            58,
            72,
            "diagonal",
            60,
            "#00BAFF",
        ),
        scene(
            "galaxy-ripples",
            "Galaxy Ripples",
            "Concentric deep-space interference rings in cobalt & violet",
            "cosmic",
            "ripples",
            &["#0C001C", "#0018E8", "#7A00F7", "#C83CB9", "#F06BFF"],
            88,
            48,
            54,
            70,
            "radial_out",
            60,
            "#7A00F7",
        ),
        scene(
            "dark-magic",
            "Dark Magic",
            "Arcane ultraviolet currents pierced by crimson energy flares",
            "curated",
            "nebula",
            &["#0A0014", "#3A0073", "#9E004A", "#FF0022", "#FF6B8A"],
            88,
            50,
            52,
            76,
            "forward",
            60,
            "#FF0022",
        ),
        scene(
            "neon-storm",
            "Neon Storm",
            "Electric storm cells crackling with cyan lightning and violet rain",
            "cinema",
            "storm",
            &["#000D16", "#00283B", "#00F0FF", "#E600FF", "#FFFFFF"],
            90,
            56,
            55,
            74,
            "forward",
            60,
            "#00F0FF",
        ),
        scene(
            "poison-bloom",
            "Poison Bloom",
            "Toxic violet tendrils unfurling into phosphorescent emerald",
            "curated",
            "jade_flow",
            &["#09001A", "#36008C", "#7A12FF", "#C04BFF", "#00E88F"],
            88,
            45,
            58,
            72,
            "diagonal",
            60,
            "#00E88F",
        ),
        scene(
            "deep-space",
            "Deep Space",
            "Drifting cosmic dust and distant starlight in frozen blue",
            "cosmic",
            "starfield",
            &["#000714", "#001838", "#0E3A75", "#7CC4FF", "#FFFFFF"],
            86,
            38,
            60,
            78,
            "forward",
            60,
            "#7CC4FF",
        ),
        scene(
            "visor-stealth",
            "Visor Stealth",
            "Razor-thin crimson scanner sweep across obsidian black",
            "cinema",
            "visor",
            &["#000000", "#1F000B", "#FF0055", "#FF5599", "#FFFFFF"],
            92,
            54,
            50,
            82,
            "forward",
            60,
            "#FF0055",
        ),
        scene(
            "psychedelic-silk",
            "Psychedelic Silk",
            "Fluid chromatic eddies weaving violet, cyan and magenta",
            "nature",
            "liquid",
            &["#14002E", "#002E38", "#7B00FF", "#00E5FF", "#FF00CC"],
            88,
            48,
            52,
            64,
            "diagonal",
            60,
            "#00E5FF",
        ),
        scene(
            "multizone-studio",
            "Multizone Studio",
            "Precision architectural color sweep calibrated across every zone",
            "architectural",
            "multizone",
            &["#0055FF", "#6E00FF", "#FF00AA", "#FF6A00", "#FFD000"],
            86,
            32,
            50,
            45,
            "forward",
            60,
            "#FF00AA",
        ),
        scene(
            "boreal-curtain",
            "Boreal Curtain",
            "Northern lights rippling through cold teal and violet skies",
            "nature",
            "aurora",
            &["#000A12", "#003844", "#00E59B", "#00A8FF", "#8B5CF6"],
            88,
            42,
            56,
            70,
            "forward",
            60,
            "#00E59B",
        ),
        scene(
            "obsidian-ember",
            "Obsidian Ember",
            "Glowing furnace coal embers rising through smoldering obsidian",
            "nature",
            "ember",
            &["#080100", "#4A0A00", "#D92B00", "#FF7A00", "#FFD27D"],
            90,
            52,
            58,
            74,
            "forward",
            60,
            "#FF7A00",
        ),
        scene(
            "tokyo-rain",
            "Tokyo Rain",
            "Neon rain streaks sliding across a midnight cyberpunk alley",
            "cinema",
            "meteor",
            &["#050214", "#160838", "#FF1E6E", "#00D8FF", "#9D4EDD"],
            90,
            62,
            55,
            78,
            "diagonal",
            60,
            "#FF1E6E",
        ),
        scene(
            "bioluminescence",
            "Bioluminescence",
            "Abyssal water glowing with pulsing turquoise life",
            "nature",
            "jade_flow",
            &["#00060F", "#001D3D", "#0066CC", "#00F5D4", "#9BF6FF"],
            88,
            40,
            60,
            70,
            "radial_out",
            60,
            "#00F5D4",
        ),
        scene(
            "sunset-drive",
            "Sunset Drive",
            "Synthwave horizon melting through magenta into golden amber",
            "cinema",
            "prism",
            &["#140424", "#5E0B5C", "#E62465", "#FF7326", "#FFD166"],
            88,
            42,
            50,
            60,
            "diagonal",
            60,
            "#FF7326",
        ),
        scene(
            "liquid-mercury",
            "Liquid Mercury",
            "Polished chrome ribbons flowing in cool monochrome light",
            "architectural",
            "liquid",
            &["#05070A", "#1B2430", "#64748B", "#CBD5E1", "#FFFFFF"],
            82,
            36,
            54,
            68,
            "forward",
            60,
            "#CBD5E1",
        ),
        scene(
            "solar-flare",
            "Solar Flare",
            "Radiant plasma corona erupting in molten gold and crimson",
            "cosmic",
            "ember",
            &["#0F0200", "#661000", "#FF3300", "#FF9900", "#FFF2B2"],
            92,
            58,
            52,
            72,
            "radial_out",
            60,
            "#FF3300",
        ),
        scene(
            "crimson-eclipse",
            "Crimson Eclipse",
            "Blood-red interference rings collapsing toward a dark core",
            "curated",
            "ripples",
            &["#050002", "#2E000A", "#99001A", "#FF1433", "#FF8A80"],
            88,
            44,
            54,
            76,
            "radial_in",
            60,
            "#FF1433",
        ),
        scene(
            "nordic-frost",
            "Nordic Frost",
            "Glacial aurora drifting over pale arctic ice fields",
            "nature",
            "aurora",
            &["#020812", "#0A2540", "#1E6091", "#56CFE1", "#E0FBFC"],
            84,
            36,
            58,
            66,
            "forward",
            60,
            "#56CFE1",
        ),
        scene(
            "warm-tungsten",
            "Warm Tungsten",
            "Slow breathing amber glow from a classic filament lamp",
            "architectural",
            "breathe",
            &["#140800", "#5C2604", "#C96012", "#FF9E44", "#FFD8A8"],
            78,
            28,
            50,
            55,
            "forward",
            60,
            "#FF9E44",
        ),
        scene(
            "optical-prism",
            "Optical Prism",
            "Refracted spectral ribbons splitting pure white light",
            "architectural",
            "prism",
            &["#08001A", "#0055FF", "#00E5C3", "#FF4D8D", "#FFB703"],
            86,
            40,
            48,
            58,
            "forward",
            60,
            "#00E5C3",
        ),
        scene(
            "audio-horizon",
            "Audio Horizon",
            "Reactive spectral horizon pulsing with live desktop audio",
            "reactive",
            "audio_horizon",
            &["#040014", "#1B0059", "#00C2FF", "#FF007A", "#FFFFFF"],
            92,
            55,
            52,
            70,
            "forward",
            70,
            "#00C2FF",
        ),
        scene(
            "g60sd-ambience",
            "G60SD Ambience",
            "Spatial screen sync mirroring your OLED monitor edge to edge",
            "reactive",
            "ambient",
            &["#000000", "#333333", "#888888", "#CCCCCC", "#FFFFFF"],
            90,
            50,
            50,
            50,
            "forward",
            65,
            "#888888",
        ),
        scene(
            "rtx-thermal",
            "RTX Thermal",
            "Live GPU thermal spectrum from icy blue to warning crimson",
            "reactive",
            "thermal",
            &["#0066FF", "#00E59B", "#FFB703", "#FF2A00", "#FF0044"],
            88,
            40,
            50,
            55,
            "forward",
            60,
            "#FFB703",
        ),
    ]
}

// ---------------------------------------------------------------------------
// Application state
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Telemetry {
    pub ram_mb: f64,
    pub gpu_temp_c: i32,
    pub audio_level: f64,
    pub fps: u32,
}

impl Default for Telemetry {
    fn default() -> Self {
        Self {
            ram_mb: 6.0,
            gpu_temp_c: 0,
            audio_level: 0.0,
            fps: 0,
        }
    }
}

/// Dynamic auto-discovered RGB device outside the 7 primary chassis zones
/// (HID LampArray, MSI/Gigabyte/ASRock/Corsair/Lian Li/NZXT/Razer/Logitech/
/// SteelSeries/Wooting/QMK, OpenRGB SDK, JSON community plugins, extra RAM DIMMs).
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct UniversalDeviceInfo {
    pub id: String,
    pub name: String,
    pub vendor: String,
    pub kind: String,
    pub is_keyboard: bool,
    pub led_count: u32,
    pub connected: bool,
    pub enabled: bool,
    pub detail: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct AppState {
    pub active_profile_id: String,
    pub lights_out: bool,
    pub sync_keyboard_with_pc: bool,
    pub launch_on_startup: bool,
    pub startup_elevated: bool,
    pub is_elevated: bool,
    pub pawnio_installed: bool,
    pub fps_limit: u32,
    pub openrgb_bridge: bool,
    pub openrgb_status: String,
    pub pawnio_status: String,
    pub plugins_loaded: usize,
    pub led_gamma: f32,
    pub pc_effect: EffectConfig,
    pub keyboard_effect: EffectConfig,
    pub zones: ZonesState,
    pub universal_devices: Vec<UniversalDeviceInfo>,
    pub disabled_extra_ids: Vec<String>,
    pub profiles: Vec<Profile>,
    pub telemetry: Telemetry,
    #[serde(default)]
    pub star_prompt_starred: bool,
    #[serde(default)]
    pub star_prompt_next_at_unix: u64,
}

impl Default for AppState {
    fn default() -> Self {
        let profiles = builtin_profiles();
        let active = profiles
            .iter()
            .find(|p| p.id == DEFAULT_PROFILE_ID)
            .cloned()
            .unwrap_or_else(|| profiles[0].clone());
        let startup = startup_status();
        Self {
            active_profile_id: DEFAULT_PROFILE_ID.into(),
            lights_out: false,
            sync_keyboard_with_pc: active.sync_keyboard_with_pc,
            launch_on_startup: startup.enabled,
            startup_elevated: startup.elevated,
            is_elevated: is_process_elevated(),
            pawnio_installed: crate::hw::ene_ram::is_pawnio_dll_installed(),
            fps_limit: DEFAULT_FPS_LIMIT,
            openrgb_bridge: false,
            openrgb_status: "Disabled".into(),
            pawnio_status: "Checking...".into(),
            plugins_loaded: 0,
            led_gamma: DEFAULT_GAMMA,
            pc_effect: active.pc_effect.clone(),
            keyboard_effect: active.keyboard_effect.clone(),
            zones: ZonesState::default(),
            universal_devices: Vec::new(),
            disabled_extra_ids: Vec::new(),
            profiles,
            telemetry: Telemetry::default(),
            star_prompt_starred: false,
            star_prompt_next_at_unix: 0,
        }
    }
}

/// Returns current Unix timestamp in whole seconds (0 if clock predates epoch).
pub fn current_unix_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Computes the next eligible Unix timestamp for the non-annoying in-app GitHub Star reminder,
/// randomized uniformly between 4 hours (`14_400s`) and 5 hours (`18_000s`) from `now_unix`.
pub fn next_star_prompt_unix(now_unix: u64, entropy_seed: u64) -> u64 {
    const MIN_COOLDOWN_SECS: u64 = 4 * 3600;
    const SPAN_SECS: u64 = 3600 + 1; // 14_400..=18_000 inclusive
    let mut z = entropy_seed.wrapping_add(0x9E37_79B9_7F4A_7C15);
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^= z >> 31;
    now_unix.saturating_add(MIN_COOLDOWN_SECS + (z % SPAN_SECS))
}

impl AppState {
    /// Apply a profile by id. Returns true if it existed.
    pub fn apply_profile(&mut self, id: &str) -> bool {
        let Some(p) = self.profiles.iter().find(|p| p.id == id).cloned() else {
            return false;
        };
        self.active_profile_id = p.id;
        self.sync_keyboard_with_pc = p.sync_keyboard_with_pc;
        self.pc_effect = p.pc_effect;
        self.keyboard_effect = p.keyboard_effect;
        self.lights_out = self.pc_effect.effect == "lights_out";
        true
    }
}

// ---------------------------------------------------------------------------
// Persistence (%APPDATA%\Lumen\config.json)
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
struct PersistedConfig {
    active_profile_id: Option<String>,
    lights_out: Option<bool>,
    sync_keyboard_with_pc: Option<bool>,
    openrgb_bridge: Option<bool>,
    fps_limit: Option<u32>,
    disabled_extra_ids: Vec<String>,
    led_gamma: f32,
    pc_effect: Option<EffectConfig>,
    keyboard_effect: Option<EffectConfig>,
    zones: ZonesState,
    custom_profiles: Vec<Profile>,
    star_prompt_starred: bool,
    star_prompt_next_at_unix: u64,
}

impl Default for PersistedConfig {
    fn default() -> Self {
        Self {
            active_profile_id: None,
            lights_out: None,
            sync_keyboard_with_pc: None,
            openrgb_bridge: None,
            fps_limit: None,
            disabled_extra_ids: Vec::new(),
            led_gamma: DEFAULT_GAMMA,
            pc_effect: None,
            keyboard_effect: None,
            zones: ZonesState::default(),
            custom_profiles: Vec::new(),
            star_prompt_starred: false,
            star_prompt_next_at_unix: 0,
        }
    }
}

impl PersistedConfig {
    fn from_state(state: &AppState) -> Self {
        Self {
            active_profile_id: Some(state.active_profile_id.clone()),
            lights_out: Some(state.lights_out),
            sync_keyboard_with_pc: Some(state.sync_keyboard_with_pc),
            openrgb_bridge: Some(state.openrgb_bridge),
            fps_limit: Some(state.fps_limit),
            disabled_extra_ids: state.disabled_extra_ids.clone(),
            led_gamma: normalize_gamma(state.led_gamma),
            pc_effect: Some(state.pc_effect.clone()),
            keyboard_effect: Some(state.keyboard_effect.clone()),
            zones: state.zones.clone(),
            custom_profiles: state
                .profiles
                .iter()
                .filter(|p| !p.builtin)
                .cloned()
                .collect(),
            star_prompt_starred: state.star_prompt_starred,
            star_prompt_next_at_unix: state.star_prompt_next_at_unix,
        }
    }
}

pub fn config_dir() -> PathBuf {
    if let Ok(appdata) = std::env::var("APPDATA") {
        if !appdata.is_empty() {
            return Path::new(&appdata).join("LumenRGB");
        }
    }
    if let Ok(profile) = std::env::var("USERPROFILE") {
        return Path::new(&profile)
            .join("AppData")
            .join("Roaming")
            .join("LumenRGB");
    }
    PathBuf::from("LumenRGB")
}

/// Legacy v1.x `%APPDATA%\Lumen` directory, checked transparently for seamless upgrades.
pub fn legacy_config_dir() -> Option<PathBuf> {
    if let Ok(appdata) = std::env::var("APPDATA") {
        if !appdata.is_empty() {
            return Some(Path::new(&appdata).join("Lumen"));
        }
    }
    if let Ok(profile) = std::env::var("USERPROFILE") {
        return Some(
            Path::new(&profile)
                .join("AppData")
                .join("Roaming")
                .join("Lumen"),
        );
    }
    None
}

pub fn config_path() -> PathBuf {
    config_dir().join("config.json")
}

fn quarantine_corrupt(path: &Path) {
    let dest = config_dir().join("config.json.corrupt");
    let _ = std::fs::remove_file(&dest);
    let _ = std::fs::rename(path, &dest);
}

/// Serialize one persisted snapshot atomically: write full JSON to
/// `config.json.tmp.<pid>`, fsync, then rename over `config.json`.
fn write_persisted_atomic(cfg: &PersistedConfig) -> bool {
    use std::io::Write;

    let dir = config_dir();
    if std::fs::create_dir_all(&dir).is_err() {
        return false;
    }
    let Ok(json) = serde_json::to_vec_pretty(cfg) else {
        return false;
    };
    let path = dir.join("config.json");
    let tmp = dir.join(format!("config.json.tmp.{}", std::process::id()));

    let write_result = (|| -> std::io::Result<()> {
        let mut file = std::fs::File::create(&tmp)?;
        file.write_all(&json)?;
        file.sync_all()?;
        Ok(())
    })();
    if write_result.is_err() {
        let _ = std::fs::remove_file(&tmp);
        return false;
    }
    if std::fs::rename(&tmp, &path).is_ok() {
        true
    } else {
        let _ = std::fs::remove_file(&tmp);
        false
    }
}

impl AppState {
    pub fn load() -> Self {
        let mut state = AppState::default();
        let mut path = config_path();
        if !path.exists() {
            if let Some(legacy_dir) = legacy_config_dir() {
                let legacy_cfg = legacy_dir.join("config.json");
                if legacy_cfg.exists() {
                    path = legacy_cfg;
                }
            }
        }
        let text = match std::fs::read_to_string(&path) {
            Ok(text) => text,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                let st = startup_status();
                state.launch_on_startup = st.enabled;
                state.startup_elevated = st.elevated;
                return state;
            }
            Err(_) => {
                // Unreadable / invalid-UTF-8 config is treated as corrupt.
                if path.exists() {
                    quarantine_corrupt(&path);
                }
                let st = startup_status();
                state.launch_on_startup = st.enabled;
                state.startup_elevated = st.elevated;
                return state;
            }
        };

        let saved = match serde_json::from_str::<PersistedConfig>(&text) {
            Ok(saved) => saved,
            Err(_) => {
                // Never wipe/overwrite a corrupt config: preserve it for diagnosis
                // and fall back to clean defaults.
                quarantine_corrupt(&path);
                let st = startup_status();
                state.launch_on_startup = st.enabled;
                state.startup_elevated = st.elevated;
                return state;
            }
        };

        if let Some(id) = saved.active_profile_id {
            if !id.trim().is_empty() {
                state.active_profile_id = id;
            }
        }
        if let Some(v) = saved.lights_out {
            state.lights_out = v;
        }
        if let Some(v) = saved.sync_keyboard_with_pc {
            state.sync_keyboard_with_pc = v;
        }
        if let Some(v) = saved.openrgb_bridge {
            state.openrgb_bridge = v;
        }
        if let Some(v) = saved.fps_limit {
            state.fps_limit = normalize_fps(v);
        }
        state.disabled_extra_ids = saved.disabled_extra_ids;
        state.led_gamma = normalize_gamma(saved.led_gamma);
        state.star_prompt_starred = saved.star_prompt_starred;
        state.star_prompt_next_at_unix = saved.star_prompt_next_at_unix;

        if let Some(mut pc) = saved.pc_effect {
            pc.normalize();
            state.pc_effect = pc;
        }
        if let Some(mut kb) = saved.keyboard_effect {
            kb.normalize();
            state.keyboard_effect = kb;
        }

        state.zones = saved.zones;
        state.zones.normalize();

        // Built-ins first, then persisted custom profiles (deduplicated).
        let builtin_ids: Vec<String> = state.profiles.iter().map(|p| p.id.clone()).collect();
        for mut p in saved.custom_profiles {
            let id = p.id.trim().to_string();
            if p.builtin || id.is_empty() || builtin_ids.contains(&id) {
                continue;
            }
            if state.profiles.iter().any(|x| x.id == id) {
                continue;
            }
            p.id = id;
            if p.name.trim().is_empty() {
                p.name = "Custom Profile".into();
            }
            p.builtin = false;
            p.normalize();
            state.profiles.push(p);
        }

        if !state
            .profiles
            .iter()
            .any(|p| p.id == state.active_profile_id)
        {
            state.active_profile_id = DEFAULT_PROFILE_ID.into();
        }

        // Task Scheduler + Registry are authoritative for the startup toggle.
        let st = startup_status();
        state.launch_on_startup = st.enabled;
        state.startup_elevated = st.elevated;
        state
    }

    #[allow(dead_code)]
    pub fn to_persisted(&self) -> impl Serialize {
        PersistedConfig::from_state(self)
    }

    #[allow(dead_code)]
    pub fn save(&self) -> bool {
        write_persisted_atomic(&PersistedConfig::from_state(self))
    }
}

// ---------------------------------------------------------------------------
// Windows elevation check & logon startup (Elevated Scheduled Task + HKCU Run)
// ---------------------------------------------------------------------------

const RUN_KEY: windows::core::PCWSTR = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run");
const RUN_VALUE_NAME: windows::core::PCWSTR = w!("LumenRGB");
const LEGACY_RUN_VALUE_NAME: windows::core::PCWSTR = w!("Lumen");
const STARTUP_TASK_NAME: &str = "LumenRGB";
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct StartupStatus {
    pub enabled: bool,
    pub elevated: bool,
}

/// Returns true when the current process token has Administrator elevation.
pub fn is_process_elevated() -> bool {
    unsafe {
        let mut token = HANDLE::default();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token).is_err() {
            return false;
        }
        let mut elev = TOKEN_ELEVATION::default();
        let mut ret_len = 0u32;
        let ok = GetTokenInformation(
            token,
            TokenElevation,
            Some(&mut elev as *mut TOKEN_ELEVATION as *mut c_void),
            std::mem::size_of::<TOKEN_ELEVATION>() as u32,
            &mut ret_len,
        )
        .is_ok();
        let _ = CloseHandle(token);
        ok && elev.TokenIsElevated != 0
    }
}

/// Returns the current interactive user's SID string (e.g. `S-1-5-21-...`),
/// which avoids username-escaping and localization issues in Task Scheduler XML.
fn current_user_sid() -> Option<String> {
    unsafe {
        let mut token = HANDLE::default();
        OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token).ok()?;
        let mut needed = 0u32;
        let _ = GetTokenInformation(token, TokenUser, None, 0, &mut needed);
        if needed == 0 {
            let _ = CloseHandle(token);
            return None;
        }
        let mut buf = vec![0u8; needed as usize];
        let ok = GetTokenInformation(
            token,
            TokenUser,
            Some(buf.as_mut_ptr() as *mut c_void),
            needed,
            &mut needed,
        )
        .is_ok();
        let _ = CloseHandle(token);
        if !ok {
            return None;
        }
        let tu = &*(buf.as_ptr() as *const TOKEN_USER);
        let mut sid_ptr = PWSTR::null();
        if ConvertSidToStringSidW(tu.User.Sid, &mut sid_ptr).is_err() || sid_ptr.is_null() {
            return None;
        }
        let mut len = 0usize;
        while *sid_ptr.0.add(len) != 0 {
            len += 1;
        }
        let sid = String::from_utf16_lossy(std::slice::from_raw_parts(sid_ptr.0, len));
        let _ = LocalFree(Some(HLOCAL(sid_ptr.0 as *mut c_void)));
        (!sid.is_empty()).then_some(sid)
    }
}

fn schtasks_path() -> PathBuf {
    if let Some(sr) = std::env::var_os("SystemRoot") {
        let p = PathBuf::from(sr).join("System32").join("schtasks.exe");
        if p.is_file() {
            return p;
        }
    }
    PathBuf::from("schtasks.exe")
}

fn run_schtasks(args: &[&str]) -> std::io::Result<std::process::Output> {
    Command::new(schtasks_path())
        .args(args)
        .creation_flags(CREATE_NO_WINDOW)
        .output()
}

fn xml_escape(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            _ => out.push(ch),
        }
    }
    out
}

fn xml_unescape(input: &str) -> String {
    input
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&amp;", "&")
}

/// Build a Task Scheduler 1.2 XML definition that launches `exe_path --tray`
/// elevated at logon with no UAC prompt, battery-friendly settings, and no 72h cap.
fn build_elevated_startup_task_xml(user_sid: &str, exe_path: &Path) -> String {
    let sid = xml_escape(user_sid);
    let exe = xml_escape(&exe_path.display().to_string());
    let work_dir = exe_path
        .parent()
        .map(|p| xml_escape(&p.display().to_string()))
        .unwrap_or_default();
    let work_dir_tag = if work_dir.is_empty() {
        String::new()
    } else {
        format!("\n      <WorkingDirectory>{work_dir}</WorkingDirectory>")
    };
    format!(
        r#"<?xml version="1.0" encoding="UTF-16"?>
<Task version="1.2" xmlns="http://schemas.microsoft.com/windows/2004/02/mit/task">
  <RegistrationInfo>
    <Description>Launch LumenRGB silently in the system tray at logon with Administrator rights for PawnIO SMBus RAM control.</Description>
  </RegistrationInfo>
  <Triggers>
    <LogonTrigger>
      <Enabled>true</Enabled>
      <UserId>{sid}</UserId>
    </LogonTrigger>
  </Triggers>
  <Principals>
    <Principal id="Author">
      <UserId>{sid}</UserId>
      <LogonType>InteractiveToken</LogonType>
      <RunLevel>HighestAvailable</RunLevel>
    </Principal>
  </Principals>
  <Settings>
    <MultipleInstancesPolicy>IgnoreNew</MultipleInstancesPolicy>
    <DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries>
    <StopIfGoingOnBatteries>false</StopIfGoingOnBatteries>
    <AllowHardTerminate>false</AllowHardTerminate>
    <StartWhenAvailable>true</StartWhenAvailable>
    <RunOnlyIfNetworkAvailable>false</RunOnlyIfNetworkAvailable>
    <IdleSettings>
      <StopOnIdleEnd>false</StopOnIdleEnd>
      <RestartOnIdle>false</RestartOnIdle>
    </IdleSettings>
    <AllowStartOnDemand>true</AllowStartOnDemand>
    <Enabled>true</Enabled>
    <Hidden>false</Hidden>
    <RunOnlyIfIdle>false</RunOnlyIfIdle>
    <WakeToRun>false</WakeToRun>
    <ExecutionTimeLimit>PT0S</ExecutionTimeLimit>
    <Priority>5</Priority>
  </Settings>
  <Actions Context="Author">
    <Exec>
      <Command>{exe}</Command>
      <Arguments>--tray</Arguments>{work_dir_tag}
    </Exec>
  </Actions>
</Task>
"#
    )
}

fn decode_schtasks_xml(bytes: &[u8]) -> String {
    if bytes.len() >= 2 && bytes[0] == 0xFF && bytes[1] == 0xFE {
        let u16s: Vec<u16> = bytes[2..]
            .as_chunks::<2>()
            .0
            .iter()
            .map(|&[lo, hi]| u16::from_le_bytes([lo, hi]))
            .collect();
        String::from_utf16_lossy(&u16s)
    } else if bytes.len() >= 4 && bytes[1] == 0 && bytes[3] == 0 {
        let u16s: Vec<u16> = bytes
            .as_chunks::<2>()
            .0
            .iter()
            .map(|&[lo, hi]| u16::from_le_bytes([lo, hi]))
            .collect();
        String::from_utf16_lossy(&u16s)
    } else {
        String::from_utf8_lossy(bytes).into_owned()
    }
}

fn extract_xml_tag(xml: &str, tag: &str) -> Option<String> {
    let open = format!("<{tag}>");
    let close = format!("</{tag}>");
    let start = xml.find(&open)? + open.len();
    let end = xml[start..].find(&close)? + start;
    Some(xml_unescape(xml[start..end].trim()))
}

fn is_valid_lumen_exe(exe: &str) -> bool {
    let exe = exe.trim().trim_matches('"');
    if exe.is_empty() {
        return false;
    }
    let path = Path::new(exe);
    let is_lumen_exe = path
        .file_name()
        .and_then(|name| name.to_str())
        .map(|name| {
            name.eq_ignore_ascii_case("lumenrgb.exe") || name.eq_ignore_ascii_case("lumen.exe")
        })
        .unwrap_or(false);
    if !is_lumen_exe {
        return false;
    }
    if path.exists() {
        return true;
    }
    std::env::current_exe()
        .map(|cur| cur == path)
        .unwrap_or(false)
}

fn is_elevated_startup_task_enabled() -> bool {
    let Ok(out) = run_schtasks(&["/Query", "/TN", STARTUP_TASK_NAME, "/XML"]) else {
        return false;
    };
    if !out.status.success() {
        return false;
    }
    let xml = decode_schtasks_xml(&out.stdout);
    let Some(cmd) = extract_xml_tag(&xml, "Command") else {
        return false;
    };
    let highest = extract_xml_tag(&xml, "RunLevel")
        .map(|rl| rl.eq_ignore_ascii_case("HighestAvailable"))
        .unwrap_or(false);
    highest && is_valid_lumen_exe(&cmd)
}

fn create_elevated_startup_task() -> bool {
    let Ok(exe) = std::env::current_exe() else {
        return false;
    };
    let Some(sid) = current_user_sid() else {
        return false;
    };
    let xml = build_elevated_startup_task_xml(&sid, &exe);
    let dir = config_dir();
    if std::fs::create_dir_all(&dir).is_err() {
        return false;
    }
    let tmp = dir.join(format!("lumenrgb-task.{}.xml", std::process::id()));
    let mut utf16_bytes = Vec::with_capacity(2 + xml.len() * 2);
    utf16_bytes.extend_from_slice(&[0xFF, 0xFE]); // UTF-16 LE BOM expected by schtasks /XML
    for u in xml.encode_utf16() {
        utf16_bytes.extend_from_slice(&u.to_le_bytes());
    }
    if std::fs::write(&tmp, &utf16_bytes).is_err() {
        return false;
    }
    let tmp_str = tmp.to_string_lossy().into_owned();
    let ok = run_schtasks(&["/Create", "/TN", STARTUP_TASK_NAME, "/XML", &tmp_str, "/F"])
        .map(|o| o.status.success())
        .unwrap_or(false);
    let _ = std::fs::remove_file(&tmp);
    ok
}

fn delete_elevated_startup_task() -> bool {
    match run_schtasks(&["/Delete", "/TN", STARTUP_TASK_NAME, "/F"]) {
        Ok(out) => out.status.success(),
        Err(_) => false,
    }
}

fn run_command_exe(command: &str) -> &str {
    let command = command.trim();
    if let Some(rest) = command.strip_prefix('"') {
        rest.split('"').next().unwrap_or("")
    } else {
        command.split_whitespace().next().unwrap_or("")
    }
}

/// Verify the HKCU Run entry exists AND points to an existing `lumenrgb.exe`.
fn is_registry_startup_enabled() -> bool {
    unsafe {
        let mut size: u32 = 0;
        if RegGetValueW(
            HKEY_CURRENT_USER,
            RUN_KEY,
            RUN_VALUE_NAME,
            RRF_RT_REG_SZ,
            None,
            None,
            Some(&mut size),
        ) != ERROR_SUCCESS
            || size == 0
        {
            return false;
        }
        let mut buf: Vec<u16> = vec![0; (size as usize).div_ceil(2).max(1)];
        let mut read_size = size;
        if RegGetValueW(
            HKEY_CURRENT_USER,
            RUN_KEY,
            RUN_VALUE_NAME,
            RRF_RT_REG_SZ,
            None,
            Some(buf.as_mut_ptr() as *mut c_void),
            Some(&mut read_size),
        ) != ERROR_SUCCESS
        {
            return false;
        }
        let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        let command = String::from_utf16_lossy(&buf[..end]);
        let exe = run_command_exe(&command);
        is_valid_lumen_exe(exe)
    }
}

fn set_registry_startup_enabled(enabled: bool) -> bool {
    unsafe {
        let mut hkey = HKEY::default();
        if RegOpenKeyExW(
            HKEY_CURRENT_USER,
            RUN_KEY,
            Some(0),
            KEY_SET_VALUE,
            &mut hkey,
        ) != ERROR_SUCCESS
        {
            return false;
        }
        let ok = if enabled {
            if let Ok(exe) = std::env::current_exe() {
                let cmd = format!("\"{}\" --tray", exe.display());
                let mut wide: Vec<u16> = cmd.encode_utf16().collect();
                wide.push(0);
                let bytes = std::slice::from_raw_parts(wide.as_ptr() as *const u8, wide.len() * 2);
                let _ = RegDeleteValueW(hkey, LEGACY_RUN_VALUE_NAME);
                RegSetValueExW(hkey, RUN_VALUE_NAME, Some(0), REG_SZ, Some(bytes)) == ERROR_SUCCESS
            } else {
                false
            }
        } else {
            let r1 = RegDeleteValueW(hkey, RUN_VALUE_NAME);
            let _ = RegDeleteValueW(hkey, LEGACY_RUN_VALUE_NAME);
            r1 == ERROR_SUCCESS || r1 == ERROR_FILE_NOT_FOUND
        };
        let _ = RegCloseKey(hkey);
        ok
    }
}

pub fn startup_status() -> StartupStatus {
    if is_elevated_startup_task_enabled() {
        StartupStatus {
            enabled: true,
            elevated: true,
        }
    } else if is_registry_startup_enabled() {
        StartupStatus {
            enabled: true,
            elevated: false,
        }
    } else {
        StartupStatus {
            enabled: false,
            elevated: false,
        }
    }
}

pub fn is_startup_enabled() -> bool {
    startup_status().enabled
}

/// Backwards-compatible name for `is_startup_enabled`.
#[allow(dead_code)]
pub fn startup_enabled() -> bool {
    is_startup_enabled()
}

/// Configure Windows logon startup:
/// - When elevated, registers a `HighestAvailable` Scheduled Task (so PawnIO SMBus
///   RAM RGB works automatically at logon with zero UAC prompt) and removes any
///   redundant `HKCU\...\Run` entry.
/// - When running as a standard user, writes `HKCU\...\Run\LumenRGB`.
/// - When disabling, removes both the Scheduled Task and registry values.
pub fn set_startup_enabled(enabled: bool) -> bool {
    if enabled {
        if is_process_elevated() && create_elevated_startup_task() {
            let _ = set_registry_startup_enabled(false);
            return true;
        }
        set_registry_startup_enabled(true)
    } else {
        let reg_ok = set_registry_startup_enabled(false);
        if is_elevated_startup_task_enabled() {
            let task_ok = delete_elevated_startup_task();
            reg_ok && task_ok
        } else {
            reg_ok
        }
    }
}

// ---------------------------------------------------------------------------
// Shared runtime state between the engine thread, telemetry thread and UI
// ---------------------------------------------------------------------------

pub struct Shared {
    pub state: Mutex<AppState>,
    /// Incremented whenever the UI needs a fresh `__LUMEN_STATE__` snapshot.
    pub state_rev: AtomicU64,
    /// Mirror of the generation guarded by `wake_mu` (fast lock-free read).
    pub config_gen: AtomicU64,
    pub wake_mu: Mutex<u64>,
    pub wake_cv: Condvar,
    /// Serializes all on-disk persistence writers (single atomic writer).
    pub save_mutex: Mutex<()>,
    /// Revision that needs to be persisted; `saved_rev` only advances on success.
    pub dirty_rev: AtomicU64,
    pub saved_rev: AtomicU64,
    /// Wakes the persistence thread when a new revision needs saving.
    pub persist_mu: Mutex<u64>,
    pub persist_cv: Condvar,
    pub latest_frame: Mutex<Option<Frame>>,
    pub audio_bits: AtomicU32,
    pub gpu_temp: AtomicI32,
    pub ram_bits: AtomicU64,
    /// Real measured render FPS (never hard-coded).
    pub measured_fps: AtomicU32,
    /// Active zone-identify flash: (zone key, start time). Lasts 1.5 seconds.
    pub identify_zone: Mutex<Option<(String, Instant)>>,
    pub rescan: AtomicBool,
    pub export_diag: AtomicBool,
    pub suspended: AtomicBool,
    pub quit: AtomicBool,
}

impl Shared {
    pub fn new(state: AppState) -> Self {
        Self {
            state: Mutex::new(state),
            state_rev: AtomicU64::new(1),
            config_gen: AtomicU64::new(0),
            wake_mu: Mutex::new(0),
            wake_cv: Condvar::new(),
            save_mutex: Mutex::new(()),
            dirty_rev: AtomicU64::new(0),
            saved_rev: AtomicU64::new(0),
            persist_mu: Mutex::new(0),
            persist_cv: Condvar::new(),
            latest_frame: Mutex::new(None),
            audio_bits: AtomicU32::new(0f32.to_bits()),
            gpu_temp: AtomicI32::new(0),
            ram_bits: AtomicU64::new((6.0f64).to_bits()),
            measured_fps: AtomicU32::new(0),
            identify_zone: Mutex::new(None),
            rescan: AtomicBool::new(false),
            export_diag: AtomicBool::new(false),
            suspended: AtomicBool::new(false),
            quit: AtomicBool::new(false),
        }
    }

    /// Notify UI, render engine and persistence that lighting config changed.
    pub fn bump(&self) {
        self.touch_and_persist();
        self.notify_engine();
    }

    /// Notify only the render engine (no UI state push, no persistence write).
    pub fn notify_engine(&self) {
        let mut g = self.wake_mu.lock().unwrap_or_else(|e| e.into_inner());
        *g = g.wrapping_add(1);
        self.config_gen.store(*g, Ordering::SeqCst);
        self.wake_cv.notify_all();
    }

    /// Wake the persistence worker thread.
    pub fn notify_persistence(&self) {
        let mut g = self.persist_mu.lock().unwrap_or_else(|e| e.into_inner());
        *g = g.wrapping_add(1);
        self.persist_cv.notify_all();
    }

    /// Mark UI state snapshot dirty without waking the render engine.
    pub fn touch_state(&self) {
        self.state_rev.fetch_add(1, Ordering::SeqCst);
    }

    /// Mark a persisted state change: bumps `state_rev`, advances `dirty_rev`
    /// and wakes the persistence thread. Use for custom profile save/delete too.
    pub fn touch_and_persist(&self) -> u64 {
        let rev = self
            .state_rev
            .fetch_add(1, Ordering::SeqCst)
            .wrapping_add(1);
        self.dirty_rev.fetch_max(rev, Ordering::SeqCst);
        self.notify_persistence();
        rev
    }

    pub fn has_pending_save(&self) -> bool {
        self.dirty_rev.load(Ordering::SeqCst) > self.saved_rev.load(Ordering::SeqCst)
    }

    pub fn audio(&self) -> f32 {
        f32::from_bits(self.audio_bits.load(Ordering::Relaxed))
    }
    pub fn set_audio(&self, v: f32) {
        self.audio_bits.store(v.to_bits(), Ordering::Relaxed);
    }
    pub fn gpu_temp_c(&self) -> i32 {
        self.gpu_temp.load(Ordering::Relaxed)
    }
    pub fn set_gpu_temp(&self, v: i32) {
        self.gpu_temp.store(v, Ordering::Relaxed);
    }
    pub fn ram_mb(&self) -> f64 {
        f64::from_bits(self.ram_bits.load(Ordering::Relaxed))
    }
    pub fn set_ram_mb(&self, v: f64) {
        self.ram_bits.store(v.to_bits(), Ordering::Relaxed);
    }
    pub fn measured_fps(&self) -> u32 {
        self.measured_fps.load(Ordering::Relaxed)
    }
    pub fn set_measured_fps(&self, fps: u32) {
        self.measured_fps.store(fps, Ordering::Relaxed);
    }

    /// Start a 1.5 s hardware-identify flash for a valid zone key.
    pub fn trigger_identify(&self, zone: &str) -> bool {
        let zone = zone.trim();
        if !ZONE_KEYS.contains(&zone) {
            return false;
        }
        *self
            .identify_zone
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = Some((zone.to_string(), Instant::now()));
        self.notify_engine();
        true
    }

    /// Return the currently active identify zone, expiring it after 1.5 s.
    pub fn active_identify(&self) -> Option<String> {
        let mut guard = self
            .identify_zone
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let expired = match guard.as_ref() {
            Some((_, started)) => started.elapsed() >= IDENTIFY_DURATION,
            None => false,
        };
        if expired {
            *guard = None;
            return None;
        }
        guard.as_ref().map(|(zone, _)| zone.clone())
    }

    #[allow(dead_code)]
    pub fn clear_identify(&self) {
        let mut guard = self
            .identify_zone
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if guard.take().is_some() {
            drop(guard);
            self.notify_engine();
        }
    }

    /// Serialize the full application state (with fresh telemetry) for `__LUMEN_STATE__`.
    pub fn state_json(&self) -> String {
        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        st.telemetry.ram_mb = (self.ram_mb() * 10.0).round() / 10.0;
        st.telemetry.gpu_temp_c = self.gpu_temp_c();
        st.telemetry.audio_level = (self.audio() as f64 * 1000.0).round() / 1000.0;
        st.telemetry.fps = self.measured_fps.load(Ordering::Relaxed);
        serde_json::to_string(&*st).unwrap_or_else(|_| "{}".into())
    }

    /// Save the current state to disk atomically. Captures the target revision
    /// BEFORE cloning the snapshot so concurrent edits are never lost; only
    /// advances `saved_rev` if the write+rename fully succeeded.
    pub fn save_now(&self) -> bool {
        let _guard = self.save_mutex.lock().unwrap_or_else(|e| e.into_inner());
        let target_rev = self.dirty_rev.load(Ordering::SeqCst);
        let snapshot = {
            let st = self.state.lock().unwrap_or_else(|e| e.into_inner());
            PersistedConfig::from_state(&st)
        };
        let ok = write_persisted_atomic(&snapshot);
        if ok {
            self.saved_rev.fetch_max(target_rev, Ordering::SeqCst);
            if self.has_pending_save() {
                self.notify_persistence();
            }
        }
        ok
    }
}

#[cfg(test)]
mod tests {
    use super::{
        build_elevated_startup_task_xml, decode_schtasks_xml, extract_xml_tag,
        next_star_prompt_unix, AppState, PersistedConfig,
    };
    use std::path::Path;

    #[test]
    fn elevated_startup_task_xml_escapes_paths_and_sets_highest_run_level() {
        let exe = Path::new(r"C:\Program Files\Lumen & RGB\lumenrgb.exe");
        let xml = build_elevated_startup_task_xml("S-1-5-21-1000-2000-3000-1001", exe);
        assert!(xml.contains("<RunLevel>HighestAvailable</RunLevel>"));
        assert!(xml.contains("<DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries>"));
        assert!(xml.contains("<StopIfGoingOnBatteries>false</StopIfGoingOnBatteries>"));
        assert!(xml.contains("<ExecutionTimeLimit>PT0S</ExecutionTimeLimit>"));
        assert!(xml.contains("<Arguments>--tray</Arguments>"));
        assert!(xml.contains("Lumen &amp; RGB\\lumenrgb.exe"));
        assert_eq!(
            extract_xml_tag(&xml, "Command").as_deref(),
            Some(r"C:\Program Files\Lumen & RGB\lumenrgb.exe")
        );
        assert_eq!(
            extract_xml_tag(&xml, "RunLevel").as_deref(),
            Some("HighestAvailable")
        );

        // Verify UTF-16 LE decoding round-trip (as emitted by schtasks /Query /XML).
        let mut utf16 = vec![0xFFu8, 0xFEu8];
        for u in xml.encode_utf16() {
            utf16.extend_from_slice(&u.to_le_bytes());
        }
        let decoded = decode_schtasks_xml(&utf16);
        assert_eq!(
            extract_xml_tag(&decoded, "Command").as_deref(),
            Some(r"C:\Program Files\Lumen & RGB\lumenrgb.exe")
        );
    }

    #[test]
    fn star_prompt_cooldown_randomizes_within_4_to_5_hours() {
        let t0 = 1_800_000_000u64;
        let mut distinct = std::collections::HashSet::new();
        for seed in 0..40u64 {
            let next = next_star_prompt_unix(t0, seed);
            let delta = next - t0;
            assert!((14_400..=18_000).contains(&delta), "delta out of 4-5h range: {delta}");
            distinct.insert(delta);
        }
        assert!(distinct.len() > 20, "cooldown should randomize across 4-5h window");

        let st = AppState {
            star_prompt_starred: true,
            star_prompt_next_at_unix: t0 + 16_000,
            ..AppState::default()
        };
        let persisted = PersistedConfig::from_state(&st);
        let json = serde_json::to_string(&persisted).expect("serialize persisted config");
        let parsed: PersistedConfig = serde_json::from_str(&json).expect("deserialize persisted config");
        assert!(parsed.star_prompt_starred);
        assert_eq!(parsed.star_prompt_next_at_unix, t0 + 16_000);
    }
}
