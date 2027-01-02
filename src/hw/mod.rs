//! Universal multi-layer RGB hardware manager for LumenRGB.
//!
//! Discovery layers (zero double-open conflicts via shared VID:PID claim set):
//! 1. Dedicated high-speed native drivers:
//!    - ASUS Aura USB HID motherboards & ARGB Gen2 hubs (`asus_aura`)
//!    - Universal DDR4/DDR5 SMBus RAM via PawnIO across 6 host buses (`ene_ram`:
//!      ENE Aura, Corsair DRAM, Corsair Vengeance DDR4, T-Force Xtreem,
//!      Kingston Fury, Crucial Ballistix)
//!    - Royuan / Attack Shark / Ajazz / Aula USB HID keyboards (`keyboard_r85he`)
//!    - Opt-in cooperative Corsair VOID Wireless v2 headset (`void_v2`, `--corsair`)
//! 2. Universal standard: USB HID LampArray / Windows Dynamic Lighting (`lamp_array`,
//!    with dynamic Report Descriptor parsing & ASUS ROG Omni Receiver unlock)
//! 3. Major brand native USB HID controllers (`universal_hid` + `catalog` — 950+
//!    verified models across 35 brands + universal Logitech HID++ 2.0 & QMK/VialRGB/Keychron)
//! 4. Community declarative JSON device plugins (`plugins`)
//! 5. Native anti-cheat-safe NVIDIA GPU RGB via signed `nvapi64.dll` (`nvidia_gpu`:
//!    official ClientIllumZones + 402 PCI 4-tuple read-only-verified AIB cards)
//! 6. Opt-in local LAN RGB sync (`lan_sync`: WLED/DDP, Govee LAN/Razer RGBIC, Philips WiZ)
//! 7. Optional local OpenRGB SDK v0..v5 TCP bridge (`openrgb_client`)

pub mod asus_aura;
pub mod catalog;
pub mod diagnostics;
pub mod ene_ram;
pub mod keyboard_r85he;
pub mod lamp_array;
pub mod lan_sync;
pub mod nvidia_gpu;
pub mod nvidia_gpu_table;
pub mod openrgb_client;
pub mod plugins;
pub mod universal_hid;
pub mod void_v2;

use hidapi::HidApi;
use std::collections::HashSet;
use std::path::PathBuf;

use crate::effects::Frame;
use crate::state::{AppState, UniversalDeviceInfo, ZoneConfig};

use asus_aura::AsusAura;
use ene_ram::EneRam;
use keyboard_r85he::KeyboardR85he;
use lamp_array::LampArrayDevice;
use lan_sync::LanSyncManager;
use nvidia_gpu::NvidiaGpuManager;
use openrgb_client::OpenRgbBridge;
use plugins::PluginDevice;
use universal_hid::UniversalHidDevice;

const HEALTH_ERROR_LIMIT: u32 = 10;

pub struct HardwareManager {
    pub asus: AsusAura,
    pub ram: EneRam,
    pub keyboard: KeyboardR85he,
    pub lamp_arrays: Vec<LampArrayDevice>,
    pub hid_devices: Vec<UniversalHidDevice>,
    pub plugin_devices: Vec<PluginDevice>,
    pub void_controller: Option<void_v2::VoidController>,
    pub nvidia_gpus: NvidiaGpuManager,
    pub lan_sync: LanSyncManager,
    pub plugins_loaded: usize,
    pub openrgb: OpenRgbBridge,
    pub consecutive_errors: u32,
    pub total_errors: u64,
    pub healthy: bool,
    pub last_error: String,
}

