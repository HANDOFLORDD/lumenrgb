//! Optional pure-Rust OpenRGB SDK TCP client (`127.0.0.1:6742`).
//!
//! Disabled by default so LumenRGB opens zero network sockets unless the user
//! explicitly enables the OpenRGB SDK Bridge in the Hardware view. When enabled,
//! negotiates protocol v0..v5, parses modes/zones/segments/LEDs accurately across
//! every version, activates volatile `"Direct"` mode via `PKT_UPDATE_MODE (1101)`,
//! and streams LumenRGB's 60 FPS Oklab shaders to any controller exposed by OpenRGB.

use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::time::Duration;

const MAGIC: &[u8; 4] = b"ORGB";
const MAX_SUPPORTED_PROTO: u32 = 5;

const PKT_REQUEST_CONTROLLER_COUNT: u32 = 0;
const PKT_REQUEST_CONTROLLER_DATA: u32 = 1;
const PKT_REQUEST_PROTOCOL_VERSION: u32 = 40;
const PKT_SET_CLIENT_NAME: u32 = 50;
const PKT_UPDATE_LEDS: u32 = 1050;
const PKT_SET_CUSTOM_MODE: u32 = 1100;
const PKT_UPDATE_MODE: u32 = 1101;

const MODE_FLAG_HAS_DIRECTION_LR: u32 = 1 << 1;
const MODE_FLAG_HAS_DIRECTION_UD: u32 = 1 << 2;
const MODE_FLAG_HAS_DIRECTION_HV: u32 = 1 << 3;
const MODE_FLAG_HAS_BRIGHTNESS: u32 = 1 << 4;
const MODE_FLAG_HAS_PER_LED_COLOR: u32 = 1 << 5;
const MODE_FLAG_AUTOMATIC_SAVE: u32 = 1 << 9;
const MODE_COLORS_PER_LED: u32 = 1;

const CONNECT_TIMEOUT: Duration = Duration::from_millis(200);
const IO_TIMEOUT: Duration = Duration::from_millis(180);
const ERROR_LIMIT: u32 = 10;

#[derive(Clone, Debug, PartialEq, Eq)]
struct OpenRgbMode {
    name: String,
    value: i32,
    flags: u32,
    speed_min: u32,
    speed_max: u32,
    brightness_min: u32,
    brightness_max: u32,
    colors_min: u32,
    colors_max: u32,
    speed: u32,
    brightness: u32,
    direction: u32,
    color_mode: u32,
    colors: Vec<u32>,
}

#[derive(Clone, Debug)]
pub struct OpenRgbController {
    pub index: u32,
    pub id: String,
    pub name: String,
    pub vendor: String,
    pub kind: String,
    pub is_keyboard: bool,
    pub led_count: u32,
    pub detail: String,
}

#[derive(Clone, Debug)]
struct ParsedController {
    controller: OpenRgbController,
    modes: Vec<OpenRgbMode>,
}

pub struct OpenRgbBridge {
    stream: Option<TcpStream>,
    #[allow(dead_code)]
    pub enabled: bool,
    pub connected: bool,
    pub controllers: Vec<OpenRgbController>,
    pub status: String,
    consecutive_errors: u32,
}

impl OpenRgbBridge {
    pub fn disabled() -> Self {
        Self {
            stream: None,
            enabled: false,
            connected: false,
            controllers: Vec::new(),
            status: "Disabled".into(),
            consecutive_errors: 0,
        }
    }

