//! Universal USB HID LampArray driver (HID Usage Page 0x0059, Usage 0x0001).
//!
//! Supports Windows Dynamic Lighting and any standards-compliant HID LampArray
//! peripheral (keyboards, mice, ARGB controllers, light strips, and motherboards)
//! using standard HID Feature reports without vendor-specific protocols.
//!
//! Key Windows fixes:
//! - Reads LampArrayAttributes into a 256-byte buffer (Windows `IOCTL_HID_GET_FEATURE`
//!   fails when the caller's buffer is shorter than `FeatureReportByteLength`, which is
//!   >= 51 bytes on any device supporting `LampMultiUpdate`).
//! - Parses `hidapi::HidDevice::get_report_descriptor` to discover the device's actual
//!   Report IDs for Attributes (`0x02`), MultiUpdate (`0x50`), RangeUpdate (`0x60`), and
//!   AutonomousControl (`0x70`) instead of assuming hardcoded `1/4/5/6`.
//! - Never claims `(vid, pid)` when attributes read fails or `lamp_count == 0`, so
//!   vendor drivers in Layer 3 can still take over.

use hidapi::{HidApi, HidDevice};
use std::collections::HashSet;

pub const USAGE_PAGE_LIGHTING: u16 = 0x0059;
pub const USAGE_LAMP_ARRAY: u16 = 0x0001;

const USAGE_ATTRIBUTES_REPORT: u16 = 0x0002;
const USAGE_MULTI_UPDATE_REPORT: u16 = 0x0050;
const USAGE_RANGE_UPDATE_REPORT: u16 = 0x0060;
const USAGE_AUTONOMOUS_REPORT: u16 = 0x0070;

const DEFAULT_REPORT_ATTRIBUTES: u8 = 0x01;
const DEFAULT_REPORT_MULTI_UPDATE: u8 = 0x04;
const DEFAULT_REPORT_RANGE_UPDATE: u8 = 0x05;
const DEFAULT_REPORT_AUTONOMOUS_MODE: u8 = 0x06;

const MULTI_UPDATE_MAX_LAMPS: usize = 8;
const MAX_LAMP_COUNT: usize = 1024;
const ERROR_LIMIT: u32 = 12;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LampReportIds {
    pub attributes: u8,
    pub multi_update: u8,
    pub range_update: Option<u8>,
    pub autonomous: u8,
}

impl Default for LampReportIds {
    fn default() -> Self {
        Self {
            attributes: DEFAULT_REPORT_ATTRIBUTES,
            multi_update: DEFAULT_REPORT_MULTI_UPDATE,
            range_update: Some(DEFAULT_REPORT_RANGE_UPDATE),
            autonomous: DEFAULT_REPORT_AUTONOMOUS_MODE,
        }
    }
}

/// Parse a HID Report Descriptor (Usage Page 0x0059) to extract the exact
/// Report IDs assigned to each LampArray report usage. Falls back to standard
/// default IDs (`0x01 / 0x04 / 0x05 / 0x06`) if any entry is absent.
pub fn parse_lamp_report_ids(desc: &[u8]) -> LampReportIds {
    let mut ids = LampReportIds::default();
    let mut found_any = false;
    let mut range_seen = false;
    let mut usage_page: u16 = 0;
    let mut last_usage: u16 = 0;
    let mut i = 0usize;

    while i < desc.len() {
        let prefix = desc[i];
        i += 1;
        if prefix == 0xFE {
            // Long item: [0xFE, data_size, tag, data...]
            if i >= desc.len() {
                break;
            }
            let sz = desc[i] as usize;
            i = i.saturating_add(2 + sz);
            continue;
        }
        let size_code = prefix & 0x03;
        let data_len = if size_code == 3 { 4 } else { size_code as usize };
        if i + data_len > desc.len() {
            break;
        }
        let item_type = (prefix >> 2) & 0x03; // 0=Main, 1=Global, 2=Local
        let tag = (prefix >> 4) & 0x0F;
        let val: u32 = match data_len {
            0 => 0,
            1 => u32::from(desc[i]),
            2 => u32::from(u16::from_le_bytes([desc[i], desc[i + 1]])),
            4 => u32::from_le_bytes([desc[i], desc[i + 1], desc[i + 2], desc[i + 3]]),
            _ => 0,
        };
        i += data_len;

        match (item_type, tag) {
            (1, 0x0) => {
                // Global: Usage Page
                usage_page = (val & 0xFFFF) as u16;
            }
            (2, 0x0) => {
                // Local: Usage (may include 16-bit extended usage page in upper 16 bits)
                if data_len == 4 {
                    usage_page = ((val >> 16) & 0xFFFF) as u16;
                }
                last_usage = (val & 0xFFFF) as u16;
            }
            (1, 0x8) => {
                // Global: Report ID — associate with the most recent 0x0059 collection usage.
                let rid = (val & 0xFF) as u8;
                if usage_page == USAGE_PAGE_LIGHTING && rid != 0 {
                    match last_usage {
                        USAGE_ATTRIBUTES_REPORT => {
                            ids.attributes = rid;
                            found_any = true;
                        }
                        USAGE_MULTI_UPDATE_REPORT => {
                            ids.multi_update = rid;
                            found_any = true;
                        }
                        USAGE_RANGE_UPDATE_REPORT => {
                            ids.range_update = Some(rid);
                            range_seen = true;
                            found_any = true;
                        }
                        USAGE_AUTONOMOUS_REPORT => {
                            ids.autonomous = rid;
                            found_any = true;
                        }
                        _ => {}
                    }
                }
            }
            _ => {}
        }
    }

    if found_any && !range_seen {
        ids.range_update = None;
    }
    ids
}

