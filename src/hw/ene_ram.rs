//! Pure-Rust universal DDR4/DDR5 SMBus RGB RAM driver via PawnIO.
//!
//! Transport: PawnIO (`PawnIOLib.dll` loaded strictly from trusted system paths
//! `%ProgramFiles%\PawnIO\PawnIOLib.dll` or `%SystemRoot%\System32\PawnIOLib.dll`)
//! with automatic multi-bus SMBus host probing across:
//! - AMD PIIX4 Port 0 (`0x0B00`) and Port 1 (`0x0B20`)
//! - Intel PCH I801 (`SmbusI801.bin`)
//! - Intel Skylake/HEDT IMC Bus 0 & Bus 1 (`SmbusIntelSkylakeIMC.bin`)
//! - Nuvoton NCT6793 SuperIO (`SmbusNCT6793.bin`)
//!
//! All traffic is serialized through `Global\Access_SMBUS.HTP.Method` (300 ms cap).
//!
//! Supported RGB RAM families (strict read-only signature verification before writes):
//! 1. **ENE Aura DDR4 / DDR5** (G.Skill Trident Z/Neo/Royal/Z5, TeamGroup T-Force
//!    Delta, XPG Spectrix, Biwin, Patriot Viper, Silicon Power, GeIL)
//! 2. **Corsair DRAM DDR4 / DDR5** (Vengeance RGB Pro / Pro SL / RS / DDR5 / Shugo,
//!    Dominator Platinum RGB DDR4/DDR5, Dominator Titanium RGB DDR5 — verified via
//!    32-byte `ReadDeviceInfo()` + CRC-8 + `protocol_version >= 4` + word fallback)
//! 3. **Corsair Vengeance RGB DDR4** (original 1-zone — 16/16 bytes `0xA0..0xAF == 0xBA`)
//! 4. **TeamGroup T-Force Xtreem ARGB DDR4** (17/17 bytes `0x90..=0xA0 == 0x10..=0x20`)
//! 5. **Kingston Fury DDR4 / DDR5** (Fury Beast, Fury Beast White, Fury Renegade, incl. `0x13`)
//! 6. **Crucial Ballistix RGB DDR4** (Micron / Ballistix Tactical Tracer & RGB)

use libloading::Library;
use std::ffi::{c_char, c_void};
use std::path::PathBuf;
use std::time::{Duration, Instant};
use windows::core::w;
use windows::Win32::Foundation::{CloseHandle, HANDLE, WAIT_ABANDONED, WAIT_OBJECT_0};
use windows::Win32::System::Threading::{CreateMutexW, ReleaseMutex, WaitForSingleObject};

const SMBUS_PIIX4_BIN: &[u8] = include_bytes!("../../assets/SmbusPIIX4.bin");
const SMBUS_I801_BIN: &[u8] = include_bytes!("../../assets/SmbusI801.bin");
const SMBUS_SKYLAKE_IMC_BIN: &[u8] = include_bytes!("../../assets/SmbusIntelSkylakeIMC.bin");
const SMBUS_NCT6793_BIN: &[u8] = include_bytes!("../../assets/SmbusNCT6793.bin");

const SMBUS_MUTEX_NAME: windows::core::PCWSTR = w!("Global\\Access_SMBUS.HTP.Method");
const SMBUS_MUTEX_TIMEOUT_MS: u32 = 300;
const ERR_MUTEX_UNAVAILABLE: i32 = -101;
const ERR_MUTEX_TIMEOUT: i32 = -102;

/// Primary 7-bit ENE Aura SMBus addresses (0x71/0x73 probed first for A2/B2 kits).
pub const ENE_PRIMARY_ADDRS: [u8; 8] = [0x71, 0x73, 0x70, 0x72, 0x74, 0x75, 0x76, 0x77];
/// Extended ENE Aura DRAM SMBus addresses (strict `0xA0..0xAF` + DRAM chip name check).
const ENE_EXTRA_ADDRS: [u8; 8] = [0x4F, 0x66, 0x67, 0x39, 0x3A, 0x3B, 0x3C, 0x3D];
/// Corsair Vengeance Pro / Dominator Platinum / Titanium & Vengeance RGB DDR4/DDR5 addresses.
const CORSAIR_DRAM_ADDRS: [u8; 16] = [
    0x58, 0x59, 0x5A, 0x5B, 0x5C, 0x5D, 0x5E, 0x5F, 0x18, 0x19, 0x1A, 0x1B, 0x1C, 0x1D, 0x1E,
    0x1F,
];
/// TeamGroup T-Force Xtreem ARGB DDR4 addresses.
const XTREEM_DRAM_ADDRS: [u8; 13] = [
    0x70, 0x71, 0x72, 0x73, 0x74, 0x75, 0x76, 0x78, 0x39, 0x3A, 0x3B, 0x3C, 0x3D,
];
/// Kingston Fury Beast / Renegade DDR5 (0x60..0x67) and DDR4 (0x58..0x5F) addresses.
const KINGSTON_DDR5_ADDRS: [u8; 8] = [0x60, 0x61, 0x62, 0x63, 0x64, 0x65, 0x66, 0x67];
const KINGSTON_DDR4_ADDRS: [u8; 8] = [0x58, 0x59, 0x5A, 0x5B, 0x5C, 0x5D, 0x5E, 0x5F];
/// Crucial Ballistix RGB DDR4 SMBus addresses.
const CRUCIAL_DRAM_ADDRS: [u8; 8] = [0x39, 0x3A, 0x3B, 0x3C, 0x20, 0x21, 0x22, 0x23];

const MAX_STICKS: usize = 8;

const I2C_SMBUS_WRITE: u8 = 0;
const I2C_SMBUS_READ: u8 = 1;
const I2C_SMBUS_BYTE_DATA: u8 = 2;
const I2C_SMBUS_WORD_DATA: u8 = 3;
const I2C_SMBUS_BLOCK_DATA: u8 = 5;

// ENE Aura registers (0x80A0 is ENE_REG_APPLY for ALL ENE V1 & V2 controllers)
const REG_DEVICE_NAME: u16 = 0x1000;
const REG_CONFIG_TABLE: u16 = 0x1C00;
const REG_DIRECT_MODE: u16 = 0x8020;
const REG_DIRECT_MODE_2: u16 = 0x8021;
const REG_ENE_APPLY: u16 = 0x80A0;
const REG_COLOR_V1: u16 = 0x8000;
const REG_COLOR_V2: u16 = 0x8100;

// T-Force Xtreem ARGB registers
const XTREEM_REG_DIRECT: u16 = 0xE020;
const XTREEM_REG_APPLY: u16 = 0xE02F;
const XTREEM_REG_COLOR: u16 = 0xE100;

// Corsair DRAM registers
const CORSAIR_REG_BINARY_START: u8 = 0x21;
const CORSAIR_REG_COLOR_BLOCK_1: u8 = 0x31;
const CORSAIR_REG_COLOR_BLOCK_2: u8 = 0x32;
const CORSAIR_REG_BINARY_DATA: u8 = 0x40;
const CORSAIR_REG_CHECKSUM: u8 = 0x42;
const CORSAIR_REG_SIG_1: u8 = 0x43;
const CORSAIR_REG_SIG_2: u8 = 0x44;
const CORSAIR_REG_GET_DEVICE_INFO: u8 = 0x61;

// Kingston Fury registers
const FURY_REG_MODEL: u8 = 0x06;
const FURY_REG_APPLY: u8 = 0x08;
const FURY_REG_MODE: u8 = 0x09;
const FURY_REG_BRIGHTNESS: u8 = 0x20;
const FURY_REG_BASE_RED: u8 = 0x50;
const FURY_BEGIN_TRANSFER: u8 = 0x53;
const FURY_END_TRANSFER: u8 = 0x44;
const FURY_MODE_DIRECT: u8 = 0x10;