    /// Connect to a local OpenRGB SDK server on `127.0.0.1:6742` if enabled.
    pub fn open(enabled: bool) -> Self {
        if !enabled {
            return Self::disabled();
        }
        let addr: SocketAddr = "127.0.0.1:6742".parse().unwrap();
        let Ok(mut stream) = TcpStream::connect_timeout(&addr, CONNECT_TIMEOUT) else {
            return Self {
                stream: None,
                enabled: true,
                connected: false,
                controllers: Vec::new(),
                status: "No local OpenRGB SDK server on 127.0.0.1:6742".into(),
                consecutive_errors: 0,
            };
        };
        let _ = stream.set_nodelay(true);
        let _ = stream.set_read_timeout(Some(IO_TIMEOUT));
        let _ = stream.set_write_timeout(Some(IO_TIMEOUT));

        // Negotiate protocol up to v5 (cap at v5 to avoid v6 breaking header changes).
        let _ = send_packet(
            &mut stream,
            0,
            PKT_REQUEST_PROTOCOL_VERSION,
            &MAX_SUPPORTED_PROTO.to_le_bytes(),
        );
        let proto = match recv_expected_packet(&mut stream, PKT_REQUEST_PROTOCOL_VERSION) {
            Ok(payload) if payload.len() >= 4 => {
                u32::from_le_bytes([payload[0], payload[1], payload[2], payload[3]])
                    .min(MAX_SUPPORTED_PROTO)
            }
            _ => 0,
        };

        // Identify client.
        let _ = send_packet(&mut stream, 0, PKT_SET_CLIENT_NAME, b"LumenRGB\0");

        // Query controller count.
        if send_packet(&mut stream, 0, PKT_REQUEST_CONTROLLER_COUNT, &[]).is_err() {
            return Self::failed("Failed to query OpenRGB controller count");
        }
        let count = match recv_expected_packet(&mut stream, PKT_REQUEST_CONTROLLER_COUNT) {
            Ok(payload) if payload.len() >= 4 => {
                u32::from_le_bytes([payload[0], payload[1], payload[2], payload[3]]).min(64)
            }
            _ => return Self::failed("Invalid OpenRGB controller count reply"),
        };

        let mut controllers = Vec::new();
        for idx in 0..count {
            let req_body = if proto >= 1 {
                proto.to_le_bytes().to_vec()
            } else {
                Vec::new()
            };
            if send_packet(&mut stream, idx, PKT_REQUEST_CONTROLLER_DATA, &req_body).is_err() {
                continue;
            }
            let Ok(payload) = recv_expected_packet(&mut stream, PKT_REQUEST_CONTROLLER_DATA) else {
                continue;
            };
            if let Some(parsed) = parse_controller_data(idx, proto, &payload) {
                if let Some(mode_idx) = select_direct_mode(&parsed.modes) {
                    let update_payload =
                        build_update_mode_payload(mode_idx as i32, &parsed.modes[mode_idx], proto);
                    let _ = send_packet(&mut stream, idx, PKT_UPDATE_MODE, &update_payload);
                } else {
                    let _ = send_packet(&mut stream, idx, PKT_SET_CUSTOM_MODE, &[]);
                }
                controllers.push(parsed.controller);
            }
        }

        let n = controllers.len();
        Self {
            stream: Some(stream),
            enabled: true,
            connected: true,
            controllers,
            status: format!(
                "Connected (v{proto}) · {n} device{}",
                if n == 1 { "" } else { "s" }
            ),
            consecutive_errors: 0,
        }
    }

    fn failed(msg: &str) -> Self {
        Self {
            stream: None,
            enabled: true,
            connected: false,
            controllers: Vec::new(),
            status: msg.into(),
            consecutive_errors: 0,
        }
    }

    /// Stream one frame to a specific OpenRGB controller index.
    pub fn send_controller_colors(
        &mut self,
        index: u32,
        led_count: u32,
        colors: &[[u8; 3]],
    ) -> bool {
        if !self.connected || colors.is_empty() || led_count == 0 {
            return false;
        }
        let Some(stream) = self.stream.as_mut() else {
            return false;
        };
        let n = (led_count as usize).min(512);
        let data_size = (4 + 2 + n * 4) as u32;
        let mut payload = Vec::with_capacity(data_size as usize);
        payload.extend_from_slice(&data_size.to_le_bytes());
        payload.extend_from_slice(&(n as u16).to_le_bytes());
        for i in 0..n {
            let src = (i * colors.len()) / n;
            let [r, g, b] = colors[src.min(colors.len() - 1)];
            payload.push(r);
            payload.push(g);
            payload.push(b);
            payload.push(0);
        }
        match send_packet(stream, index, PKT_UPDATE_LEDS, &payload) {
            Ok(()) => {
                self.consecutive_errors = 0;
                true
            }
            Err(_) => {
                self.consecutive_errors = self.consecutive_errors.saturating_add(1);
                if self.consecutive_errors >= ERROR_LIMIT {
                    self.connected = false;
                    self.stream = None;
                    self.status = "Disconnected".into();
                }
                false
            }
        }
    }