impl HardwareManager {
    /// Probe and initialize every supported RGB hardware layer. Never panics.
    pub fn open(openrgb_enabled: bool) -> Self {
        let mut claimed: HashSet<(u16, u16)> = HashSet::new();

        // Layer 1: Dedicated high-throughput drivers
        let asus = AsusAura::open();
        if asus.connected && asus.product_id != 0 {
            claimed.insert((asus_aura::VENDOR_ID, asus.product_id));
        }
        let ram = EneRam::open();
        let keyboard = KeyboardR85he::open();
        if keyboard.connected && keyboard.product_id != 0 {
            claimed.insert((keyboard_r85he::VENDOR_ID, keyboard.product_id));
        }

        let void_controller = void_v2::VoidController::start();
        // This receiver is never safe to drive through a generic HID profile.
        if void_controller.is_some() {
            claimed.insert((0x1B1C, 0x2A08));
        }

        // Layer 2, 3, 4: Shared HidApi scan for LampArray, Major Vendors, and JSON Plugins
        let (lamp_arrays, hid_devices, plugin_devices, plugins_loaded) = match HidApi::new() {
            Ok(api) => {
                let lamps = lamp_array::discover(&api, &mut claimed);
                let hid = universal_hid::discover(&api, &mut claimed);
                let (plugs, loaded) = plugins::discover(&api, &mut claimed);
                (lamps, hid, plugs, loaded)
            }
            Err(_) => (Vec::new(), Vec::new(), Vec::new(), 0),
        };

        // Layer 5: Anti-cheat-safe native NVIDIA GPU RGB via signed nvapi64.dll
        let nvidia_gpus = NvidiaGpuManager::open();

        // Layer 6: Opt-in local LAN RGB sync (0 sockets unless configured in lan_devices.json)
        let lan_sync = LanSyncManager::open();

        // Layer 7: Optional OpenRGB SDK v0..v5 Bridge (only when user enabled it)
        let openrgb = OpenRgbBridge::open(openrgb_enabled);

        Self {
            asus,
            ram,
            keyboard,
            lamp_arrays,
            hid_devices,
            plugin_devices,
            void_controller,
            nvidia_gpus,
            lan_sync,
            plugins_loaded,
            openrgb,
            consecutive_errors: 0,
            total_errors: 0,
            healthy: true,
            last_error: String::new(),
        }
    }

    pub fn pawnio_status_text(&self) -> String {
        if self.ram.pawnio_ok {
            let sticks = self.ram.sticks.iter().filter(|s| s.present).count();
            if self.ram.bus_name.is_empty() {
                format!("Active · {sticks} RAM module(s)")
            } else {
                format!("Active ({}) · {sticks} RAM module(s)", self.ram.bus_name)
            }
        } else if !ene_ram::is_pawnio_dll_installed() {
            "PawnIO not installed (optional — only needed for SMBus RAM RGB)".into()
        } else if !crate::state::is_process_elevated() {
            "PawnIO installed — run as Administrator for SMBus RAM RGB".into()
        } else if self.ram.pawnio_error.is_empty() {
            "Unavailable".into()
        } else {
            format!("PawnIO error: {}", self.ram.pawnio_error)
        }
    }

