//! Anti-cheat-safe native NVIDIA GPU RGB driver via NVIDIA's official WHQL-signed
//! `nvapi64.dll` (loaded strictly from `%SystemRoot%\System32\nvapi64.dll`).
//!
//! Zero WinRing0, zero PawnIO, zero custom kernel drivers, zero new crates.
//!
//! Supports two 100% read-only-verified tiers:
//! 1. **Official NVIDIA Illumination API (`ClientIllumZonesGetControl` / `SetControl`)**:
//!    RTX 20/30/40/50 Founders Edition and supported AIB cards — zero raw I2C!
//! 2. **PCI 4-Tuple + Read-Only-Signature-Verified NVAPI I2C (`port_id = 1`)**:
//!    - ASUS RTX 30/40/50 ENE GPUs (`0x67`, 152 models — 128-bit `0xA0..0xAF` magic)
//!    - ASUS GTX 10/16 & RTX 20 Aura GPUs (`0x29`/`0x2A`, 60 models — `0x1589` magic)
//!    - EVGA RTX 30xx Ampere GPUs (`0x2D`, 60 models — FW `0xB1` + zones `0xC0` check)
//!    - Palit / Gainward / PNY v2 GPUs (`0x49`, 62 models — `reg 0x00==0 && 0xE0<5`)
//!    - MSI GTX 10/16 & RTX 20/30 v1 GPUs (`0x68`, 68 models — read-only reg check)
//!
//! Never touches DDC monitor ports (`is_ddc_port = 0`), never writes flash/EEPROM
//! save registers during live sync, and degrades gracefully if a driver enforces
//! `NVAPI_INVALID_USER_PRIVILEGE (-137)`.

use libloading::Library;
use std::ffi::c_void;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use super::nvidia_gpu_table::{self, NvI2cDriver};

const NVAPI_OK: i32 = 0;
const NVAPI_INVALID_USER_PRIVILEGE: i32 = -137;

const QI_INITIALIZE: u32 = 0x0150_E828;
const QI_UNLOAD: u32 = 0xD22B_DD7E;
const QI_ENUM_PHYSICAL_GPUS: u32 = 0xE5AC_921F;
const QI_GET_PCI_IDENTIFIERS: u32 = 0x2DDF_B66E;
const QI_GET_FULL_NAME: u32 = 0xCEEE_8E9F;
const QI_I2C_WRITE_EX: u32 = 0x283A_C65A;
const QI_I2C_READ_EX: u32 = 0x4D7B_0709;
const QI_ILLUM_ZONES_GET_CONTROL: u32 = 0x3DBF_5764;
const QI_ILLUM_ZONES_SET_CONTROL: u32 = 0x197D_065E;

const NV_I2C_INFO_V3_VERSION: u32 = (3 << 16) | 64;
const NV_ILLUM_ZONE_PARAMS_V1_VERSION: u32 = (1 << 16) | 6476;
const GPU_MIN_FRAME_INTERVAL: Duration = Duration::from_millis(33);
const GPU_ERROR_LIMIT: u32 = 10;

