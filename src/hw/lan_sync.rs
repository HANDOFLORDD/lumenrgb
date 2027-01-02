//! Opt-in zero-bloat local LAN RGB sync (`%APPDATA%\LumenRGB\lan_devices.json`).
//!
//! Strictly OFF by default: opens ZERO sockets and creates ZERO background threads
//! unless the user explicitly configures at least one enabled LAN device.
//! Uses a single ephemeral outbound `UdpSocket::bind("0.0.0.0:0")` (no inbound
//! bind, zero Windows Firewall popups, zero external crates).
//!
//! Supported local LAN protocols:
//! - **WLED / DDP (`ddp`)** — UDP port `4048` (10-byte BE header + up to 480 LEDs/pkt)
//! - **Govee LAN (`govee`)** — UDP port `4003` (universal single-color `colorwc` JSON)
//! - **Govee Razer RGBIC (`govee_razer`)** — UDP port `4003` (per-segment base64 `0xB0` + XOR)
//! - **Philips WiZ (`wiz`)** — UDP port `38899` (`setPilot` JSON with `"state":false` black quirk)

use serde::Deserialize;
use std::net::{IpAddr, SocketAddr, UdpSocket};
use std::path::PathBuf;
use std::time::{Duration, Instant};

use crate::state::config_dir;

const MAX_LAN_DEVICES: usize = 32;
const DDP_MAX_LEDS_PER_PKT: usize = 480;
const DDP_KEEPALIVE: Duration = Duration::from_millis(1000);
const GOVEE_KEEPALIVE: Duration = Duration::from_secs(25);
const SLOW_UDP_MIN_INTERVAL: Duration = Duration::from_millis(100);
const FAST_UDP_MIN_INTERVAL: Duration = Duration::from_millis(33);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LanProto {
    Ddp,
    Govee,
    GoveeRazer,
    Wiz,
}

impl LanProto {
    fn default_port(self) -> u16 {
        match self {
            Self::Ddp => 4048,
            Self::Govee | Self::GoveeRazer => 4003,
            Self::Wiz => 38899,
        }
    }

    fn vendor_name(self) -> &'static str {
        match self {
            Self::Ddp => "WLED / DDP",
            Self::Govee | Self::GoveeRazer => "Govee LAN",
            Self::Wiz => "Philips WiZ",
        }
    }
}

#[derive(Clone, Debug, Deserialize)]
pub struct LanDeviceConfig {
    pub name: String,
    pub protocol: LanProto,
    pub ip: String,
    #[serde(default)]
    pub port: Option<u16>,
    #[serde(default = "default_leds")]
    pub led_count: u32,
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default)]
    pub gradient: bool,
}

fn default_leds() -> u32 {
    30
}

fn default_true() -> bool {
    true
}

pub struct LanDevice {
    pub id: String,
    pub name: String,
    pub vendor: String,
    pub kind: String,
    pub led_count: u32,
    pub detail: String,
    pub connected: bool,
    proto: LanProto,
    addr: SocketAddr,
    gradient: bool,
    ddp_seq: u8,
    last_sent_rgb: Option<[u8; 3]>,
    last_tx: Option<Instant>,
}

pub struct LanSyncManager {
    socket: Option<UdpSocket>,
    pub devices: Vec<LanDevice>,
}

pub fn lan_config_path() -> PathBuf {
    config_dir().join("lan_devices.json")
}