    /// Sync all discovered hardware metadata into `AppState` (both the 7 core
    /// chassis zones and the dynamic `universal_devices` list).
    pub fn sync_into_state(&self, st: &mut AppState) -> bool {
        let mut changed = false;
        let pawnio_installed = ene_ram::is_pawnio_dll_installed();
        let elevated = crate::state::is_process_elevated();
        if st.pawnio_installed != pawnio_installed {
            st.pawnio_installed = pawnio_installed;
            changed = true;
        }
        if st.is_elevated != elevated {
            st.is_elevated = elevated;
            changed = true;
        }

        let mut apply = |zone: &mut ZoneConfig,
                         label: Option<String>,
                         connected: bool,
                         detail: String,
                         detected_leds: Option<u32>| {
            if let Some(lbl) = label {
                if !lbl.is_empty() && zone.label != lbl {
                    zone.label = lbl;
                    changed = true;
                }
            }
            if zone.connected != connected || zone.detail != detail {
                zone.connected = connected;
                zone.detail = detail;
                changed = true;
            }
            if let Some(n) = detected_leds {
                let n = n.clamp(1, 240);
                if zone.led_count != n {
                    zone.led_count = n;
                    changed = true;
                }
            }
        };

        // Motherboard zone
        let mobo_label = if self.asus.connected {
            Some(if self.asus.product_name.is_empty() {
                "ASUS Aura Motherboard".into()
            } else {
                self.asus.product_name.clone()
            })
        } else {
            Some("Motherboard & 12V RGB".into())
        };
        let mobo_detail = if self.asus.connected {
            self.asus.detail.clone()
        } else {
            "ASUS Aura USB · not detected".into()
        };
        let mobo_leds = if self.asus.connected {
            let total = self.asus.main_leds + self.asus.header_leds;
            if total > 0 { Some(total as u32) } else { None }
        } else {
            None
        };
        apply(&mut st.zones.mobo, mobo_label, self.asus.connected, mobo_detail, mobo_leds);

        // ARGB headers (never overwrite user's custom LED counts)
        for (idx, key) in ["argb1", "argb2", "argb3"].iter().enumerate() {
            let ch = idx + 1;
            let present = self.asus.connected && idx < self.asus.argb_channels.min(3);
            let detail = if present {
                format!("Gen2 ARGB Ch {ch} · up to 120 LEDs")
            } else if self.asus.connected {
                format!("Gen2 ARGB Ch {ch} · not present")
            } else {
                "ARGB Header · offline".into()
            };
            if let Some(z) = st.zones.get_mut(key) {
                apply(z, None, present, detail, None);
            }
        }

        // Primary 2 RAM slots
        for (idx, key) in ["ram1", "ram2"].iter().enumerate() {
            if let Some(stick) = self.ram.sticks.get(idx) {
                let label = if stick.present {
                    Some(format!("RGB Memory Slot {} (0x{:02X})", idx + 1, stick.addr7))
                } else {
                    Some(format!("RGB Memory Slot {}", idx + 1))
                };
                let detail = if stick.detail.is_empty() {
                    format!("SMBus 0x{:02X} · not detected", stick.addr7)
                } else {
                    stick.detail.clone()
                };
                let detected = if stick.present && (1..=32).contains(&stick.leds) {
                    Some(stick.leds)
                } else {
                    None
                };
                if let Some(z) = st.zones.get_mut(key) {
                    apply(z, label, stick.present, detail, detected);
                }
            }
        }

        // Primary Keyboard slot
        let matrix_keyboard = self
            .hid_devices
            .iter()
            .find(|d| d.connected && universal_hid::keyboard_6x22_tx(d.vid, d.pid).is_some());
        let kb_label = if self.keyboard.connected {
            Some(self.keyboard.product_name.clone())
        } else if let Some(d) = matrix_keyboard {
            Some(d.name.clone())
        } else if let Some(d) = self.lamp_arrays.iter().find(|d| d.is_keyboard && d.connected) {
            Some(d.name.clone())
        } else if let Some(d) = self.hid_devices.iter().find(|d| d.is_keyboard && d.connected) {
            Some(d.name.clone())
        } else {
            Some("Primary Keyboard".into())
        };
        let kb_detail = if self.keyboard.connected {
            self.keyboard.detail.clone()
        } else if let Some(d) = matrix_keyboard {
            d.detail.clone()
        } else {
            "USB HID Keyboard · not detected".into()
        };
        let kb_leds = if self.keyboard.connected {
            Some(85)
        } else if matrix_keyboard.is_some() {
            Some(132)
        } else {
            None
        };
        apply(
            &mut st.zones.keyboard,
            kb_label,
            self.keyboard.connected || matrix_keyboard.is_some(),
            kb_detail,
            kb_leds,
        );

        let matrix = matrix_keyboard.is_some() && !self.keyboard.connected;
        if st.zones.keyboard.matrix_6x22 != matrix {
            st.zones.keyboard.matrix_6x22 = matrix;
            st.zones.keyboard.set_led_count("keyboard", if matrix { 132 } else { 85 });
            changed = true;
        }

        // Build unified list of all extra auto-discovered devices
        let mut extras: Vec<UniversalDeviceInfo> = Vec::new();
        let disabled: HashSet<&str> = st.disabled_extra_ids.iter().map(|s| s.as_str()).collect();

        // Extra RAM DIMMs (slots 3 & 4 on 4-stick kits)
        for (idx, stick) in self.ram.sticks.iter().enumerate().skip(2) {
            if !stick.present {
                continue;
            }
            let id = format!("ram:0x{:02x}", stick.addr7);
            extras.push(UniversalDeviceInfo {
                enabled: !disabled.contains(id.as_str()),
                id,
                name: format!("RGB Memory Slot {} (0x{:02X})", idx + 1, stick.addr7),
                vendor: "PawnIO SMBus".into(),
                kind: "ram".into(),
                is_keyboard: false,
                led_count: stick.leds,
                connected: stick.present,
                detail: stick.detail.clone(),
            });
        }

        for d in &self.lamp_arrays {
            extras.push(UniversalDeviceInfo {
                enabled: !disabled.contains(d.id.as_str()),
                id: d.id.clone(),
                name: d.name.clone(),
                vendor: d.vendor.clone(),
                kind: d.kind.clone(),
                is_keyboard: d.is_keyboard,
                led_count: d.led_count,
                connected: d.connected,
                detail: d.detail.clone(),
            });
        }

        for d in &self.hid_devices {
            extras.push(UniversalDeviceInfo {
                enabled: !disabled.contains(d.id.as_str()),
                id: d.id.clone(),
                name: d.name.clone(),
                vendor: d.vendor.clone(),
                kind: d.kind.clone(),
                is_keyboard: d.is_keyboard,
                led_count: d.led_count,
                connected: d.connected,
                detail: d.detail.clone(),
            });
        }

        for d in &self.plugin_devices {
            extras.push(UniversalDeviceInfo {
                enabled: !disabled.contains(d.id.as_str()),
                id: d.id.clone(),
                name: d.name.clone(),
                vendor: d.vendor.clone(),
                kind: d.kind.clone(),
                is_keyboard: d.is_keyboard,
                led_count: d.led_count,
                connected: d.connected,
                detail: d.detail.clone(),
            });
        }

        if let Some(d) = &self.void_controller {
            extras.push(UniversalDeviceInfo {
                enabled: !disabled.contains(void_v2::ID),
                id: void_v2::ID.into(),
                name: "Corsair VOID Wireless v2".into(),
                vendor: "Corsair".into(),
                kind: "headset".into(),
                is_keyboard: false,
                led_count: 2,
                connected: d.connected(),
                detail: d.detail(),
            });
        }

        for g in &self.nvidia_gpus.devices {
            extras.push(UniversalDeviceInfo {
                enabled: !disabled.contains(g.id.as_str()),
                id: g.id.clone(),
                name: g.name.clone(),
                vendor: g.vendor.clone(),
                kind: "gpu".into(),
                is_keyboard: false,
                led_count: g.led_count,
                connected: g.connected,
                detail: g.detail.clone(),
            });
        }

        for l in &self.lan_sync.devices {
            extras.push(UniversalDeviceInfo {
                enabled: !disabled.contains(l.id.as_str()),
                id: l.id.clone(),
                name: l.name.clone(),
                vendor: l.vendor.clone(),
                kind: l.kind.clone(),
                is_keyboard: false,
                led_count: l.led_count,
                connected: l.connected,
                detail: l.detail.clone(),
            });
        }

        for c in &self.openrgb.controllers {
            extras.push(UniversalDeviceInfo {
                enabled: !disabled.contains(c.id.as_str()),
                id: c.id.clone(),
                name: c.name.clone(),
                vendor: c.vendor.clone(),
                kind: c.kind.clone(),
                is_keyboard: c.is_keyboard,
                led_count: c.led_count,
                connected: self.openrgb.connected,
                detail: c.detail.clone(),
            });
        }

        if st.universal_devices != extras {
            st.universal_devices = extras;
            changed = true;
        }

        let pawnio = self.pawnio_status_text();
        if st.pawnio_status != pawnio {
            st.pawnio_status = pawnio;
            changed = true;
        }
        if st.openrgb_status != self.openrgb.status {
            st.openrgb_status = self.openrgb.status.clone();
            changed = true;
        }
        if st.plugins_loaded != self.plugins_loaded {
            st.plugins_loaded = self.plugins_loaded;
            changed = true;
        }

        changed
    }