#[derive(Clone, Copy, Debug)]
struct LampArrayAttributes {
    lamp_count: usize,
    lamp_kind: u32,
}

pub struct LampArrayDevice {
    pub id: String,
    pub name: String,
    pub vendor: String,
    #[allow(dead_code)]
    pub vid: u16,
    #[allow(dead_code)]
    pub pid: u16,
    pub kind: String,
    pub is_keyboard: bool,
    pub led_count: u32,
    pub detail: String,
    pub connected: bool,
    device: HidDevice,
    report_ids: LampReportIds,
    range_supported: bool,
    last_sent: Option<[u8; 3]>,
    /// Set by `send_blackout`; keeps the device dark on drop instead of handing it back
    /// to the firmware's default lighting effect.
    blacked_out: bool,
    consecutive_errors: u32,
}

impl LampArrayDevice {
    fn read_report_ids(dev: &HidDevice) -> LampReportIds {
        let mut desc = [0u8; 4096];
        match dev.get_report_descriptor(&mut desc) {
            Ok(n) if n > 0 => parse_lamp_report_ids(&desc[..n]),
            _ => LampReportIds::default(),
        }
    }

    fn read_attributes(dev: &HidDevice, report_id: u8) -> Option<LampArrayAttributes> {
        // Windows `IOCTL_HID_GET_FEATURE` requires buffer >= FeatureReportByteLength (>= 51 B).
        let mut buf = [0u8; 256];
        buf[0] = report_id;
        let n = dev.get_feature_report(&mut buf).ok()?;
        if n < 3 {
            return None;
        }
        let lamp_count = u16::from_le_bytes([buf[1], buf[2]]) as usize;
        if lamp_count == 0 {
            return None;
        }
        let lamp_kind = if n >= 19 {
            u32::from_le_bytes([buf[15], buf[16], buf[17], buf[18]])
        } else {
            0
        };
        Some(LampArrayAttributes {
            lamp_count: lamp_count.min(MAX_LAMP_COUNT),
            lamp_kind,
        })
    }

    fn set_autonomous(&self, autonomous: bool) -> bool {
        let report = [self.report_ids.autonomous, u8::from(autonomous)];
        self.device.send_feature_report(&report).is_ok()
    }

    /// Stream per-LED colors to this LampArray device.
    /// Uses LampRangeUpdate for solid/single-color frames (1 packet) when supported,
    /// falling back automatically to LampMultiUpdate chunks (8 lamps/report).
    pub fn send_colors(&mut self, colors: &[[u8; 3]]) -> bool {
        if !self.connected || colors.is_empty() {
            return false;
        }
        self.blacked_out = false;
        let n = (self.led_count as usize).clamp(1, MAX_LAMP_COUNT);

        // Fast path: if all LEDs share the same RGB (or single-LED device), try LampRangeUpdate.
        let first = colors[0];
        let uniform = n == 1 || colors.iter().all(|&c| c == first);
        if uniform {
            if self.last_sent == Some(first) {
                return true;
            }
            if self.range_supported {
                if let Some(range_id) = self.report_ids.range_update {
                    if self.send_range(range_id, 0, (n - 1) as u16, first) {
                        self.last_sent = Some(first);
                        self.consecutive_errors = 0;
                        return true;
                    }
                    // Some LampArray firmwares only implement LampMultiUpdate; disable range path.
                    self.range_supported = false;
                }
            }
            let ok = self.send_multi_uniform(n, first);
            if ok {
                self.last_sent = Some(first);
                self.consecutive_errors = 0;
            } else {
                self.record_error();
            }
            return ok;
        }

        self.last_sent = None;
        let ok = self.send_multi_colors(n, colors);
        if ok {
            self.consecutive_errors = 0;
        } else {
            self.record_error();
        }
        ok
    }