impl LanSyncManager {
    /// Load `%APPDATA%\LumenRGB\lan_devices.json` if present. Opens ZERO sockets
    /// when the file does not exist or contains no enabled private-LAN entries.
    pub fn open() -> Self {
        let path = lan_config_path();
        let Ok(text) = std::fs::read_to_string(&path) else {
            return Self {
                socket: None,
                devices: Vec::new(),
            };
        };
        let Ok(configs) = serde_json::from_str::<Vec<LanDeviceConfig>>(&text) else {
            return Self {
                socket: None,
                devices: Vec::new(),
            };
        };

        let mut devices = Vec::new();
        for (idx, cfg) in configs.into_iter().take(MAX_LAN_DEVICES).enumerate() {
            if !cfg.enabled {
                continue;
            }
            let Ok(ip) = cfg.ip.trim().parse::<IpAddr>() else {
                continue;
            };
            // Strictly restrict LAN sync to private/loopback/link-local addresses.
            if !is_local_lan_ip(ip) {
                continue;
            }
            let port = cfg.port.unwrap_or_else(|| cfg.protocol.default_port());
            let addr = SocketAddr::new(ip, port);
            let led_count = match cfg.protocol {
                LanProto::Ddp => cfg.led_count.clamp(1, 2048),
                LanProto::GoveeRazer => cfg.led_count.clamp(1, 255),
                LanProto::Govee | LanProto::Wiz => 1,
            };
            let clean_name = if cfg.name.trim().is_empty() {
                format!("{} ({ip})", cfg.protocol.vendor_name())
            } else {
                cfg.name.trim().to_string()
            };
            devices.push(LanDevice {
                id: format!("lan:{}:{idx}", ip),
                name: clean_name,
                vendor: cfg.protocol.vendor_name().into(),
                kind: "strip".into(),
                led_count,
                detail: format!("{} · {}:{} · {} LEDs", cfg.protocol.vendor_name(), ip, port, led_count),
                connected: true,
                proto: cfg.protocol,
                addr,
                gradient: cfg.gradient,
                ddp_seq: 1,
                last_sent_rgb: None,
                last_tx: None,
            });
        }

        if devices.is_empty() {
            return Self {
                socket: None,
                devices,
            };
        }

        let Ok(sock) = UdpSocket::bind("0.0.0.0:0") else {
            return Self {
                socket: None,
                devices: Vec::new(),
            };
        };
        let _ = sock.set_nonblocking(true);

        // Initialize Govee Razer mode once on startup.
        for d in &devices {
            if d.proto == LanProto::GoveeRazer {
                let _ = sock.send_to(GOVEE_RAZER_ENABLE_JSON.as_bytes(), d.addr);
            }
        }

        Self {
            socket: Some(sock),
            devices,
        }
    }

    pub fn send_device_colors(&mut self, index: usize, colors: &[[u8; 3]]) -> bool {
        let Some(sock) = self.socket.as_ref() else {
            return false;
        };
        let Some(dev) = self.devices.get_mut(index) else {
            return false;
        };
        if !dev.connected || colors.is_empty() {
            return false;
        }
        let now = Instant::now();
        let avg = avg_rgb(colors);

        match dev.proto {
            LanProto::Ddp => {
                let keepalive = dev.last_tx.is_none_or(|t| now.duration_since(t) >= DDP_KEEPALIVE);
                let uniform = colors.iter().all(|&c| c == avg);
                if uniform && dev.last_sent_rgb == Some(avg) && !keepalive {
                    return true;
                }
                let ok = send_ddp_frame(sock, dev.addr, dev.led_count as usize, colors, &mut dev.ddp_seq);
                if ok {
                    dev.last_sent_rgb = if uniform { Some(avg) } else { None };
                    dev.last_tx = Some(now);
                }
                ok
            }
            LanProto::Govee => {
                let keepalive = dev.last_tx.is_none_or(|t| now.duration_since(t) >= GOVEE_KEEPALIVE);
                if dev.last_sent_rgb == Some(avg) && !keepalive {
                    return true;
                }
                if dev.last_tx.is_some_and(|t| now.duration_since(t) < SLOW_UDP_MIN_INTERVAL) {
                    return true;
                }
                let pkt = build_govee_colorwc_json(avg);
                let ok = sock.send_to(pkt.as_bytes(), dev.addr).is_ok();
                if ok {
                    dev.last_sent_rgb = Some(avg);
                    dev.last_tx = Some(now);
                }
                ok
            }
            LanProto::GoveeRazer => {
                let keepalive = dev.last_tx.is_none_or(|t| now.duration_since(t) >= GOVEE_KEEPALIVE);
                let uniform = colors.iter().all(|&c| c == avg);
                if uniform && dev.last_sent_rgb == Some(avg) && !keepalive {
                    return true;
                }
                if dev.last_tx.is_some_and(|t| now.duration_since(t) < FAST_UDP_MIN_INTERVAL) {
                    return true;
                }
                let pkt = build_govee_razer_frame_json(dev.led_count as usize, colors, dev.gradient);
                let ok = sock.send_to(pkt.as_bytes(), dev.addr).is_ok();
                if ok {
                    dev.last_sent_rgb = if uniform { Some(avg) } else { None };
                    dev.last_tx = Some(now);
                }
                ok
            }
            LanProto::Wiz => {
                if dev.last_sent_rgb == Some(avg) {
                    return true;
                }
                if dev.last_tx.is_some_and(|t| now.duration_since(t) < SLOW_UDP_MIN_INTERVAL) {
                    return true;
                }
                let pkt = build_wiz_pilot_json(avg);
                let ok = sock.send_to(pkt.as_bytes(), dev.addr).is_ok();
                if ok {
                    dev.last_sent_rgb = Some(avg);
                    dev.last_tx = Some(now);
                }
                ok
            }
        }
    }