// Crucial Ballistix registers
const CRUCIAL_REG_MICRON_1: u16 = 0x1025;
const CRUCIAL_REG_MICRON_2: u16 = 0x1030;
const CRUCIAL_REG_DIRECT_R: u16 = 0x8300;
const CRUCIAL_REG_DIRECT_G: u16 = 0x8340;
const CRUCIAL_REG_DIRECT_B: u16 = 0x8380;

const RAM_MIN_FRAME_INTERVAL: Duration = Duration::from_millis(40);
const FURY_MIN_FRAME_INTERVAL: Duration = Duration::from_millis(100);
const FURY_DELAY: Duration = Duration::from_millis(10);
const FURY_INIT_ATTEMPTS: u32 = 5;
const FURY_DETECT_ATTEMPTS: u32 = 3;
const FURY_FRAME_ATTEMPTS: u32 = 3;
const RAM_WRITE_ERROR_THRESHOLD: u32 = 8;

type PawnioOpen = unsafe extern "system" fn(*mut *mut c_void) -> i32;
type PawnioLoad = unsafe extern "system" fn(*mut c_void, *const u8, usize) -> i32;
type PawnioExecute = unsafe extern "system" fn(
    *mut c_void,
    *const c_char,
    *const u64,
    usize,
    *mut u64,
    usize,
    *mut usize,
) -> i32;
type PawnioClose = unsafe extern "system" fn(*mut c_void) -> i32;

struct SmbusGuard {
    handle: HANDLE,
}

impl SmbusGuard {
    fn acquire(mutex: Option<HANDLE>) -> Result<Self, i32> {
        let Some(handle) = mutex else {
            return Err(ERR_MUTEX_UNAVAILABLE);
        };
        if handle.0.is_null() {
            return Err(ERR_MUTEX_UNAVAILABLE);
        }
        let r = unsafe { WaitForSingleObject(handle, SMBUS_MUTEX_TIMEOUT_MS) };
        if r == WAIT_OBJECT_0 || r == WAIT_ABANDONED {
            Ok(Self { handle })
        } else {
            Err(ERR_MUTEX_TIMEOUT)
        }
    }
}