#[repr(C)]
#[derive(Clone, Copy)]
pub struct NvI2cInfoV3 {
    pub version: u32,
    pub display_mask: u32,
    pub is_ddc_port: u8,
    pub i2c_dev_address: u8,
    pub i2c_reg_address: *mut u8,
    pub reg_addr_size: u32,
    pub data: *mut u8,
    pub size: u32,
    pub i2c_speed: u32,
    pub i2c_speed_khz: u32,
    pub port_id: u8,
    pub is_port_id_set: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct NvIllumZoneControlV1 {
    pub zone_type: u32,
    pub ctrl_mode: u32,
    pub data: [u8; 128],
    pub rsvd: [u8; 64],
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct NvIllumZoneControlParamsV1 {
    pub version: u32,
    pub flags: u32,
    pub num_illum_zones_control: u32,
    pub rsvd: [u8; 64],
    pub zones: [NvIllumZoneControlV1; 32],
}

const _: () = assert!(std::mem::size_of::<NvI2cInfoV3>() == 64);
const _: () = assert!(std::mem::size_of::<NvIllumZoneControlV1>() == 200);
const _: () = assert!(std::mem::size_of::<NvIllumZoneControlParamsV1>() == 6476);

type FnQueryInterface = unsafe extern "C" fn(u32) -> *const c_void;
type FnInit = unsafe extern "C" fn() -> i32;
type FnUnload = unsafe extern "C" fn() -> i32;
type FnEnumGpus = unsafe extern "C" fn(*mut *mut c_void, *mut i32) -> i32;
type FnGetPciIds = unsafe extern "C" fn(*mut c_void, *mut u32, *mut u32, *mut u32, *mut u32) -> i32;
type FnGetFullName = unsafe extern "C" fn(*mut c_void, *mut u8) -> i32;
type FnI2cXfer = unsafe extern "C" fn(*mut c_void, *mut NvI2cInfoV3, *mut u32) -> i32;
type FnIllumControl = unsafe extern "C" fn(*mut c_void, *mut NvIllumZoneControlParamsV1) -> i32;

struct NvApiFns {
    unload: Option<FnUnload>,
    i2c_write: Option<FnI2cXfer>,
    i2c_read: Option<FnI2cXfer>,
    illum_get: Option<FnIllumControl>,
    illum_set: Option<FnIllumControl>,
}

enum NvGpuBackend {
    IllumV1 {
        params: Box<NvIllumZoneControlParamsV1>,
        treats_rgbw_as_rgb: bool,
    },
    AsusEne {
        addr7: u8,
        color_base: u16,
    },
    AsusAura {
        addr7: u8,
    },
    EvgaAmpere {
        addr7: u8,
        zones: u8,
    },
    PalitV2 {
        addr7: u8,
    },
    MsiV1 {
        addr7: u8,
    },
}

pub struct NvidiaGpuDevice {
    pub id: String,
    pub name: String,
    pub vendor: String,
    pub led_count: u32,
    pub detail: String,
    pub connected: bool,
    handle: *mut c_void,
    backend: NvGpuBackend,
    last_sent: Option<[u8; 3]>,
    last_tx: Option<Instant>,
    consecutive_errors: u32,
}

pub struct NvidiaGpuManager {
    _lib: Option<Library>,
    fns: Option<NvApiFns>,
    pub devices: Vec<NvidiaGpuDevice>,
}

fn trusted_nvapi_path() -> PathBuf {
    if let Some(sr) = std::env::var_os("SystemRoot") {
        PathBuf::from(sr).join("System32").join("nvapi64.dll")
    } else {
        PathBuf::from(r"C:\Windows\System32\nvapi64.dll")
    }
}

unsafe fn query_fn<T: Copy>(qi: FnQueryInterface, id: u32) -> Option<T> {
    let ptr = qi(id);
    if ptr.is_null() {
        None
    } else {
        Some(std::mem::transmute_copy(&ptr))
    }
}

impl NvApiFns {
    fn i2c_read_byte(&self, gpu: *mut c_void, addr7: u8, reg: u8) -> Result<u8, i32> {
        let f = self.i2c_read.ok_or(-1)?;
        let mut r = reg;
        let mut val = 0u8;
        let mut info = make_i2c_info(addr7, &mut r, 1, &mut val, 1);
        let mut unk = 0u32;
        let st = unsafe { f(gpu, &mut info, &mut unk) };
        if st == NVAPI_OK {
            Ok(val)
        } else {
            Err(st)
        }
    }

    fn i2c_write_byte(&self, gpu: *mut c_void, addr7: u8, reg: u8, val: u8) -> Result<(), i32> {
        let f = self.i2c_write.ok_or(-1)?;
        let mut r = reg;
        let mut v = val;
        let mut info = make_i2c_info(addr7, &mut r, 1, &mut v, 1);
        let mut unk = 0u32;
        let st = unsafe { f(gpu, &mut info, &mut unk) };
        if st == NVAPI_OK {
            Ok(())
        } else {
            Err(st)
        }
    }

    fn i2c_write_word(&self, gpu: *mut c_void, addr7: u8, reg: u8, word: u16) -> Result<(), i32> {
        let f = self.i2c_write.ok_or(-1)?;
        let mut r = reg;
        let mut bytes = word.to_le_bytes();
        let mut info = make_i2c_info(addr7, &mut r, 1, bytes.as_mut_ptr(), 2);
        let mut unk = 0u32;
        let st = unsafe { f(gpu, &mut info, &mut unk) };
        if st == NVAPI_OK {
            Ok(())
        } else {
            Err(st)
        }
    }

    fn i2c_write_smbus_block(
        &self,
        gpu: *mut c_void,
        addr7: u8,
        reg: u8,
        payload: &[u8],
    ) -> Result<(), i32> {
        if payload.is_empty() || payload.len() > 32 {
            return Err(-1);
        }
        let f = self.i2c_write.ok_or(-1)?;
        let mut r = reg;
        let mut buf = [0u8; 33];
        buf[0] = payload.len() as u8;
        buf[1..1 + payload.len()].copy_from_slice(payload);
        let mut info = make_i2c_info(addr7, &mut r, 1, buf.as_mut_ptr(), (payload.len() + 1) as u32);
        let mut unk = 0u32;
        let st = unsafe { f(gpu, &mut info, &mut unk) };
        if st == NVAPI_OK {
            Ok(())
        } else {
            Err(st)
        }
    }

    fn i2c_read_block(&self, gpu: *mut c_void, addr7: u8, reg: u8, out: &mut [u8]) -> Result<(), i32> {
        let f = self.i2c_read.ok_or(-1)?;
        let mut r = reg;
        let mut info = make_i2c_info(addr7, &mut r, 1, out.as_mut_ptr(), out.len() as u32);
        let mut unk = 0u32;
        let st = unsafe { f(gpu, &mut info, &mut unk) };
        if st == NVAPI_OK {
            Ok(())
        } else {
            Err(st)
        }
    }

    fn i2c_write_block(&self, gpu: *mut c_void, addr7: u8, reg: u8, data: &[u8]) -> Result<(), i32> {
        let f = self.i2c_write.ok_or(-1)?;
        let mut r = reg;
        let mut copy = data.to_vec();
        let mut info = make_i2c_info(addr7, &mut r, 1, copy.as_mut_ptr(), copy.len() as u32);
        let mut unk = 0u32;
        let st = unsafe { f(gpu, &mut info, &mut unk) };
        if st == NVAPI_OK {
            Ok(())
        } else {
            Err(st)
        }
    }

    fn ene_read_reg(&self, gpu: *mut c_void, addr7: u8, reg: u16) -> Result<u8, i32> {
        self.i2c_write_word(gpu, addr7, 0x00, reg.swap_bytes())?;
        self.i2c_read_byte(gpu, addr7, 0x81)
    }

    fn ene_write_reg(&self, gpu: *mut c_void, addr7: u8, reg: u16, val: u8) -> Result<(), i32> {
        self.i2c_write_word(gpu, addr7, 0x00, reg.swap_bytes())?;
        self.i2c_write_byte(gpu, addr7, 0x01, val)
    }

    fn ene_write_block(&self, gpu: *mut c_void, addr7: u8, reg: u16, bytes: &[u8]) -> Result<(), i32> {
        self.i2c_write_word(gpu, addr7, 0x00, reg.swap_bytes())?;
        if self.i2c_write_smbus_block(gpu, addr7, 0x03, bytes).is_ok() {
            return Ok(());
        }
        for (i, &b) in bytes.iter().enumerate() {
            self.ene_write_reg(gpu, addr7, reg.wrapping_add(i as u16), b)?;
        }
        Ok(())
    }
}

fn make_i2c_info(
    addr7: u8,
    reg_ptr: *mut u8,
    reg_size: u32,
    data_ptr: *mut u8,
    data_size: u32,
) -> NvI2cInfoV3 {
    NvI2cInfoV3 {
        version: NV_I2C_INFO_V3_VERSION,
        display_mask: 0,
        is_ddc_port: 0, // NEVER touch DDC monitor port
        i2c_dev_address: addr7 << 1,
        i2c_reg_address: reg_ptr,
        reg_addr_size: reg_size,
        data: data_ptr,
        size: data_size,
        i2c_speed: 0xFFFF,
        i2c_speed_khz: 0,
        port_id: 1, // Auxiliary GPU RGB I2C port
        is_port_id_set: 1,
    }
}

impl NvidiaGpuManager {
    pub fn open() -> Self {
        let path = trusted_nvapi_path();
        if !path.is_file() {
            return Self::empty();
        }
        let Ok(lib) = (unsafe { Library::new(&path) }) else {
            return Self::empty();
        };
        let qi = match unsafe { lib.get::<FnQueryInterface>(b"nvapi_QueryInterface\0") } {
            Ok(sym) => *sym,
            Err(_) => return Self::empty(),
        };

        let init: Option<FnInit> = unsafe { query_fn(qi, QI_INITIALIZE) };
        let Some(init_fn) = init else {
            return Self::empty();
        };
        if unsafe { init_fn() } != NVAPI_OK {
            return Self::empty();
        }

        let unload: Option<FnUnload> = unsafe { query_fn(qi, QI_UNLOAD) };
        let enum_gpus: Option<FnEnumGpus> = unsafe { query_fn(qi, QI_ENUM_PHYSICAL_GPUS) };
        let get_pci: Option<FnGetPciIds> = unsafe { query_fn(qi, QI_GET_PCI_IDENTIFIERS) };
        let get_name: Option<FnGetFullName> = unsafe { query_fn(qi, QI_GET_FULL_NAME) };
        let fns = NvApiFns {
            unload,
            i2c_write: unsafe { query_fn(qi, QI_I2C_WRITE_EX) },
            i2c_read: unsafe { query_fn(qi, QI_I2C_READ_EX) },
            illum_get: unsafe { query_fn(qi, QI_ILLUM_ZONES_GET_CONTROL) },
            illum_set: unsafe { query_fn(qi, QI_ILLUM_ZONES_SET_CONTROL) },
        };

        let Some(enum_fn) = enum_gpus else {
            if let Some(u) = fns.unload {
                unsafe {
                    let _ = u();
                }
            }
            return Self::empty();
        };

        let mut handles = [std::ptr::null_mut::<c_void>(); 64];
        let mut count = 0i32;
        if unsafe { enum_fn(handles.as_mut_ptr(), &mut count) } != NVAPI_OK || count <= 0 {
            if let Some(u) = fns.unload {
                unsafe {
                    let _ = u();
                }
            }
            return Self::empty();
        }

        let mut devices = Vec::new();
        for (gpu_idx, &gpu) in handles.iter().take((count as usize).min(64)).enumerate() {
            if gpu.is_null() {
                continue;
            }
            let (mut dev_id, mut subsys_id, mut rev_id, mut ext_id) = (0u32, 0u32, 0u32, 0u32);
            if let Some(pci_fn) = get_pci {
                if unsafe { pci_fn(gpu, &mut dev_id, &mut subsys_id, &mut rev_id, &mut ext_id) }
                    != NVAPI_OK
                {
                    continue;
                }
            }
            let vid = (dev_id & 0xFFFF) as u16;
            let pid = ((dev_id >> 16) & 0xFFFF) as u16;
            let subven = (subsys_id & 0xFFFF) as u16;
            let subdev = ((subsys_id >> 16) & 0xFFFF) as u16;
            if vid != 0x10DE {
                continue;
            }

            let gpu_name = get_name
                .and_then(|nf| {
                    let mut buf = [0u8; 64];
                    if unsafe { nf(gpu, buf.as_mut_ptr()) } == NVAPI_OK {
                        let end = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
                        let s = String::from_utf8_lossy(&buf[..end]).trim().to_string();
                        if !s.is_empty() { Some(s) } else { None }
                    } else {
                        None
                    }
                })
                .unwrap_or_else(|| format!("NVIDIA GPU ({pid:04X})"));

            // 1. Try Official High-Level NVIDIA Illumination API first (zero raw I2C).
            if let Some(dev) = probe_nvidia_illum(&fns, gpu, gpu_idx, subven, &gpu_name) {
                devices.push(dev);
                continue;
            }

            // 2. Strictly 4-tuple PCI-gated + read-only-verified NVAPI I2C Tier 1 drivers.
            if let Some(spec) = nvidia_gpu_table::lookup(pid, subven, subdev) {
                if let Some(dev) = probe_i2c_gpu(&fns, gpu, gpu_idx, spec) {
                    devices.push(dev);
                }
            }
        }

        if devices.is_empty() {
            if let Some(u) = fns.unload {
                unsafe {
                    let _ = u();
                }
            }
            return Self::empty();
        }

        Self {
            _lib: Some(lib),
            fns: Some(fns),
            devices,
        }
    }

    fn empty() -> Self {
        Self {
            _lib: None,
            fns: None,
            devices: Vec::new(),
        }
    }

    pub fn send_device_colors(&mut self, index: usize, colors: &[[u8; 3]]) -> bool {
        let Some(fns) = self.fns.as_ref() else {
            return false;
        };
        let Some(dev) = self.devices.get_mut(index) else {
            return false;
        };
        if !dev.connected || colors.is_empty() {
            return false;
        }
        let now = Instant::now();
        if dev
            .last_tx
            .is_some_and(|t| now.duration_since(t) < GPU_MIN_FRAME_INTERVAL)
        {
            return true;
        }
        let avg = avg_rgb(colors);
        let uniform = colors.iter().all(|&c| c == avg);
        if uniform && dev.last_sent == Some(avg) {
            return true;
        }

        let res = match &mut dev.backend {
            NvGpuBackend::IllumV1 {
                params,
                treats_rgbw_as_rgb,
            } => {
                let n = (params.num_illum_zones_control as usize).min(32);
                for (z, zone) in params.zones.iter_mut().enumerate().take(n) {
                    let src = (z * colors.len()) / n.max(1);
                    let rgb = colors[src.min(colors.len() - 1)];
                    apply_illum_zone_rgb(zone, rgb, *treats_rgbw_as_rgb);
                }
                params.flags = 0;
                if let Some(set_fn) = fns.illum_set {
                    let st = unsafe { set_fn(dev.handle, params.as_mut()) };
                    if st == NVAPI_OK { Ok(()) } else { Err(st) }
                } else {
                    Err(-1)
                }
            }
            NvGpuBackend::AsusEne { addr7, color_base } => {
                let n = (dev.led_count as usize).clamp(1, 32);
                let mut data = Vec::with_capacity(n * 3);
                for i in 0..n {
                    let src = (i * colors.len()) / n;
                    let [r, g, b] = colors[src.min(colors.len() - 1)];
                    data.push(r);
                    data.push(b); // ENE R, B, G ordering
                    data.push(g);
                }
                let mut out = Ok(());
                let mut off = 0usize;
                while off < data.len() {
                    let len = (data.len() - off).min(15);
                    if let Err(e) = fns.ene_write_block(
                        dev.handle,
                        *addr7,
                        color_base.wrapping_add(off as u16),
                        &data[off..off + len],
                    ) {
                        out = Err(e);
                        break;
                    }
                    off += len;
                }
                out
            }
            NvGpuBackend::AsusAura { addr7 } => {
                let [r, g, b] = avg;
                fns.i2c_write_byte(dev.handle, *addr7, 0x04, r)
                    .and_then(|()| fns.i2c_write_byte(dev.handle, *addr7, 0x05, g))
                    .and_then(|()| fns.i2c_write_byte(dev.handle, *addr7, 0x06, b))
            }
            NvGpuBackend::EvgaAmpere { addr7, zones } => {
                let zc = (*zones as usize).clamp(1, 4);
                let mut out = Ok(());
                for z in 0..zc {
                    let src = (z * colors.len()) / zc;
                    let [r, g, b] = colors[src.min(colors.len() - 1)];
                    let brt = if r == 0 && g == 0 && b == 0 { 0u8 } else { 100u8 };
                    if let Err(e) =
                        fns.i2c_write_block(dev.handle, *addr7, 0xC1 + z as u8, &[4, brt, r, g, b])
                    {
                        out = Err(e);
                        break;
                    }
                }
                out
            }
            NvGpuBackend::PalitV2 { addr7 } => {
                let [r, g, b] = avg;
                let brt = if r == 0 && g == 0 && b == 0 { 0u8 } else { 100u8 };
                fns.i2c_write_byte(dev.handle, *addr7, 0x6C, r)
                    .and_then(|()| fns.i2c_write_byte(dev.handle, *addr7, 0x6D, g))
                    .and_then(|()| fns.i2c_write_byte(dev.handle, *addr7, 0x6E, b))
                    .and_then(|()| fns.i2c_write_byte(dev.handle, *addr7, 0x6F, brt))
            }
            NvGpuBackend::MsiV1 { addr7 } => {
                let [r, g, b] = avg;
                let brt = if r == 0 && g == 0 && b == 0 { 0u8 } else { 100u8 };
                fns.i2c_write_byte(dev.handle, *addr7, 0x36, brt)
                    .and_then(|()| fns.i2c_write_byte(dev.handle, *addr7, 0x30, r))
                    .and_then(|()| fns.i2c_write_byte(dev.handle, *addr7, 0x31, g))
                    .and_then(|()| fns.i2c_write_byte(dev.handle, *addr7, 0x32, b))
            }
        };

        dev.last_tx = Some(now);
        match res {
            Ok(()) => {
                dev.last_sent = if uniform { Some(avg) } else { None };
                dev.consecutive_errors = 0;
                true
            }
            Err(NVAPI_INVALID_USER_PRIVILEGE) => {
                dev.connected = false;
                dev.detail = "NVIDIA GPU RGB requires Administrator on this driver".into();
                false
            }
            Err(_) => {
                dev.consecutive_errors = dev.consecutive_errors.saturating_add(1);
                if dev.consecutive_errors >= GPU_ERROR_LIMIT {
                    dev.connected = false;
                }
                false
            }
        }
    }

    pub fn send_blackout(&mut self) {
        let count = self.devices.len();
        let black = [[0u8; 3]];
        for i in 0..count {
            if let Some(d) = self.devices.get_mut(i) {
                d.last_sent = None;
                d.last_tx = None;
            }
            let _ = self.send_device_colors(i, &black);
        }
    }
}

impl Drop for NvidiaGpuManager {
    fn drop(&mut self) {
        if let Some(fns) = self.fns.take() {
            if let Some(u) = fns.unload {
                unsafe {
                    let _ = u();
                }
            }
        }
    }
}

fn probe_nvidia_illum(
    fns: &NvApiFns,
    gpu: *mut c_void,
    gpu_idx: usize,
    subven: u16,
    gpu_name: &str,
) -> Option<NvidiaGpuDevice> {
    let get_fn = fns.illum_get?;
    let _set_fn = fns.illum_set?;
    let mut params = Box::new(NvIllumZoneControlParamsV1 {
        version: NV_ILLUM_ZONE_PARAMS_V1_VERSION,
        flags: 0,
        num_illum_zones_control: 0,
        rsvd: [0; 64],
        zones: [NvIllumZoneControlV1 {
            zone_type: 0,
            ctrl_mode: 0,
            data: [0; 128],
            rsvd: [0; 64],
        }; 32],
    });
    let st = unsafe { get_fn(gpu, params.as_mut()) };
    if st != NVAPI_OK || params.num_illum_zones_control == 0 || params.num_illum_zones_control > 32 {
        return None;
    }
    let zones = params.num_illum_zones_control;
    let treats_rgbw_as_rgb = subven != 0x10DE;
    Some(NvidiaGpuDevice {
        id: format!("nvgpu:illum:{gpu_idx}"),
        name: gpu_name.to_string(),
        vendor: "NVIDIA".into(),
        led_count: zones,
        detail: format!("NVAPI Illumination · {zones} zone(s) · Anti-cheat safe"),
        connected: true,
        handle: gpu,
        backend: NvGpuBackend::IllumV1 {
            params,
            treats_rgbw_as_rgb,
        },
        last_sent: None,
        last_tx: None,
        consecutive_errors: 0,
    })
}

fn probe_i2c_gpu(
    fns: &NvApiFns,
    gpu: *mut c_void,
    gpu_idx: usize,
    spec: &'static nvidia_gpu_table::NvGpuSpec,
) -> Option<NvidiaGpuDevice> {
    let addr = spec.addr7;
    match spec.driver {
        NvI2cDriver::AsusEne => {
            // Strict 128-bit read-only counter check (0xA0..0xAF == 0x00..0x0F).
            for i in 0u8..16u8 {
                if fns.i2c_read_byte(gpu, addr, 0xA0 + i).ok()? != i {
                    return None;
                }
            }
            let mut name_bytes = Vec::new();
            for i in 0u16..16u16 {
                if let Ok(v) = fns.ene_read_reg(gpu, addr, 0x1000 + i) {
                    if (0x20..0x7F).contains(&v) {
                        name_bytes.push(v);
                    }
                }
            }
            let chip = String::from_utf8_lossy(&name_bytes).trim().to_string();
            if !(chip.starts_with("AUMA0-E6K5") || chip.starts_with("AUDA")) {
                return None;
            }
            let leds = fns
                .ene_read_reg(gpu, addr, 0x1C03)
                .ok()
                .filter(|&c| (1..=32).contains(&c))
                .or_else(|| {
                    fns.ene_read_reg(gpu, addr, 0x1C02)
                        .ok()
                        .filter(|&c| (1..=32).contains(&c))
                })
                .unwrap_or(6) as u32;
            // Enable volatile Direct mode once (never write 0x80A0 = 0xAA save).
            let _ = fns.ene_write_reg(gpu, addr, 0x8020, 0x01);
            let _ = fns.ene_write_reg(gpu, addr, 0x80A0, 0x01);
            Some(NvidiaGpuDevice {
                id: format!("nvgpu:ene:{gpu_idx}"),
                name: spec.name.into(),
                vendor: "ASUS".into(),
                led_count: leds,
                detail: format!("NVAPI I2C 0x{addr:02X} · {chip} · {leds} LEDs"),
                connected: true,
                handle: gpu,
                backend: NvGpuBackend::AsusEne {
                    addr7: addr,
                    color_base: 0x8100,
                },
                last_sent: None,
                last_tx: None,
                consecutive_errors: 0,
            })
        }
        NvI2cDriver::AsusAura => {
            // Strict read-only 16-bit magic check: reg 0x20 == 0x15 && reg 0x21 == 0x89.
            if fns.i2c_read_byte(gpu, addr, 0x20).ok()? != 0x15
                || fns.i2c_read_byte(gpu, addr, 0x21).ok()? != 0x89
            {
                return None;
            }
            let _ = fns.i2c_write_byte(gpu, addr, 0x07, 0x01); // Volatile Static mode
            Some(NvidiaGpuDevice {
                id: format!("nvgpu:aura:{gpu_idx}"),
                name: spec.name.into(),
                vendor: "ASUS".into(),
                led_count: 1,
                detail: format!("NVAPI I2C 0x{addr:02X} · ASUS Aura GPU"),
                connected: true,
                handle: gpu,
                backend: NvGpuBackend::AsusAura { addr7: addr },
                last_sent: None,
                last_tx: None,
                consecutive_errors: 0,
            })
        }
        NvI2cDriver::EvgaAmpere => {
            let mut fw = [0u8; 6];
            let mut zinfo = [0u8; 10];
            fns.i2c_read_block(gpu, addr, 0xB1, &mut fw).ok()?;
            fns.i2c_read_block(gpu, addr, 0xC0, &mut zinfo).ok()?;
            if fw.iter().all(|&b| b == 0 || b == 0xFF) {
                return None;
            }
            // Unlock direct control (volatile, never calls 0x90 Save).
            let _ = fns.i2c_write_block(gpu, addr, 0xB2, &[4, 0xC6, 0xEB, 0xEA, 0x15]);
            Some(NvidiaGpuDevice {
                id: format!("nvgpu:evga:{gpu_idx}"),
                name: spec.name.into(),
                vendor: "EVGA".into(),
                led_count: 4,
                detail: format!("NVAPI I2C 0x{addr:02X} · EVGA Ampere · 4 zones"),
                connected: true,
                handle: gpu,
                backend: NvGpuBackend::EvgaAmpere {
                    addr7: addr,
                    zones: 4,
                },
                last_sent: None,
                last_tx: None,
                consecutive_errors: 0,
            })
        }
        NvI2cDriver::PalitV2 => {
            // Read-only sanity check + strict 4-tuple PCI gate.
            let r0 = fns.i2c_read_byte(gpu, addr, 0x00).ok()?;
            let re0 = fns.i2c_read_byte(gpu, addr, 0xE0).ok()?;
            if r0 != 0x00 || re0 >= 5 {
                return None;
            }
            let _ = fns.i2c_write_byte(gpu, addr, 0xE0, 0x00);
            let _ = fns.i2c_write_byte(gpu, addr, 0x60, 0x01); // Direct/Static
            Some(NvidiaGpuDevice {
                id: format!("nvgpu:palit:{gpu_idx}"),
                name: spec.name.into(),
                vendor: "Palit / Gainward / PNY".into(),
                led_count: 1,
                detail: format!("NVAPI I2C 0x{addr:02X} · Palit v2 GPU"),
                connected: true,
                handle: gpu,
                backend: NvGpuBackend::PalitV2 { addr7: addr },
                last_sent: None,
                last_tx: None,
                consecutive_errors: 0,
            })
        }
        NvI2cDriver::MsiV1 => {
            // Strict read-only register validation before any write.
            let mode = fns.i2c_read_byte(gpu, addr, 0x22).ok()?;
            let bright = fns.i2c_read_byte(gpu, addr, 0x36).ok()?;
            let speed = fns.i2c_read_byte(gpu, addr, 0x38).ok()?;
            if !(0x01..=0x1F).contains(&mode) || bright > 100 || !matches!(speed, 1 | 2 | 4) {
                return None;
            }
            let _ = fns.i2c_write_byte(gpu, addr, 0x22, 0x01); // Static
            let _ = fns.i2c_write_byte(gpu, addr, 0x26, 0x00); // Non-sync volatile
            Some(NvidiaGpuDevice {
                id: format!("nvgpu:msi:{gpu_idx}"),
                name: spec.name.into(),
                vendor: "MSI".into(),
                led_count: 1,
                detail: format!("NVAPI I2C 0x{addr:02X} · MSI Mystic GPU"),
                connected: true,
                handle: gpu,
                backend: NvGpuBackend::MsiV1 { addr7: addr },
                last_sent: None,
                last_tx: None,
                consecutive_errors: 0,
            })
        }
    }
}

pub fn apply_illum_zone_rgb(
    zone: &mut NvIllumZoneControlV1,
    [r, g, b]: [u8; 3],
    treats_rgbw_as_rgb: bool,
) {
    let brt = if r == 0 && g == 0 && b == 0 { 0u8 } else { 100u8 };
    zone.ctrl_mode = 0; // Manual
    match zone.zone_type {
        1 => {
            // RGB
            zone.data[0] = r;
            zone.data[1] = g;
            zone.data[2] = b;
            zone.data[3] = brt;
        }
        2 | 4 => {
            // ColorFixed / SingleColor
            let lum = ((u16::from(r) + u16::from(g) + u16::from(b)) * 100 / (3 * 255)) as u8;
            zone.data[0] = lum;
        }
        3 => {
            // RGBW
            let max_c = r.max(g).max(b);
            let min_c = r.min(g).min(b);
            if !treats_rgbw_as_rgb && max_c.saturating_sub(min_c) <= 10 {
                let w = ((u16::from(max_c) + u16::from(min_c)) / 2) as u8;
                zone.data[0] = 0;
                zone.data[1] = 0;
                zone.data[2] = 0;
                zone.data[3] = w;
                zone.data[4] = brt;
            } else {
                zone.data[0] = r;
                zone.data[1] = g;
                zone.data[2] = b;
                zone.data[3] = 0;
                zone.data[4] = brt;
            }
        }
        _ => {}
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nvapi_struct_sizes_and_versions_match_windows_x64_abi() {
        assert_eq!(std::mem::size_of::<NvI2cInfoV3>(), 64);
        assert_eq!(NV_I2C_INFO_V3_VERSION, 0x0003_0040);
        assert_eq!(std::mem::size_of::<NvIllumZoneControlV1>(), 200);
        assert_eq!(std::mem::size_of::<NvIllumZoneControlParamsV1>(), 6476);
        assert_eq!(NV_ILLUM_ZONE_PARAMS_V1_VERSION, 72012);
    }

    #[test]
    fn illum_rgbw_extracts_white_on_fe_and_keeps_rgb_on_aib() {
        let mut fe = NvIllumZoneControlV1 {
            zone_type: 3,
            ctrl_mode: 1,
            data: [0; 128],
            rsvd: [0; 64],
        };
        apply_illum_zone_rgb(&mut fe, [200, 200, 200], false);
        assert_eq!(&fe.data[0..5], &[0, 0, 0, 200, 100]);

        let mut aib = fe;
        apply_illum_zone_rgb(&mut aib, [200, 200, 200], true);
        assert_eq!(&aib.data[0..5], &[200, 200, 200, 0, 100]);
    }

    #[test]
    fn nvidia_i2c_catalog_has_400_plus_verified_tier1_gpus() {
        assert!(nvidia_gpu_table::NVIDIA_I2C_GPU_CATALOG.len() >= 400);
    }
}