    pub fn detected_summary_lines(&self) -> Vec<String> {
        let mut lines = Vec::new();
        if self.asus.connected {
            lines.push(format!("**Motherboard:** {} (`{}`)", self.asus.product_name, self.asus.detail));
        }
        for (i, s) in self.ram.sticks.iter().enumerate() {
            if s.present {
                lines.push(format!("**RAM Slot {}:** `{}`", i + 1, s.detail));
            }
        }
        if self.keyboard.connected {
            lines.push(format!("**Keyboard:** {} (`{}`)", self.keyboard.product_name, self.keyboard.detail));
        }
        for d in &self.lamp_arrays {
            lines.push(format!("**LampArray ({}):** {} (`{}`)", d.vendor, d.name, d.detail));
        }
        for d in &self.hid_devices {
            lines.push(format!("**Universal HID ({}):** {} (`{}`)", d.vendor, d.name, d.detail));
        }
        for d in &self.plugin_devices {
            lines.push(format!("**Plugin ({}):** {} (`{}`)", d.vendor, d.name, d.detail));
        }
        for g in &self.nvidia_gpus.devices {
            lines.push(format!("**NVIDIA GPU ({}):** {} (`{}`)", g.vendor, g.name, g.detail));
        }
        for l in &self.lan_sync.devices {
            lines.push(format!("**LAN Sync ({}):** {} (`{}`)", l.vendor, l.name, l.detail));
        }
        for c in &self.openrgb.controllers {
            lines.push(format!("**OpenRGB ({}):** {} (`{}`)", c.vendor, c.name, c.detail));
        }
        lines
    }