    pub fn send_blackout(&mut self) {
        if !self.connected {
            return;
        }
        let targets: Vec<(u32, u32)> = self
            .controllers
            .iter()
            .map(|c| (c.index, c.led_count))
            .collect();
        let black = [[0u8; 3]];
        for (idx, count) in targets {
            let _ = self.send_controller_colors(idx, count, &black);
        }
    }
}

fn send_packet(
    stream: &mut TcpStream,
    dev_idx: u32,
    pkt_id: u32,
    payload: &[u8],
) -> std::io::Result<()> {
    let mut header = [0u8; 16];
    header[0..4].copy_from_slice(MAGIC);
    header[4..8].copy_from_slice(&dev_idx.to_le_bytes());
    header[8..12].copy_from_slice(&pkt_id.to_le_bytes());
    header[12..16].copy_from_slice(&(payload.len() as u32).to_le_bytes());
    stream.write_all(&header)?;
    if !payload.is_empty() {
        stream.write_all(payload)?;
    }
    Ok(())
}

fn recv_packet(stream: &mut TcpStream) -> std::io::Result<(u32, Vec<u8>)> {
    let mut header = [0u8; 16];
    stream.read_exact(&mut header)?;
    if &header[0..4] != MAGIC {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "bad OpenRGB magic",
        ));
    }
    let pkt_id = u32::from_le_bytes([header[8], header[9], header[10], header[11]]);
    let size = u32::from_le_bytes([header[12], header[13], header[14], header[15]]) as usize;
    if size > 2 * 1024 * 1024 {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "OpenRGB packet too large",
        ));
    }
    let mut buf = vec![0u8; size];
    if size > 0 {
        stream.read_exact(&mut buf)?;
    }
    Ok((pkt_id, buf))
}

/// Skip unsolicited notifications (e.g., `DEVICE_LIST_UPDATED = 100`) until the
/// expected response packet ID arrives.
fn recv_expected_packet(stream: &mut TcpStream, expected_id: u32) -> std::io::Result<Vec<u8>> {
    for _ in 0..8 {
        let (pkt_id, payload) = recv_packet(stream)?;
        if pkt_id == expected_id {
            return Ok(payload);
        }
    }
    Err(std::io::Error::new(
        std::io::ErrorKind::TimedOut,
        "did not receive expected OpenRGB packet",
    ))
}

struct Cursor<'a> {
    data: &'a [u8],
    pos: usize,
}

impl<'a> Cursor<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self { data, pos: 0 }
    }
    fn u16(&mut self) -> Option<u16> {
        let s = self.data.get(self.pos..self.pos + 2)?;
        self.pos += 2;
        Some(u16::from_le_bytes([s[0], s[1]]))
    }
    fn u32(&mut self) -> Option<u32> {
        let s = self.data.get(self.pos..self.pos + 4)?;
        self.pos += 4;
        Some(u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
    }
    fn i32(&mut self) -> Option<i32> {
        self.u32().map(|v| v as i32)
    }
    fn skip(&mut self, n: usize) -> Option<()> {
        if self.pos.checked_add(n)? > self.data.len() {
            return None;
        }
        self.pos += n;
        Some(())
    }
    fn string(&mut self) -> Option<String> {
        let len = self.u16()? as usize;
        let s = self.data.get(self.pos..self.pos + len)?;
        self.pos += len;
        let trimmed = s.strip_suffix(&[0]).unwrap_or(s);
        Some(String::from_utf8_lossy(trimmed).trim().to_string())
    }
}