    fn send_multi_uniform(&self, n: usize, rgb: [u8; 3]) -> bool {
        let single = [rgb];
        self.send_multi_colors(n, &single)
    }

    fn send_multi_colors(&self, n: usize, colors: &[[u8; 3]]) -> bool {
        let mut start = 0usize;
        while start < n {
            let chunk = (n - start).min(MULTI_UPDATE_MAX_LAMPS);
            let is_last = start + chunk >= n;
            let mut pkt = [0u8; 51];
            pkt[0] = self.report_ids.multi_update;
            pkt[1] = chunk as u8;
            pkt[2] = if is_last { 0x01 } else { 0x00 }; // UpdateComplete flag
            for i in 0..chunk {
                let lamp_id = (start + i) as u16;
                let id_off = 3 + i * 2;
                pkt[id_off] = (lamp_id & 0xFF) as u8;
                pkt[id_off + 1] = (lamp_id >> 8) as u8;

                let src_idx = ((start + i) * colors.len()) / n;
                let [r, g, b] = colors[src_idx.min(colors.len() - 1)];
                let col_off = 19 + i * 4;
                pkt[col_off] = r;
                pkt[col_off + 1] = g;
                pkt[col_off + 2] = b;
                pkt[col_off + 3] = 0xFF; // Intensity
            }
            if self.device.send_feature_report(&pkt).is_err() {
                return false;
            }
            start += chunk;
        }
        true
    }

    fn send_range(&self, report_id: u8, start_id: u16, end_id: u16, rgb: [u8; 3]) -> bool {
        let mut pkt = [0u8; 10];
        pkt[0] = report_id;
        pkt[1] = 0x01; // UpdateComplete
        pkt[2] = (start_id & 0xFF) as u8;
        pkt[3] = (start_id >> 8) as u8;
        pkt[4] = (end_id & 0xFF) as u8;
        pkt[5] = (end_id >> 8) as u8;
        pkt[6] = rgb[0];
        pkt[7] = rgb[1];
        pkt[8] = rgb[2];
        pkt[9] = 0xFF; // Intensity
        self.device.send_feature_report(&pkt).is_ok()
    }

    pub fn send_blackout(&mut self) {
        if self.connected {
            let n = (self.led_count as usize).clamp(1, MAX_LAMP_COUNT);
            let sent = if let Some(range_id) = self.report_ids.range_update.filter(|_| self.range_supported) {
                self.send_range(range_id, 0, (n - 1) as u16, [0, 0, 0])
            } else {
                false
            };
            if !sent {
                let _ = self.send_multi_uniform(n, [0, 0, 0]);
            }
            self.last_sent = Some([0, 0, 0]);
            self.blacked_out = true;
        }
    }

    fn record_error(&mut self) {
        self.consecutive_errors = self.consecutive_errors.saturating_add(1);
        if self.consecutive_errors >= ERROR_LIMIT {
            self.connected = false;
        }
    }
}

impl Drop for LampArrayDevice {
    fn drop(&mut self) {
        // After a blackout (quit) stay in host-controlled mode so the LEDs remain off;
        // autonomous mode would make the firmware restore its own lighting effect.
        if self.connected && !self.blacked_out {
            let _ = self.set_autonomous(true);
        }
    }
}

fn kind_from_lamp_array(lamp_kind: u32, raw_name: &str) -> (&'static str, bool) {
    match lamp_kind {
        1 => ("keyboard", true),
        2 => ("mouse", false),
        3 => ("gamepad", false),
        7 => ("controller", false),
        11 => ("headset", false),
        12 | 13 => ("peripheral", false),
        _ => {
            let lower = raw_name.to_ascii_lowercase();
            let is_keyboard = lower.contains("keyboard")
                || lower.contains("keychron")
                || lower.contains("wooting")
                || lower.contains("huntsman")
                || lower.contains("blackwidow")
                || lower.contains("apex")
                || lower.contains("k70")
                || lower.contains("k100")
                || lower.contains("g915")
                || lower.contains("g815");
            if is_keyboard {
                ("keyboard", true)
            } else if lower.contains("mouse")
                || lower.contains("viper")
                || lower.contains("deathadder")
                || lower.contains("basilisk")
                || lower.contains("g502")
                || lower.contains("aerox")
                || lower.contains("rival")
            {
                ("mouse", false)
            } else if lower.contains("headset") || lower.contains("kraken") || lower.contains("g733") {
                ("headset", false)
            } else {
                ("controller", false)
            }
        }
    }
}