    pub fn export_diagnostics(&self) -> (PathBuf, bool) {
        let summary = self.detected_summary_lines();
        let pawnio = self.pawnio_status_text();
        diagnostics::export_hardware_report(&summary, &pawnio)
    }

    fn update_health(&mut self, ok: bool, error: &str) {
        let _was_healthy = self.healthy;
        if ok {
            self.consecutive_errors = 0;
            self.healthy = true;
            self.last_error.clear();
        } else {
            self.consecutive_errors = self.consecutive_errors.saturating_add(1);
            self.total_errors = self.total_errors.saturating_add(1);
            self.healthy = self.consecutive_errors < HEALTH_ERROR_LIMIT;
            self.last_error = error.to_string();
        }
    }

    #[allow(dead_code)]
    pub fn is_healthy(&self) -> bool {
        self.healthy
    }

    /// Stream one frame to all USB HID, LampArray, Plugin, and OpenRGB devices.
    pub fn send_panel_frame(&mut self, frame: &Frame, disabled_extras: &HashSet<String>) -> bool {
        let asus_ok = self
            .asus
            .send_frame(&frame.mobo, &frame.argb1, &frame.argb2, &frame.argb3);
        let kb_ok = self.keyboard.send_frame(&frame.keyboard);

        let pc_strip: &[[u8; 3]] = if !frame.argb1.is_empty() {
            &frame.argb1
        } else {
            &frame.mobo
        };
        let black = [[0u8; 3]];
        let mut any_extra_ok = false;
        if let Some(d) = &self.void_controller {
            if !disabled_extras.contains(void_v2::ID) {
                d.submit(pc_strip);
            } else {
                d.submit(&black);
            }
        }

        for d in &mut self.lamp_arrays {
            if !d.connected {
                continue;
            }
            let src = if disabled_extras.contains(&d.id) {
                &black[..]
            } else if d.is_keyboard {
                &frame.keyboard[..]
            } else {
                pc_strip
            };
            if d.send_colors(src) {
                any_extra_ok = true;
            }
        }

        for d in &mut self.hid_devices {
            if !d.connected {
                continue;
            }
            let src = if disabled_extras.contains(&d.id) {
                &black[..]
            } else if d.is_keyboard {
                &frame.keyboard[..]
            } else {
                pc_strip
            };
            if d.send_colors(src) {
                any_extra_ok = true;
            }
        }

        for d in &mut self.plugin_devices {
            if !d.connected {
                continue;
            }
            let src = if disabled_extras.contains(&d.id) {
                &black[..]
            } else if d.is_keyboard {
                &frame.keyboard[..]
            } else {
                pc_strip
            };
            if d.send_colors(src) {
                any_extra_ok = true;
            }
        }

        for i in 0..self.nvidia_gpus.devices.len() {
            let (id, connected) = {
                let g = &self.nvidia_gpus.devices[i];
                (g.id.clone(), g.connected)
            };
            if !connected {
                continue;
            }
            let src = if disabled_extras.contains(&id) {
                &black[..]
            } else {
                pc_strip
            };
            if self.nvidia_gpus.send_device_colors(i, src) {
                any_extra_ok = true;
            }
        }

        for i in 0..self.lan_sync.devices.len() {
            let (id, connected) = {
                let l = &self.lan_sync.devices[i];
                (l.id.clone(), l.connected)
            };
            if !connected {
                continue;
            }
            let src = if disabled_extras.contains(&id) {
                &black[..]
            } else {
                pc_strip
            };
            if self.lan_sync.send_device_colors(i, src) {
                any_extra_ok = true;
            }
        }

        if self.openrgb.connected {
            let targets: Vec<(u32, String, bool, u32)> = self
                .openrgb
                .controllers
                .iter()
                .map(|c| (c.index, c.id.clone(), c.is_keyboard, c.led_count))
                .collect();
            for (idx, id, is_kb, leds) in targets {
                let src = if disabled_extras.contains(&id) {
                    &black[..]
                } else if is_kb {
                    &frame.keyboard[..]
                } else {
                    pc_strip
                };
                if self.openrgb.send_controller_colors(idx, leds, src) {
                    any_extra_ok = true;
                }
            }
        }

        let asus_failed = self.asus.connected && !asus_ok;
        let kb_failed = self.keyboard.connected && !kb_ok;
        let ok = !(asus_failed || kb_failed);
        if !ok {
            let mut msg = String::new();
            if asus_failed {
                msg.push_str("ASUS: ");
                msg.push_str(&self.asus.last_error);
            }
            if kb_failed {
                if !msg.is_empty() {
                    msg.push_str("; ");
                }
                msg.push_str("keyboard: ");
                msg.push_str(&self.keyboard.last_error);
            }
            self.update_health(false, &msg);
        } else {
            self.update_health(true, "");
        }
        asus_ok || kb_ok || any_extra_ok
    }

