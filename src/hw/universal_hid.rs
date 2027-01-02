//! Universal native Rust USB HID RGB drivers for 955+ verified models across 35 brands.
//!
//! Powered by the verified `catalog` hardware table (with exact Windows HID interface,
//! usage page, and usage collection matchers) plus universal dynamic protocol probing for:
//! - Logitech G HID++ 2.0 Lightsync (`0x8071` & `0x8070`, wired + multi-device Lightspeed)
//! - QMK OpenRGB per-LED direct streaming (`0xFF60 / 0x0061`, protocol rev 9..E)
//! - QMK VialRGB per-LED direct streaming (`0xFF60 / 0x0061`, 33B HSV fastset)
//! - Keychron Official Q/V/K Pro/Max/HE/Lemokey (`0x3434`, wired & 2.4GHz dongles)

use hidapi::{DeviceInfo, HidApi, HidDevice};
use std::collections::HashSet;
use std::time::Duration;

use super::catalog::{self, CatalogProto};
use super::ene_ram::crc8_smbus;

const ERROR_LIMIT: u32 = 12;

const HYDRO_MAGIC_1: [u8; 61] = [
    0x01, 0x01, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF,
    0x7F, 0x7F, 0x7F, 0x7F, 0xFF, 0x00, 0xFF, 0xFF, 0xFF, 0xFF, 0x00, 0xFF, 0xFF, 0xFF, 0xFF,
    0x00, 0xFF, 0xFF, 0xFF, 0xFF, 0x00, 0xFF, 0xFF, 0xFF, 0xFF, 0x00, 0xFF, 0xFF, 0xFF, 0xFF,
    0x00, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF,
    0xFF,
];
const HYDRO_MAGIC_2: [u8; 61] = [
    0x00, 0x01, 0x02, 0x03, 0x04, 0x05, 0x06, 0x07, 0x08, 0x09, 0x0A, 0x0B, 0x0C, 0x0D, 0x0E,
    0x0F, 0x10, 0x11, 0x12, 0x13, 0x14, 0x15, 0x16, 0x17, 0x18, 0x19, 0x1A, 0x1B, 0x1C, 0x1D,
    0x1E, 0x1F, 0x20, 0x21, 0x22, 0x23, 0x24, 0x25, 0x26, 0x27, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF,
    0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF,
    0xFF,
];
const HYDRO_MAGIC_3: [u8; 61] = [
    0x28, 0x29, 0x2A, 0x2B, 0x2C, 0x2D, 0x2E, 0x2F, 0x30, 0x31, 0x32, 0x33, 0x34, 0x35, 0x36,
    0x37, 0x38, 0x39, 0x3A, 0x3B, 0x3C, 0x3D, 0x3E, 0x3F, 0x40, 0x41, 0x42, 0x43, 0x44, 0x45,
    0x46, 0x47, 0x48, 0x49, 0x4A, 0x4B, 0x4C, 0x4D, 0x4E, 0x4F, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF,
    0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF,
    0xFF,
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MsiVariant {
    Report185,
    Report162,
    Report112,
    Report761,
    Fallback72,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LogitechTarget {
    pub dev_idx: u8,
    pub feature_id: u16, // 0x8071 or 0x8070
    pub feature_idx: u8,
    pub zone_count: u8,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HidProtocol {
    MsiMysticLight { variant: MsiVariant },
    GigabyteRgbFusion { pid: u16 },
    AsrockPolychrome,
    CorsairNode { channels: u8 },
    CorsairCommanderCore { pkt_len: usize },
    CorsairPeripheralV1 { mode: u8 },
    CorsairBragi { pkt_len: usize, planar: bool, write_cmd: u8, light_ctrl: u8 },
    CorsairICueLink,
    CorsairHydroPlatinum { seq: u8 },
    LianLi { channels: u8, sl_inf: bool, sl_v2: bool, al_146: bool },
    NzxtHue2 { channels: u8 },
    Nzxt2024Plus { channels: u8 },
    NzxtKrakenX2,
    NzxtLift,
    RazerExtended { tx_id: u8, led_id: u8, report_id: u8, per_led: bool },
    RazerStandard { tx_id: u8 },
    RazerCustom { tx_id: u8 },
    RazerArgbController,
    LogitechHidpp { targets: Vec<LogitechTarget> },
    LogitechG203L,
    LogitechG213,
    SteelSeriesPrism,
    SteelSeriesAerox,
    SteelSeriesRival3,
    SteelSeriesRival300,
    SteelSeriesQck,
    ThermaltakeRiing { ports: u8 },
    ThermaltakeRiingQuad { ports: u8 },
    ThermaltakeRiingTrio { ports: u8 },
    CoolerMasterArgb,
    CoolerMasterSmallArgb,
    AmdWraithPrism,
    NollieArgb { channels: u8 },
    NollieFs { channels: u8 },
    SrgbmodsPico { channels: u8 },
    SkydimoHid,
    EkLoopConnect,
    HyperXDirect,
    HyperXMatrix { pkts: u8, init_count_zero: bool },
    HyperXMic,
    WootingDirect { version: u8 },
    QmkOpenRgb { proto_ver: u8 },
    QmkVialRgb,
    QmkKeychron,
    AsusRogKeyboard { mode: u8 },
    AsusRogMouse { direct_leds: u8, bright_max: u8, pnk_shift: bool },
    AsusRogBalteus,
    AsusRogThrone,
    AsusRogAlly,
    SonyDualSense { bluetooth: bool },
    SonyDualShock4 { bluetooth: bool },
    EvisionKeyboard { cherry: bool },
    RoccatAimoMouse { variant: u8 },
    RoccatSenseMat,
    RoccatElo,
    DrgbV4 { channels: u8 },
    DrgbV3 { channels: u8 },
    DrgbV2 { channels: u8 },
    Lenovo4Zone,
    LenovoPerKey,
    RedragonMouse,
    EvgaKeyboard,
    EvgaMouse { mode: u8 },
    GloriousWireless,
    HpOmen30L,
    AorusHoltek { variant: u8 },
    ThingmBlink1,
}

pub struct UniversalHidDevice {
    pub id: String,
    pub name: String,
    pub vendor: String,
    pub kind: String,
    pub is_keyboard: bool,
    #[allow(dead_code)]
    pub vid: u16,
    #[allow(dead_code)]
    pub pid: u16,
    pub led_count: u32,
    pub detail: String,
    pub connected: bool,
    device: HidDevice,
    protocol: HidProtocol,
    last_sent: Option<[u8; 3]>,
    consecutive_errors: u32,
}

impl Drop for UniversalHidDevice {
    fn drop(&mut self) {
        // Restore onboard hardware control on devices that lose knobs/lighting if left in SW mode.
        match &self.protocol {
            HidProtocol::CorsairCommanderCore { pkt_len } => {
                let mut pkt = vec![0u8; *pkt_len];
                pkt[1] = 0x08;
                pkt[2] = 0x01;
                pkt[3] = 0x03;
                pkt[5] = 0x01; // Hardware mode
                let _ = self.device.write(&pkt);
            }
            HidProtocol::CorsairBragi { pkt_len, write_cmd, .. } => {
                let mut pkt = vec![0u8; *pkt_len];
                pkt[1] = *write_cmd;
                pkt[2] = 0x01;
                pkt[3] = 0x03;
                pkt[5] = 0x01; // Hardware mode
                let _ = self.device.write(&pkt);
            }
            HidProtocol::CorsairICueLink => {
                let _ = corsair_icue_link_cmd(&self.device, &[0x01, 0x03, 0x00, 0x01]);
            }
            HidProtocol::LogitechHidpp { targets } => {
                for t in targets {
                    let mut pkt = [0u8; 20];
                    pkt[0] = 0x11;
                    pkt[1] = t.dev_idx;
                    pkt[2] = t.feature_idx;
                    if t.feature_id == 0x8071 {
                        pkt[3] = 0x5A;
                        pkt[4] = 0x01;
                        pkt[5] = 0x03;
                        pkt[6] = 0x00;
                    } else {
                        pkt[3] = 0x8A;
                    }
                    let _ = self.device.write(&pkt);
                }
            }
            HidProtocol::LenovoPerKey => {
                let mut rel = [0u8; 192];
                rel[0] = 0x07;
                rel[1] = 0xB1;
                let _ = self.device.send_feature_report(&rel);
            }
            _ => {}
        }
    }
}

// Matrix transaction IDs are independent of the static lighting profile.
// Only opt in after verifying the collection, layout and row protocol.
pub(super) fn keyboard_6x22_tx(vid: u16, pid: u16) -> Option<u8> {
    match (vid, pid) {
        (0x1532, 0x021E) => Some(0x3F), // Ornata Chroma
        _ => None,
    }
}

impl UniversalHidDevice {
    pub fn send_colors(&mut self, colors: &[[u8; 3]]) -> bool {
        if !self.connected || colors.is_empty() {
            return false;
        }
        let avg = average_rgb(colors);
        let matrix_tx = keyboard_6x22_tx(self.vid, self.pid)
            .filter(|_| colors.len() == 132 && colors.iter().any(|c| *c != colors[0]));
        let ok = match self.protocol.clone() {
            HidProtocol::MsiMysticLight { variant } => {
                if self.last_sent == Some(avg) {
                    return true;
                }
                self.send_msi(variant, avg)
            }
            HidProtocol::GigabyteRgbFusion { pid } => {
                if self.last_sent == Some(avg) {
                    return true;
                }
                self.send_gigabyte(pid, avg)
            }
            HidProtocol::AsrockPolychrome => {
                if self.last_sent == Some(avg) {
                    return true;
                }
                self.send_asrock(avg)
            }
            HidProtocol::CorsairNode { channels } => self.send_corsair_node(channels, colors),
            HidProtocol::CorsairCommanderCore { pkt_len } => {
                self.send_corsair_commander_core(pkt_len, colors)
            }
            HidProtocol::CorsairPeripheralV1 { mode } => {
                if self.last_sent == Some(avg) {
                    return true;
                }
                self.send_corsair_peripheral_v1(mode, avg)
            }
            HidProtocol::CorsairBragi {
                pkt_len,
                planar,
                write_cmd,
                light_ctrl,
            } => self.send_corsair_bragi(pkt_len, planar, write_cmd, light_ctrl, colors),
            HidProtocol::CorsairICueLink => self.send_corsair_icue_link(colors),
            HidProtocol::CorsairHydroPlatinum { mut seq } => {
                let r = self.send_corsair_hydro_platinum(&mut seq, colors);
                if let HidProtocol::CorsairHydroPlatinum { seq: s } = &mut self.protocol {
                    *s = seq;
                }
                r
            }
            HidProtocol::LianLi {
                channels,
                sl_v2,
                al_146,
                ..
            } => self.send_lian_li(channels, sl_v2, al_146, colors),
            HidProtocol::NzxtHue2 { channels } => self.send_nzxt_hue2(channels, colors),
            HidProtocol::Nzxt2024Plus { channels } => self.send_nzxt_2024_plus(channels, colors),
            HidProtocol::NzxtKrakenX2 => self.send_nzxt_kraken_x2(colors),
            HidProtocol::NzxtLift => self.send_nzxt_lift(colors),
            HidProtocol::RazerExtended {
                tx_id,
                led_id,
                report_id,
                per_led,
            } => {
                if let Some(matrix_tx) = matrix_tx {
                    self.last_sent = None;
                    extended_6x22_reports(matrix_tx, colors).is_some_and(|reports| {
                        reports.iter().all(|pkt| self.device.send_feature_report(pkt).is_ok())
                    })
                } else if per_led && colors.len() > 1 && report_id == 0 {
                    self.send_razer_extended_matrix(tx_id, colors)
                        || self.send_razer_extended_static(tx_id, led_id, report_id, avg)
                } else {
                    if self.last_sent == Some(avg) {
                        return true;
                    }
                    self.send_razer_extended_static(tx_id, led_id, report_id, avg)
                }
            }
            HidProtocol::RazerStandard { tx_id } => {
                if self.last_sent == Some(avg) {
                    return true;
                }
                self.send_razer_standard_static(tx_id, avg)
            }
            HidProtocol::RazerCustom { tx_id } => {
                if self.last_sent == Some(avg) {
                    return true;
                }
                self.send_razer_custom_static(tx_id, avg)
            }
            HidProtocol::RazerArgbController => self.send_razer_argb(colors),
            HidProtocol::LogitechHidpp { targets } => {
                if self.last_sent == Some(avg) {
                    return true;
                }
                self.send_logitech_hidpp(&targets, avg)
            }
            HidProtocol::LogitechG203L => self.send_logitech_g203l(colors),
            HidProtocol::LogitechG213 => self.send_logitech_g213(colors),
            HidProtocol::SteelSeriesPrism => {
                if self.last_sent == Some(avg) {
                    return true;
                }
                self.send_steelseries_prism(avg)
            }
            HidProtocol::SteelSeriesAerox => {
                if self.last_sent == Some(avg) {
                    return true;
                }
                self.send_steelseries_aerox(avg)
            }
            HidProtocol::SteelSeriesRival3 => {
                if self.last_sent == Some(avg) {
                    return true;
                }
                self.send_steelseries_rival3(avg)
            }
            HidProtocol::SteelSeriesRival300 => {
                if self.last_sent == Some(avg) {
                    return true;
                }
                self.send_steelseries_rival300(avg)
            }
            HidProtocol::SteelSeriesQck => self.send_steelseries_qck(colors),
            HidProtocol::ThermaltakeRiing { ports } => self.send_thermaltake_riing(ports, colors),
            HidProtocol::ThermaltakeRiingQuad { ports } => {
                self.send_thermaltake_riing_quad(ports, colors)
            }
            HidProtocol::ThermaltakeRiingTrio { ports } => {
                self.send_thermaltake_riing_trio(ports, colors)
            }
            HidProtocol::CoolerMasterArgb => {
                if self.last_sent == Some(avg) {
                    return true;
                }
                self.send_coolermaster_argb(avg)
            }
            HidProtocol::CoolerMasterSmallArgb => self.send_coolermaster_small_argb(colors),
            HidProtocol::AmdWraithPrism => {
                if self.last_sent == Some(avg) {
                    return true;
                }
                self.send_amd_wraith_prism(avg)
            }
            HidProtocol::NollieArgb { channels } => self.send_nollie_hs(channels, colors),
            HidProtocol::NollieFs { channels } => self.send_nollie_fs(channels, colors),
            HidProtocol::SrgbmodsPico { channels } => self.send_srgbmods_pico(channels, colors),
            HidProtocol::SkydimoHid => self.send_skydimo(colors),
            HidProtocol::EkLoopConnect => {
                if self.last_sent == Some(avg) {
                    return true;
                }
                self.send_ek_loop(avg)
            }
            HidProtocol::HyperXDirect => {
                if self.last_sent == Some(avg) {
                    return true;
                }
                self.send_hyperx_direct(avg)
            }
            HidProtocol::HyperXMatrix {
                pkts,
                init_count_zero,
            } => self.send_hyperx_matrix(pkts, init_count_zero, colors),
            HidProtocol::HyperXMic => self.send_hyperx_mic(colors),
            HidProtocol::WootingDirect { version } => self.send_wooting(version, colors),
            HidProtocol::QmkOpenRgb { proto_ver } => self.send_qmk_openrgb(proto_ver, colors),
            HidProtocol::QmkVialRgb => self.send_qmk_vialrgb(colors),
            HidProtocol::QmkKeychron => self.send_qmk_keychron(colors),
            HidProtocol::AsusRogKeyboard { mode } => {
                if self.last_sent == Some(avg) {
                    return true;
                }
                self.send_asus_rog_keyboard(mode, avg)
            }
            HidProtocol::AsusRogMouse {
                direct_leds,
                bright_max,
                pnk_shift,
            } => {
                if direct_leds > 0 {
                    self.send_asus_rog_mouse_direct(direct_leds, colors)
                } else {
                    if self.last_sent == Some(avg) {
                        return true;
                    }
                    self.send_asus_rog_mouse_static(bright_max, pnk_shift, avg)
                }
            }
            HidProtocol::AsusRogBalteus => self.send_asus_rog_balteus(colors),
            HidProtocol::AsusRogThrone => self.send_asus_rog_throne(colors),
            HidProtocol::AsusRogAlly => self.send_asus_rog_ally(colors),
            HidProtocol::SonyDualSense { bluetooth } => {
                if self.last_sent == Some(avg) {
                    return true;
                }
                self.send_sony_dualsense(bluetooth, avg)
            }
            HidProtocol::SonyDualShock4 { bluetooth } => {
                if self.last_sent == Some(avg) {
                    return true;
                }
                self.send_sony_dualshock4(bluetooth, avg)
            }
            HidProtocol::EvisionKeyboard { cherry } => {
                if self.last_sent == Some(avg) {
                    return true;
                }
                self.send_evision_keyboard(cherry, avg)
            }
            HidProtocol::RoccatAimoMouse { variant } => self.send_roccat_aimo_mouse(variant, colors),
            HidProtocol::RoccatSenseMat => self.send_roccat_sense_mat(colors),
            HidProtocol::RoccatElo => {
                if self.last_sent == Some(avg) {
                    return true;
                }
                self.send_roccat_elo(avg)
            }
            HidProtocol::DrgbV4 { channels } => self.send_drgb_v4(channels, colors),
            HidProtocol::DrgbV3 { channels } => self.send_drgb_v3(channels, colors),
            HidProtocol::DrgbV2 { channels } => self.send_drgb_v2(channels, colors),
            HidProtocol::Lenovo4Zone => self.send_lenovo_4zone(colors),
            HidProtocol::LenovoPerKey => self.send_lenovo_perkey(colors),
            HidProtocol::RedragonMouse => {
                if self.last_sent == Some(avg) {
                    return true;
                }
                self.send_redragon_mouse(avg)
            }
            HidProtocol::EvgaKeyboard => self.send_evga_keyboard(colors),
            HidProtocol::EvgaMouse { mode } => {
                if self.last_sent == Some(avg) {
                    return true;
                }
                self.send_evga_mouse(mode, avg)
            }
            HidProtocol::GloriousWireless => {
                if self.last_sent == Some(avg) {
                    return true;
                }
                self.send_glorious_wireless(avg)
            }
            HidProtocol::HpOmen30L => self.send_hp_omen_30l(colors),
            HidProtocol::AorusHoltek { variant } => {
                if self.last_sent == Some(avg) {
                    return true;
                }
                self.send_aorus_holtek(variant, avg)
            }
            HidProtocol::ThingmBlink1 => self.send_thingm_blink1(colors),
        };

        if ok {
            // A matrix and a solid color can share an average but require different modes.
            self.last_sent = matrix_tx.is_none().then_some(avg);
            self.consecutive_errors = 0;
        } else {
            self.consecutive_errors = self.consecutive_errors.saturating_add(1);
            if self.consecutive_errors >= ERROR_LIMIT {
                self.connected = false;
            }
        }
        ok
    }

    pub fn send_blackout(&mut self) {
        if self.connected {
            self.last_sent = None;
            let _ = self.send_colors(&[[0, 0, 0]]);
        }
    }

    fn drain_reply(&self, len: usize, timeout_ms: i32) {
        let mut buf = vec![0u8; len.clamp(8, 512)];
        let _ = self.device.read_timeout(&mut buf, timeout_ms);
    }

    // --- MSI Mystic Light (fixed exact 11-byte struct offsets for 185B) ----
    fn send_msi(&self, variant: MsiVariant, [r, g, b]: [u8; 3]) -> bool {
        match variant {
            MsiVariant::Report185 | MsiVariant::Report162 | MsiVariant::Report112 => {
                let (len, offsets): (usize, &[usize]) = match variant {
                    MsiVariant::Report185 => (
                        185,
                        &[1, 11, 21, 31, 42, 53, 64, 74, 84, 94, 104, 114, 124, 134, 144, 154, 164, 174],
                    ),
                    MsiVariant::Report162 => (
                        162,
                        &[1, 11, 21, 31, 41, 51, 61, 71, 81, 91, 101, 111, 121, 131, 141, 151],
                    ),
                    _ => (112, &[1, 11, 21, 31, 41, 51, 61, 71, 81, 91, 101]),
                };
                let mut pkt = vec![0u8; len];
                pkt[0] = 0x52;
                let _ = self.device.get_feature_report(&mut pkt);
                pkt[0] = 0x52;
                for &off in offsets {
                    if off + 8 < len {
                        pkt[off] = 0x01; // Static
                        pkt[off + 1] = r;
                        pkt[off + 2] = g;
                        pkt[off + 3] = b;
                        pkt[off + 4] = 0x28; // Max brightness
                        pkt[off + 5] = r;
                        pkt[off + 6] = g;
                        pkt[off + 7] = b;
                        pkt[off + 8] = 0x80; // Custom color / sync
                    }
                }
                self.device.send_feature_report(&pkt).is_ok()
            }
            MsiVariant::Report761 => {
                // Modern AM5/X870/B850/Z890 MSI 0x50 hardware mode setup table (safe static).
                let mut pkt = vec![0u8; 290];
                pkt[0] = 0x50;
                if self.device.get_feature_report(&mut pkt).is_ok() {
                    pkt[0] = 0x50;
                    for base in (2usize..280).step_by(16) {
                        if pkt[base] != 0 && base + 7 < pkt.len() {
                            pkt[base + 1] = 0x01;
                            pkt[base + 2] = r;
                            pkt[base + 3] = g;
                            pkt[base + 4] = b;
                            pkt[base + 5] = 0x64;
                        }
                    }
                    if self.device.send_feature_report(&pkt).is_ok() {
                        return true;
                    }
                }
                let mut fallback = [0u8; 72];
                fallback[0] = 0x52;
                fallback[1] = 0x01;
                fallback[2] = r;
                fallback[3] = g;
                fallback[4] = b;
                fallback[5] = 0x28;
                self.device.send_feature_report(&fallback).is_ok()
            }
            MsiVariant::Fallback72 => {
                let mut small = [0u8; 72];
                small[0] = 0x52;
                small[1] = 0x01;
                small[2] = r;
                small[3] = g;
                small[4] = b;
                small[5] = 0x28;
                self.device.send_feature_report(&small).is_ok() || self.device.write(&small).is_ok()
            }
        }
    }

    // --- Gigabyte / AORUS RGB Fusion 2.0 (incl. 0x5711 extra zones + 0xA100) -
    fn send_gigabyte(&self, pid: u16, [r, g, b]: [u8; 3]) -> bool {
        let mut any_ok = false;
        if pid == 0xA100 {
            let mut pkt = [0u8; 64];
            pkt[0] = 0xCC;
            pkt[1] = 0x20;
            pkt[2] = 0xFF;
            pkt[11] = 0x01;
            pkt[12] = 0x64;
            pkt[14] = b;
            pkt[15] = g;
            pkt[16] = r;
            any_ok |= self.device.send_feature_report(&pkt).is_ok();
        } else {
            for zone in 0x20u8..=0x27u8 {
                let mut pkt = [0u8; 64];
                pkt[0] = 0xCC;
                pkt[1] = zone;
                pkt[2] = 0x01 << (zone - 0x20);
                pkt[11] = 0x01;
                pkt[12] = 0x64;
                pkt[14] = b;
                pkt[15] = g;
                pkt[16] = r;
                if self.device.send_feature_report(&pkt).is_ok() {
                    any_ok = true;
                }
            }
            if pid == 0x5711 {
                for (i, hdr) in [0x90u8, 0x91, 0x92].into_iter().enumerate() {
                    let mut pkt = [0u8; 64];
                    pkt[0] = 0xCC;
                    pkt[1] = hdr;
                    pkt[3] = 1u8 << i;
                    pkt[11] = 0x01;
                    pkt[12] = 0x64;
                    pkt[14] = b;
                    pkt[15] = g;
                    pkt[16] = r;
                    if self.device.send_feature_report(&pkt).is_ok() {
                        any_ok = true;
                    }
                }
            }
        }
        let mut apply = [0u8; 64];
        apply[0] = 0xCC;
        apply[1] = 0x28;
        apply[2] = 0xFF;
        if pid == 0x5711 {
            apply[3] = 0x07;
        }
        let _ = self.device.send_feature_report(&apply);
        any_ok
    }

    // --- ASRock Polychrome USB (with reply drain) --------------------------
    fn send_asrock(&self, [r, g, b]: [u8; 3]) -> bool {
        let mut pkt = [0u8; 65];
        pkt[1] = 0x10;
        pkt[4] = 0x01;
        pkt[5] = r;
        pkt[6] = g;
        pkt[7] = b;
        pkt[9] = 0xFF;
        pkt[16] = 0x01;
        let ok = self.device.write(&pkt).is_ok() || self.device.send_feature_report(&pkt).is_ok();
        self.drain_reply(64, 10);
        let mut commit = [0u8; 65];
        commit[1] = 0x12;
        let _ = self.device.write(&commit);
        self.drain_reply(64, 10);
        ok
    }

    // --- Corsair Lighting Node PRO/CORE, Commander PRO, LT100, Z-Sync ------
    fn send_corsair_node(&self, channels: u8, colors: &[[u8; 3]]) -> bool {
        let n = (self.led_count as usize).clamp(1, 200);
        let ch_count = channels.clamp(1, 8);
        let mut any_ok = false;
        for ch in 0..ch_count {
            let mut start = 0usize;
            while start < n {
                let count = (n - start).min(50);
                for (color_ch, comp) in [(0u8, 0usize), (1u8, 1usize), (2u8, 2usize)] {
                    let mut pkt = [0u8; 65];
                    pkt[1] = 0x32;
                    pkt[2] = ch;
                    pkt[3] = start as u8;
                    pkt[4] = count as u8;
                    pkt[5] = color_ch;
                    for i in 0..count {
                        let src = ((start + i) * colors.len()) / n;
                        pkt[6 + i] = colors[src.min(colors.len() - 1)][comp];
                    }
                    if self.device.write(&pkt).is_ok() {
                        any_ok = true;
                        self.drain_reply(17, 15);
                    }
                }
                start += count;
            }
        }
        let mut commit = [0u8; 65];
        commit[1] = 0x33;
        commit[2] = 0xFF;
        let _ = self.device.write(&commit);
        self.drain_reply(17, 15);
        any_ok
    }

    // --- Corsair Commander CORE / CORE XT / Capellix (exact pkt size + tx) -
    fn send_corsair_commander_core(&self, pkt_len: usize, colors: &[[u8; 3]]) -> bool {
        let n = (self.led_count as usize).clamp(1, 204);
        let mut payload = Vec::with_capacity(n * 3 + 2);
        payload.push(0x12);
        payload.push(0x00);
        for i in 0..n {
            let src = (i * colors.len()) / n;
            let [r, g, b] = colors[src.min(colors.len() - 1)];
            payload.push(r);
            payload.push(g);
            payload.push(b);
        }
        let mut open = vec![0u8; pkt_len];
        open[1] = 0x08;
        open[2] = 0x0D;
        open[4] = 0x22;
        let _ = self.device.write(&open);
        self.drain_reply(pkt_len, 15);

        let mut any_ok = false;
        let mut offset = 0usize;
        let mut first = true;
        while offset < payload.len() {
            let mut pkt = vec![0u8; pkt_len];
            pkt[1] = 0x08;
            if first {
                pkt[2] = 0x06;
                pkt[3] = 0x00;
                let total = payload.len() as u32;
                pkt[4..8].copy_from_slice(&total.to_le_bytes());
                let chunk = (payload.len() - offset).min(pkt_len - 8);
                pkt[8..8 + chunk].copy_from_slice(&payload[offset..offset + chunk]);
                offset += chunk;
                first = false;
            } else {
                pkt[2] = 0x07;
                pkt[3] = 0x00;
                let chunk = (payload.len() - offset).min(pkt_len - 4);
                pkt[4..4 + chunk].copy_from_slice(&payload[offset..offset + chunk]);
                offset += chunk;
            }
            if self.device.write(&pkt).is_ok() {
                any_ok = true;
                self.drain_reply(pkt_len, 15);
            }
        }
        let mut close = vec![0u8; pkt_len];
        close[1] = 0x08;
        close[2] = 0x05;
        close[3] = 0x01;
        let _ = self.device.write(&close);
        self.drain_reply(pkt_len, 15);
        any_ok
    }

    // --- Corsair Peripherals V1 (KB 3x60+24 chunks, Mouse, MM800/ST100, K55) -
    fn send_corsair_peripheral_v1(&self, mode: u8, [r, g, b]: [u8; 3]) -> bool {
        match mode {
            1 => {
                // V1 Mouse: [0, 0x07, 0x22, num_zones, 0x00, z, r, g, b, ...]
                let zones = (self.led_count as usize).clamp(1, 4);
                let mut pkt = [0u8; 65];
                pkt[1] = 0x07;
                pkt[2] = 0x22;
                pkt[3] = zones as u8;
                for z in 0..zones {
                    let off = 5 + z * 4;
                    pkt[off] = z as u8;
                    pkt[off + 1] = r;
                    pkt[off + 2] = g;
                    pkt[off + 3] = b;
                }
                self.device.write(&pkt).is_ok()
            }
            2 => {
                // MM800 / ST100: [0, 0x07, 0x22, num_zones, 0x00, r, g, b, ...]
                let zones = (self.led_count as usize).clamp(1, 15);
                let mut pkt = [0u8; 65];
                pkt[1] = 0x07;
                pkt[2] = 0x22;
                pkt[3] = zones as u8;
                for z in 0..zones {
                    let off = 5 + z * 3;
                    pkt[off] = r;
                    pkt[off + 1] = g;
                    pkt[off + 2] = b;
                }
                self.device.write(&pkt).is_ok()
            }
            3 => {
                // K55 RGB 3-zone
                let mut pkt = [0u8; 65];
                pkt[1] = 0x07;
                pkt[2] = 0x22;
                for z in 0..3 {
                    let off = 5 + z * 3;
                    pkt[off] = r;
                    pkt[off + 1] = g;
                    pkt[off + 2] = b;
                }
                self.device.write(&pkt).is_ok()
            }
            _ => {
                // V1 Keyboard: 3 channels (R=1, G=2, B=3), chunks 1(60B), 2(60B), 3(24B)
                let mut any_ok = false;
                for (ch, val, fin) in [(1u8, r, 1u8), (2u8, g, 1u8), (3u8, b, 2u8)] {
                    for (chunk_idx, count) in [(1u8, 60usize), (2u8, 60usize), (3u8, 24usize)] {
                        let mut pkt = [0u8; 65];
                        pkt[1] = 0x7F;
                        pkt[2] = chunk_idx;
                        pkt[3] = count as u8;
                        for slot in pkt.iter_mut().skip(5).take(count) {
                            *slot = val;
                        }
                        if self.device.write(&pkt).is_ok() {
                            any_ok = true;
                        }
                    }
                    let mut commit = [0u8; 65];
                    commit[1] = 0x07;
                    commit[2] = 0x28;
                    commit[3] = ch;
                    commit[4] = 0x03;
                    commit[5] = fin;
                    let _ = self.device.write(&commit);
                }
                any_ok
            }
        }
    }

    // --- Corsair Bragi V2 (exact pkt_len, planar vs triplet, transaction) ---
    fn send_corsair_bragi(
        &self,
        pkt_len: usize,
        planar: bool,
        write_cmd: u8,
        light_ctrl: u8,
        colors: &[[u8; 3]],
    ) -> bool {
        let n = (self.led_count as usize).clamp(1, 140);
        let mut payload = Vec::with_capacity(n * 3 + 2);
        if planar {
            for comp in 0..3 {
                for i in 0..n {
                    let src = (i * colors.len()) / n;
                    payload.push(colors[src.min(colors.len() - 1)][comp]);
                }
            }
        } else {
            payload.push(0x12);
            payload.push(0x00);
            for i in 0..n {
                let src = (i * colors.len()) / n;
                let [r, g, b] = colors[src.min(colors.len() - 1)];
                payload.push(r);
                payload.push(g);
                payload.push(b);
            }
        }

        // Start transaction on handle 1
        let mut start = vec![0u8; pkt_len];
        start[1] = write_cmd;
        start[2] = 0x0D;
        start[3] = 0x01;
        start[4] = light_ctrl;
        let _ = self.device.write(&start);
        self.drain_reply(pkt_len, 15);

        let mut any_ok = false;
        let mut offset = 0usize;
        let mut first = true;
        while offset < payload.len() {
            let mut pkt = vec![0u8; pkt_len];
            pkt[1] = write_cmd;
            if first {
                pkt[2] = 0x06;
                pkt[3] = 0x01;
                let total = payload.len() as u32;
                pkt[4..8].copy_from_slice(&total.to_le_bytes());
                let chunk = (payload.len() - offset).min(pkt_len - 8);
                pkt[8..8 + chunk].copy_from_slice(&payload[offset..offset + chunk]);
                offset += chunk;
                first = false;
            } else {
                pkt[2] = 0x07;
                pkt[3] = 0x01;
                let chunk = (payload.len() - offset).min(pkt_len - 4);
                pkt[4..4 + chunk].copy_from_slice(&payload[offset..offset + chunk]);
                offset += chunk;
            }
            if self.device.write(&pkt).is_ok() {
                any_ok = true;
                self.drain_reply(pkt_len, 15);
            }
        }

        let mut stop = vec![0u8; pkt_len];
        stop[1] = write_cmd;
        stop[2] = 0x05;
        stop[3] = 0x01;
        let _ = self.device.write(&stop);
        self.drain_reply(pkt_len, 15);
        any_ok
    }

    // --- Corsair iCUE LINK System Hub (0x1B1C:0x0C3F, 513B/512B) -----------
    fn send_corsair_icue_link(&self, colors: &[[u8; 3]]) -> bool {
        let n = (self.led_count as usize).clamp(1, 160);
        let rgb_bytes = n * 3;
        let len_field = (rgb_bytes + 2) as u16;
        let mut payload = Vec::with_capacity(6 + rgb_bytes);
        payload.extend_from_slice(&len_field.to_le_bytes());
        payload.push(0x00);
        payload.push(0x00);
        payload.push(0x12);
        payload.push(0x00);
        for i in 0..n {
            let src = (i * colors.len()) / n;
            let [r, g, b] = colors[src.min(colors.len() - 1)];
            payload.push(r);
            payload.push(g);
            payload.push(b);
        }

        let _ = corsair_icue_link_cmd(&self.device, &[0x05, 0x01, 0x01, 0x22]);
        let _ = corsair_icue_link_cmd(&self.device, &[0x0D, 0x00, 0x22]);
        let mut any_ok = false;
        let mut offset = 0usize;
        let mut first = true;
        while offset < payload.len() {
            let chunk = (payload.len() - offset).min(508);
            let mut cmd = Vec::with_capacity(2 + chunk);
            cmd.push(if first { 0x06 } else { 0x07 });
            cmd.push(0x00);
            cmd.extend_from_slice(&payload[offset..offset + chunk]);
            if corsair_icue_link_cmd(&self.device, &cmd) {
                any_ok = true;
            }
            offset += chunk;
            first = false;
        }
        let _ = corsair_icue_link_cmd(&self.device, &[0x05, 0x01, 0x01, 0x22]);
        any_ok
    }

    // --- Corsair Hydro Platinum / Pro XT / Elite RGB (65B CRC-8 BGR) -------
    fn send_corsair_hydro_platinum(&self, seq: &mut u8, colors: &[[u8; 3]]) -> bool {
        let n = (self.led_count as usize).clamp(1, 60);
        let mut any_ok = false;
        for (pkt_i, cmd) in [(0usize, 0b100u8), (1usize, 0b101u8), (2usize, 0b110u8)] {
            let start = pkt_i * 20;
            if start >= n {
                break;
            }
            let count = (n - start).min(20);
            let mut payload = [0u8; 61];
            for i in 0..count {
                let src = ((start + i) * colors.len()) / n;
                let [r, g, b] = colors[src.min(colors.len() - 1)];
                payload[i * 3] = b;
                payload[i * 3 + 1] = g;
                payload[i * 3 + 2] = r;
            }
            if send_hydro_packet(&self.device, seq, cmd, &payload) {
                any_ok = true;
            }
        }
        any_ok
    }

    // --- Lian Li Uni Hub / AL (146B 8ch) / SL-Inf / SL V2 (353B commit) ----
    fn send_lian_li(&self, channels: u8, sl_v2: bool, al_146: bool, colors: &[[u8; 3]]) -> bool {
        let n = (self.led_count as usize).clamp(1, 48);
        let ch_count = channels.clamp(1, 8);
        let mut any_ok = false;
        let data_len = if al_146 { 146 } else { 353 };
        let commit_len = if sl_v2 { 353 } else { 65 };
        for ch in 0..ch_count {
            let mut pkt = vec![0u8; data_len];
            pkt[0] = 0xE0;
            pkt[1] = 0x30 + ch;
            for i in 0..n {
                let src = (i * colors.len()) / n;
                let [r, g, b] = colors[src.min(colors.len() - 1)];
                let off = 2 + i * 3;
                if off + 2 < pkt.len() {
                    pkt[off] = r;
                    pkt[off + 1] = b;
                    pkt[off + 2] = g;
                }
            }
            if self.device.write(&pkt).is_ok() {
                any_ok = true;
            }
            let mut commit = vec![0u8; commit_len];
            commit[0] = 0xE0;
            commit[1] = 0x10 + ch;
            commit[2] = 0x01;
            commit[5] = 0x00;
            let _ = self.device.write(&commit);
        }
        any_ok
    }

    // --- NZXT Hue 2 (fixed 64B report size!), 2024 Plus, Kraken X2, Lift ---
    fn send_nzxt_hue2(&self, channels: u8, colors: &[[u8; 3]]) -> bool {
        let n = (self.led_count as usize).clamp(1, 20);
        let ch_count = channels.clamp(1, 6);
        let mut any_ok = false;
        for ch in 0..ch_count {
            let mut pkt = [0u8; 64];
            pkt[0] = 0x22;
            pkt[1] = 0x10;
            pkt[2] = 1u8 << ch;
            for i in 0..n {
                let src = (i * colors.len()) / n;
                let [r, g, b] = colors[src.min(colors.len() - 1)];
                let off = 4 + i * 3;
                if off + 2 < pkt.len() {
                    pkt[off] = g;
                    pkt[off + 1] = r;
                    pkt[off + 2] = b;
                }
            }
            if self.device.write(&pkt).is_ok() {
                any_ok = true;
            }
            let mut apply = [0u8; 64];
            apply[0] = 0x22;
            apply[1] = 0xA0;
            apply[2] = 1u8 << ch;
            apply[4] = 0x01;
            apply[7] = 0x28;
            apply[10] = 0x80;
            apply[12] = 0x32;
            apply[15] = 0x01;
            let _ = self.device.write(&apply);
        }
        any_ok
    }

    fn send_nzxt_2024_plus(&self, channels: u8, colors: &[[u8; 3]]) -> bool {
        let n = (self.led_count as usize).clamp(1, 40);
        let ch_count = channels.clamp(1, 6);
        let mut any_ok = false;
        for ch in 0..ch_count {
            let mut pkt = [0u8; 512];
            pkt[0] = 0x26;
            pkt[1] = 0x14;
            pkt[2] = 1u8 << ch;
            for i in 0..n {
                let src = (i * colors.len()) / n;
                let [r, g, b] = colors[src.min(colors.len() - 1)];
                let off = 4 + i * 3;
                if off + 2 < pkt.len() {
                    pkt[off] = g;
                    pkt[off + 1] = r;
                    pkt[off + 2] = b;
                }
            }
            if self.device.write(&pkt).is_ok() {
                any_ok = true;
            }
            let mut apply = [0u8; 512];
            apply[0] = 0x26;
            apply[1] = 0x06;
            apply[2] = 1u8 << ch;
            let _ = self.device.write(&apply);
        }
        any_ok
    }

    fn send_nzxt_kraken_x2(&self, colors: &[[u8; 3]]) -> bool {
        let mut any_ok = false;
        for ch in [0x01u8, 0x02u8] {
            let mut pkt = [0u8; 64];
            pkt[0] = 0x02;
            pkt[1] = 0x4C;
            pkt[2] = ch;
            pkt[3] = 0x00; // Fixed
            pkt[4] = 0x02;
            for i in 0..9 {
                let src = (i * colors.len()) / 9;
                let [r, g, b] = colors[src.min(colors.len() - 1)];
                let off = 5 + i * 3;
                pkt[off] = g;
                pkt[off + 1] = r;
                pkt[off + 2] = b;
            }
            if self.device.write(&pkt).is_ok() {
                any_ok = true;
            }
        }
        any_ok
    }

    fn send_nzxt_lift(&self, colors: &[[u8; 3]]) -> bool {
        let mut pkt = [0u8; 64];
        pkt[0] = 0x43;
        pkt[1] = 0xAE;
        pkt[3] = 0x10;
        pkt[4] = 0x02;
        pkt[5] = 0x3F;
        pkt[24] = 0x06;
        for (i, off) in [25usize, 29, 33, 37, 41, 45].into_iter().enumerate() {
            let src = (i * colors.len()) / 6;
            let [r, g, b] = colors[src.min(colors.len() - 1)];
            pkt[off] = r;
            pkt[off + 1] = g;
            pkt[off + 2] = b;
        }
        self.device.write(&pkt).is_ok()
    }

    // --- Razer Chroma (fixed led_id, report_id, Standard, Custom, ARGB) ----
    fn send_razer_extended_static(
        &self,
        tx_id: u8,
        led_id: u8,
        report_id: u8,
        [r, g, b]: [u8; 3],
    ) -> bool {
        let pkt = build_razer_extended_static_with_led(tx_id, led_id, report_id, [r, g, b]);
        self.device.send_feature_report(&pkt).is_ok()
    }

    fn send_razer_extended_matrix(&self, tx_id: u8, colors: &[[u8; 3]]) -> bool {
        let cols = (self.led_count as usize).clamp(1, 22);
        let mut row_rgb = Vec::with_capacity(cols * 3);
        for i in 0..cols {
            let src = (i * colors.len()) / cols;
            let [r, g, b] = colors[src.min(colors.len() - 1)];
            row_rgb.push(r);
            row_rgb.push(g);
            row_rgb.push(b);
        }
        let frame_pkt = build_razer_extended_frame(tx_id, 0, (cols - 1) as u8, &row_rgb);
        let apply_pkt = build_razer_extended_custom_mode(tx_id);
        self.device.send_feature_report(&frame_pkt).is_ok()
            && self.device.send_feature_report(&apply_pkt).is_ok()
    }

    fn send_razer_standard_static(&self, tx_id: u8, [r, g, b]: [u8; 3]) -> bool {
        let mut pkt = [0u8; 91];
        pkt[2] = tx_id;
        pkt[6] = 0x04;
        pkt[7] = 0x03;
        pkt[8] = 0x0A;
        pkt[9] = 0x06;
        pkt[10] = r;
        pkt[11] = g;
        pkt[12] = b;
        pkt[89] = razer_crc(&pkt);
        self.device.send_feature_report(&pkt).is_ok()
    }

    fn send_razer_custom_static(&self, tx_id: u8, [r, g, b]: [u8; 3]) -> bool {
        let mut any_ok = false;
        for led in [0x01u8, 0x04u8, 0x05u8] {
            let mut rgb_pkt = [0u8; 91];
            rgb_pkt[2] = tx_id;
            rgb_pkt[6] = 0x05;
            rgb_pkt[7] = 0x03;
            rgb_pkt[8] = 0x01; // Set LED RGB
            rgb_pkt[9] = 0x00; // Volatile
            rgb_pkt[10] = led;
            rgb_pkt[11] = r;
            rgb_pkt[12] = g;
            rgb_pkt[13] = b;
            rgb_pkt[89] = razer_crc(&rgb_pkt);
            if self.device.send_feature_report(&rgb_pkt).is_ok() {
                any_ok = true;
            }
            let mut eff = [0u8; 91];
            eff[2] = tx_id;
            eff[6] = 0x03;
            eff[7] = 0x03;
            eff[8] = 0x02; // Set LED Effect
            eff[9] = 0x00;
            eff[10] = led;
            eff[11] = 0x00; // Static
            eff[89] = razer_crc(&eff);
            let _ = self.device.send_feature_report(&eff);
        }
        any_ok
    }

    fn send_razer_argb(&self, colors: &[[u8; 3]]) -> bool {
        let n = (self.led_count as usize).clamp(1, 40);
        let mut any_ok = false;
        for ch in 0u8..6u8 {
            let mut pkt = [0u8; 321];
            pkt[0] = 0x00;
            pkt[1] = if ch < 5 { 0x04 } else { 0x84 };
            pkt[2] = ch;
            pkt[3] = ch;
            pkt[4] = 0x00;
            pkt[5] = (n - 1) as u8;
            for i in 0..n {
                let src = (i * colors.len()) / n;
                let [r, g, b] = colors[src.min(colors.len() - 1)];
                let off = 6 + i * 3;
                if off + 2 < pkt.len() {
                    pkt[off] = r;
                    pkt[off + 1] = g;
                    pkt[off + 2] = b;
                }
            }
            if self.device.send_feature_report(&pkt).is_ok() || self.device.write(&pkt).is_ok() {
                any_ok = true;
            }
        }
        any_ok
    }

    // --- Logitech G Lightsync HID++ 2.0 (0x8071 + 0x8070, volatile RAM!) ---
    fn send_logitech_hidpp(&self, targets: &[LogitechTarget], [r, g, b]: [u8; 3]) -> bool {
        let mut any_ok = false;
        for t in targets {
            let zones = t.zone_count.clamp(1, 8);
            let func_sw = if t.feature_id == 0x8070 { 0x3A } else { 0x1A };
            let fixed_flag = if r == 0 && g == 0 && b == 0 { 0x00 } else { 0x02 };
            for zone in 0..zones {
                let mut pkt = [0u8; 20];
                pkt[0] = 0x11;
                pkt[1] = t.dev_idx;
                pkt[2] = t.feature_idx;
                pkt[3] = func_sw;
                pkt[4] = zone;
                pkt[5] = 0x01; // Static fixed color
                pkt[6] = r;
                pkt[7] = g;
                pkt[8] = b;
                pkt[9] = fixed_flag;
                pkt[16] = 0x00; // 0x00 = volatile RAM only (ZERO flash/NVM wear!)
                if self.device.write(&pkt).is_ok() {
                    any_ok = true;
                }
            }
        }
        any_ok
    }

    // --- Logitech G203L (fixed 1-indexed 3-LED packet + 0xFF terminator) ---
    fn send_logitech_g203l(&self, colors: &[[u8; 3]]) -> bool {
        let c0 = colors[0];
        let c1 = colors[colors.len() / 2];
        let c2 = colors[colors.len() - 1];
        let pkt: [u8; 20] = [
            0x11, 0xFF, 0x12, 0x10, 0x01, c0[0], c0[1], c0[2], 0x02, c1[0], c1[1], c1[2], 0x03,
            c2[0], c2[1], c2[2], 0xFF, 0x00, 0x00, 0x00,
        ];
        let ok = self.device.write(&pkt).is_ok();
        let mut apply = [0u8; 20];
        apply[0] = 0x11;
        apply[1] = 0xFF;
        apply[2] = 0x12;
        apply[3] = 0x70;
        let _ = self.device.write(&apply);
        ok
    }

    fn send_logitech_g213(&self, colors: &[[u8; 3]]) -> bool {
        let mut any_ok = false;
        for zone in 1u8..=5u8 {
            let src = (((zone - 1) as usize) * colors.len()) / 5;
            let [r, g, b] = colors[src.min(colors.len() - 1)];
            let mut pkt = [0u8; 20];
            pkt[0] = 0x11;
            pkt[1] = 0xFF;
            pkt[2] = 0x0C;
            pkt[3] = 0x3A;
            pkt[4] = zone;
            pkt[5] = 0x01;
            pkt[6] = r;
            pkt[7] = g;
            pkt[8] = b;
            pkt[9] = 0x02;
            if self.device.write(&pkt).is_ok() {
                any_ok = true;
                self.drain_reply(20, 10);
            }
        }
        any_ok
    }

    // --- SteelSeries (Prism, Aerox, Rival 3, Rival 300, fixed QcK) ---------
    fn send_steelseries_prism(&self, [r, g, b]: [u8; 3]) -> bool {
        let mut pkt = [0u8; 65];
        pkt[1] = 0x21;
        pkt[2] = 0xFF;
        pkt[3] = r;
        pkt[4] = g;
        pkt[5] = b;
        self.device.send_feature_report(&pkt).is_ok() || self.device.write(&pkt).is_ok()
    }

    fn send_steelseries_aerox(&self, [r, g, b]: [u8; 3]) -> bool {
        let mut pkt = [0u8; 65];
        pkt[1] = 0x21;
        pkt[2] = 0x07;
        pkt[3] = r;
        pkt[4] = g;
        pkt[5] = b;
        self.device.write(&pkt).is_ok() || self.device.send_feature_report(&pkt).is_ok()
    }

    fn send_steelseries_rival3(&self, [r, g, b]: [u8; 3]) -> bool {
        let mut any_ok = false;
        for zone in 0u8..3u8 {
            let mut pkt = [0u8; 65];
            pkt[1] = 0x05;
            pkt[2] = 0x00;
            pkt[3] = zone;
            pkt[4] = r;
            pkt[5] = g;
            pkt[6] = b;
            pkt[7] = 0xFF;
            if self.device.write(&pkt).is_ok() || self.device.send_feature_report(&pkt).is_ok() {
                any_ok = true;
            }
        }
        any_ok
    }

    fn send_steelseries_rival300(&self, [r, g, b]: [u8; 3]) -> bool {
        let mut any_ok = false;
        for zone in 1u8..=2u8 {
            let mut pkt = [0u8; 10];
            pkt[1] = 0x08;
            pkt[2] = zone;
            pkt[3] = r;
            pkt[4] = g;
            pkt[5] = b;
            if self.device.write(&pkt).is_ok() {
                any_ok = true;
            }
        }
        any_ok
    }

    fn send_steelseries_qck(&self, colors: &[[u8; 3]]) -> bool {
        let c0 = colors[0];
        let c1 = colors[colors.len() - 1];
        let mut pkt = [0u8; 525];
        pkt[1] = 0x0E;
        pkt[3] = 0x02;
        pkt[5] = c0[0];
        pkt[6] = c0[1];
        pkt[7] = c0[2];
        pkt[8] = 0xFF;
        pkt[9] = 0x32;
        pkt[10] = 0xC8;
        pkt[14] = 0x01;
        pkt[16] = 0x01;
        pkt[17] = c1[0];
        pkt[18] = c1[1];
        pkt[19] = c1[2];
        pkt[20] = 0xFF;
        pkt[21] = 0x32;
        pkt[22] = 0xC8;
        pkt[25] = 0x01;
        pkt[26] = 0x01;
        pkt[28] = 0x01;
        let ok = self.device.send_feature_report(&pkt).is_ok();
        let mut commit = [0u8; 65];
        commit[1] = 0x0D;
        let _ = self.device.write(&commit);
        ok
    }

    // --- Thermaltake Riing / Quad (193B 0x24) / Trio (chunked 0x24) --------
    fn send_thermaltake_riing(&self, ports: u8, colors: &[[u8; 3]]) -> bool {
        let port_count = ports.clamp(1, 5);
        let leds_per_port = (self.led_count as usize).clamp(1, 18);
        let mut any_ok = false;
        for port in 1..=port_count {
            let mut pkt = [0u8; 65];
            pkt[1] = 0x32;
            pkt[2] = 0x52;
            pkt[3] = port;
            pkt[4] = 0x18;
            for i in 0..leds_per_port {
                let src = (i * colors.len()) / leds_per_port;
                let [r, g, b] = colors[src.min(colors.len() - 1)];
                let off = 5 + i * 3;
                if off + 2 < pkt.len() {
                    pkt[off] = g;
                    pkt[off + 1] = r;
                    pkt[off + 2] = b;
                }
            }
            if self.device.write(&pkt).is_ok() {
                any_ok = true;
            }
        }
        any_ok
    }

    fn send_thermaltake_riing_quad(&self, ports: u8, colors: &[[u8; 3]]) -> bool {
        let port_count = ports.clamp(1, 5);
        let leds_per_port = (self.led_count as usize).clamp(1, 54);
        let mut any_ok = false;
        for port in 1..=port_count {
            let mut pkt = [0u8; 193];
            pkt[1] = 0x32;
            pkt[2] = 0x52;
            pkt[3] = port;
            pkt[4] = 0x24; // Per-LED Direct for Quad
            for i in 0..leds_per_port {
                let src = (i * colors.len()) / leds_per_port;
                let [r, g, b] = colors[src.min(colors.len() - 1)];
                let off = 5 + i * 3;
                if off + 2 < pkt.len() {
                    pkt[off] = g;
                    pkt[off + 1] = r;
                    pkt[off + 2] = b;
                }
            }
            if self.device.write(&pkt).is_ok() {
                any_ok = true;
            }
        }
        any_ok
    }

    fn send_thermaltake_riing_trio(&self, ports: u8, colors: &[[u8; 3]]) -> bool {
        let port_count = ports.clamp(1, 5);
        let leds_per_port = (self.led_count as usize).clamp(1, 30);
        let mut any_ok = false;
        for port in 1..=port_count {
            let mut start = 0usize;
            let mut chunk_id = 1u8;
            while start < leds_per_port {
                let count = (leds_per_port - start).min(18);
                let mut pkt = [0u8; 65];
                pkt[1] = 0x32;
                pkt[2] = 0x52;
                pkt[3] = port;
                pkt[4] = 0x24;
                pkt[6] = chunk_id;
                for i in 0..count {
                    let src = ((start + i) * colors.len()) / leds_per_port;
                    let [r, g, b] = colors[src.min(colors.len() - 1)];
                    let off = 8 + i * 3;
                    if off + 2 < pkt.len() {
                        pkt[off] = g;
                        pkt[off + 1] = r;
                        pkt[off + 2] = b;
                    }
                }
                if self.device.write(&pkt).is_ok() {
                    any_ok = true;
                }
                start += count;
                chunk_id = chunk_id.saturating_add(1);
            }
        }
        any_ok
    }

    // --- Cooler Master ARGB (fixed offsets!) & AMD Wraith Prism (fixed!) ---
    fn send_coolermaster_argb(&self, [r, g, b]: [u8; 3]) -> bool {
        let mut any_ok = false;
        for zone in [0x01u8, 0x02, 0x04, 0x08] {
            let mut pkt = [0u8; 65];
            pkt[1] = 0x80;
            pkt[2] = 0x0B;
            pkt[3] = 0x02;
            pkt[4] = zone;
            pkt[5] = 0x0A; // Static
            pkt[6] = 0x00;
            pkt[7] = 0x02;
            pkt[8] = 0xFF; // Brightness
            pkt[9] = r;
            pkt[10] = g;
            pkt[11] = b;
            if self.device.write(&pkt).is_ok() {
                any_ok = true;
            }
        }
        any_ok
    }

    fn send_coolermaster_small_argb(&self, colors: &[[u8; 3]]) -> bool {
        let n = (self.led_count as usize).clamp(1, 16);
        let mut pkt = [0u8; 65];
        pkt[2] = 0x10;
        pkt[3] = 0x02;
        for i in 0..n {
            let src = (i * colors.len()) / n;
            let [r, g, b] = colors[src.min(colors.len() - 1)];
            let off = 4 + i * 3;
            if off + 2 < pkt.len() {
                pkt[off] = r;
                pkt[off + 1] = g;
                pkt[off + 2] = b;
            }
        }
        self.device.write(&pkt).is_ok()
    }

    fn send_amd_wraith_prism(&self, [r, g, b]: [u8; 3]) -> bool {
        let mut any_ok = false;
        // Exact channels: 0x00 (Ring), 0x05 (Logo), 0x06 (Fan) with exact offsets.
        for ch in [0x00u8, 0x05u8, 0x06u8] {
            let mut pkt = [0u8; 65];
            pkt[1] = 0x51;
            pkt[2] = 0x2C;
            pkt[3] = 0x01;
            pkt[4] = 0x00;
            pkt[5] = ch;
            pkt[6] = 0xFF;
            pkt[7] = 0x00;
            pkt[8] = 0x01; // Static
            pkt[9] = 0x00;
            pkt[10] = 0xFF; // Brightness
            pkt[11] = r;
            pkt[12] = g;
            pkt[13] = b;
            if self.device.write(&pkt).is_ok() {
                any_ok = true;
                self.drain_reply(64, 15);
            }
        }
        let mut apply = [0u8; 65];
        apply[1] = 0x51;
        apply[2] = 0x28;
        apply[5] = 0xE0;
        let _ = self.device.write(&apply);
        self.drain_reply(64, 15);
        any_ok
    }

    // --- Nollie High-Speed (uncapped 32CH!) & Full-Speed (65B) -------------
    fn send_nollie_hs(&self, channels: u8, colors: &[[u8; 3]]) -> bool {
        let ch_count = channels.clamp(1, 32);
        let n = (self.led_count as usize).clamp(1, 64);
        let mut any_ok = false;
        for ch in 0..ch_count {
            let mut pkt = [0u8; 1025];
            pkt[1] = ch;
            pkt[3] = (n / 256) as u8;
            pkt[4] = (n % 256) as u8;
            for i in 0..n {
                let src = (i * colors.len()) / n;
                let [r, g, b] = colors[src.min(colors.len() - 1)];
                let off = 5 + i * 3;
                if off + 2 < pkt.len() {
                    pkt[off] = g;
                    pkt[off + 1] = r;
                    pkt[off + 2] = b;
                }
            }
            if self.device.write(&pkt).is_ok() {
                any_ok = true;
            }
        }
        let mut commit = [0u8; 65];
        commit[1] = 0xFF;
        let _ = self.device.write(&commit);
        any_ok
    }

    fn send_nollie_fs(&self, channels: u8, colors: &[[u8; 3]]) -> bool {
        let ch_count = channels.clamp(1, 16);
        let n = (self.led_count as usize).clamp(1, 60);
        let per_pkt = 21usize;
        let mut any_ok = false;
        for ch in 0..ch_count {
            let mut start = 0usize;
            let mut pkt_id = 0u8;
            while start < n {
                let count = (n - start).min(per_pkt);
                let mut pkt = [0u8; 65];
                pkt[1] = pkt_id + ch.saturating_mul(6);
                for i in 0..count {
                    let src = ((start + i) * colors.len()) / n;
                    let [r, g, b] = colors[src.min(colors.len() - 1)];
                    let off = 2 + i * 3;
                    if off + 2 < pkt.len() {
                        pkt[off] = g;
                        pkt[off + 1] = r;
                        pkt[off + 2] = b;
                    }
                }
                if self.device.write(&pkt).is_ok() {
                    any_ok = true;
                }
                start += count;
                pkt_id = pkt_id.saturating_add(1);
            }
        }
        let mut commit = [0u8; 65];
        commit[1] = 0xFF;
        let _ = self.device.write(&commit);
        any_ok
    }

    // --- SRGBmods Pico (fixed 1-indexed pkt_idx & reset=0) -----------------
    fn send_srgbmods_pico(&self, channels: u8, colors: &[[u8; 3]]) -> bool {
        let ch_count = channels.clamp(1, 2);
        let n = (self.led_count as usize).clamp(1, 60);
        let per_pkt = 20usize;
        let total_pkts = n.div_ceil(per_pkt);
        let mut any_ok = false;
        for ch in 0..ch_count {
            for pkt_idx in 0..total_pkts {
                let start = pkt_idx * per_pkt;
                let count = (n - start).min(per_pkt);
                let mut pkt = [0u8; 65];
                pkt[1] = (pkt_idx + 1) as u8;
                pkt[2] = 0x00; // Do not force reset every frame
                pkt[3] = total_pkts as u8;
                pkt[4] = ch + 1;
                for i in 0..count {
                    let src = ((start + i) * colors.len()) / n;
                    let [r, g, b] = colors[src.min(colors.len() - 1)];
                    let off = 5 + i * 3;
                    pkt[off] = r;
                    pkt[off + 1] = g;
                    pkt[off + 2] = b;
                }
                if self.device.write(&pkt).is_ok() {
                    any_ok = true;
                }
            }
        }
        any_ok
    }

    fn send_skydimo(&self, colors: &[[u8; 3]]) -> bool {
        let n = 49usize;
        let mut frame = [0u8; 49 * 3];
        for i in 0..n {
            let src = (i * colors.len()) / n;
            let [r, g, b] = colors[src.min(colors.len() - 1)];
            frame[i * 3] = r;
            frame[i * 3 + 1] = g;
            frame[i * 3 + 2] = b;
        }
        let mut any_ok = false;
        let mut led = 0usize;
        while led < n {
            let chunk_leds = (n - led).min(20);
            let mut pkt = [0u8; 64];
            pkt[0] = 0x01;
            pkt[1] = led as u8;
            let bytes = chunk_leds * 3;
            pkt[3..3 + bytes].copy_from_slice(&frame[led * 3..led * 3 + bytes]);
            pkt[63] = crc8_smbus(&pkt[..63]);
            if self.device.write(&pkt).is_ok() {
                any_ok = true;
            }
            led += chunk_leds;
        }
        let mut end = [0u8; 64];
        end[0] = 0x01;
        end[1] = 0xFF;
        end[2] = 0xFF;
        end[3] = n as u8;
        end[60] = 0x1E;
        end[63] = crc8_smbus(&end[..63]);
        let _ = self.device.write(&end);
        any_ok
    }

    // --- EK-Loop Connect (fixed +1 byte shift & pkt[47]=0xFF) --------------
    fn send_ek_loop(&self, [r, g, b]: [u8; 3]) -> bool {
        let mut pkt = [0u8; 64];
        let hdr = [
            0x10, 0x12, 0x29, 0xAA, 0x01, 0x10, 0xA2, 0x60, 0x00, 0x10, 0x20, 0x01, 0x01, 0x00,
            0xFF, 0x64,
        ];
        pkt[..hdr.len()].copy_from_slice(&hdr);
        pkt[16] = r;
        pkt[17] = g;
        pkt[18] = b;
        pkt[47] = 0xFF;
        self.device.write(&pkt).is_ok()
    }

    // --- HyperX (Direct mice, Matrix KB/Mats, QuadCast S / DuoCast mics) ---
    fn send_hyperx_direct(&self, [r, g, b]: [u8; 3]) -> bool {
        let mut pkt = [0u8; 65];
        pkt[1] = 0x04;
        pkt[2] = 0xF2;
        pkt[4] = 0x01;
        pkt[8] = r;
        pkt[9] = g;
        pkt[10] = b;
        self.device.send_feature_report(&pkt).is_ok() || self.device.write(&pkt).is_ok()
    }

    fn send_hyperx_matrix(&self, pkts: u8, init_count_zero: bool, colors: &[[u8; 3]]) -> bool {
        let n_pkts = pkts.clamp(1, 9);
        let mut init = [0u8; 65];
        init[1] = 0x04;
        init[2] = 0xF2;
        init[9] = if init_count_zero { 0 } else { n_pkts };
        if self.device.send_feature_report(&init).is_err() {
            return false;
        }
        let total = (n_pkts as usize) * 16;
        let mut any_ok = false;
        for p in 0..(n_pkts as usize) {
            let mut pkt = [0u8; 65];
            for i in 0..16 {
                let idx = p * 16 + i;
                let src = (idx * colors.len()) / total;
                let [r, g, b] = colors[src.min(colors.len() - 1)];
                pkt[1 + i * 4] = 0x81;
                pkt[2 + i * 4] = r;
                pkt[3 + i * 4] = g;
                pkt[4 + i * 4] = b;
            }
            if self.device.send_feature_report(&pkt).is_ok() {
                any_ok = true;
            }
        }
        any_ok
    }

    fn send_hyperx_mic(&self, colors: &[[u8; 3]]) -> bool {
        let top = colors[0];
        let bot = colors[colors.len() - 1];
        let mut col = [0u8; 65];
        col[1] = 0x81;
        col[2] = top[0];
        col[3] = top[1];
        col[4] = top[2];
        col[5] = 0x81;
        col[6] = bot[0];
        col[7] = bot[1];
        col[8] = bot[2];
        if self.device.send_feature_report(&col).is_err() {
            return false;
        }
        let mut apply = [0u8; 65];
        apply[1] = 0x04;
        apply[2] = 0xF2;
        apply[9] = 0x01;
        self.device.send_feature_report(&apply).is_ok()
    }

    // --- Wooting Direct RGB565 (fixed V2 257B single-pkt & V3 60HE v2!) ----
    fn send_wooting(&self, version: u8, colors: &[[u8; 3]]) -> bool {
        let mut pkt = [0u8; 257];
        if version == 3 {
            pkt[0] = 0x04;
            pkt[1] = 0xD1;
            pkt[2] = 0xDA;
            pkt[3] = 0x0B;
        } else {
            pkt[0] = 0x00;
            pkt[1] = 0xD0;
            pkt[2] = 0xDA;
            pkt[3] = 0x0B;
        }
        let max_keys = (self.led_count as usize).clamp(1, 126);
        for k in 0..max_keys {
            let src = (k * colors.len()) / max_keys;
            let [r, g, b] = colors[src.min(colors.len() - 1)];
            let rgb565 =
                ((u16::from(r >> 3)) << 11) | ((u16::from(g >> 2)) << 5) | u16::from(b >> 3);
            let off = 4 + k * 2;
            if off + 1 < pkt.len() {
                pkt[off] = (rgb565 & 0xFF) as u8;
                pkt[off + 1] = (rgb565 >> 8) as u8;
            }
        }
        self.device.write(&pkt).is_ok()
    }

    // --- QMK OpenRGB Per-LED Direct Streaming (rev 9..E) -------------------
    fn send_qmk_openrgb(&self, proto_ver: u8, colors: &[[u8; 3]]) -> bool {
        let n = (self.led_count as usize).clamp(1, 160);
        let mut any_ok = false;
        if proto_ver >= 0x0D {
            // Rev D/E: 15 LEDs/pkt [0x00, 0x09, count, idx0, r0, g0, b0, ...]
            let mut start = 0usize;
            while start < n {
                let count = (n - start).min(15);
                let mut pkt = [0u8; 65];
                pkt[1] = 0x09;
                pkt[2] = count as u8;
                for i in 0..count {
                    let src = ((start + i) * colors.len()) / n;
                    let [r, g, b] = colors[src.min(colors.len() - 1)];
                    let off = 3 + i * 4;
                    pkt[off] = (start + i) as u8;
                    pkt[off + 1] = r;
                    pkt[off + 2] = g;
                    pkt[off + 3] = b;
                }
                if self.device.write(&pkt).is_ok() {
                    any_ok = true;
                }
                start += count;
            }
        } else {
            // Rev 9..C: 20 LEDs/pkt [0x00, 0x09, start_led, count, r0, g0, b0, ...]
            let mut start = 0usize;
            while start < n {
                let count = (n - start).min(20);
                let mut pkt = [0u8; 65];
                pkt[1] = 0x09;
                pkt[2] = start as u8;
                pkt[3] = count as u8;
                for i in 0..count {
                    let src = ((start + i) * colors.len()) / n;
                    let [r, g, b] = colors[src.min(colors.len() - 1)];
                    let off = 4 + i * 3;
                    pkt[off] = r;
                    pkt[off + 1] = g;
                    pkt[off + 2] = b;
                }
                if self.device.write(&pkt).is_ok() {
                    any_ok = true;
                }
                start += count;
            }
        }
        any_ok
    }

    // --- QMK VialRGB Per-LED Direct Streaming (33B HSV fastset) ------------
    fn send_qmk_vialrgb(&self, colors: &[[u8; 3]]) -> bool {
        let n = (self.led_count as usize).clamp(1, 160);
        let mut any_ok = false;
        let mut start = 0usize;
        while start < n {
            let count = (n - start).min(9);
            let mut pkt = [0u8; 33];
            pkt[1] = 0x07;
            pkt[2] = 0x42; // VIALRGB_DIRECT_FASTSET
            pkt[3] = (start & 0xFF) as u8;
            pkt[4] = (start >> 8) as u8;
            pkt[5] = count as u8;
            for i in 0..count {
                let src = ((start + i) * colors.len()) / n;
                let [r, g, b] = colors[src.min(colors.len() - 1)];
                let (h, s, v) = rgb_to_hsv(r, g, b);
                let off = 6 + i * 3;
                pkt[off] = h;
                pkt[off + 1] = s;
                pkt[off + 2] = v;
            }
            if self.device.write(&pkt).is_ok() {
                any_ok = true;
                self.drain_reply(32, 10);
            }
            start += count;
        }
        any_ok
    }

    // --- QMK Keychron Official Per-LED Streaming (VID 0x3434, 33B HSV) -----
    fn send_qmk_keychron(&self, colors: &[[u8; 3]]) -> bool {
        let n = (self.led_count as usize).clamp(1, 160);
        let mut any_ok = false;
        let mut start = 0usize;
        while start < n {
            let count = (n - start).min(9);
            let mut pkt = [0u8; 33];
            pkt[1] = 0xA8;
            pkt[2] = 0x0A;
            pkt[3] = start as u8;
            pkt[4] = count as u8;
            for i in 0..count {
                let src = ((start + i) * colors.len()) / n;
                let [r, g, b] = colors[src.min(colors.len() - 1)];
                let (h, s, v) = rgb_to_hsv(r, g, b);
                let off = 5 + i * 3;
                pkt[off] = h;
                pkt[off + 1] = s;
                pkt[off + 2] = v;
            }
            if self.device.write(&pkt).is_ok() {
                any_ok = true;
                self.drain_reply(32, 10);
            }
            start += count;
        }
        any_ok
    }

    // --- ASUS ROG / TUF Keyboards, Mice, Balteus, Throne, Ally -------------
    fn send_asus_rog_keyboard(&self, mode: u8, [r, g, b]: [u8; 3]) -> bool {
        let mut pkt = [0u8; 65];
        match mode {
            2 => {
                // ROG Claymore
                pkt[1] = 0x51;
                pkt[2] = 0x2C;
                pkt[8] = 0xFF;
                pkt[9] = 0xFF;
                pkt[10] = 0xFF;
                pkt[11] = r;
                pkt[12] = g;
                pkt[13] = b;
                let ok = self.device.write(&pkt).is_ok();
                self.drain_reply(65, 15);
                let mut apply = [0u8; 65];
                apply[1] = 0x51;
                apply[2] = 0x28;
                let _ = self.device.write(&apply);
                self.drain_reply(65, 15);
                ok
            }
            1 => {
                // 5-zone TUF K1 / K5
                pkt[1] = 0x51;
                pkt[2] = 0x2C;
                pkt[6] = 0x64;
                pkt[9] = r;
                pkt[10] = g;
                pkt[11] = b;
                let ok = self.device.write(&pkt).is_ok();
                self.drain_reply(65, 15);
                ok
            }
            _ => {
                // Standard ROG / TUF per-LED keyboards (volatile RAM Static)
                pkt[1] = 0x51;
                pkt[2] = 0x2C;
                pkt[6] = 0x64;
                pkt[9] = 0x02;
                pkt[10] = r;
                pkt[11] = g;
                pkt[12] = b;
                let ok = self.device.write(&pkt).is_ok();
                self.drain_reply(65, 15);
                ok
            }
        }
    }

    fn send_asus_rog_mouse_direct(&self, direct_leds: u8, colors: &[[u8; 3]]) -> bool {
        let total = (direct_leds as usize).clamp(1, 9);
        let mut any_ok = false;
        let mut off = 0usize;
        while off < total {
            let count = (total - off).min(5);
            let mut pkt = [0u8; 65];
            pkt[1] = 0x51;
            pkt[2] = 0x29;
            pkt[3] = count as u8;
            pkt[5] = off as u8;
            for i in 0..count {
                let src = ((off + i) * colors.len()) / total;
                let [r, g, b] = colors[src.min(colors.len() - 1)];
                pkt[6 + i * 3] = r;
                pkt[7 + i * 3] = g;
                pkt[8 + i * 3] = b;
            }
            if self.device.write(&pkt).is_ok() {
                any_ok = true;
                self.drain_reply(65, 10);
            }
            off += count;
        }
        any_ok
    }

    fn send_asus_rog_mouse_static(
        &self,
        bright_max: u8,
        pnk_shift: bool,
        [r, g, b]: [u8; 3],
    ) -> bool {
        let mut any_ok = false;
        let zones = (self.led_count as u8).clamp(1, 3);
        let brt = if r == 0 && g == 0 && b == 0 { 0 } else { bright_max.max(1) };
        for z in 0..zones {
            let mut pkt = [0u8; 65];
            pkt[1] = 0x51;
            pkt[2] = 0x28;
            pkt[3] = z;
            pkt[6] = brt;
            let base = if pnk_shift { 8 } else { 7 };
            pkt[base] = r;
            pkt[base + 1] = g;
            pkt[base + 2] = b;
            if self.device.write(&pkt).is_ok() {
                any_ok = true;
                self.drain_reply(65, 10);
            }
        }
        any_ok
    }

    fn send_asus_rog_balteus(&self, colors: &[[u8; 3]]) -> bool {
        let mut pkt = [0u8; 65];
        pkt[0] = 0xEE;
        pkt[1] = 0xC0;
        pkt[2] = 0x81;
        for i in 0..15 {
            let src = (i * colors.len()) / 15;
            let [r, g, b] = colors[src.min(colors.len() - 1)];
            let off = 5 + i * 4;
            pkt[off + 1] = r;
            pkt[off + 2] = g;
            pkt[off + 3] = b;
        }
        self.device.write(&pkt).is_ok()
    }

    fn send_asus_rog_throne(&self, colors: &[[u8; 3]]) -> bool {
        let mut p0 = [0u8; 65];
        p0[1] = 0xC0;
        p0[2] = 0x81;
        p0[3] = 0x00;
        for i in 0..15 {
            let src = (i * colors.len()) / 18;
            let [r, g, b] = colors[src.min(colors.len() - 1)];
            let off = 5 + i * 4;
            p0[off + 1] = r;
            p0[off + 2] = g;
            p0[off + 3] = b;
        }
        let mut p1 = [0u8; 65];
        p1[1] = 0xC0;
        p1[2] = 0x81;
        p1[3] = 0x01;
        for i in 0..3 {
            let src = ((15 + i) * colors.len()) / 18;
            let [r, g, b] = colors[src.min(colors.len() - 1)];
            let off = 5 + i * 4;
            p1[off + 1] = r;
            p1[off + 2] = g;
            p1[off + 3] = b;
        }
        self.device.write(&p0).is_ok() && self.device.write(&p1).is_ok()
    }

    fn send_asus_rog_ally(&self, colors: &[[u8; 3]]) -> bool {
        let mut pkt = [0u8; 64];
        pkt[0] = 0x5A;
        pkt[1] = 0xD1;
        pkt[2] = 0x08;
        pkt[3] = 0x0C;
        for i in 0..4 {
            let src = (i * colors.len()) / 4;
            let [r, g, b] = colors[src.min(colors.len() - 1)];
            pkt[4 + i * 3] = r;
            pkt[5 + i * 3] = g;
            pkt[6 + i * 3] = b;
        }
        self.device.send_feature_report(&pkt).is_ok()
    }

    // --- Sony PlayStation DualSense & DualShock 4 (USB + Bluetooth CRC32) --
    fn send_sony_dualsense(&self, bluetooth: bool, [r, g, b]: [u8; 3]) -> bool {
        if bluetooth {
            let pkt = build_dualsense_bt_packet([r, g, b]);
            self.device.write(&pkt).is_ok()
        } else {
            let pkt = build_dualsense_usb_packet([r, g, b]);
            self.device.write(&pkt).is_ok()
        }
    }

    fn send_sony_dualshock4(&self, bluetooth: bool, [r, g, b]: [u8; 3]) -> bool {
        if bluetooth {
            let pkt = build_ds4_bt_packet([r, g, b]);
            self.device.write(&pkt).is_ok()
        } else {
            let pkt = [0x05u8, 0x07, 0x00, 0x00, 0x00, 0x00, r, g, b, 0x00, 0x00];
            self.device.write(&pkt).is_ok()
        }
    }

    // --- EVision / Sonix & Cherry Keyboards (64B Output + 16-bit checksum) -
    fn send_evision_keyboard(&self, cherry: bool, [r, g, b]: [u8; 3]) -> bool {
        let mut begin = [0u8; 64];
        begin[0] = 0x04;
        begin[1] = 0x01;
        begin[3] = 0x01;
        let _ = self.device.write(&begin);
        self.drain_reply(64, 15);

        let pkt = build_evision_static_packet(cherry, [r, g, b]);
        let ok = self.device.write(&pkt).is_ok();
        self.drain_reply(64, 15);

        let mut end = [0u8; 64];
        end[0] = 0x04;
        end[1] = 0x02;
        end[3] = 0x02;
        let _ = self.device.write(&end);
        self.drain_reply(64, 15);
        ok
    }

    // --- ROCCAT / Turtle Beach AIMO Mice, Sense Mat, Elo 7.1 ---------------
    fn send_roccat_aimo_mouse(&self, variant: u8, colors: &[[u8; 3]]) -> bool {
        match variant {
            1 => {
                // Kone AIMO / 16K: 46B Feature Report (11 LEDs)
                let mut pkt = [0u8; 46];
                pkt[0] = 0x0D;
                pkt[1] = 0x2E;
                for i in 0..11 {
                    let src = (i * colors.len()) / 11;
                    let [r, g, b] = colors[src.min(colors.len() - 1)];
                    let off = 2 + i * 4;
                    pkt[off] = r;
                    pkt[off + 1] = g;
                    pkt[off + 2] = b;
                }
                self.device.send_feature_report(&pkt).is_ok()
            }
            2 => {
                // Kone XP: 122B Feature Report (20 LEDs)
                let mut pkt = [0u8; 122];
                pkt[0] = 0x0D;
                pkt[1] = 0x7A;
                for i in 0..20 {
                    let src = (i * colors.len()) / 20;
                    let [r, g, b] = colors[src.min(colors.len() - 1)];
                    let off = 2 + i * 6;
                    pkt[off] = r;
                    pkt[off + 1] = g;
                    pkt[off + 2] = b;
                    pkt[off + 3] = 0xFF;
                    pkt[off + 4] = 0xFF;
                    pkt[off + 5] = 0xFF;
                }
                self.device.send_feature_report(&pkt).is_ok()
            }
            _ => {
                // Burst Core / Burst Pro / Kone Pro: 11B Feature Report
                let c0 = colors[0];
                let c1 = colors[colors.len() - 1];
                let pkt = [0x0Du8, 0x0B, c0[0], c0[1], c0[2], c1[0], c1[1], c1[2], 0, 0, 0];
                self.device.send_feature_report(&pkt).is_ok()
            }
        }
    }

    fn send_roccat_sense_mat(&self, colors: &[[u8; 3]]) -> bool {
        let c0 = colors[0];
        let c1 = colors[colors.len() - 1];
        let pkt = [0x03u8, c0[0], c0[1], c0[2], 0xFF, c1[0], c1[1], c1[2], 0xFF];
        self.device.send_feature_report(&pkt).is_ok()
    }

    fn send_roccat_elo(&self, [r, g, b]: [u8; 3]) -> bool {
        let mut pkt = [0u8; 16];
        pkt[0] = 0xFF;
        pkt[1] = 0x04;
        pkt[4] = r;
        pkt[5] = g;
        pkt[6] = b;
        self.device.write(&pkt).is_ok()
    }

    // --- DRGB / Airgoo / YICO ARGB Controllers (V4/V5, V3, V2) -------------
    fn send_drgb_v4(&self, channels: u8, colors: &[[u8; 3]]) -> bool {
        let ch_count = (channels as usize).clamp(1, 36);
        let leds_per_ch = (self.led_count as usize).clamp(1, 32);
        let mut payload = Vec::with_capacity(72 + ch_count * leds_per_ch * 3);
        for ch in 0..36 {
            let cnt = if ch < ch_count { leds_per_ch as u16 } else { 0u16 };
            payload.extend_from_slice(&cnt.to_be_bytes());
        }
        for _ch in 0..ch_count {
            for i in 0..leds_per_ch {
                let src = (i * colors.len()) / leds_per_ch;
                let [r, g, b] = colors[src.min(colors.len() - 1)];
                payload.push(r);
                payload.push(g);
                payload.push(b);
            }
        }
        let total_pkts = payload.len().div_ceil(1020);
        let mut any_ok = false;
        for idx in 0..total_pkts {
            let start = idx * 1020;
            let chunk = &payload[start..(start + 1020).min(payload.len())];
            let mut pkt = [0u8; 1025];
            pkt[1] = (idx as u8).saturating_add(100);
            pkt[2] = (total_pkts as u8).saturating_add(99);
            pkt[3] = (chunk.len() >> 8) as u8;
            pkt[4] = (chunk.len() & 0xFF) as u8;
            pkt[5..5 + chunk.len()].copy_from_slice(chunk);
            if self.device.write(&pkt).is_ok() {
                any_ok = true;
            }
        }
        any_ok
    }

    fn send_drgb_v3(&self, channels: u8, colors: &[[u8; 3]]) -> bool {
        let ch_count = (channels as usize).clamp(1, 16);
        let leds_per_ch = (self.led_count as usize).clamp(1, 32);
        let mut hdr = [0u8; 65];
        hdr[1] = 0x60;
        hdr[2] = 0xBB;
        for ch in 0..ch_count {
            let off = 3 + ch * 2;
            if off + 1 < hdr.len() {
                let bytes = (leds_per_ch as u16).to_be_bytes();
                hdr[off] = bytes[0];
                hdr[off + 1] = bytes[1];
            }
        }
        if self.device.write(&hdr).is_err() {
            return false;
        }
        let mut rgb = Vec::with_capacity(ch_count * leds_per_ch * 3);
        for _ in 0..ch_count {
            for i in 0..leds_per_ch {
                let src = (i * colors.len()) / leds_per_ch;
                let [r, g, b] = colors[src.min(colors.len() - 1)];
                rgb.push(r);
                rgb.push(g);
                rgb.push(b);
            }
        }
        let total = rgb.len().div_ceil(63);
        let mut any_ok = false;
        for i in 0..total {
            let start = i * 63;
            let chunk = &rgb[start..(start + 63).min(rgb.len())];
            let mut pkt = [0u8; 65];
            pkt[1] = if i + 1 == total {
                0x64u8.saturating_add(100).saturating_add(i as u8)
            } else {
                0x64u8.saturating_add(i as u8)
            };
            pkt[2..2 + chunk.len()].copy_from_slice(chunk);
            if self.device.write(&pkt).is_ok() {
                any_ok = true;
            }
        }
        any_ok
    }

    fn send_drgb_v2(&self, channels: u8, colors: &[[u8; 3]]) -> bool {
        let ch_count = channels.clamp(1, 8);
        let leds_per_ch = (self.led_count as usize).clamp(1, 40);
        let per_pkt = 20usize;
        let total_pkts = leds_per_ch.div_ceil(per_pkt);
        let mut any_ok = false;
        for ch in 0..ch_count {
            for p in 0..total_pkts {
                let start = p * per_pkt;
                let count = (leds_per_ch - start).min(per_pkt);
                let mut pkt = [0u8; 65];
                pkt[1] = (p + 1) as u8;
                pkt[2] = total_pkts as u8;
                pkt[3] = ch;
                pkt[4] = 0xBB;
                for i in 0..count {
                    let src = ((start + i) * colors.len()) / leds_per_ch;
                    let [r, g, b] = colors[src.min(colors.len() - 1)];
                    let off = 5 + i * 3;
                    pkt[off] = r;
                    pkt[off + 1] = g;
                    pkt[off + 2] = b;
                }
                if self.device.write(&pkt).is_ok() {
                    any_ok = true;
                }
            }
        }
        any_ok
    }

    // --- Lenovo Legion 4-Zone & Per-Key Gaming Laptops ---------------------
    fn send_lenovo_4zone(&self, colors: &[[u8; 3]]) -> bool {
        let mut pkt = [0u8; 33];
        pkt[0] = 0xCC;
        pkt[1] = 0x16;
        pkt[2] = 0x01; // Static
        pkt[3] = 0x01;
        pkt[4] = 0x02; // High brightness
        for z in 0..4 {
            let src = (z * colors.len()) / 4;
            let [r, g, b] = colors[src.min(colors.len() - 1)];
            pkt[5 + z * 3] = r;
            pkt[6 + z * 3] = g;
            pkt[7 + z * 3] = b;
        }
        self.device.send_feature_report(&pkt).is_ok()
    }

    fn send_lenovo_perkey(&self, colors: &[[u8; 3]]) -> bool {
        let total = (self.led_count as usize).clamp(1, 140);
        let mut any_ok = false;
        let mut start = 0usize;
        while start < total {
            let count = (total - start).min(47);
            let mut pkt = [0u8; 192];
            pkt[0] = 0x07;
            pkt[1] = 0xA1;
            pkt[2] = count as u8;
            for i in 0..count {
                let src = ((start + i) * colors.len()) / total;
                let [r, g, b] = colors[src.min(colors.len() - 1)];
                let off = 4 + i * 4;
                pkt[off] = (start + i + 1) as u8;
                pkt[off + 1] = r;
                pkt[off + 2] = g;
                pkt[off + 3] = b;
            }
            if self.device.send_feature_report(&pkt).is_ok() {
                any_ok = true;
            }
            start += count;
        }
        any_ok
    }

    // --- Redragon Holtek Gaming Mice (16B Feature Report) ------------------
    fn send_redragon_mouse(&self, [r, g, b]: [u8; 3]) -> bool {
        let on = u8::from(!(r == 0 && g == 0 && b == 0));
        let pkt = [
            0x02u8, 0xF3, 0x49, 0x04, 0x06, 0x00, 0x00, 0x00, r, g, b, on, 0x00, 0x02, 0x00, 0x00,
        ];
        if self.device.send_feature_report(&pkt).is_err() {
            return false;
        }
        let apply = [0x02u8, 0xF1, 0x02, 0x04, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0];
        self.device.send_feature_report(&apply).is_ok()
    }

    // --- EVGA Z15/Z20 Keyboards (792B single-pkt Direct) & X12/X20 Mice ----
    fn send_evga_keyboard(&self, colors: &[[u8; 3]]) -> bool {
        let mut pkt = [0u8; 792];
        pkt[0] = 0x06;
        pkt[1] = 0xEA;
        pkt[2] = 0x02;
        pkt[3] = 0x01;
        for s in 0..196 {
            let src = (s * colors.len()) / 196;
            let [r, g, b] = colors[src.min(colors.len() - 1)];
            let off = 8 + s * 4;
            pkt[off] = 0xFF;
            pkt[off + 1] = r;
            pkt[off + 2] = g;
            pkt[off + 3] = b;
        }
        let sum = pkt[8..792].iter().fold(0u8, |a, &b| a.wrapping_add(b));
        pkt[7] = 0u8.wrapping_sub(sum);
        self.device.send_feature_report(&pkt).is_ok()
    }

    fn send_evga_mouse(&self, mode: u8, [r, g, b]: [u8; 3]) -> bool {
        if mode == 0 {
            // EVGA X12
            let mut pkt = [0u8; 65];
            pkt[1] = 0xEA;
            pkt[2] = 0x02;
            pkt[3] = 0x02; // Static
            for slot in 0..4 {
                let off = 4 + slot * 4;
                pkt[off] = 0xFF;
                pkt[off + 1] = r;
                pkt[off + 2] = g;
                pkt[off + 3] = b;
            }
            self.device.send_feature_report(&pkt).is_ok()
        } else {
            // EVGA X20 (1=wired, 2=wireless)
            let mut any_ok = false;
            for led in 0u8..3u8 {
                let mut pkt = [0u8; 65];
                pkt[3] = mode;
                pkt[4] = 0x1D;
                pkt[5] = 0x02;
                pkt[7] = 0x02;
                pkt[8] = led;
                pkt[9] = 0x01; // Static
                pkt[10] = 0xFF;
                pkt[11] = 100;
                pkt[15] = 0x01;
                pkt[16] = r;
                pkt[17] = g;
                pkt[18] = b;
                if self.device.send_feature_report(&pkt).is_ok() {
                    any_ok = true;
                    self.drain_reply(65, 10);
                }
            }
            any_ok
        }
    }

    // --- Glorious Model O/D Wireless (65B Feature Report) ------------------
    fn send_glorious_wireless(&self, [r, g, b]: [u8; 3]) -> bool {
        let mut pkt = [0u8; 65];
        pkt[3] = 0x02;
        pkt[4] = 0x05;
        pkt[5] = 0x02;
        pkt[7] = 0x01;
        pkt[8] = 0xFF;
        if r == 0 && g == 0 && b == 0 {
            pkt[9] = 0x00; // Off
        } else {
            pkt[9] = 0x04; // Static
            pkt[11] = 0x09;
            pkt[12] = r;
            pkt[13] = g;
            pkt[14] = b;
        }
        self.device.send_feature_report(&pkt).is_ok()
    }

    // --- HP Omen 30L Desktop (58B Output Report, 7 zones) ------------------
    fn send_hp_omen_30l(&self, colors: &[[u8; 3]]) -> bool {
        let mut any_ok = false;
        for z in 1u8..=7u8 {
            let src = (((z - 1) as usize) * colors.len()) / 7;
            let [r, g, b] = colors[src.min(colors.len() - 1)];
            let mut pkt = [0u8; 58];
            pkt[2] = 0x12;
            pkt[3] = 0x04; // Direct
            pkt[4] = 0x01;
            pkt[5] = 0x01;
            let off = 8 + ((z - 1) as usize) * 4;
            pkt[off] = 0x64;
            pkt[off + 1] = r;
            pkt[off + 2] = g;
            pkt[off + 3] = b;
            pkt[0x30] = 0x64;
            pkt[0x31] = 0x04;
            pkt[0x36] = z;
            pkt[0x37] = 0x01;
            if self.device.write(&pkt).is_ok() {
                any_ok = true;
            }
        }
        any_ok
    }

    // --- Gigabyte AORUS Holtek Trio (M2, C300, ATC800) ---------------------
    fn send_aorus_holtek(&self, variant: u8, [r, g, b]: [u8; 3]) -> bool {
        match variant {
            0 => {
                // AORUS M2 Mouse
                let pkt = [0xCDu8, 0x00, r, g, b, 0, 0, 0];
                self.device.send_feature_report(&pkt).is_ok()
            }
            1 => {
                // AORUS C300 Glass Case
                let p1 = [0x00u8, 0x01, 0xC8, r, g, b, 0x08, 0x01, 0x00];
                let p2 = [0x00u8, 0x01, 0xC9, 0x01, 0x0A, 0x05, 0x01, 0x08, 0x00];
                let p3 = [0x00u8, 0x01, 0xB6, 0, 0, 0, 0, 0, 0];
                self.device.send_feature_report(&p1).is_ok()
                    && self.device.send_feature_report(&p2).is_ok()
                    && self.device.send_feature_report(&p3).is_ok()
            }
            _ => {
                // AORUS ATC800 Cooler
                let p1 = [0x00u8, 0x01, 0xC9, 0x01, 0x0A, 0x05, 0x01, 0x01, 0x00];
                let p2 = [0x00u8, 0x01, 0xBC, r, g, b, 0x01, 0x00, 0x00];
                let p3 = [0x00u8, 0x01, 0xB6, 0, 0, 0, 0, 0, 0];
                self.device.send_feature_report(&p1).is_ok()
                    && self.device.send_feature_report(&p2).is_ok()
                    && self.device.send_feature_report(&p3).is_ok()
            }
        }
    }

    // --- ThingM blink(1) mk2 (9B Feature Report) ---------------------------
    fn send_thingm_blink1(&self, colors: &[[u8; 3]]) -> bool {
        let c0 = colors[0];
        let c1 = colors[colors.len() - 1];
        let p1 = [0x01u8, b'c', c0[0], c0[1], c0[2], 0, 0, 1, 0];
        let p2 = [0x01u8, b'c', c1[0], c1[1], c1[2], 0, 0, 2, 0];
        self.device.send_feature_report(&p1).is_ok() && self.device.send_feature_report(&p2).is_ok()
    }
}

fn corsair_icue_link_cmd(dev: &HidDevice, cmd: &[u8]) -> bool {
    let mut pkt = [0u8; 513];
    pkt[2] = 0x01;
    let copy = cmd.len().min(510);
    pkt[3..3 + copy].copy_from_slice(&cmd[..copy]);
    if dev.write(&pkt).is_err() {
        return false;
    }
    let mut resp = [0u8; 512];
    let _ = dev.read_timeout(&mut resp, 50);
    true
}

fn send_hydro_packet(dev: &HidDevice, seq: &mut u8, cmd: u8, payload: &[u8; 61]) -> bool {
    *seq = if *seq >= 31 { 1 } else { *seq + 1 };
    let mut pkt = [0u8; 65];
    pkt[1] = 0x3F;
    pkt[2] = (*seq << 3) | (cmd & 0x07);
    pkt[3..64].copy_from_slice(payload);
    pkt[64] = crc8_smbus(&pkt[2..64]);
    let ok = dev.write(&pkt).is_ok();
    let mut resp = [0u8; 65];
    let _ = dev.read_timeout(&mut resp, 30);
    std::thread::sleep(Duration::from_millis(5));
    ok
}

/// Standard IEEE CRC-32 (`0xEDB88320`) used by Sony Bluetooth HID reports.
pub fn crc32_ieee(prefix: u8, data: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for &b in std::iter::once(&prefix).chain(data.iter()) {
        crc ^= u32::from(b);
        for _ in 0..8 {
            if (crc & 1) != 0 {
                crc = (crc >> 1) ^ 0xEDB8_8320;
            } else {
                crc >>= 1;
            }
        }
    }
    !crc
}

pub fn build_dualsense_usb_packet([r, g, b]: [u8; 3]) -> [u8; 48] {
    let mut buf = [0u8; 48];
    buf[0] = 0x02;
    buf[1] = 0x0F;
    buf[2] = 0x55;
    buf[39] = 0xFF;
    buf[43] = 0x00;
    buf[44] = 0x20;
    buf[45] = r;
    buf[46] = g;
    buf[47] = b;
    buf
}

pub fn build_dualsense_bt_packet([r, g, b]: [u8; 3]) -> [u8; 78] {
    let mut buf = [0u8; 78];
    buf[0] = 0x31;
    buf[1] = 0x02;
    buf[2] = 0x0F;
    buf[3] = 0x55;
    buf[40] = 0xFF;
    buf[43] = 0x02;
    buf[45] = 0x20;
    buf[46] = r;
    buf[47] = g;
    buf[48] = b;
    let crc = crc32_ieee(0xA2, &buf[..74]);
    buf[74..78].copy_from_slice(&crc.to_le_bytes());
    buf
}

pub fn build_ds4_bt_packet([r, g, b]: [u8; 3]) -> [u8; 78] {
    let mut buf = [0u8; 78];
    buf[0] = 0x11;
    buf[1] = 0xC0;
    buf[3] = 0x07;
    buf[8] = r;
    buf[9] = g;
    buf[10] = b;
    let crc = crc32_ieee(0xA2, &buf[..74]);
    buf[74..78].copy_from_slice(&crc.to_le_bytes());
    buf
}

pub fn build_evision_static_packet(cherry: bool, [r, g, b]: [u8; 3]) -> [u8; 64] {
    let mut buf = [0u8; 64];
    buf[0] = 0x04;
    buf[3] = 0x06;
    if cherry {
        buf[4] = 0x09;
        buf[8] = 0x00;
        buf[9] = 0x03; // Static
        buf[10] = 0x04; // Max brightness
        buf[11] = 0x02;
        buf[14] = r;
        buf[15] = g;
        buf[16] = b;
    } else {
        buf[4] = 0x08;
        buf[8] = 0x06; // Static
        buf[9] = 0x04; // Max brightness
        buf[10] = 0x03;
        buf[13] = r;
        buf[14] = g;
        buf[15] = b;
    }
    let sum: u16 = buf[3..64].iter().map(|&v| u16::from(v)).sum();
    buf[1] = (sum & 0xFF) as u8;
    buf[2] = (sum >> 8) as u8;
    buf
}

/// XOR checksum across Razer 90-byte protocol payload (`pkt[3..89]`).
pub fn razer_crc(pkt: &[u8; 91]) -> u8 {
    pkt[3..89].iter().fold(0u8, |acc, &b| acc ^ b)
}

/// Build a Razer Chroma Extended Matrix Static report (volatile RAM, zero flash wear).
#[allow(dead_code)]
pub fn build_razer_extended_static(tx_id: u8, rgb: [u8; 3]) -> [u8; 91] {
    build_razer_extended_static_with_led(tx_id, 0x00, 0x00, rgb)
}

pub fn build_razer_extended_static_with_led(
    tx_id: u8,
    led_id: u8,
    report_id: u8,
    [r, g, b]: [u8; 3],
) -> [u8; 91] {
    let mut pkt = [0u8; 91];
    pkt[0] = report_id;
    pkt[2] = tx_id;
    pkt[6] = 0x09;
    pkt[7] = 0x0F;
    pkt[8] = 0x02;
    pkt[9] = 0x00; // VARSTORE (volatile)
    pkt[10] = led_id;
    pkt[11] = 0x01; // Static
    pkt[14] = 0x01;
    pkt[15] = r;
    pkt[16] = g;
    pkt[17] = b;
    pkt[89] = razer_crc(&pkt);
    pkt
}

pub fn build_razer_extended_frame(
    tx_id: u8,
    row_index: u8,
    stop_col: u8,
    rgb_data: &[u8],
) -> [u8; 91] {
    let mut pkt = [0u8; 91];
    let copy_len = rgb_data.len().min(75);
    pkt[2] = tx_id;
    pkt[6] = (copy_len + 5) as u8;
    pkt[7] = 0x0F;
    pkt[8] = 0x03;
    pkt[11] = row_index;
    pkt[12] = 0x00;
    pkt[13] = stop_col;
    pkt[14..14 + copy_len].copy_from_slice(&rgb_data[..copy_len]);
    pkt[89] = razer_crc(&pkt);
    pkt
}

/// Six row-major extended reports followed by a single custom-mode command.
fn extended_6x22_reports(tx_id: u8, colors: &[[u8; 3]]) -> Option<[[u8; 91]; 7]> {
    if colors.len() != 132 {
        return None;
    }
    let mut reports = [[0u8; 91]; 7];
    for (row, pixels) in colors.chunks(22).enumerate() {
        reports[row] = build_razer_extended_frame(tx_id, row as u8, 21, pixels.as_flattened());
    }
    reports[6] = build_razer_extended_custom_mode(tx_id);
    Some(reports)
}

/// Build a Razer Extended Matrix Custom Mode apply report (`class 0x0F, cmd 0x02, mode 0x08`).
pub fn build_razer_extended_custom_mode(tx_id: u8) -> [u8; 91] {
    let mut pkt = [0u8; 91];
    pkt[2] = tx_id;
    pkt[6] = 0x0C;
    pkt[7] = 0x0F;
    pkt[8] = 0x02;
    pkt[9] = 0x00;
    pkt[10] = 0x00;
    pkt[11] = 0x08;
    pkt[89] = razer_crc(&pkt);
    pkt
}

pub fn average_rgb(colors: &[[u8; 3]]) -> [u8; 3] {
    if colors.is_empty() {
        return [0, 0, 0];
    }
    let (mut r, mut g, mut b) = (0u64, 0u64, 0u64);
    for &[cr, cg, cb] in colors {
        r += u64::from(cr);
        g += u64::from(cg);
        b += u64::from(cb);
    }
    let n = colors.len() as u64;
    [(r / n) as u8, (g / n) as u8, (b / n) as u8]
}

pub fn rgb_to_hsv(r: u8, g: u8, b: u8) -> (u8, u8, u8) {
    let rf = f32::from(r) / 255.0;
    let gf = f32::from(g) / 255.0;
    let bf = f32::from(b) / 255.0;
    let max = rf.max(gf).max(bf);
    let min = rf.min(gf).min(bf);
    let delta = max - min;
    let h = if delta <= 1e-6 {
        0.0
    } else if (max - rf).abs() < 1e-6 {
        60.0 * (((gf - bf) / delta).rem_euclid(6.0))
    } else if (max - gf).abs() < 1e-6 {
        60.0 * (((bf - rf) / delta) + 2.0)
    } else {
        60.0 * (((rf - gf) / delta) + 4.0)
    };
    let s = if max <= 1e-6 { 0.0 } else { delta / max };
    (
        ((h / 360.0) * 255.0).round().clamp(0.0, 255.0) as u8,
        (s * 255.0).round().clamp(0.0, 255.0) as u8,
        (max * 255.0).round().clamp(0.0, 255.0) as u8,
    )
}

/// Probe ALL paired Logitech HID++ 2.0 devices behind a wired handle (`0xFF`)
/// or Lightspeed receiver (`0x01..=0x06`) for Feature `0x8071` or `0x8070`,
/// and query each device's actual zone count.
fn probe_logitech_rgb_features(dev: &HidDevice) -> Vec<LogitechTarget> {
    let _ = dev.set_blocking_mode(true);
    let mut drain = [0u8; 20];
    for _ in 0..8 {
        if dev.read_timeout(&mut drain, 5).unwrap_or(0) == 0 {
            break;
        }
    }
    let mut targets = Vec::new();
    for dev_idx in [0xFFu8, 0x01, 0x02, 0x03, 0x04, 0x05, 0x06] {
        for feature_id in [0x8071u16, 0x8070u16] {
            let mut req = [0u8; 20];
            req[0] = 0x11;
            req[1] = dev_idx;
            req[2] = 0x00; // IRoot
            req[3] = 0x0A; // getFeature | swId 0xA
            req[4] = (feature_id >> 8) as u8;
            req[5] = (feature_id & 0xFF) as u8;
            if dev.write(&req).is_err() {
                continue;
            }
            let mut matched_idx = None;
            for _ in 0..3 {
                let mut resp = [0u8; 20];
                if let Ok(n) = dev.read_timeout(&mut resp, 45) {
                    if n >= 5
                        && resp[0] == 0x11
                        && resp[1] == dev_idx
                        && resp[2] == 0x00
                        && resp[3] == 0x0A
                        && resp[4] != 0x00
                    {
                        matched_idx = Some(resp[4]);
                        break;
                    }
                } else {
                    break;
                }
            }
            if let Some(fidx) = matched_idx {
                let zones = query_logitech_zone_count(dev, dev_idx, feature_id, fidx);
                targets.push(LogitechTarget {
                    dev_idx,
                    feature_id,
                    feature_idx: fidx,
                    zone_count: zones,
                });
                break; // Found best feature for this dev_idx
            }
        }
    }
    targets
}

fn query_logitech_zone_count(dev: &HidDevice, dev_idx: u8, feature_id: u16, fidx: u8) -> u8 {
    let mut req = [0u8; 20];
    req[0] = 0x11;
    req[1] = dev_idx;
    req[2] = fidx;
    req[3] = 0x0A;
    if feature_id == 0x8071 {
        req[4] = 0xFF;
        req[5] = 0xFF;
        req[6] = 0x00;
    }
    if dev.write(&req).is_ok() {
        let mut resp = [0u8; 20];
        if let Ok(n) = dev.read_timeout(&mut resp, 45) {
            if n >= 7 && resp[0] == 0x11 && resp[1] == dev_idx && resp[2] == fidx {
                let z = if feature_id == 0x8071 { resp[6] } else { resp[4] };
                if (1..=8).contains(&z) {
                    return z;
                }
            }
        }
    }
    2
}

fn probe_msi_variant(dev: &HidDevice) -> MsiVariant {
    let mut buf = [0u8; 200];
    buf[0] = 0x52;
    if let Ok(n) = dev.get_feature_report(&mut buf) {
        if (185..=186).contains(&n) {
            return MsiVariant::Report185;
        }
        if (162..=163).contains(&n) {
            return MsiVariant::Report162;
        }
        if (112..=113).contains(&n) {
            return MsiVariant::Report112;
        }
    }
    let mut enable = [0u8; 290];
    enable[0] = 0x50;
    if dev.get_feature_report(&mut enable).is_ok() {
        return MsiVariant::Report761;
    }
    MsiVariant::Fallback72
}

/// Probe `0xFF60 / 0x0061` Raw HID keyboards for QMK OpenRGB, Keychron Official, or VialRGB.
fn probe_qmk_family(dev: &HidDevice, vid: u16) -> Option<(HidProtocol, u32, &'static str)> {
    let _ = dev.set_blocking_mode(true);
    let mut resp = [0u8; 65];

    // 1. QMK OpenRGB (strict version 0x09..=0x0E AND resp[2] == 0x00 so VIA doesn't false-match).
    let mut req = [0u8; 65];
    req[1] = 0x01;
    if dev.write(&req).is_ok() {
        if let Ok(n) = dev.read_timeout(&mut resp, 50) {
            if n >= 3 && resp[0] == 0x01 && (0x09..=0x0E).contains(&resp[1]) && resp[2] == 0x00 {
                let ver = resp[1];
                let mut leds = 68u32;
                let mut info_req = [0u8; 65];
                info_req[1] = 0x03; // GET_DEVICE_INFO
                if dev.write(&info_req).is_ok() {
                    let mut info_resp = [0u8; 65];
                    if let Ok(m) = dev.read_timeout(&mut info_resp, 50) {
                        if m >= 2 && (1..=200).contains(&info_resp[1]) {
                            leds = u32::from(info_resp[1]);
                        }
                    }
                }
                // Enter volatile Direct mode (0x07 SET_MODE, mode=0x01, save=0x00).
                let mut init = [0u8; 65];
                init[1] = 0x07;
                init[4] = 0xFF;
                init[5] = 0x01;
                init[6] = 0x7F;
                let _ = dev.write(&init);
                return Some((HidProtocol::QmkOpenRgb { proto_ver: ver }, leds, "QMK OpenRGB"));
            }
        }
    }

    // 2. Keychron Official Q/V/K Pro/Max/HE/Lemokey (VID 0x3434, 33B reports).
    if vid == 0x3434 {
        let mut kc = [0u8; 33];
        kc[1] = 0xA2; // KC_GET_SUPPORT_FEATURE
        if dev.write(&kc).is_ok() {
            let mut r = [0u8; 32];
            if let Ok(n) = dev.read_timeout(&mut r, 50) {
                if n >= 3 && r[0] == 0xA2 && (u16::from_le_bytes([r[1], r[2]]) & 0x0080) != 0 {
                    let mut leds = 84u32;
                    let mut cnt = [0u8; 33];
                    cnt[1] = 0xA8;
                    cnt[2] = 0x05;
                    if dev.write(&cnt).is_ok() {
                        let mut cr = [0u8; 32];
                        if let Ok(m) = dev.read_timeout(&mut cr, 50) {
                            if m >= 4 && (1..=200).contains(&cr[3]) {
                                leds = u32::from(cr[3]);
                            }
                        }
                    }
                    // Enable Keychron per-key solid effect + full brightness.
                    let mut m1 = [0u8; 33];
                    m1[1] = 0x07;
                    m1[2] = 0x03;
                    m1[3] = 0x02;
                    m1[4] = 23;
                    let _ = dev.write(&m1);
                    let _ = dev.read_timeout(&mut r, 20);
                    let mut m2 = [0u8; 33];
                    m2[1] = 0xA8;
                    m2[2] = 0x08;
                    let _ = dev.write(&m2);
                    let _ = dev.read_timeout(&mut r, 20);
                    let mut m3 = [0u8; 33];
                    m3[1] = 0x07;
                    m3[2] = 0x03;
                    m3[3] = 0x01;
                    m3[4] = 0xFF;
                    let _ = dev.write(&m3);
                    let _ = dev.read_timeout(&mut r, 20);
                    return Some((HidProtocol::QmkKeychron, leds, "Keychron"));
                }
            }
        }
    }

    // 3. QMK VialRGB (33B reports: VIA ver >= 9 + Vial ver >= 4 & vialrgb_flag == 1).
    let mut via = [0u8; 33];
    via[1] = 0x01;
    if dev.write(&via).is_ok() {
        let mut vr = [0u8; 32];
        if let Ok(n) = dev.read_timeout(&mut vr, 50) {
            if n >= 4 && vr[0] == 0x01 && u16::from_le_bytes([vr[2], vr[3]]) >= 9 {
                let mut vial = [0u8; 33];
                vial[1] = 0xFE;
                if dev.write(&vial).is_ok() {
                    let mut idr = [0u8; 32];
                    if let Ok(m) = dev.read_timeout(&mut idr, 50) {
                        let vial_ver = if m >= 4 {
                            u32::from_le_bytes([idr[0], idr[1], idr[2], idr[3]])
                        } else {
                            0
                        };
                        if m >= 13 && vial_ver >= 4 && (idr[12] & 1) == 1 {
                            let mut leds = 68u32;
                            let mut lc = [0u8; 33];
                            lc[1] = 0x08;
                            lc[2] = 0x43;
                            if dev.write(&lc).is_ok() {
                                let mut lcr = [0u8; 32];
                                if let Ok(k) = dev.read_timeout(&mut lcr, 50) {
                                    let c = u16::from_le_bytes([lcr[2], lcr[3]]) as u32;
                                    if k >= 4 && (1..=200).contains(&c) {
                                        leds = c;
                                    }
                                }
                            }
                            let mut init = [0u8; 33];
                            init[1] = 0x07;
                            init[2] = 0x41;
                            init[3] = 0x01;
                            init[5] = 0x7F;
                            init[7] = 0xFF;
                            init[8] = 0xFF;
                            let _ = dev.write(&init);
                            let _ = dev.read_timeout(&mut vr, 20);
                            return Some((HidProtocol::QmkVialRgb, leds, "QMK VialRGB"));
                        }
                    }
                }
            }
        }
    }
    None
}

fn init_device(dev: &HidDevice, pid: u16, proto: &mut HidProtocol) {
    match proto {
        HidProtocol::CorsairCommanderCore { pkt_len } => {
            let mut sw = vec![0u8; *pkt_len];
            sw[1] = 0x08;
            sw[2] = 0x01;
            sw[3] = 0x03;
            sw[5] = 0x02;
            let _ = dev.write(&sw);
            let mut r = vec![0u8; *pkt_len];
            let _ = dev.read_timeout(&mut r, 25);
        }
        HidProtocol::CorsairBragi { pkt_len, write_cmd, .. } => {
            let mut sw = vec![0u8; *pkt_len];
            sw[1] = *write_cmd;
            sw[2] = 0x01;
            sw[3] = 0x03;
            sw[5] = 0x02;
            let _ = dev.write(&sw);
            let mut r = vec![0u8; *pkt_len];
            let _ = dev.read_timeout(&mut r, 25);
        }
        HidProtocol::CorsairICueLink => {
            let _ = corsair_icue_link_cmd(dev, &[0x01, 0x03, 0x00, 0x02]);
        }
        HidProtocol::CorsairHydroPlatinum { seq } => {
            let _ = send_hydro_packet(dev, seq, 0b001, &HYDRO_MAGIC_1);
            let _ = send_hydro_packet(dev, seq, 0b010, &HYDRO_MAGIC_2);
            let _ = send_hydro_packet(dev, seq, 0b011, &HYDRO_MAGIC_3);
        }
        HidProtocol::CorsairNode { channels } => {
            for ch in 0..(*channels).clamp(1, 8) {
                let mut begin = [0u8; 65];
                begin[1] = 0x38;
                begin[2] = ch;
                begin[3] = 0x02;
                let _ = dev.write(&begin);
            }
        }
        HidProtocol::CorsairPeripheralV1 { mode } => {
            let mut sw = [0u8; 65];
            sw[1] = 0x07;
            sw[2] = 0x05;
            sw[3] = 0x02;
            sw[5] = match *mode {
                1 => 0x01, // Mice
                2 => 0x04, // MM800/ST100
                _ => 0x03, // Keyboards
            };
            let _ = dev.write(&sw);
            let mut spec = [0u8; 65];
            spec[1] = 0x07;
            spec[2] = 0x04;
            spec[3] = 0x02;
            let _ = dev.write(&spec);
        }
        HidProtocol::LianLi {
            channels,
            sl_inf,
            sl_v2,
            ..
        } => {
            let len = if *sl_v2 { 353 } else { 65 };
            for ch in 0..(*channels).clamp(1, 8) {
                let mut init = vec![0u8; len];
                init[0] = 0xE0;
                init[1] = 0x10;
                init[2] = 0x60;
                if *sl_inf {
                    init[3] = 1 + (ch / 2);
                    init[4] = 0x04;
                } else {
                    init[3] = (ch << 4) | 0x04;
                }
                let _ = dev.write(&init);
            }
        }
        HidProtocol::ThermaltakeRiing { .. } | HidProtocol::ThermaltakeRiingTrio { .. } => {
            let mut init = [0u8; 65];
            init[1] = 0xFE;
            init[2] = 0x33;
            let _ = dev.write(&init);
        }
        HidProtocol::ThermaltakeRiingQuad { .. } => {
            let mut init = [0u8; 193];
            init[1] = 0xFE;
            init[2] = 0x33;
            let _ = dev.write(&init);
        }
        HidProtocol::LogitechHidpp { targets } => {
            for t in targets.iter() {
                let mut pkt = [0u8; 20];
                pkt[0] = 0x11;
                pkt[1] = t.dev_idx;
                pkt[2] = t.feature_idx;
                if t.feature_id == 0x8071 {
                    pkt[3] = 0x5A;
                    pkt[4] = 0x01;
                    pkt[5] = 0x03;
                    pkt[6] = 0x05;
                } else {
                    pkt[3] = 0x8A;
                    pkt[4] = 0x01;
                    pkt[5] = 0x01;
                }
                let _ = dev.write(&pkt);
            }
        }
        HidProtocol::LogitechG203L => {
            let mut init = [0u8; 20];
            init[0] = 0x11;
            init[1] = 0xFF;
            init[2] = 0x0E;
            init[3] = 0x50;
            init[4] = 0x01;
            init[5] = 0x03;
            init[6] = 0x07;
            let _ = dev.write(&init);
        }
        HidProtocol::RazerExtended { tx_id, .. } | HidProtocol::RazerStandard { tx_id } => {
            if matches!(pid, 0x0F26 | 0x0F07 | 0x0068) {
                let mut pkt = [0u8; 91];
                pkt[2] = *tx_id;
                pkt[6] = 0x02;
                pkt[7] = 0x00;
                pkt[8] = 0x04; // Set Device Mode = Driver (0x03)
                pkt[9] = 0x03;
                pkt[89] = razer_crc(&pkt);
                let _ = dev.send_feature_report(&pkt);
            }
        }
        HidProtocol::CoolerMasterSmallArgb => {
            let mut p1 = [0u8; 65];
            p1[1] = 0x80;
            p1[2] = 0x01;
            p1[3] = 0x01;
            let _ = dev.write(&p1);
            let mut p2 = [0u8; 65];
            p2[1] = 0x80;
            p2[2] = 0x10;
            p2[3] = 0x01;
            let _ = dev.write(&p2);
        }
        HidProtocol::AmdWraithPrism => {
            let mut en = [0u8; 65];
            en[1] = 0x41;
            en[2] = 0x80;
            let _ = dev.write(&en);
            let mut map = [0u8; 65];
            map[1] = 0x51;
            map[2] = 0xA0;
            map[3] = 0x01;
            map[6] = 0x03;
            map[9] = 0x00;
            map[10] = 0x05;
            map[11] = 0x06;
            let _ = dev.write(&map);
        }
        HidProtocol::WootingDirect { .. } => {
            let init = [0x00u8, 0xD0, 0xDA, 33, 0, 0, 0, 0];
            let _ = dev.send_feature_report(&init);
        }
        HidProtocol::AsusRogAlly => {
            let mut p1 = [0u8; 64];
            p1[0] = 0x5D;
            p1[1] = 0xB9;
            let _ = dev.send_feature_report(&p1);
            let mut p2 = [0u8; 64];
            p2[0] = 0x5D;
            let msg = b"ASUS Tech.Inc.";
            p2[1..1 + msg.len()].copy_from_slice(msg);
            let _ = dev.send_feature_report(&p2);
        }
        HidProtocol::RoccatAimoMouse { .. } => {
            let init = [0x0Eu8, 0x06, 0x01, 0x01, 0x00, 0xFF];
            let _ = dev.send_feature_report(&init);
        }
        HidProtocol::RoccatElo => {
            for seq in [
                [0xFFu8, 0x01, 0, 0],
                [0xFF, 0x02, 0, 0],
                [0xFF, 0x03, 0, 1],
                [0xFF, 0x04, 0, 0],
                [0xFF, 0x01, 0, 0],
            ] {
                let mut pkt = [0u8; 16];
                pkt[..4].copy_from_slice(&seq);
                let _ = dev.write(&pkt);
            }
        }
        HidProtocol::LenovoPerKey => {
            let mut pkt = [0u8; 192];
            pkt[0] = 0x07;
            pkt[1] = 0xB2;
            let _ = dev.send_feature_report(&pkt);
        }
        HidProtocol::RedragonMouse => {
            let p1 = [0x02u8, 0xF3, 0x2C, 0x00, 0x01, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0];
            let p2 = [0x02u8, 0xF1, 0x02, 0x04, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0];
            let _ = dev.send_feature_report(&p1);
            let _ = dev.send_feature_report(&p2);
        }
        _ => {}
    }
}

/// Initialize Razer Chroma ARGB Controller (`0x1532:0x0F1F`) zone sizes on Interface 0.
fn init_razer_argb_zone_sizes(api: &HidApi) {
    for info in api.device_list() {
        if info.vendor_id() == 0x1532 && info.product_id() == 0x0F1F && info.interface_number() == 0 {
            if let Ok(dev) = info.open_device(api) {
                let mut pkt = [0u8; 91];
                pkt[2] = 0x3F;
                pkt[6] = 0x0D;
                pkt[7] = 0x0F;
                pkt[8] = 0x08; // SetAddressableZoneSizes
                for ch in 0..6 {
                    pkt[9 + ch * 2] = 0x1A + ch as u8;
                    pkt[10 + ch * 2] = 40;
                }
                pkt[89] = razer_crc(&pkt);
                let _ = dev.send_feature_report(&pkt);
            }
            break;
        }
    }
}

fn product_or(info: &DeviceInfo, fallback: &str) -> String {
    info.product_string()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(fallback)
        .to_string()
}

fn logitech_hidpp_collection_matches(up: u16, usage: u16) -> bool {
    match up {
        0xFF00 => usage == 0x0002 || usage == 0,
        0xFF43 => (usage & 0xFF) == 0x02 || usage == 0,
        _ => false,
    }
}

struct ResolvedSpec {
    name: String,
    vendor: String,
    kind: String,
    is_keyboard: bool,
    led_count: u32,
    proto: CatalogProto,
    param: u8,
    extra: u8,
    qmk_probe: bool,
}

fn resolve_device(info: &DeviceInfo) -> Option<ResolvedSpec> {
    let vid = info.vendor_id();
    let pid = info.product_id();
    let iface = info.interface_number();
    let up = info.usage_page();
    let usage = info.usage();

    // 1. Exact verified match from the 955+ compiled-in hardware catalog (with usage matching!).
    if let Some(spec) = catalog::lookup_matching(vid, pid, iface, up, usage) {
        if matches!(
            spec.proto,
            CatalogProto::AsusAuraNative | CatalogProto::RoyuanNative
        ) {
            return None; // Handled by Layer 1 dedicated drivers.
        }
        if matches!(spec.proto, CatalogProto::LogitechHidpp)
            && !logitech_hidpp_collection_matches(up, usage)
        {
            return None;
        }
        let name = product_or(info, spec.model);
        return Some(ResolvedSpec {
            name,
            vendor: spec.brand.to_string(),
            kind: spec.kind.to_string(),
            is_keyboard: spec.is_keyboard,
            led_count: u32::from(spec.leds),
            proto: spec.proto,
            param: spec.param,
            extra: spec.extra,
            qmk_probe: false,
        });
    }

    // 2. Dynamic universal fallback for any unlisted Logitech G HID++ 2.0 RGB device.
    if vid == 0x046D && logitech_hidpp_collection_matches(up, usage) {
        let name = product_or(info, "Logitech G Lightsync Device");
        let lower = name.to_ascii_lowercase();
        let is_kb = lower.contains("keyboard")
            || lower.contains("g915")
            || lower.contains("g815")
            || lower.contains("g515")
            || lower.contains("g512");
        let kind = if is_kb {
            "keyboard"
        } else if lower.contains("headset") || lower.contains("speaker") {
            "peripheral"
        } else {
            "mouse"
        };
        return Some(ResolvedSpec {
            name,
            vendor: "Logitech G".into(),
            kind: kind.into(),
            is_keyboard: is_kb,
            led_count: if is_kb { 85 } else { 4 },
            proto: CatalogProto::LogitechHidpp,
            param: 0,
            extra: 0,
            qmk_probe: false,
        });
    }

    // 3. Dynamic universal fallback for unlisted MSI Mystic Light boards (0x1462:0x7B00..0x7FFF).
    if vid == 0x1462 && (0x7B00..=0x7FFF).contains(&pid) && (up == 0x0001 || up >= 0xFF00) {
        return Some(ResolvedSpec {
            name: product_or(info, "MSI Mystic Light Motherboard"),
            vendor: "MSI".into(),
            kind: "motherboard".into(),
            is_keyboard: false,
            led_count: 32,
            proto: CatalogProto::MsiMysticLight,
            param: 0,
            extra: 0,
            qmk_probe: false,
        });
    }

    // 4. Universal QMK OpenRGB / Keychron Official / VialRGB Raw HID keyboards (0xFF60 / 0x0061).
    if up == 0xFF60 && usage == 0x0061 {
        return Some(ResolvedSpec {
            name: product_or(info, "QMK RGB Keyboard"),
            vendor: "QMK".into(),
            kind: "keyboard".into(),
            is_keyboard: true,
            led_count: 68,
            proto: CatalogProto::WootingDirect,
            param: 0,
            extra: 0,
            qmk_probe: true,
        });
    }

    None
}

/// Auto-discover all supported major-brand USB HID RGB controllers & peripherals.
/// Tracks opened interfaces by OS device path so users with multiple identical hubs
/// (e.g., 2x Lian Li / Corsair / Nollie) get all of them detected cleanly while
/// still respecting cross-layer claims from Layer 1 and Layer 2.
pub fn discover(api: &HidApi, claimed_vid_pid: &mut HashSet<(u16, u16)>) -> Vec<UniversalHidDevice> {
    let mut devices = Vec::new();
    let mut seen_paths: HashSet<String> = HashSet::new();
    let mut newly_claimed: HashSet<(u16, u16)> = HashSet::new();
    let mut razer_argb_inited = false;

    for info in api.device_list() {
        let vid = info.vendor_id();
        let pid = info.product_id();
        if claimed_vid_pid.contains(&(vid, pid)) {
            continue;
        }
        let path_key = info.path().to_string_lossy().into_owned();
        if seen_paths.contains(&path_key) {
            continue;
        }
        let Some(mut spec) = resolve_device(info) else {
            continue;
        };

        let lower = spec.name.to_ascii_lowercase();
        if (lower.contains("hyperpolling") || lower.contains("dongle"))
            && !lower.contains("dock")
            && !lower.contains("chroma")
            && !lower.contains("lightspeed")
            && vid != 0x3434
        {
            continue;
        }

        let Ok(dev) = info.open_device(api) else {
            continue;
        };

        let mut protocol = if spec.qmk_probe {
            let Some((qmk_proto, qmk_leds, qmk_vendor)) = probe_qmk_family(&dev, vid) else {
                continue;
            };
            spec.led_count = qmk_leds;
            spec.vendor = qmk_vendor.into();
            qmk_proto
        } else {
            match spec.proto {
                CatalogProto::AsusAuraNative | CatalogProto::RoyuanNative => continue,
                CatalogProto::MsiMysticLight => HidProtocol::MsiMysticLight {
                    variant: probe_msi_variant(&dev),
                },
                CatalogProto::GigabyteRgbFusion => HidProtocol::GigabyteRgbFusion { pid },
                CatalogProto::AsrockPolychrome => HidProtocol::AsrockPolychrome,
                CatalogProto::CorsairNode => HidProtocol::CorsairNode {
                    channels: spec.param.max(1),
                },
                CatalogProto::CorsairCommanderCore => HidProtocol::CorsairCommanderCore {
                    pkt_len: match spec.extra {
                        1 => 65,
                        2 => 385,
                        _ => 97,
                    },
                },
                CatalogProto::CorsairPeripheralV1 => HidProtocol::CorsairPeripheralV1 {
                    mode: spec.extra,
                },
                CatalogProto::CorsairBragi => {
                    let pkt_len = if (spec.extra & 1) != 0 { 1025 } else { 65 };
                    let planar = (spec.extra & 2) != 0;
                    let write_cmd = if (spec.extra & 4) != 0 {
                        0x80
                    } else if (spec.extra & 8) != 0 {
                        0x09
                    } else {
                        0x08
                    };
                    let light_ctrl = if (spec.extra & 4) != 0 { 0x01 } else { 0x22 };
                    HidProtocol::CorsairBragi {
                        pkt_len,
                        planar,
                        write_cmd,
                        light_ctrl,
                    }
                }
                CatalogProto::CorsairICueLink => HidProtocol::CorsairICueLink,
                CatalogProto::CorsairHydroPlatinum => HidProtocol::CorsairHydroPlatinum { seq: 0 },
                CatalogProto::LianLiUni => HidProtocol::LianLi {
                    channels: spec.param.max(4),
                    sl_inf: false,
                    sl_v2: false,
                    al_146: false,
                },
                CatalogProto::LianLiAl => HidProtocol::LianLi {
                    channels: spec.param.max(8),
                    sl_inf: false,
                    sl_v2: false,
                    al_146: true,
                },
                CatalogProto::LianLiSlInf => HidProtocol::LianLi {
                    channels: spec.param.max(8),
                    sl_inf: true,
                    sl_v2: false,
                    al_146: false,
                },
                CatalogProto::LianLiSlV2 => HidProtocol::LianLi {
                    channels: spec.param.max(4),
                    sl_inf: false,
                    sl_v2: true,
                    al_146: false,
                },
                CatalogProto::NzxtHue2 => HidProtocol::NzxtHue2 {
                    channels: spec.param.max(4),
                },
                CatalogProto::Nzxt2024Plus => HidProtocol::Nzxt2024Plus {
                    channels: spec.param.max(4),
                },
                CatalogProto::NzxtKrakenX2 => HidProtocol::NzxtKrakenX2,
                CatalogProto::NzxtLift => HidProtocol::NzxtLift,
                CatalogProto::RazerExtended => HidProtocol::RazerExtended {
                    tx_id: if spec.param == 0 { 0x1F } else { spec.param },
                    led_id: spec.extra & 0x7F,
                    report_id: if (spec.extra & 0x80) != 0 { 0x07 } else { 0x00 },
                    per_led: spec.kind == "mousemat" || spec.kind == "controller",
                },
                CatalogProto::RazerStandard => HidProtocol::RazerStandard {
                    tx_id: if spec.param == 0 { 0x3F } else { spec.param },
                },
                CatalogProto::RazerCustom => HidProtocol::RazerCustom {
                    tx_id: if spec.param == 0 { 0x3F } else { spec.param },
                },
                CatalogProto::RazerArgbController => {
                    if !razer_argb_inited {
                        init_razer_argb_zone_sizes(api);
                        razer_argb_inited = true;
                    }
                    HidProtocol::RazerArgbController
                }
                CatalogProto::LogitechHidpp => {
                    let targets = probe_logitech_rgb_features(&dev);
                    if targets.is_empty() {
                        continue;
                    }
                    HidProtocol::LogitechHidpp { targets }
                }
                CatalogProto::LogitechG203L => HidProtocol::LogitechG203L,
                CatalogProto::LogitechG213 => HidProtocol::LogitechG213,
                CatalogProto::SteelSeriesPrism => HidProtocol::SteelSeriesPrism,
                CatalogProto::SteelSeriesAerox => HidProtocol::SteelSeriesAerox,
                CatalogProto::SteelSeriesRival3 => HidProtocol::SteelSeriesRival3,
                CatalogProto::SteelSeriesRival300 => HidProtocol::SteelSeriesRival300,
                CatalogProto::SteelSeriesQck => HidProtocol::SteelSeriesQck,
                CatalogProto::ThermaltakeRiing => HidProtocol::ThermaltakeRiing {
                    ports: spec.param.max(5),
                },
                CatalogProto::ThermaltakeRiingQuad => HidProtocol::ThermaltakeRiingQuad {
                    ports: spec.param.max(5),
                },
                CatalogProto::ThermaltakeRiingTrio => HidProtocol::ThermaltakeRiingTrio {
                    ports: spec.param.max(5),
                },
                CatalogProto::CoolerMasterArgb => HidProtocol::CoolerMasterArgb,
                CatalogProto::CoolerMasterSmallArgb => HidProtocol::CoolerMasterSmallArgb,
                CatalogProto::AmdWraithPrism => HidProtocol::AmdWraithPrism,
                CatalogProto::NollieArgb => HidProtocol::NollieArgb {
                    channels: spec.param.max(1),
                },
                CatalogProto::NollieFs => HidProtocol::NollieFs {
                    channels: spec.param.max(1),
                },
                CatalogProto::SrgbmodsPico => HidProtocol::SrgbmodsPico {
                    channels: spec.param.max(2),
                },
                CatalogProto::SkydimoHid => HidProtocol::SkydimoHid,
                CatalogProto::EkLoopConnect => HidProtocol::EkLoopConnect,
                CatalogProto::HyperXDirect => HidProtocol::HyperXDirect,
                CatalogProto::HyperXMatrix => HidProtocol::HyperXMatrix {
                    pkts: spec.param.max(2),
                    init_count_zero: spec.extra != 0,
                },
                CatalogProto::HyperXMic => HidProtocol::HyperXMic,
                CatalogProto::WootingDirect => HidProtocol::WootingDirect {
                    version: spec.param.max(2),
                },
                CatalogProto::AsusRogKeyboard => HidProtocol::AsusRogKeyboard { mode: spec.param },
                CatalogProto::AsusRogMouse => HidProtocol::AsusRogMouse {
                    direct_leds: if (spec.param & 0x80) != 0 {
                        spec.param & 0x7F
                    } else {
                        0
                    },
                    bright_max: if spec.extra == 0 { 0x64 } else { spec.extra },
                    pnk_shift: spec.param == 1,
                },
                CatalogProto::AsusRogBalteus => HidProtocol::AsusRogBalteus,
                CatalogProto::AsusRogThrone => HidProtocol::AsusRogThrone,
                CatalogProto::AsusRogAlly => HidProtocol::AsusRogAlly,
                CatalogProto::SonyDualSense => HidProtocol::SonyDualSense {
                    bluetooth: info.interface_number() == -1,
                },
                CatalogProto::SonyDualShock4 => HidProtocol::SonyDualShock4 {
                    bluetooth: info.interface_number() == -1,
                },
                CatalogProto::EvisionKeyboard => HidProtocol::EvisionKeyboard {
                    cherry: spec.param != 0,
                },
                CatalogProto::RoccatAimoMouse => HidProtocol::RoccatAimoMouse {
                    variant: spec.param,
                },
                CatalogProto::RoccatSenseMat => HidProtocol::RoccatSenseMat,
                CatalogProto::RoccatElo => HidProtocol::RoccatElo,
                CatalogProto::DrgbV4 => HidProtocol::DrgbV4 {
                    channels: spec.param.max(4),
                },
                CatalogProto::DrgbV3 => HidProtocol::DrgbV3 {
                    channels: spec.param.max(8),
                },
                CatalogProto::DrgbV2 => HidProtocol::DrgbV2 {
                    channels: spec.param.max(8),
                },
                CatalogProto::Lenovo4Zone => HidProtocol::Lenovo4Zone,
                CatalogProto::LenovoPerKey => HidProtocol::LenovoPerKey,
                CatalogProto::RedragonMouse => HidProtocol::RedragonMouse,
                CatalogProto::EvgaKeyboard => HidProtocol::EvgaKeyboard,
                CatalogProto::EvgaMouse => HidProtocol::EvgaMouse { mode: spec.param },
                CatalogProto::GloriousWireless => HidProtocol::GloriousWireless,
                CatalogProto::HpOmen30L => HidProtocol::HpOmen30L,
                CatalogProto::AorusHoltek => HidProtocol::AorusHoltek {
                    variant: spec.param,
                },
                CatalogProto::ThingmBlink1 => HidProtocol::ThingmBlink1,
            }
        };

        init_device(&dev, pid, &mut protocol);
        seen_paths.insert(path_key);
        newly_claimed.insert((vid, pid));

        devices.push(UniversalHidDevice {
            id: format!("hid:{vid:04x}:{pid:04x}:{}", devices.len()),
            name: spec.name,
            vendor: spec.vendor.clone(),
            kind: spec.kind,
            is_keyboard: spec.is_keyboard,
            vid,
            pid,
            led_count: spec.led_count,
            detail: format!("USB HID {vid:04X}:{pid:04X} · {}", spec.vendor),
            connected: true,
            device: dev,
            protocol,
            last_sent: None,
            consecutive_errors: 0,
        });
    }

    claimed_vid_pid.extend(newly_claimed);
    devices
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matrix_6x22_only_selects_verified_catalog_entries() {
        let enabled: Vec<_> = catalog::HARDWARE_CATALOG
            .iter()
            .filter_map(|d| keyboard_6x22_tx(d.vid, d.pid).map(|tx| {
                (d.vid, d.pid, d.iface, d.usage_page, d.usage, d.leds, tx)
            }))
            .collect();
        assert_eq!(enabled, [(0x1532, 0x021E, 2, 1, 2, 132, 0x3F)]);
    }

    #[test]
    fn matrix_6x22_reports_preserve_every_cell_and_apply_last() {
        let colors: Vec<[u8; 3]> = (0..132)
            .map(|i| [i as u8, 255 - i as u8, (i / 22) as u8])
            .collect();
        let reports = extended_6x22_reports(0x3F, &colors).unwrap();
        assert!(extended_6x22_reports(0x3F, &colors[..131]).is_none());
        assert!(extended_6x22_reports(0x3F, &[[0; 3]; 133]).is_none());
        let alternate = extended_6x22_reports(0x1F, &colors).unwrap();
        for (original, other) in reports.iter().zip(alternate) {
            let mut expected = *original;
            expected[2] = 0x1F;
            assert_eq!(other, expected);
        }
        assert_eq!(reports[6][89], 0x09);
        for (row, p) in reports[..6].iter().enumerate() {
            assert_eq!(
                (p[2], p[6], p[7], p[8], p[11], p[12], p[13]),
                (0x3F, 0x47, 0x0F, 3, row as u8, 0, 21)
            );
            for col in 0..22 {
                assert_eq!(p[14 + col * 3..17 + col * 3], colors[row * 22 + col]);
            }
            // Complementary R/G and an even column count cancel the RGB payload.
            assert_eq!(p[89], [0x5E, 0x5F, 0x5C, 0x5D, 0x5A, 0x5B][row]);
        }
        assert_eq!(
            (reports[6][7], reports[6][8], reports[6][11]),
            (0x0F, 0x02, 0x08)
        );
    }

    #[test]
    fn razer_control_collections_reject_sibling_interfaces_and_pages() {
        for (pid, iface, page, usage) in [
            (0x021E, 2, 0x0001, 0x0002), // Ornata Chroma
            (0x0099, 3, 0x000C, 0x0001), // Basilisk V3
            (0x0287, 3, 0x000C, 0x0001), // BlackWidow V4 (FW >= 1.5)
            (0x0287, 3, 0x0001, 0x0000), // BlackWidow V4 (FW < 1.5)
            (0x026C, 3, 0x000C, 0x0001), // Huntsman V2
        ] {
            assert!(
                catalog::lookup_matching(0x1532, pid, iface, page, usage).is_some(),
                "expected Razer 1532:{pid:04X} to match ({iface}, {page:04X}, {usage:04X})"
            );
            assert!(catalog::lookup_matching(0x1532, pid, 0, 0xFF00, 0x0001).is_none());
        }
    }

    #[test]
    fn razer_static_and_frame_packets_have_valid_xor_crc() {
        let s = build_razer_extended_static_with_led(0x1F, 0x05, 0x00, [0x10, 0x80, 0xFF]);
        assert_eq!(s[2], 0x1F);
        assert_eq!(s[7], 0x0F);
        assert_eq!(s[8], 0x02);
        assert_eq!(s[10], 0x05);
        assert_eq!(&s[15..18], &[0x10, 0x80, 0xFF]);
        assert_eq!(s[89], razer_crc(&s));

        let f = build_razer_extended_frame(0x3F, 0, 1, &[255, 0, 0, 0, 255, 0]);
        assert_eq!(f[7], 0x0F);
        assert_eq!(f[8], 0x03);
        assert_eq!(f[89], razer_crc(&f));
    }

    #[test]
    fn sony_dualsense_bt_crc32_and_usb_packet_match_spec() {
        let usb = build_dualsense_usb_packet([0x12, 0x34, 0x56]);
        assert_eq!(usb[0], 0x02);
        assert_eq!(&usb[45..48], &[0x12, 0x34, 0x56]);

        let bt = build_dualsense_bt_packet([0xFF, 0x80, 0x00]);
        assert_eq!(bt[0], 0x31);
        assert_eq!(&bt[46..49], &[0xFF, 0x80, 0x00]);
        let expected = crc32_ieee(0xA2, &bt[..74]).to_le_bytes();
        assert_eq!(&bt[74..78], &expected);
    }

    #[test]
    fn evision_and_cherry_packets_have_exact_16bit_checksum() {
        for cherry in [false, true] {
            let p = build_evision_static_packet(cherry, [0xAA, 0xBB, 0xCC]);
            assert_eq!(p[0], 0x04);
            let sum: u16 = p[3..64].iter().map(|&v| u16::from(v)).sum();
            assert_eq!(u16::from_le_bytes([p[1], p[2]]), sum);
        }
    }

    #[test]
    fn average_rgb_and_hsv_handle_edge_cases() {
        assert_eq!(average_rgb(&[]), [0, 0, 0]);
        assert_eq!(average_rgb(&[[100, 200, 50], [200, 100, 150]]), [150, 150, 100]);
        assert_eq!(rgb_to_hsv(255, 0, 0), (0, 255, 255));
        assert_eq!(rgb_to_hsv(0, 0, 0), (0, 0, 0));
    }
}