fn select_direct_mode(modes: &[OpenRgbMode]) -> Option<usize> {
    let is_volatile_per_led = |m: &OpenRgbMode| {
        (m.flags & MODE_FLAG_HAS_PER_LED_COLOR) != 0 && (m.flags & MODE_FLAG_AUTOMATIC_SAVE) == 0
    };
    modes
        .iter()
        .position(|m| m.name.eq_ignore_ascii_case("Direct") && is_volatile_per_led(m))
        .or_else(|| {
            modes
                .iter()
                .position(|m| m.name.eq_ignore_ascii_case("Direct"))
        })
        .or_else(|| {
            modes
                .iter()
                .position(|m| m.name.eq_ignore_ascii_case("Custom") && is_volatile_per_led(m))
        })
        .or_else(|| modes.iter().position(is_volatile_per_led))
}

fn build_update_mode_payload(mode_idx: i32, mode: &OpenRgbMode, proto: u32) -> Vec<u8> {
    let mut m = mode.clone();
    if (m.flags & MODE_FLAG_HAS_PER_LED_COLOR) != 0 {
        m.color_mode = MODE_COLORS_PER_LED;
    }
    if (m.flags & MODE_FLAG_HAS_BRIGHTNESS) != 0 && m.brightness == 0 {
        m.brightness = m.brightness_max;
    }
    let dir_flags = MODE_FLAG_HAS_DIRECTION_LR | MODE_FLAG_HAS_DIRECTION_UD | MODE_FLAG_HAS_DIRECTION_HV;
    if (m.flags & dir_flags) == 0 {
        m.direction = 0;
    }

    let name_bytes = m.name.as_bytes();
    let name_len = (name_bytes.len() + 1) as u16;
    let mut body = Vec::with_capacity(96 + name_bytes.len() + m.colors.len() * 4);
    body.extend_from_slice(&0u32.to_le_bytes()); // data_size placeholder
    body.extend_from_slice(&mode_idx.to_le_bytes());
    body.extend_from_slice(&name_len.to_le_bytes());
    body.extend_from_slice(name_bytes);
    body.push(0);
    body.extend_from_slice(&m.value.to_le_bytes());
    body.extend_from_slice(&m.flags.to_le_bytes());
    body.extend_from_slice(&m.speed_min.to_le_bytes());
    body.extend_from_slice(&m.speed_max.to_le_bytes());
    if proto >= 3 {
        body.extend_from_slice(&m.brightness_min.to_le_bytes());
        body.extend_from_slice(&m.brightness_max.to_le_bytes());
    }
    body.extend_from_slice(&m.colors_min.to_le_bytes());
    body.extend_from_slice(&m.colors_max.to_le_bytes());
    body.extend_from_slice(&m.speed.to_le_bytes());
    if proto >= 3 {
        body.extend_from_slice(&m.brightness.to_le_bytes());
    }
    body.extend_from_slice(&m.direction.to_le_bytes());
    body.extend_from_slice(&m.color_mode.to_le_bytes());
    body.extend_from_slice(&(m.colors.len() as u16).to_le_bytes());
    for c in &m.colors {
        body.extend_from_slice(&c.to_le_bytes());
    }
    let total_len = body.len() as u32;
    body[0..4].copy_from_slice(&total_len.to_le_bytes());
    body
}