impl Drop for SmbusGuard {
    fn drop(&mut self) {
        unsafe {
            let _ = ReleaseMutex(self.handle);
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RamProto {
    EneV1,
    EneV2,
    CorsairDram,
    CorsairVengeance,
    TForceXtreem,
    KingstonFury,
    CrucialBallistix,
}

#[derive(Clone, Debug)]
pub struct StickInfo {
    pub addr7: u8,
    pub present: bool,
    pub device_name: String,
    pub leds: u32,
    pub color_base: u16,
    pub reverse_leds: bool,
    pub proto: RamProto,
    pub detail: String,
    pub last_error: String,
    pub consecutive_errors: u32,
    last_rgb: Vec<[u8; 3]>,
}

impl StickInfo {
    fn absent(addr7: u8) -> Self {
        Self {
            addr7,
            present: false,
            device_name: String::new(),
            leds: 8,
            color_base: REG_COLOR_V2,
            reverse_leds: false,
            proto: RamProto::EneV2,
            detail: format!("SMBus 0x{addr7:02X} · not detected"),
            last_error: String::new(),
            consecutive_errors: 0,
            last_rgb: Vec::new(),
        }
    }

    fn running_detail(&self) -> String {
        format!(
            "SMBus 0x{:02X} · {} LEDs · PawnIO ({})",
            self.addr7, self.leds, self.device_name
        )
    }
}

pub struct EneRam {
    _lib: Option<Library>,
    exec_fn: Option<PawnioExecute>,
    close_fn: Option<PawnioClose>,
    handle: *mut c_void,
    handle_open: bool,
    smbus_mutex: Option<HANDLE>,
    pub pawnio_ok: bool,
    pub pawnio_error: String,
    pub bus_name: String,
    pub sticks: Vec<StickInfo>,
    last_write: Option<Instant>,
    throttled: bool,
}

#[inline]
pub fn swap16(reg: u16) -> u16 {
    reg.swap_bytes()
}

/// Standard SMBus CRC-8 (polynomial 0x07, init 0x00) used by Corsair DRAM & Hydro AIOs.
pub fn crc8_smbus(data: &[u8]) -> u8 {
    let mut crc = 0u8;
    for &byte in data {
        crc ^= byte;
        for _ in 0..8 {
            if (crc & 0x80) != 0 {
                crc = (crc << 1) ^ 0x07;
            } else {
                crc <<= 1;
            }
        }
    }
    crc
}

/// Only accept genuine ENE DRAM chip identifiers (excludes ASUS motherboard/GPU
/// Aura controllers such as `LED-0116` or `AUMA0-E6K5-*` on PIIX4 Port 1 `0x4F`).
fn proto_from_ene_dram_name(name: &str) -> Option<(RamProto, u16)> {
    let trimmed = name.trim();
    match trimmed {
        "DIMM_LED-0102" | "DIMM_LED-0103" => Some((RamProto::EneV1, REG_COLOR_V1)),
        "AUDA0-E6K5-0101" | "AUDA0-E6K5-0102" | "AUDA0-E6K5-0103" => {
            Some((RamProto::EneV2, REG_COLOR_V2))
        }
        _ if trimmed.starts_with("AUDA") || trimmed.starts_with("DIMM_LED") => {
            Some((RamProto::EneV2, REG_COLOR_V2))
        }
        _ => None,
    }
}

/// Parse Corsair DRAM 32-byte `ReadDeviceInfo()` payload.
/// Returns `(model_name, led_count, reverse_leds, protocol_version)`.
pub fn parse_corsair_device_info(info: &[u8; 32]) -> Option<(&'static str, u32, bool, u8)> {
    let vid = u16::from_le_bytes([info[0], info[1]]);
    if vid != 0x1B1C {
        return None;
    }
    let pid = u16::from_le_bytes([info[2], info[3]]);
    let proto_ver = info[28];
    let (name, leds, rev) = match pid {
        0x0100 | 0x0101 => ("Corsair Vengeance RGB Pro DDR4", 10, false),
        0x0200 | 0x0201 => ("Corsair Dominator Platinum RGB DDR4", 12, true),
        0x0300 | 0x0301 => ("Corsair Vengeance RGB Pro SL DDR4", 10, false),
        0x0400 | 0x0401 => ("Corsair Vengeance RGB RS DDR4", 6, false),
        0x0600 | 0x0601 => ("Corsair Dominator Platinum RGB DDR5", 12, true),
        0x0800 | 0x0801 | 0x0810 | 0x0811 => ("Corsair Dominator Titanium RGB DDR5", 12, true),
        0x0700 | 0x0701 | 0x0900 | 0x0901 | 0x0910 | 0x0911 => {
            ("Corsair Vengeance RGB DDR5", 10, false)
        }
        0x0A00 | 0x0A01 | 0x0A10 | 0x0A11 => ("Corsair Vengeance Shugo DDR5", 10, false),
        0x0B00 | 0x0B01 => ("Corsair Vengeance RGB RS DDR5", 6, false),
        _ => ("Corsair RGB DRAM", 10, false),
    };
    Some((name, leds, rev, proto_ver))
}

/// Folded strip LED mapping for TeamGroup T-Force Xtreem ARGB DDR4 (15 LEDs).
#[inline]
pub fn xtreem_hw_index(logical: usize) -> usize {
    if (logical & 1) != 0 {
        14usize.saturating_sub(logical >> 1)
    } else {
        logical >> 1
    }
}

/// Pack a Corsair DRAM direct-mode packet into `(reg, word)` pairs for SMBus
/// hosts that do not support 32-byte block writes (such as Intel IMC).
pub fn encode_corsair_word_writes(pkt: &[u8]) -> Vec<(u8, u16)> {
    let mut out = Vec::new();
    let mut idx = 0usize;
    while idx < pkt.len() {
        let mut reg0 = if idx == 0 { 0x90u8 } else { 0xA0u8 };
        let mut reg1 = 0x00u8;
        let mut w0 = u16::from(pkt[idx]);
        idx += 1;
        if idx < pkt.len() {
            w0 |= u16::from(pkt[idx]) << 8;
            idx += 1;
        }
        if idx < pkt.len() {
            let b = pkt[idx];
            idx += 1;
            reg1 = 0xA0 | ((b & 0xF0) >> 4);
            reg0 |= b & 0x0F;
        }
        let mut w1 = 0u16;
        if idx < pkt.len() {
            w1 = u16::from(pkt[idx]);
            idx += 1;
        }
        if idx < pkt.len() {
            w1 |= u16::from(pkt[idx]) << 8;
            idx += 1;
        }
        out.push((reg0, w0));
        if reg1 != 0 {
            out.push((reg1, w1));
        }
    }
    out
}

fn trusted_pawnio_paths() -> Vec<PathBuf> {
    let mut paths = Vec::new();
    if let Some(pf) = std::env::var_os("ProgramFiles") {
        paths.push(PathBuf::from(pf).join("PawnIO").join("PawnIOLib.dll"));
    } else {
        paths.push(PathBuf::from(r"C:\Program Files\PawnIO\PawnIOLib.dll"));
    }
    if let Some(sr) = std::env::var_os("SystemRoot") {
        paths.push(PathBuf::from(sr).join("System32").join("PawnIOLib.dll"));
    }
    paths
}

pub fn is_pawnio_dll_installed() -> bool {
    trusted_pawnio_paths().into_iter().any(|p| p.is_file())
}

enum BusKind {
    Piix4(u64),
    I801,
    SkylakeImc(u64),
    Nct6793,
}

impl EneRam {
    /// Load PawnIO, auto-scan all SMBus host controllers (AMD PIIX4 Port 0 & 1,
    /// Intel I801, Intel IMC Bus 0 & 1, Nuvoton NCT6793), and probe all 6 safe
    /// RGB RAM families. Never panics if PawnIO or RAM is absent.
    pub fn open() -> Self {
        let mut loaded_lib: Option<Library> = None;
        let mut last_load_err = String::new();
        for path in trusted_pawnio_paths() {
            if !path.is_file() {
                continue;
            }
            match unsafe { Library::new(&path) } {
                Ok(lib) => {
                    loaded_lib = Some(lib);
                    break;
                }
                Err(e) => {
                    last_load_err = format!("{e}");
                }
            }
        }
        let Some(lib) = loaded_lib else {
            let msg = if last_load_err.is_empty() {
                "PawnIOLib.dll load failed (not installed)".into()
            } else {
                format!("PawnIOLib.dll load failed: {last_load_err}")
            };
            return Self::unavailable(msg);
        };

        let (open_fn, load_fn, exec_fn, close_fn) = {
            let syms = unsafe {
                (
                    lib.get::<PawnioOpen>(b"pawnio_open\0"),
                    lib.get::<PawnioLoad>(b"pawnio_load\0"),
                    lib.get::<PawnioExecute>(b"pawnio_execute\0"),
                    lib.get::<PawnioClose>(b"pawnio_close\0"),
                )
            };
            match syms {
                (Ok(o), Ok(l), Ok(e), Ok(c)) => (*o, *l, *e, *c),
                _ => return Self::unavailable("PawnIOLib exports missing".into()),
            }
        };

        let mut ram = Self {
            _lib: Some(lib),
            exec_fn: Some(exec_fn),
            close_fn: Some(close_fn),
            handle: std::ptr::null_mut(),
            handle_open: false,
            smbus_mutex: None,
            pawnio_ok: false,
            pawnio_error: String::new(),
            bus_name: String::new(),
            sticks: vec![StickInfo::absent(0x71), StickInfo::absent(0x73)],
            last_write: None,
            throttled: false,
        };

        match unsafe { CreateMutexW(None, false, SMBUS_MUTEX_NAME) } {
            Ok(h) if !h.0.is_null() => ram.smbus_mutex = Some(h),
            Ok(_) => {
                ram.pawnio_error = "SMBus mutex creation returned null handle".into();
                ram.mark_sticks_unavailable();
                return ram;
            }
            Err(e) => {
                ram.pawnio_error = format!("SMBus mutex unavailable: {e}");
                ram.mark_sticks_unavailable();
                return ram;
            }
        }

        let candidates: [(&str, &[u8], BusKind); 6] = [
            ("AMD PIIX4 (Port 0)", SMBUS_PIIX4_BIN, BusKind::Piix4(0)),
            ("AMD PIIX4 (Port 1)", SMBUS_PIIX4_BIN, BusKind::Piix4(1)),
            ("Intel I801", SMBUS_I801_BIN, BusKind::I801),
            ("Intel IMC (Bus 0)", SMBUS_SKYLAKE_IMC_BIN, BusKind::SkylakeImc(0)),
            ("Intel IMC (Bus 1)", SMBUS_SKYLAKE_IMC_BIN, BusKind::SkylakeImc(1)),
            ("Nuvoton NCT6793", SMBUS_NCT6793_BIN, BusKind::Nct6793),
        ];

        let mut last_err = String::new();
        let mut first_ok_bus: Option<String> = None;

        for (bus_label, bin, kind) in candidates {
            let mut handle: *mut c_void = std::ptr::null_mut();
            let hr = unsafe { open_fn(&mut handle) };
            if hr != 0 || handle.is_null() {
                last_err = format!("pawnio_open failed (0x{:08X})", hr as u32);
                break;
            }
            let hr_load = unsafe { load_fn(handle, bin.as_ptr(), bin.len()) };
            if hr_load != 0 {
                unsafe {
                    let _ = close_fn(handle);
                }
                last_err = format!("{bus_label} load failed (0x{:08X})", hr_load as u32);
                continue;
            }

            // Configure host bus port / index and optional sleep mode.
            let select_res = match kind {
                BusKind::Piix4(port) => {
                    let input = [port];
                    let mut out = [0u64; 1];
                    let mut ret = 0usize;
                    match SmbusGuard::acquire(ram.smbus_mutex) {
                        Ok(_g) => unsafe {
                            exec_fn(
                                handle,
                                c"ioctl_piix4_port_sel".as_ptr(),
                                input.as_ptr(),
                                1,
                                out.as_mut_ptr(),
                                1,
                                &mut ret,
                            )
                        },
                        Err(e) => e,
                    }
                }
                BusKind::SkylakeImc(idx) => {
                    let input = [idx];
                    let mut out = [0u64; 1];
                    let mut ret = 0usize;
                    match SmbusGuard::acquire(ram.smbus_mutex) {
                        Ok(_g) => unsafe {
                            exec_fn(
                                handle,
                                c"ioctl_smbus_index".as_ptr(),
                                input.as_ptr(),
                                1,
                                out.as_mut_ptr(),
                                1,
                                &mut ret,
                            )
                        },
                        Err(e) => e,
                    }
                }
                BusKind::I801 | BusKind::Nct6793 => 0,
            };
            if select_res != 0 {
                unsafe {
                    let _ = close_fn(handle);
                }
                last_err = format!("{bus_label} select failed (0x{:08X})", select_res as u32);
                continue;
            }

            // Prefer non-busy-spin sleep mode on PIIX4 / I801 / NCT6793 (best-effort).
            if !matches!(kind, BusKind::SkylakeImc(_)) {
                if let Ok(_g) = SmbusGuard::acquire(ram.smbus_mutex) {
                    let mode = [2u64]; // PAWNIO_SLEEPMODE_ALWAYSSLEEP
                    let mut ret = 0usize;
                    unsafe {
                        let _ = exec_fn(
                            handle,
                            c"ioctl_set_sleep_mode".as_ptr(),
                            mode.as_ptr(),
                            1,
                            std::ptr::null_mut(),
                            0,
                            &mut ret,
                        );
                    }
                }
            }

            if first_ok_bus.is_none() {
                first_ok_bus = Some(bus_label.to_string());
            }

            ram.handle = handle;
            ram.handle_open = true;
            ram.pawnio_ok = true;
            ram.bus_name = bus_label.into();
            ram.probe_all();
            if ram.sticks.iter().any(|s| s.present) {
                return ram;
            }
            ram.close_executor();
            ram.pawnio_ok = false;
        }

        if let Some(ok_bus) = first_ok_bus {
            // PawnIO itself loaded cleanly; the system simply has no RGB RAM modules.
            ram.pawnio_ok = true;
            ram.bus_name = ok_bus;
            ram.pawnio_error.clear();
            ram.sticks = vec![StickInfo::absent(0x71), StickInfo::absent(0x73)];
        } else {
            ram.pawnio_error = if last_err.is_empty() {
                "No compatible SMBus controller detected".into()
            } else {
                last_err
            };
            ram.mark_sticks_unavailable();
        }
        ram
    }

    fn unavailable(err: String) -> Self {
        let mut ram = Self {
            _lib: None,
            exec_fn: None,
            close_fn: None,
            handle: std::ptr::null_mut(),
            handle_open: false,
            smbus_mutex: None,
            pawnio_ok: false,
            pawnio_error: err,
            bus_name: String::new(),
            sticks: vec![StickInfo::absent(0x71), StickInfo::absent(0x73)],
            last_write: None,
            throttled: false,
        };
        ram.mark_sticks_unavailable();
        ram
    }

    fn close_executor(&mut self) {
        if self.handle_open && !self.handle.is_null() {
            if let Some(close_fn) = self.close_fn {
                unsafe {
                    let _ = close_fn(self.handle);
                }
            }
            self.handle_open = false;
            self.handle = std::ptr::null_mut();
        }
    }

    fn mark_sticks_unavailable(&mut self) {
        for s in &mut self.sticks {
            s.present = false;
            s.detail = if self.pawnio_error.is_empty() {
                format!("SMBus 0x{:02X} · not detected", s.addr7)
            } else {
                format!("SMBus 0x{:02X} · PawnIO unavailable", s.addr7)
            };
        }
    }

    fn execute_ioctl_raw(
        &mut self,
        name: &std::ffi::CStr,
        input: &[u64],
        out: &mut [u64],
    ) -> Result<usize, i32> {
        if !self.pawnio_ok || self.handle.is_null() {
            return Err(-1);
        }
        let Some(exec_fn) = self.exec_fn else {
            return Err(-1);
        };
        let mut ret = 0usize;
        let hr = unsafe {
            exec_fn(
                self.handle,
                name.as_ptr(),
                input.as_ptr(),
                input.len(),
                out.as_mut_ptr(),
                out.len(),
                &mut ret,
            )
        };
        if hr == 0 {
            Ok(ret)
        } else {
            Err(hr)
        }
    }

    fn xfer_raw(
        &mut self,
        addr7: u8,
        rw: u8,
        command: u8,
        protocol: u8,
        data: [u64; 5],
    ) -> Result<u64, i32> {
        let mut input = [0u64; 9];
        input[0] = addr7 as u64;
        input[1] = rw as u64;
        input[2] = command as u64;
        input[3] = protocol as u64;
        input[4..9].copy_from_slice(&data);
        let mut out = [0u64; 5];
        self.execute_ioctl_raw(c"ioctl_smbus_xfer", &input, &mut out)?;
        Ok(out[0])
    }

    fn smbus_write_word_raw(&mut self, addr7: u8, command: u8, word: u16) -> Result<(), i32> {
        let mut data = [0u64; 5];
        data[0] = word as u64;
        self.xfer_raw(addr7, I2C_SMBUS_WRITE, command, I2C_SMBUS_WORD_DATA, data)
            .map(|_| ())
    }

    fn smbus_read_word_raw(&mut self, addr7: u8, command: u8) -> Result<u16, i32> {
        let data = [0u64; 5];
        let out = self.xfer_raw(addr7, I2C_SMBUS_READ, command, I2C_SMBUS_WORD_DATA, data)?;
        Ok((out & 0xFFFF) as u16)
    }

    fn smbus_write_byte_raw(&mut self, addr7: u8, command: u8, value: u8) -> Result<(), i32> {
        let mut data = [0u64; 5];
        data[0] = value as u64;
        self.xfer_raw(addr7, I2C_SMBUS_WRITE, command, I2C_SMBUS_BYTE_DATA, data)
            .map(|_| ())
    }

    fn smbus_read_byte_raw(&mut self, addr7: u8, command: u8) -> Result<u8, i32> {
        let data = [0u64; 5];
        let out = self.xfer_raw(addr7, I2C_SMBUS_READ, command, I2C_SMBUS_BYTE_DATA, data)?;
        Ok((out & 0xFF) as u8)
    }

    fn fury_transaction<T>(
        &mut self,
        attempts: u32,
        mut f: impl FnMut(&mut Self) -> Result<T, i32>,
    ) -> Result<T, i32> {
        let mut last = ERR_MUTEX_UNAVAILABLE;
        for n in 1..=attempts {
            match SmbusGuard::acquire(self.smbus_mutex) {
                Ok(_guard) => match f(self) {
                    Ok(v) => return Ok(v),
                    Err(e) => last = e,
                },
                Err(e) => last = e,
            }
            if n < attempts {
                std::thread::sleep(FURY_DELAY * 3 * n);
            }
        }
        Err(last)
    }

    fn smbus_write_block_raw(&mut self, addr7: u8, command: u8, bytes: &[u8]) -> Result<(), i32> {
        if bytes.is_empty() || bytes.len() > 32 {
            return Err(-1);
        }
        let mut raw = [0u8; 40];
        raw[0] = bytes.len() as u8;
        raw[1..1 + bytes.len()].copy_from_slice(bytes);
        let mut data = [0u64; 5];
        for (i, cell) in data.iter_mut().enumerate() {
            let mut v = 0u64;
            for b in 0..8 {
                v |= (raw[i * 8 + b] as u64) << (b * 8);
            }
            *cell = v;
        }
        self.xfer_raw(addr7, I2C_SMBUS_WRITE, command, I2C_SMBUS_BLOCK_DATA, data)
            .map(|_| ())
    }

    fn ene_read_reg_locked(&mut self, addr7: u8, reg: u16) -> Result<u8, i32> {
        self.smbus_write_word_raw(addr7, 0x00, swap16(reg))?;
        self.smbus_read_byte_raw(addr7, 0x81)
    }

    fn ene_write_reg_locked(&mut self, addr7: u8, reg: u16, value: u8) -> Result<(), i32> {
        self.smbus_write_word_raw(addr7, 0x00, swap16(reg))?;
        self.smbus_write_byte_raw(addr7, 0x01, value)
    }

    fn ene_write_block_locked(&mut self, addr7: u8, reg: u16, bytes: &[u8]) -> Result<(), i32> {
        self.smbus_write_word_raw(addr7, 0x00, swap16(reg))?;
        if self.smbus_write_block_raw(addr7, 0x03, bytes).is_ok() {
            return Ok(());
        }
        // Fallback for hosts without SMBus block write support (e.g. Intel IMC / NCT6793).
        for (i, &b) in bytes.iter().enumerate() {
            self.ene_write_reg_locked(addr7, reg.wrapping_add(i as u16), b)?;
        }
        Ok(())
    }

    fn ene_read_reg(&mut self, addr7: u8, reg: u16) -> Result<u8, i32> {
        let _guard = SmbusGuard::acquire(self.smbus_mutex)?;
        self.ene_read_reg_locked(addr7, reg)
    }

    fn ene_write_reg(&mut self, addr7: u8, reg: u16, value: u8) -> Result<(), i32> {
        let _guard = SmbusGuard::acquire(self.smbus_mutex)?;
        self.ene_write_reg_locked(addr7, reg, value)
    }

    /// Strict 100% read-only test for ENE / Crucial counter table `0xA0..0xAF == 0x00..0x0F`.
    fn verify_ene_counter_table(&mut self, addr7: u8) -> bool {
        let Ok(_guard) = SmbusGuard::acquire(self.smbus_mutex) else {
            return false;
        };
        for i in 0u8..16u8 {
            match self.smbus_read_byte_raw(addr7, 0xA0 + i) {
                Ok(v) if v == i => {}
                _ => return false,
            }
        }
        true
    }

    /// Strict 100% read-only test for TeamGroup T-Force Xtreem (`0x90..=0xA0 == 0x10..=0x20`).
    fn verify_xtreem_counter_table(&mut self, addr7: u8) -> bool {
        let Ok(_guard) = SmbusGuard::acquire(self.smbus_mutex) else {
            return false;
        };
        for reg in 0x90u8..=0xA0u8 {
            match self.smbus_read_byte_raw(addr7, reg) {
                Ok(v) if v == reg - 0x80 => {}
                _ => return false,
            }
        }
        true
    }

    /// Strict 100% read-only test for Corsair Vengeance RGB DDR4 (`0xA0..0xAF == 0xBA`).
    fn verify_corsair_vengeance_sig(&mut self, addr7: u8) -> bool {
        let Ok(_guard) = SmbusGuard::acquire(self.smbus_mutex) else {
            return false;
        };
        for i in 0u8..16u8 {
            match self.smbus_read_byte_raw(addr7, 0xA0 + i) {
                Ok(0xBA) => {}
                _ => return false,
            }
        }
        true
    }

    fn probe_all(&mut self) {
        let mut found: Vec<StickInfo> = Vec::new();
        let mut claimed_addrs = [false; 128];

        // 1. Primary ENE Aura DDR4/DDR5 addresses (strict read-only 0xA0..0xAF check first!).
        for &addr in &ENE_PRIMARY_ADDRS {
            if found.len() >= MAX_STICKS {
                break;
            }
            if self.verify_ene_counter_table(addr) {
                if let Some(info) = self.probe_ene_stick(addr) {
                    claimed_addrs[addr as usize] = true;
                    found.push(info);
                }
            }
        }

        // 2. TeamGroup T-Force Xtreem ARGB DDR4 (strict 17-byte 0x90..=0xA0 check).
        if found.len() < MAX_STICKS {
            for &addr in &XTREEM_DRAM_ADDRS {
                if found.len() >= MAX_STICKS {
                    break;
                }
                if claimed_addrs[addr as usize] {
                    continue;
                }
                if self.verify_xtreem_counter_table(addr) {
                    let mut info = StickInfo {
                        addr7: addr,
                        present: true,
                        device_name: "T-Force Xtreem ARGB DDR4".into(),
                        leds: 15,
                        color_base: XTREEM_REG_COLOR,
                        reverse_leds: false,
                        proto: RamProto::TForceXtreem,
                        detail: String::new(),
                        last_error: String::new(),
                        consecutive_errors: 0,
                        last_rgb: Vec::new(),
                    };
                    info.detail = info.running_detail();
                    claimed_addrs[addr as usize] = true;
                    found.push(info);
                }
            }
        }

        // 3. Corsair Vengeance Pro / Dominator Platinum / Titanium DDR4 & DDR5.
        if found.len() < MAX_STICKS {
            for &addr in &CORSAIR_DRAM_ADDRS {
                if found.len() >= MAX_STICKS {
                    break;
                }
                if claimed_addrs[addr as usize] {
                    continue;
                }
                if let Some(info) = self.probe_corsair_stick(addr) {
                    claimed_addrs[addr as usize] = true;
                    found.push(info);
                }
            }
        }

        // 4. Original Corsair Vengeance RGB DDR4 (strict 16/16 0xBA signature).
        if found.len() < MAX_STICKS {
            for &addr in &CORSAIR_DRAM_ADDRS {
                if found.len() >= MAX_STICKS {
                    break;
                }
                if claimed_addrs[addr as usize] {
                    continue;
                }
                if self.verify_corsair_vengeance_sig(addr) {
                    let mut info = StickInfo {
                        addr7: addr,
                        present: true,
                        device_name: "Corsair Vengeance RGB DDR4".into(),
                        leds: 1,
                        color_base: 0,
                        reverse_leds: false,
                        proto: RamProto::CorsairVengeance,
                        detail: String::new(),
                        last_error: String::new(),
                        consecutive_errors: 0,
                        last_rgb: Vec::new(),
                    };
                    info.detail = info.running_detail();
                    claimed_addrs[addr as usize] = true;
                    found.push(info);
                }
            }
        }

        // 5. Crucial Ballistix RGB DDR4 (strict 0xA0..0xAF + "Micron" check).
        if found.len() < MAX_STICKS {
            for &addr in &CRUCIAL_DRAM_ADDRS {
                if found.len() >= MAX_STICKS {
                    break;
                }
                if claimed_addrs[addr as usize] {
                    continue;
                }
                if let Some(info) = self.probe_crucial_stick(addr) {
                    claimed_addrs[addr as usize] = true;
                    found.push(info);
                }
            }
        }

        // 6. Extended ENE Aura DRAM addresses (strict 0xA0..0xAF + DRAM-only chip ID check).
        if found.len() < MAX_STICKS {
            for &addr in &ENE_EXTRA_ADDRS {
                if found.len() >= MAX_STICKS {
                    break;
                }
                if claimed_addrs[addr as usize] {
                    continue;
                }
                if self.verify_ene_counter_table(addr) {
                    if let Some(info) = self.probe_ene_stick(addr) {
                        claimed_addrs[addr as usize] = true;
                        found.push(info);
                    }
                }
            }
        }

        // 7. Kingston Fury DDR5 (0x60..0x67) & DDR4 (0x58..0x5F) — only when no other RAM found,
        //    and gated on corresponding SPD slot presence (0x50..0x57) so non-RAM I2C devices
        //    on secondary buses are never probed with Fury transfer writes.
        if found.is_empty() {
            let mut spd_present = [false; 8];
            for (slot, flag) in spd_present.iter_mut().enumerate() {
                let spd_addr = 0x50u8 + slot as u8;
                if let Ok(_g) = SmbusGuard::acquire(self.smbus_mutex) {
                    if let Ok(b) = self.smbus_read_byte_raw(spd_addr, 0x00) {
                        *flag = b != 0xFF;
                    }
                }
            }
            if spd_present.iter().any(|&p| p) {
                for _pass in 0..2 {
                    if found.len() >= 2 {
                        break;
                    }
                    for (slot, &addr) in KINGSTON_DDR5_ADDRS.iter().enumerate() {
                        if found.len() >= MAX_STICKS || claimed_addrs[addr as usize] || !spd_present[slot] {
                            continue;
                        }
                        if let Some(info) = self.probe_kingston_fury_stick(addr, true) {
                            claimed_addrs[addr as usize] = true;
                            found.push(info);
                        }
                    }
                    for (slot, &addr) in KINGSTON_DDR4_ADDRS.iter().enumerate() {
                        if found.len() >= MAX_STICKS || claimed_addrs[addr as usize] || !spd_present[slot] {
                            continue;
                        }
                        if let Some(info) = self.probe_kingston_fury_stick(addr, false) {
                            claimed_addrs[addr as usize] = true;
                            found.push(info);
                        }
                    }
                }
            }
        }

        while found.len() < 2 {
            let fallback_addr = if found.is_empty() { 0x71 } else { 0x73 };
            let mut s = StickInfo::absent(fallback_addr);
            if !self.pawnio_ok {
                s.detail = format!("SMBus 0x{fallback_addr:02X} · PawnIO unavailable");
            }
            found.push(s);
        }
        self.sticks = found;

        // Initialize volatile Direct mode for each detected stick family.
        for idx in 0..self.sticks.len() {
            if !self.sticks[idx].present {
                continue;
            }
            let addr = self.sticks[idx].addr7;
            let proto = self.sticks[idx].proto;
            let mut err_msg: Option<String> = None;

            match proto {
                RamProto::EneV1 | RamProto::EneV2 => {
                    if let Err(e) = self.ene_write_reg(addr, REG_DIRECT_MODE, 0x01) {
                        err_msg = Some(format!("0x8020 write err {e}"));
                    }
                    let _ = self.ene_write_reg(addr, REG_DIRECT_MODE_2, 0x01);
                    if let Err(e) = self.ene_write_reg(addr, REG_ENE_APPLY, 0x01) {
                        if err_msg.is_none() {
                            err_msg = Some(format!("0x80A0 apply err {e}"));
                        }
                    }
                }
                RamProto::TForceXtreem => {
                    if let Err(e) = self.ene_write_reg(addr, XTREEM_REG_DIRECT, 0x01) {
                        err_msg = Some(format!("xtreem direct err {e}"));
                    }
                    let _ = self.ene_write_reg(addr, XTREEM_REG_APPLY, 0x01);
                }
                RamProto::KingstonFury => {
                    let init = self.fury_transaction(FURY_INIT_ATTEMPTS, |s| {
                        s.smbus_write_byte_raw(addr, FURY_REG_APPLY, FURY_BEGIN_TRANSFER)?;
                        std::thread::sleep(FURY_DELAY);
                        let mode = s
                            .smbus_write_byte_raw(addr, FURY_REG_MODE, FURY_MODE_DIRECT)
                            .and_then(|()| {
                                s.smbus_write_byte_raw(addr, FURY_REG_BRIGHTNESS, 100)
                            });
                        let _ = s.smbus_write_byte_raw(addr, FURY_REG_APPLY, FURY_END_TRANSFER);
                        std::thread::sleep(FURY_DELAY);
                        mode
                    });
                    if let Err(e) = init {
                        err_msg = Some(format!("fury direct mode err {e}"));
                    }
                }
                RamProto::CorsairDram
                | RamProto::CorsairVengeance
                | RamProto::CrucialBallistix => {}
            }

            let s = &mut self.sticks[idx];
            s.consecutive_errors = 0;
            match err_msg {
                Some(msg) => {
                    s.present = false;
                    s.last_error = msg.clone();
                    s.detail = format!("SMBus 0x{:02X} · init failed: {}", s.addr7, msg);
                }
                None => {
                    s.last_error.clear();
                    s.detail = s.running_detail();
                }
            }
        }
    }

    fn probe_ene_stick(&mut self, addr7: u8) -> Option<StickInfo> {
        // Reject Crucial Ballistix ("Micron" at 0x1030) so Crucial driver claims it.
        let mut maybe_micron = [0u8; 6];
        if maybe_micron
            .iter_mut()
            .enumerate()
            .all(|(i, slot)| match self.ene_read_reg(addr7, CRUCIAL_REG_MICRON_2 + i as u16) {
                Ok(v) => {
                    *slot = v;
                    true
                }
                Err(_) => false,
            })
            && &maybe_micron == b"Micron"
        {
            return None;
        }

        let mut name_bytes = Vec::new();
        let mut ok_reads = 0usize;
        for i in 0..16u16 {
            match self.ene_read_reg(addr7, REG_DEVICE_NAME + i) {
                Ok(v) => {
                    ok_reads += 1;
                    if v != 0 {
                        name_bytes.push(v);
                    }
                }
                Err(_) => {
                    if ok_reads == 0 {
                        break;
                    }
                }
            }
        }
        if ok_reads == 0 || (!name_bytes.is_empty() && name_bytes.iter().all(|&b| b == 0xFF)) {
            return None;
        }
        let device_name: String = name_bytes
            .iter()
            .filter(|&&b| (0x20..0x7F).contains(&b))
            .map(|&b| b as char)
            .collect();
        let device_name = device_name.trim().to_string();
        if device_name.is_empty() {
            return None;
        }

        let (proto, color_base) = proto_from_ene_dram_name(&device_name)?;

        let mut leds = 0u32;
        for attempt in 0..20 {
            let a = self.ene_read_reg(addr7, REG_CONFIG_TABLE + 0x02);
            std::thread::sleep(Duration::from_millis(10));
            let b = self.ene_read_reg(addr7, REG_CONFIG_TABLE + 0x03);
            std::thread::sleep(Duration::from_millis(10));
            if let (Ok(x), Ok(y)) = (a, b) {
                let count = u32::from(x.max(y));
                if (1..=32).contains(&count) {
                    leds = count;
                    if count != 5 || attempt >= 4 {
                        break;
                    }
                }
            }
        }
        if leds == 0 || leds > 32 {
            leds = 8;
        }
        let mut info = StickInfo {
            addr7,
            present: true,
            device_name,
            leds,
            color_base,
            reverse_leds: false,
            proto,
            detail: String::new(),
            last_error: String::new(),
            consecutive_errors: 0,
            last_rgb: Vec::new(),
        };
        info.detail = info.running_detail();
        Some(info)
    }

    /// Strict signature + 32-byte `ReadDeviceInfo()` + CRC-8 probe for Corsair DRAM
    /// (Vengeance RGB Pro/SL/RS/DDR5/Shugo, Dominator Platinum/Titanium DDR4 & DDR5).
    fn probe_corsair_stick(&mut self, addr7: u8) -> Option<StickInfo> {
        let (sig1, sig2) = {
            let _guard = SmbusGuard::acquire(self.smbus_mutex).ok()?;
            let s1 = self.smbus_read_byte_raw(addr7, CORSAIR_REG_SIG_1).ok()?;
            let s2 = self.smbus_read_byte_raw(addr7, CORSAIR_REG_SIG_2).ok()?;
            (s1, s2)
        };
        if !matches!(sig1, 0x1A..=0x1C) || !matches!(sig2, 0x01 | 0x03 | 0x04) {
            return None;
        }

        // Read 32-byte Corsair device info block + CRC-8 checksum to read true protocol_version.
        let mut dev_info = [0u8; 32];
        let crc = {
            let _guard = SmbusGuard::acquire(self.smbus_mutex).ok()?;
            self.smbus_write_byte_raw(addr7, CORSAIR_REG_GET_DEVICE_INFO, 0x00).ok()?;
            self.smbus_write_byte_raw(addr7, CORSAIR_REG_BINARY_START, 0x00).ok()?;
            for slot in &mut dev_info {
                *slot = self.smbus_read_byte_raw(addr7, CORSAIR_REG_BINARY_DATA).ok()?;
            }
            self.smbus_read_byte_raw(addr7, CORSAIR_REG_CHECKSUM).ok()?
        };
        if crc8_smbus(&dev_info) != crc {
            return None;
        }
        let (name, leds, reverse_leds, proto_ver) = parse_corsair_device_info(&dev_info)?;
        // Only protocol >= 4 supports volatile direct per-LED streaming without NVRAM wear.
        if proto_ver < 4 {
            return None;
        }
        let mut info = StickInfo {
            addr7,
            present: true,
            device_name: name.into(),
            leds,
            color_base: 0,
            reverse_leds,
            proto: RamProto::CorsairDram,
            detail: String::new(),
            last_error: String::new(),
            consecutive_errors: 0,
            last_rgb: Vec::new(),
        };
        info.detail = info.running_detail();
        Some(info)
    }

    fn probe_crucial_stick(&mut self, addr7: u8) -> Option<StickInfo> {
        if !self.verify_ene_counter_table(addr7) {
            return None;
        }
        let mut is_micron = false;
        for base in [CRUCIAL_REG_MICRON_1, CRUCIAL_REG_MICRON_2] {
            let mut buf = [0u8; 6];
            let mut ok = true;
            for (i, slot) in buf.iter_mut().enumerate() {
                match self.ene_read_reg(addr7, base + i as u16) {
                    Ok(v) => *slot = v,
                    Err(_) => {
                        ok = false;
                        break;
                    }
                }
            }
            if ok && &buf == b"Micron" {
                is_micron = true;
                break;
            }
        }
        if !is_micron {
            return None;
        }
        let mut info = StickInfo {
            addr7,
            present: true,
            device_name: "Crucial Ballistix RGB".into(),
            leds: 8,
            color_base: CRUCIAL_REG_DIRECT_R,
            reverse_leds: false,
            proto: RamProto::CrucialBallistix,
            detail: String::new(),
            last_error: String::new(),
            consecutive_errors: 0,
            last_rgb: Vec::new(),
        };
        info.detail = info.running_detail();
        Some(info)
    }

    fn probe_kingston_fury_stick(&mut self, addr7: u8, is_ddr5: bool) -> Option<StickInfo> {
        self.fury_transaction(FURY_DETECT_ATTEMPTS, |s| s.smbus_read_byte_raw(addr7, 0x00))
            .ok()?;

        let (sig_ok, model_code) = self
            .fury_transaction(FURY_DETECT_ATTEMPTS, |s| {
                s.smbus_write_byte_raw(addr7, FURY_REG_APPLY, FURY_BEGIN_TRANSFER)?;
                std::thread::sleep(FURY_DELAY);
                let res = (|| {
                    for (i, &want) in b"FURY".iter().enumerate() {
                        let w = s.smbus_read_word_raw(addr7, (i + 1) as u8)?;
                        std::thread::sleep(FURY_DELAY);
                        if w == 0xFFFF {
                            return Err(-2);
                        }
                        if ((w >> 8) as u8) != want {
                            return Ok((false, None));
                        }
                    }
                    let model = s.smbus_read_word_raw(addr7, FURY_REG_MODEL)?;
                    std::thread::sleep(FURY_DELAY);
                    if model == 0xFFFF {
                        return Err(-2);
                    }
                    Ok((true, Some((model >> 8) as u8)))
                })();
                let _ = s.smbus_write_byte_raw(addr7, FURY_REG_APPLY, FURY_END_TRANSFER);
                std::thread::sleep(FURY_DELAY);
                res
            })
            .ok()?;

        if !sig_ok {
            return None;
        }
        let code = model_code?;
        let valid_model = if is_ddr5 {
            matches!(code, 0x10 | 0x11 | 0x12 | 0x13 | 0x15)
        } else {
            matches!(code, 0x21 | 0x23)
        };
        if !valid_model {
            return None;
        }

        let name = match code {
            0x10 => "Kingston Fury Beast DDR5",
            0x11 => "Kingston Fury Renegade DDR5",
            0x12 => "Kingston Fury Beast White DDR5",
            0x13 => "Kingston Fury DDR5 (Rev 0x13)",
            0x15 => "Kingston Fury Beast V2 DDR5",
            0x21 => "Kingston Fury Beast White DDR4",
            0x23 => "Kingston Fury Beast DDR4",
            _ => "Kingston Fury RGB",
        };
        let leds = if is_ddr5 { 12 } else { 10 };
        let mut info = StickInfo {
            addr7,
            present: true,
            device_name: name.into(),
            leds,
            color_base: 0,
            reverse_leds: false,
            proto: RamProto::KingstonFury,
            detail: String::new(),
            last_error: String::new(),
            consecutive_errors: 0,
            last_rgb: Vec::new(),
        };
        info.detail = info.running_detail();
        Some(info)
    }

    pub fn was_throttled(&self) -> bool {
        self.throttled
    }

    pub fn send_frame(&mut self, ram1: &[[u8; 3]], ram2: &[[u8; 3]]) -> bool {
        self.send_frame_inner(ram1, ram2, false)
    }

    pub fn send_blackout(&mut self) -> bool {
        let zeros = [[0u8; 3]; 32];
        self.send_frame_inner(&zeros, &zeros, true)
    }

    fn send_frame_inner(&mut self, ram1: &[[u8; 3]], ram2: &[[u8; 3]], force: bool) -> bool {
        if !self.pawnio_ok {
            return false;
        }
        let has_fury = self
            .sticks
            .iter()
            .any(|s| s.present && s.proto == RamProto::KingstonFury);
        let min_interval = if has_fury {
            FURY_MIN_FRAME_INTERVAL
        } else {
            RAM_MIN_FRAME_INTERVAL
        };
        let now = Instant::now();
        if !force {
            if let Some(last) = self.last_write {
                if now.duration_since(last) < min_interval {
                    self.throttled = true;
                    return true;
                }
            }
        }
        self.throttled = false;
        let mut any = false;
        for idx in 0..self.sticks.len() {
            if !self.sticks[idx].present {
                continue;
            }
            let addr = self.sticks[idx].addr7;
            let base = self.sticks[idx].color_base;
            let reverse_leds = self.sticks[idx].reverse_leds;
            let proto = self.sticks[idx].proto;
            let leds = self.sticks[idx].leds.clamp(1, 32) as usize;
            let src = if idx % 2 == 0 { ram1 } else { ram2 };

            let colors: Vec<[u8; 3]> = (0..leds)
                .map(|i| src.get(i).copied().unwrap_or([0, 0, 0]))
                .collect();

            let err_msg: Option<String> = match proto {
                RamProto::EneV1 | RamProto::EneV2 => {
                    // ENE Aura RAM expects R, B, G byte ordering; Direct mode needs no per-frame apply.
                    let mut data = Vec::with_capacity(leds * 3);
                    for c in &colors {
                        data.push(c[0]);
                        data.push(c[2]);
                        data.push(c[1]);
                    }
                    match SmbusGuard::acquire(self.smbus_mutex) {
                        Ok(_guard) => {
                            let mut err = None;
                            let mut offset = 0usize;
                            while offset < data.len() {
                                let len = (data.len() - offset).min(15);
                                let reg = base.wrapping_add(offset as u16);
                                if let Err(e) = self.ene_write_block_locked(
                                    addr,
                                    reg,
                                    &data[offset..offset + len],
                                ) {
                                    err = Some(format!("write block err {e}"));
                                    break;
                                }
                                offset += len;
                            }
                            err
                        }
                        Err(e) => Some(format!("mutex err {e}")),
                    }
                }
                RamProto::TForceXtreem => {
                    let mut folded = [[0u8; 3]; 15];
                    for (i, c) in colors.iter().enumerate().take(15) {
                        folded[xtreem_hw_index(i)] = *c;
                    }
                    match SmbusGuard::acquire(self.smbus_mutex) {
                        Ok(_guard) => {
                            let mut err = None;
                            for (i, c) in folded.iter().enumerate() {
                                let rbg = [c[0], c[2], c[1]];
                                let reg = XTREEM_REG_COLOR.wrapping_add((i * 3) as u16);
                                if let Err(e) = self.ene_write_block_locked(addr, reg, &rbg) {
                                    err = Some(format!("xtreem write err {e}"));
                                    break;
                                }
                            }
                            err
                        }
                        Err(e) => Some(format!("mutex err {e}")),
                    }
                }
                RamProto::CorsairDram => {
                    let ordered: Vec<[u8; 3]> = if reverse_leds {
                        colors.iter().rev().copied().collect()
                    } else {
                        colors.clone()
                    };
                    let pkt = build_corsair_dram_packet(&ordered);
                    match SmbusGuard::acquire(self.smbus_mutex) {
                        Ok(_guard) => {
                            let first = pkt.len().min(32);
                            let blk_ok = self
                                .smbus_write_block_raw(addr, CORSAIR_REG_COLOR_BLOCK_1, &pkt[..first])
                                .and_then(|()| {
                                    if pkt.len() > 32 {
                                        self.smbus_write_block_raw(
                                            addr,
                                            CORSAIR_REG_COLOR_BLOCK_2,
                                            &pkt[32..],
                                        )
                                    } else {
                                        Ok(())
                                    }
                                });
                            if blk_ok.is_ok() {
                                None
                            } else {
                                // Word-write fallback for Intel IMC / non-block SMBus hosts.
                                let words = encode_corsair_word_writes(&pkt);
                                let mut err = None;
                                for (reg, word) in words {
                                    if let Err(e) = self.smbus_write_word_raw(addr, reg, word) {
                                        err = Some(format!("corsair word err {e}"));
                                        break;
                                    }
                                }
                                err
                            }
                        }
                        Err(e) => Some(format!("mutex err {e}")),
                    }
                }
                RamProto::CorsairVengeance => {
                    if !force && self.sticks[idx].last_rgb == colors {
                        any = true;
                        continue;
                    }
                    let [r, g, b] = colors[0];
                    let res = match SmbusGuard::acquire(self.smbus_mutex) {
                        Ok(_guard) => self
                            .smbus_write_byte_raw(addr, 0xA4, 0x00)
                            .and_then(|()| self.smbus_write_byte_raw(addr, 0xB0, r))
                            .and_then(|()| self.smbus_write_byte_raw(addr, 0xB1, g))
                            .and_then(|()| self.smbus_write_byte_raw(addr, 0xB2, b))
                            .and_then(|()| self.smbus_write_byte_raw(addr, 0xA6, 0x00)),
                        Err(e) => Err(e),
                    };
                    match res {
                        Ok(()) => {
                            self.sticks[idx].last_rgb = colors;
                            None
                        }
                        Err(e) => Some(format!("vengeance err {e}")),
                    }
                }
                RamProto::CrucialBallistix => {
                    let mut r_blk = [0u8; 8];
                    let mut g_blk = [0u8; 8];
                    let mut b_blk = [0u8; 8];
                    for i in 0..leds.min(8) {
                        r_blk[i] = colors[i][0];
                        g_blk[i] = colors[i][1];
                        b_blk[i] = colors[i][2];
                    }
                    match SmbusGuard::acquire(self.smbus_mutex) {
                        Ok(_guard) => self
                            .ene_write_block_locked(addr, CRUCIAL_REG_DIRECT_R, &r_blk)
                            .and_then(|()| {
                                self.ene_write_block_locked(addr, CRUCIAL_REG_DIRECT_G, &g_blk)
                            })
                            .and_then(|()| {
                                self.ene_write_block_locked(addr, CRUCIAL_REG_DIRECT_B, &b_blk)
                            })
                            .err()
                            .map(|e| format!("crucial write err {e}")),
                        Err(e) => Some(format!("mutex err {e}")),
                    }
                }
                RamProto::KingstonFury => {
                    if !force && self.sticks[idx].last_rgb == colors {
                        any = true;
                        continue;
                    }
                    let res = self.fury_transaction(FURY_FRAME_ATTEMPTS, |s| {
                        s.smbus_write_byte_raw(addr, FURY_REG_APPLY, FURY_BEGIN_TRANSFER)?;
                        std::thread::sleep(FURY_DELAY);
                        let mut r = Ok(());
                        for (i, c) in colors.iter().enumerate().take(12) {
                            let base_reg = FURY_REG_BASE_RED + (i as u8) * 3;
                            r = s
                                .smbus_write_byte_raw(addr, base_reg, c[0])
                                .and_then(|()| s.smbus_write_byte_raw(addr, base_reg + 1, c[1]))
                                .and_then(|()| s.smbus_write_byte_raw(addr, base_reg + 2, c[2]));
                            if r.is_err() {
                                break;
                            }
                        }
                        let _ = s.smbus_write_byte_raw(addr, FURY_REG_APPLY, FURY_END_TRANSFER);
                        std::thread::sleep(FURY_DELAY);
                        r
                    });
                    match res {
                        Ok(()) => {
                            self.sticks[idx].last_rgb = colors;
                            None
                        }
                        Err(e) => Some(format!("fury write err {e}")),
                    }
                }
            };

            match err_msg {
                None => {
                    any = true;
                    let s = &mut self.sticks[idx];
                    s.consecutive_errors = 0;
                    s.last_error.clear();
                    s.detail = s.running_detail();
                }
                Some(msg) => {
                    let s = &mut self.sticks[idx];
                    s.consecutive_errors = s.consecutive_errors.saturating_add(1);
                    s.last_error = msg.clone();
                    if s.consecutive_errors >= RAM_WRITE_ERROR_THRESHOLD {
                        s.present = false;
                        s.detail = format!(
                            "SMBus 0x{:02X} · offline after {} write errors ({})",
                            s.addr7, s.consecutive_errors, msg
                        );
                    } else {
                        s.detail = format!(
                            "SMBus 0x{:02X} · write error ({}/{}): {}",
                            s.addr7, s.consecutive_errors, RAM_WRITE_ERROR_THRESHOLD, msg
                        );
                    }
                }
            }
        }
        self.last_write = Some(now);
        any
    }
}

pub fn build_corsair_dram_packet(colors: &[[u8; 3]]) -> Vec<u8> {
    let n = colors.len().clamp(1, 16);
    let mut pkt = Vec::with_capacity(n * 3 + 2);
    pkt.push(n as u8);
    for c in &colors[..n] {
        pkt.push(c[0]);
        pkt.push(c[1]);
        pkt.push(c[2]);
    }
    let crc = crc8_smbus(&pkt);
    pkt.push(crc);
    pkt
}

impl Drop for EneRam {
    fn drop(&mut self) {
        self.close_executor();
        if let Some(h) = self.smbus_mutex.take() {
            unsafe {
                let _ = CloseHandle(h);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crc8_smbus_matches_standard_vector() {
        assert_eq!(crc8_smbus(b"123456789"), 0xF4);
        assert_eq!(crc8_smbus(&[]), 0x00);
    }

    #[test]
    fn corsair_dram_packet_encodes_count_rgb_and_crc() {
        let colors = [[255, 0, 128], [10, 20, 30]];
        let pkt = build_corsair_dram_packet(&colors);
        assert_eq!(pkt.len(), 2 * 3 + 2);
        assert_eq!(pkt[0], 2);
        assert_eq!(&pkt[1..7], &[255, 0, 128, 10, 20, 30]);
        assert_eq!(pkt[7], crc8_smbus(&pkt[..7]));
    }

    #[test]
    fn corsair_device_info_parses_dominator_titanium_and_protocol() {
        let mut info = [0u8; 32];
        info[0..2].copy_from_slice(&0x1B1Cu16.to_le_bytes());
        info[2..4].copy_from_slice(&0x0800u16.to_le_bytes());
        info[28] = 4;
        let (name, leds, rev, ver) = parse_corsair_device_info(&info).unwrap();
        assert_eq!(name, "Corsair Dominator Titanium RGB DDR5");
        assert_eq!(leds, 12);
        assert!(rev);
        assert_eq!(ver, 4);
    }

    #[test]
    fn ene_dram_name_filter_rejects_motherboard_and_gpu_chips() {
        assert!(proto_from_ene_dram_name("AUDA0-E6K5-0101").is_some());
        assert!(proto_from_ene_dram_name("DIMM_LED-0102").is_some());
        assert!(proto_from_ene_dram_name("LED-0116").is_none());
        assert!(proto_from_ene_dram_name("AUMA0-E6K5-0107").is_none());
    }

    #[test]
    fn xtreem_folded_index_covers_all_15_leds_bijectively() {
        let mut seen = [false; 15];
        for i in 0..15 {
            seen[xtreem_hw_index(i)] = true;
        }
        assert!(seen.iter().all(|&x| x));
        assert_eq!(xtreem_hw_index(0), 0);
        assert_eq!(xtreem_hw_index(1), 14);
        assert_eq!(xtreem_hw_index(2), 1);
    }

    #[test]
    fn corsair_word_fallback_packs_5_bytes_per_pair() {
        let words = encode_corsair_word_writes(&[0x01, 0x02, 0x34, 0x05, 0x06]);
        assert_eq!(words, vec![(0x94, 0x0201), (0xA3, 0x0605)]);
    }

    #[test]
    fn swap16_swaps_register_bytes() {
        assert_eq!(swap16(0x8020), 0x2080);
        assert_eq!(swap16(0x1000), 0x0010);
    }
}