    pub fn send_blackout(&mut self) {
        let Some(sock) = self.socket.as_ref() else {
            return;
        };
        let black = [[0u8; 3]];
        for dev in &mut self.devices {
            if !dev.connected {
                continue;
            }
            match dev.proto {
                LanProto::Ddp => {
                    let _ = send_ddp_frame(sock, dev.addr, dev.led_count as usize, &black, &mut dev.ddp_seq);
                }
                LanProto::Govee => {
                    let _ = sock.send_to(b"{\"msg\":{\"cmd\":\"turn\",\"data\":{\"value\":0}}}", dev.addr);
                }
                LanProto::GoveeRazer => {
                    let off = build_govee_razer_frame_json(dev.led_count as usize, &black, false);
                    let _ = sock.send_to(off.as_bytes(), dev.addr);
                    let _ = sock.send_to(GOVEE_RAZER_DISABLE_JSON.as_bytes(), dev.addr);
                }
                LanProto::Wiz => {
                    let off = build_wiz_pilot_json([0, 0, 0]);
                    let _ = sock.send_to(off.as_bytes(), dev.addr);
                }
            }
            dev.last_sent_rgb = Some([0, 0, 0]);
        }
    }
}

impl Drop for LanSyncManager {
    fn drop(&mut self) {
        if let Some(sock) = self.socket.as_ref() {
            for dev in &self.devices {
                if dev.proto == LanProto::GoveeRazer {
                    let _ = sock.send_to(GOVEE_RAZER_DISABLE_JSON.as_bytes(), dev.addr);
                }
            }
        }
    }
}

pub fn is_local_lan_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => v4.is_private() || v4.is_loopback() || v4.is_link_local(),
        IpAddr::V6(v6) => {
            v6.is_loopback()
                || (v6.segments()[0] & 0xfe00) == 0xfc00
                || (v6.segments()[0] & 0xffc0) == 0xfe80
        }
    }
}

fn avg_rgb(colors: &[[u8; 3]]) -> [u8; 3] {
    let (mut r, mut g, mut b) = (0u64, 0u64, 0u64);
    for &[cr, cg, cb] in colors {
        r += u64::from(cr);
        g += u64::from(cg);
        b += u64::from(cb);
    }
    let n = colors.len().max(1) as u64;
    [(r / n) as u8, (g / n) as u8, (b / n) as u8]
}

/// Build one DDP (Distributed Display Protocol, UDP 4048) packet into `buf`.
pub fn build_ddp_packet(
    buf: &mut [u8; 10 + DDP_MAX_LEDS_PER_PKT * 3],
    byte_offset: u32,
    chunk_rgb: &[[u8; 3]],
    seq: u8,
    push: bool,
) -> usize {
    let leds = chunk_rgb.len().min(DDP_MAX_LEDS_PER_PKT);
    let data_len = (leds * 3) as u16;
    buf[0] = 0x40 | u8::from(push); // VER_1 | optional PUSH
    buf[1] = seq & 0x0F;
    buf[2] = 0x01; // RGB 8-bit
    buf[3] = 0x01; // Default destination ID
    buf[4..8].copy_from_slice(&byte_offset.to_be_bytes());
    buf[8..10].copy_from_slice(&data_len.to_be_bytes());
    for (i, &[r, g, b]) in chunk_rgb.iter().take(leds).enumerate() {
        let off = 10 + i * 3;
        buf[off] = r;
        buf[off + 1] = g;
        buf[off + 2] = b;
    }
    10 + data_len as usize
}

fn send_ddp_frame(
    sock: &UdpSocket,
    addr: SocketAddr,
    led_count: usize,
    colors: &[[u8; 3]],
    seq: &mut u8,
) -> bool {
    let total = led_count.clamp(1, 2048);
    let mut sampled = Vec::with_capacity(total);
    for i in 0..total {
        let src = (i * colors.len()) / total;
        sampled.push(colors[src.min(colors.len() - 1)]);
    }
    let mut pkt = [0u8; 10 + DDP_MAX_LEDS_PER_PKT * 3];
    let mut start = 0usize;
    let mut all_ok = true;
    while start < total {
        let end = (start + DDP_MAX_LEDS_PER_PKT).min(total);
        let push = end == total;
        let len = build_ddp_packet(&mut pkt, (start * 3) as u32, &sampled[start..end], *seq, push);
        *seq = if *seq >= 15 { 1 } else { *seq + 1 };
        if sock.send_to(&pkt[..len], addr).is_err() {
            all_ok = false;
            break;
        }
        start = end;
    }
    all_ok
}

const GOVEE_RAZER_ENABLE_JSON: &str = "{\"msg\":{\"cmd\":\"razer\",\"data\":{\"pt\":\"uwABsQEK\"}}}";
const GOVEE_RAZER_DISABLE_JSON: &str = "{\"msg\":{\"cmd\":\"razer\",\"data\":{\"pt\":\"uwABsQAL\"}}}";