    /// Send the SMBus RAM portion of a frame (rate-limited to ~25 Hz).
    /// True if the last RAM frame was dropped by the rate limit and must be re-sent.
    pub fn ram_frame_throttled(&self) -> bool {
        self.ram.was_throttled()
    }

    pub fn send_ram_frame(&mut self, frame: &Frame) -> bool {
        let has_present = self.ram.sticks.iter().any(|s| s.present);
        let ok = self.ram.send_frame(&frame.ram1, &frame.ram2);
        let failed = self.ram.pawnio_ok && has_present && !ok;
        if failed {
            self.update_health(false, "RAM frame write failed");
        } else {
            self.update_health(true, "");
        }
        ok
    }

    /// Gracefully turn off every connected LED zone (shutdown / sleep / quit).
    pub fn send_blackout(&mut self) -> bool {
        // Corsair must release ownership before suspend or exit, not force a persistent blackout.
        drop(self.void_controller.take());
        let black = [[0u8; 3]];
        let asus_ok = self.asus.send_frame(&[], &black, &black, &black);
        let kb_ok = self.keyboard.send_frame(&black);
        let ram_ok = self.ram.send_blackout();
        for d in &mut self.lamp_arrays {
            d.send_blackout();
        }
        for d in &mut self.hid_devices {
            d.send_blackout();
        }
        for d in &mut self.plugin_devices {
            d.send_blackout();
        }
        self.nvidia_gpus.send_blackout();
        self.lan_sync.send_blackout();
        self.openrgb.send_blackout();
        asus_ok || kb_ok || ram_ok
    }
}