fn parse_controller_data(index: u32, proto: u32, payload: &[u8]) -> Option<ParsedController> {
    let mut c = Cursor::new(payload);
    let _data_size = c.u32()?;
    let dev_type = c.u32()?;
    let name = c.string()?;
    let vendor = if proto >= 1 {
        c.string()?
    } else {
        String::new()
    };
    let _description = c.string()?;
    let _version = c.string()?;
    let _serial = c.string()?;
    let _location = c.string()?;

    // Modes array (v0..v2 = 9 u32s; v3..v5 = 12 u32s with brightness fields).
    let mode_count = c.u16()? as usize;
    let _active_mode = c.i32()?;
    let mut modes = Vec::with_capacity(mode_count.min(64));
    for _ in 0..mode_count {
        let mname = c.string()?;
        let value = c.i32()?;
        let flags = c.u32()?;
        let speed_min = c.u32()?;
        let speed_max = c.u32()?;
        let (brightness_min, brightness_max) = if proto >= 3 {
            (c.u32()?, c.u32()?)
        } else {
            (0, 0)
        };
        let colors_min = c.u32()?;
        let colors_max = c.u32()?;
        let speed = c.u32()?;
        let brightness = if proto >= 3 { c.u32()? } else { 0 };
        let direction = c.u32()?;
        let color_mode = c.u32()?;
        let color_count = c.u16()? as usize;
        if color_count > 1024 {
            return None;
        }
        let mut colors = Vec::with_capacity(color_count);
        for _ in 0..color_count {
            colors.push(c.u32()?);
        }
        modes.push(OpenRgbMode {
            name: mname,
            value,
            flags,
            speed_min,
            speed_max,
            brightness_min,
            brightness_max,
            colors_min,
            colors_max,
            speed,
            brightness,
            direction,
            color_mode,
            colors,
        });
    }

    // Zones array (v4+ adds segments, v5+ adds zone flags).
    let zone_count = c.u16()? as usize;
    let mut zone_leds: u32 = 0;
    for _ in 0..zone_count {
        let _zname = c.string()?;
        let _ztype = c.u32()?;
        let _zmin = c.u32()?;
        let _zmax = c.u32()?;
        let zleds = c.u32()?;
        zone_leds = zone_leds.saturating_add(zleds);
        let matrix_len = c.u16()? as usize;
        c.skip(matrix_len)?;
        if proto >= 4 {
            let seg_count = c.u16()? as usize;
            for _ in 0..seg_count {
                let _sname = c.string()?;
                c.skip(12)?; // seg_type, start_idx, leds_count
            }
        }
        if proto >= 5 {
            let _zone_flags = c.u32()?;
        }
    }

    // Authoritative LEDs array count (must match server's colors.size() for PKT_UPDATE_LEDS).
    let num_leds = c.u16().map(u32::from).unwrap_or(0);
    let total_leds = if num_leds > 0 { num_leds } else { zone_leds };
    let led_count = total_leds.clamp(1, 512);

    Some(ParsedController {
        controller: build_controller_info(index, dev_type, name, vendor, led_count),
        modes,
    })
}