pub fn build_govee_colorwc_json([r, g, b]: [u8; 3]) -> String {
    if r == 0 && g == 0 && b == 0 {
        "{\"msg\":{\"cmd\":\"turn\",\"data\":{\"value\":0}}}".into()
    } else {
        format!(
            "{{\"msg\":{{\"cmd\":\"colorwc\",\"data\":{{\"color\":{{\"r\":{r},\"g\":{g},\"b\":{b}}},\"colorTemInKelvin\":0}}}}}}"
        )
    }
}

pub fn build_govee_razer_frame_json(segments: usize, colors: &[[u8; 3]], gradient: bool) -> String {
    let n = segments.clamp(1, 255);
    let payload_len = (2 + n * 3) as u16;
    let mut raw = Vec::with_capacity(6 + n * 3 + 1);
    raw.push(0xBB);
    raw.extend_from_slice(&payload_len.to_be_bytes());
    raw.push(0xB0);
    raw.push(u8::from(gradient));
    raw.push(n as u8);
    for i in 0..n {
        let src = (i * colors.len()) / n;
        let [r, g, b] = colors[src.min(colors.len() - 1)];
        raw.push(r);
        raw.push(g);
        raw.push(b);
    }
    let xor = raw.iter().fold(0u8, |acc, &b| acc ^ b);
    raw.push(xor);
    let b64 = encode_base64(&raw);
    format!("{{\"msg\":{{\"cmd\":\"razer\",\"data\":{{\"pt\":\"{b64}\"}}}}}}")
}

pub fn build_wiz_pilot_json([r, g, b]: [u8; 3]) -> String {
    if r == 0 && g == 0 && b == 0 {
        "{\"method\":\"setPilot\",\"params\":{\"state\":false}}".into()
    } else {
        format!(
            "{{\"method\":\"setPilot\",\"params\":{{\"r\":{r},\"g\":{g},\"b\":{b},\"c\":0,\"w\":0,\"dimming\":100,\"state\":true}}}}"
        )
    }
}

/// Zero-dependency RFC 4648 base64 encoder for Govee Razer LAN payloads.
pub fn encode_base64(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b0 = u32::from(chunk[0]);
        let b1 = u32::from(*chunk.get(1).unwrap_or(&0));
        let b2 = u32::from(*chunk.get(2).unwrap_or(&0));
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((n >> 18) & 0x3F) as usize] as char);
        out.push(TABLE[((n >> 12) & 0x3F) as usize] as char);
        if chunk.len() > 1 {
            out.push(TABLE[((n >> 6) & 0x3F) as usize] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(TABLE[(n & 0x3F) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ddp_header_and_push_flag_are_big_endian() {
        let mut buf = [0u8; 10 + DDP_MAX_LEDS_PER_PKT * 3];
        let len = build_ddp_packet(&mut buf, 1440, &[[0xAA, 0xBB, 0xCC], [1, 2, 3]], 5, true);
        assert_eq!(len, 16);
        assert_eq!(buf[0], 0x41);
        assert_eq!(buf[1], 5);
        assert_eq!(buf[2], 0x01);
        assert_eq!(buf[3], 0x01);
        assert_eq!(u32::from_be_bytes([buf[4], buf[5], buf[6], buf[7]]), 1440);
        assert_eq!(u16::from_be_bytes([buf[8], buf[9]]), 6);
        assert_eq!(&buf[10..16], &[0xAA, 0xBB, 0xCC, 1, 2, 3]);
    }

    #[test]
    fn base64_matches_govee_enable_and_disable_vectors() {
        assert_eq!(encode_base64(&[0xBB, 0x00, 0x01, 0xB1, 0x01, 0x0A]), "uwABsQEK");
        assert_eq!(encode_base64(&[0xBB, 0x00, 0x01, 0xB1, 0x00, 0x0B]), "uwABsQAL");
    }

    #[test]
    fn wiz_turns_off_cleanly_on_black_and_sets_dimming_on_color() {
        assert_eq!(
            build_wiz_pilot_json([0, 0, 0]),
            "{\"method\":\"setPilot\",\"params\":{\"state\":false}}"
        );
        assert!(build_wiz_pilot_json([10, 20, 30]).contains("\"dimming\":100,\"state\":true"));
    }

    #[test]
    fn rejects_public_ips_for_lan_sync() {
        assert!(is_local_lan_ip("192.168.1.50".parse().unwrap()));
        assert!(is_local_lan_ip("10.0.0.12".parse().unwrap()));
        assert!(!is_local_lan_ip("8.8.8.8".parse().unwrap()));
    }
}