/// Unlock the ASUS ROG Omni Receiver (0x0B05:0x1ACE) so its paired mice/keyboards
/// expose standard HID LampArray (`0x0059:0x0001`). Safe no-op if not attached.
pub fn unlock_asus_omni_receiver(api: &HidApi) {
    for info in api.device_list() {
        if info.vendor_id() == 0x0B05
            && info.product_id() == 0x1ACE
            && info.interface_number() == 2
            && info.usage_page() == 0xFF00
        {
            if let Ok(dev) = info.open_device(api) {
                let mut pkt = [0u8; 64];
                pkt[0] = 0x02;
                pkt[1] = 0x73;
                pkt[5] = 0x01;
                let _ = dev.write(&pkt);
            }
        }
    }
}

/// Discover all USB HID LampArray (Usage Page 0x0059, Usage 0x0001) devices
/// not already claimed by Layer 1. Supports multiple identical devices via per-path
/// tracking, and only adds `(vid, pid)` to `claimed_vid_pid` after confirming a valid
/// attributes response so failed/Windows-locked LampArray interfaces never block Layer 3.
pub fn discover(api: &HidApi, claimed_vid_pid: &mut HashSet<(u16, u16)>) -> Vec<LampArrayDevice> {
    unlock_asus_omni_receiver(api);

    let mut found = Vec::new();
    let mut seen_paths: HashSet<String> = HashSet::new();
    let mut newly_claimed: HashSet<(u16, u16)> = HashSet::new();

    for info in api.device_list() {
        if info.usage_page() != USAGE_PAGE_LIGHTING || info.usage() != USAGE_LAMP_ARRAY {
            continue;
        }
        let vid = info.vendor_id();
        let pid = info.product_id();
        if claimed_vid_pid.contains(&(vid, pid)) {
            continue;
        }
        let path_key = info.path().to_string_lossy().into_owned();
        if !seen_paths.insert(path_key) {
            continue;
        }

        let Ok(dev) = info.open_device(api) else {
            continue;
        };

        let report_ids = LampArrayDevice::read_report_ids(&dev);
        let Some(attrs) = LampArrayDevice::read_attributes(&dev, report_ids.attributes) else {
            // Device failed attributes read or reports 0 lamps (e.g., locked by Windows Dynamic
            // Lighting) — leave VID:PID unclaimed so Layer 3 native drivers can try it.
            continue;
        };

        let raw_name = info
            .product_string()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("HID LampArray Device")
            .to_string();
        let vendor = info
            .manufacturer_string()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("HID LampArray")
            .to_string();

        let (kind_str, is_keyboard) = kind_from_lamp_array(attrs.lamp_kind, &raw_name);
        let range_supported = report_ids.range_update.is_some();

        let dev_obj = LampArrayDevice {
            id: format!("lamparray:{vid:04x}:{pid:04x}:{}", found.len()),
            name: raw_name,
            vendor,
            vid,
            pid,
            kind: kind_str.to_string(),
            is_keyboard,
            led_count: attrs.lamp_count as u32,
            detail: format!("HID LampArray {vid:04X}:{pid:04X} · {} LEDs", attrs.lamp_count),
            connected: true,
            device: dev,
            report_ids,
            range_supported,
            last_sent: None,
            blacked_out: false,
            consecutive_errors: 0,
        };
        let _ = dev_obj.set_autonomous(false);
        newly_claimed.insert((vid, pid));
        found.push(dev_obj);
    }

    claimed_vid_pid.extend(newly_claimed);
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_non_default_lamp_array_report_ids_from_hid_descriptor() {
        // Synthetic HID descriptor on Usage Page 0x0059 with shifted Report IDs 0x51..0x54
        // and no LampRangeUpdate report (0x60 omitted).
        let desc: &[u8] = &[
            0x05, 0x59, // Usage Page (Lighting & Illumination)
            0x09, 0x01, // Usage (LampArray)
            0xA1, 0x01, // Collection (Application)
            0x09, 0x02, // Usage (LampArrayAttributesReport)
            0xA1, 0x02, // Collection (Logical)
            0x85, 0x51, // Report ID 0x51
            0xC0, // End Collection
            0x09, 0x50, // Usage (LampMultiUpdateReport)
            0xA1, 0x02,
            0x85, 0x52, // Report ID 0x52
            0xC0,
            0x09, 0x70, // Usage (LampArrayControlReport)
            0xA1, 0x02,
            0x85, 0x54, // Report ID 0x54
            0xC0,
            0xC0,
        ];
        let ids = parse_lamp_report_ids(desc);
        assert_eq!(ids.attributes, 0x51);
        assert_eq!(ids.multi_update, 0x52);
        assert_eq!(ids.range_update, None);
        assert_eq!(ids.autonomous, 0x54);
    }

    #[test]
    fn empty_descriptor_falls_back_to_standard_report_ids() {
        let ids = parse_lamp_report_ids(&[]);
        assert_eq!(ids, LampReportIds::default());
    }
}