fn build_controller_info(
    index: u32,
    dev_type: u32,
    name: String,
    vendor: String,
    led_count: u32,
) -> OpenRgbController {
    let (kind, is_keyboard) = match dev_type {
        0 => ("motherboard", false),
        1 => ("ram", false),
        2 => ("gpu", false),
        3 => ("cooler", false),
        4 => ("strip", false),
        5 => ("keyboard", true),
        6 => ("mouse", false),
        7 => ("mousemat", false),
        8 | 9 => ("headset", false),
        10 => ("gamepad", false),
        _ => ("controller", false),
    };
    let clean_name = if name.is_empty() {
        format!("OpenRGB Device #{index}")
    } else {
        name
    };
    let clean_vendor = if vendor.is_empty() {
        "OpenRGB".into()
    } else {
        vendor
    };
    OpenRgbController {
        index,
        id: format!("openrgb:{index}"),
        name: clean_name,
        vendor: clean_vendor,
        kind: kind.into(),
        is_keyboard,
        led_count,
        detail: format!("OpenRGB SDK #{index} · {led_count} LEDs"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn push_str(out: &mut Vec<u8>, s: &str) {
        out.extend_from_slice(&((s.len() + 1) as u16).to_le_bytes());
        out.extend_from_slice(s.as_bytes());
        out.push(0);
    }

    fn build_sample_controller(proto: u32, led_count: u16) -> Vec<u8> {
        let mut p = Vec::new();
        p.extend_from_slice(&0u32.to_le_bytes()); // data_size
        p.extend_from_slice(&2u32.to_le_bytes()); // GPU
        push_str(&mut p, "RTX 4090 Strix");
        if proto >= 1 {
            push_str(&mut p, "ASUS");
        }
        push_str(&mut p, "Desc");
        push_str(&mut p, "1.0");
        push_str(&mut p, "SN");
        push_str(&mut p, "I2C");

        // 2 modes: Static (auto-save) + Direct (volatile per-LED, brightness 0 -> should raise)
        p.extend_from_slice(&2u16.to_le_bytes());
        p.extend_from_slice(&0i32.to_le_bytes());
        for (mname, flags, bright) in [
            ("Static", MODE_FLAG_HAS_PER_LED_COLOR | MODE_FLAG_AUTOMATIC_SAVE, 100u32),
            ("Direct", MODE_FLAG_HAS_PER_LED_COLOR | MODE_FLAG_HAS_BRIGHTNESS, 0u32),
        ] {
            push_str(&mut p, mname);
            p.extend_from_slice(&0i32.to_le_bytes()); // value
            p.extend_from_slice(&flags.to_le_bytes());
            p.extend_from_slice(&0u32.to_le_bytes()); // speed_min
            p.extend_from_slice(&10u32.to_le_bytes()); // speed_max
            if proto >= 3 {
                p.extend_from_slice(&0u32.to_le_bytes()); // brightness_min
                p.extend_from_slice(&100u32.to_le_bytes()); // brightness_max
            }
            p.extend_from_slice(&0u32.to_le_bytes()); // colors_min
            p.extend_from_slice(&0u32.to_le_bytes()); // colors_max
            p.extend_from_slice(&0u32.to_le_bytes()); // speed
            if proto >= 3 {
                p.extend_from_slice(&bright.to_le_bytes());
            }
            p.extend_from_slice(&0u32.to_le_bytes()); // direction
            p.extend_from_slice(&0u32.to_le_bytes()); // color_mode (NONE initially)
            p.extend_from_slice(&0u16.to_le_bytes()); // colors
        }

        // 1 zone with segment (v4+) and flags (v5+)
        p.extend_from_slice(&1u16.to_le_bytes());
        push_str(&mut p, "GPU");
        p.extend_from_slice(&1u32.to_le_bytes());
        p.extend_from_slice(&(led_count as u32).to_le_bytes());
        p.extend_from_slice(&(led_count as u32).to_le_bytes());
        p.extend_from_slice(&(led_count as u32).to_le_bytes());
        p.extend_from_slice(&0u16.to_le_bytes()); // matrix_len
        if proto >= 4 {
            p.extend_from_slice(&1u16.to_le_bytes());
            push_str(&mut p, "Ring");
            p.extend_from_slice(&1u32.to_le_bytes());
            p.extend_from_slice(&0u32.to_le_bytes());
            p.extend_from_slice(&(led_count as u32).to_le_bytes());
        }
        if proto >= 5 {
            p.extend_from_slice(&0u32.to_le_bytes());
        }

        // LEDs array
        p.extend_from_slice(&led_count.to_le_bytes());
        for i in 0..led_count {
            push_str(&mut p, &format!("LED {i}"));
            p.extend_from_slice(&0u32.to_le_bytes());
        }

        let sz = p.len() as u32;
        p[0..4].copy_from_slice(&sz.to_le_bytes());
        p
    }

    #[test]
    fn parses_openrgb_v0_through_v5_exact_led_counts_and_selects_direct() {
        for proto in [0u32, 1, 2, 3, 4, 5] {
            let payload = build_sample_controller(proto, 7);
            let parsed = parse_controller_data(0, proto, &payload)
                .unwrap_or_else(|| panic!("proto v{proto} parse failed"));
            assert_eq!(parsed.controller.led_count, 7);
            assert_eq!(parsed.controller.kind, "gpu");
            let idx = select_direct_mode(&parsed.modes).unwrap();
            assert_eq!(idx, 1);
            let upd = build_update_mode_payload(idx as i32, &parsed.modes[idx], proto);
            let declared_len = u32::from_le_bytes([upd[0], upd[1], upd[2], upd[3]]) as usize;
            assert_eq!(declared_len, upd.len());
        }
    }
}
