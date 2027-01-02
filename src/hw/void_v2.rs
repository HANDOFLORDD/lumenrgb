//! Opt-in Corsair VOID Wireless v2 (1B1C:2A08), lighting endpoint 0x22.
//! No brightness/audio/firmware writes; restore only modes changed by this session.
use hidapi::HidApi;
use std::{
    fs::{File, OpenOptions},
    io::{Read, Seek, Write},
    os::windows::{fs::OpenOptionsExt, io::AsRawHandle},
    path::PathBuf,
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, SyncSender},
        Arc, Mutex,
    },
    thread::{self, JoinHandle},
    time::Duration,
};
use windows::{
    core::PCWSTR,
    Win32::{
        Devices::HumanInterfaceDevice::{
            HidD_FlushQueue, HidD_FreePreparsedData, HidD_GetPreparsedData, HidP_GetCaps,
            HIDP_CAPS, PHIDP_PREPARSED_DATA,
        },
        Foundation::{CloseHandle, ERROR_IO_PENDING, HANDLE, WAIT_OBJECT_0},
        Storage::FileSystem::{ReadFile, WriteFile},
        System::{
            Threading::{CreateEventW, WaitForSingleObject},
            IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED},
        },
    },
};
pub const ID: &str = "corsair-void-v2";
pub fn continuous_requested() -> bool {
    std::env::args().any(|a| a == "--corsair") && !std::env::args().any(|a| a == "--test-hw")
}
const VID: u16 = 0x1B1C;
const PID: u16 = 0x2A08;
type Frame = [u8; 64];
type Colors = [u8; 6];
type Result<T> = std::result::Result<T, String>;
fn frame(bytes: &[u8]) -> Frame {
    let mut f = [0; 64];
    f[..bytes.len()].copy_from_slice(bytes);
    f
}
fn color_frame(d: u8, c: Colors) -> Frame {
    let mut f = frame(&[2, d, 6, 0, 20, 0, 0, 0, 0x12, 0]);
    f[10..16].copy_from_slice(&c);
    f
}
fn ack(b: &Frame, d: u8, cmd: u8, status: u8) -> bool {
    b[..4] == [1, d - 8, cmd, status]
}
trait Bus {
    fn exchange(&mut self, f: Frame) -> Result<Frame>;
}
struct Native(File);
impl Native {
    fn open() -> Result<Self> {
        let api = HidApi::new().map_err(|e| e.to_string())?;
        let matches: Vec<_> = api
            .device_list()
            .filter(|d| {
                d.vendor_id() == VID
                    && d.product_id() == PID
                    && d.interface_number() == 4
                    && d.usage_page() == 0xff42
                    && d.usage() == 1
                    && d.path()
                        .to_string_lossy()
                        .to_ascii_uppercase()
                        .contains("&MI_04&COL01#")
            })
            .collect();
        if matches.len() != 1 {
            return Err(format!(
                "exact FF42:1 receiver collections: {}",
                matches.len()
            ));
        }
        let path = matches[0].path().to_str().map_err(|e| e.to_string())?;
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .share_mode(0)
            .custom_flags(0x40000000)
            .open(path)
            .map_err(|e| format!("exclusive open: {e}"))?;
        let h = HANDLE(file.as_raw_handle());
        let mut pd = PHIDP_PREPARSED_DATA(0);
        let mut caps = HIDP_CAPS::default();
        unsafe {
            if !HidD_GetPreparsedData(h, &mut pd) {
                return Err("caps unavailable".into());
            }
            let status = HidP_GetCaps(pd, &mut caps);
            let freed = HidD_FreePreparsedData(pd);
            if status.0 != 0x00110000
                || !freed
                || caps.Usage != 1
                || caps.UsagePage != 0xff42
                || caps.InputReportByteLength != 64
                || caps.OutputReportByteLength != 64
            {
                return Err("exact caps mismatch".into());
            }
        }
        Ok(Self(file))
    }
    fn transfer(&self, bytes: &mut Frame, write: bool) -> Result<()> {
        let h = HANDLE(self.0.as_raw_handle());
        let ev = unsafe { CreateEventW(None, true, false, PCWSTR::null()) }
            .map_err(|e| e.to_string())?;
        let mut ov = OVERLAPPED {
            hEvent: ev,
            ..Default::default()
        };
        let mut count = 0u32;
        // The overlapped storage and buffer remain alive through completion or cancel+drain.
        let result = unsafe {
            let r = if write {
                WriteFile(h, Some(bytes), Some(&mut count), Some(&mut ov))
            } else {
                ReadFile(h, Some(bytes), Some(&mut count), Some(&mut ov))
            };
            match r {
                Ok(()) => Ok(()),
                Err(e) if e.code() == ERROR_IO_PENDING.to_hresult() => {
                    if WaitForSingleObject(ev, 1000) == WAIT_OBJECT_0 {
                        GetOverlappedResult(h, &ov, &mut count, false).map_err(|e| e.to_string())
                    } else {
                        let _ = CancelIoEx(h, Some(&ov));
                        let _ = GetOverlappedResult(h, &ov, &mut count, true);
                        Err("transfer timeout; drained".into())
                    }
                }
                Err(e) => Err(e.to_string()),
            }
        };
        let _ = unsafe { CloseHandle(ev) };
        result?;
        if count != 64 {
            return Err(format!("short report {count}"));
        }
        Ok(())
    }
}
impl Bus for Native {
    fn exchange(&mut self, mut f: Frame) -> Result<Frame> {
        if f[0] != 2 || !unsafe { HidD_FlushQueue(HANDLE(self.0.as_raw_handle())) } {
            return Err("flush/report ID".into());
        }
        self.transfer(&mut f, true)?;
        let mut reply = [0; 64];
        self.transfer(&mut reply, false)?;
        Ok(reply)
    }
}
fn checked(bus: &mut impl Bus, req: Frame, status: u8) -> Result<Frame> {
    let d = req[1];
    let cmd = req[2];
    let b = bus.exchange(req)?;
    if !ack(&b, d, cmd, status) {
        return Err(format!("unexpected response to {d:02x}/{cmd:02x}"));
    }
    Ok(b)
}
fn get(bus: &mut impl Bus, d: u8, p: u8) -> Result<u32> {
    let b = checked(bus, frame(&[2, d, 2, p, 0]), 0)?;
    Ok(u32::from_le_bytes([b[4], b[5], b[6], 0]))
}
fn set_mode(bus: &mut impl Bus, d: u8, v: u8) -> Result<()> {
    checked(bus, frame(&[2, d, 1, 3, 0, v]), 0)?;
    if get(bus, d, 3)? != v as u32 {
        return Err("mode verification".into());
    }
    Ok(())
}
#[derive(Default)]
struct Session {
    receiver: Option<u8>,
    child: Option<(u8, u8)>,
    destination: u8,
    owned: bool,
    uncertain_open: bool,
}
impl Session {
    fn receiver_bitmap(&mut self, bus: &mut impl Bus, journal: &mut impl Write) -> Result<u32> {
        let mode = get(bus, 8, 3)?;
        if !(1..=2).contains(&mode) {
            return Err("receiver mode".into());
        }
        if mode == 1 {
            writeln!(journal, "reserve receiver -> 1")
                .and_then(|_| journal.flush())
                .map_err(|e| e.to_string())?;
            self.receiver = Some(1);
            set_mode(bus, 8, 2)?;
        }
        get(bus, 8, 0x36)
    }
    fn start(&mut self, bus: &mut impl Bus, journal: &mut impl Write) -> Result<()> {
        let mut bitmap = self.receiver_bitmap(bus, journal)?;
        // The receiver can enumerate before the wireless link is back.
        for delay in [250, 750, 1500] {
            if bitmap != 0 {
                break;
            }
            thread::sleep(Duration::from_millis(delay));
            bitmap = get(bus, 8, 0x36)?;
        }
        if bitmap == 0 || bitmap & !0xfe != 0 || !bitmap.is_power_of_two() {
            return Err(format!(
                "single paired child required; bitmap=0x{bitmap:06x}"
            ));
        }
        let d = 8 | bitmap.trailing_zeros() as u8;
        self.destination = d;
        if get(bus, d, 0x12)? != 0x2a09 {
            return Err("not VOID v2 child".into());
        }
        let child = get(bus, d, 3)?;
        if !(1..=2).contains(&child) {
            return Err("child mode".into());
        }
        let brightness = get(bus, d, 2)?;
        if !(1..=1000).contains(&brightness) {
            return Err("brightness not confirmed".into());
        }
        checked(bus, frame(&[2, d, 9, 0, 0]), 3)?;
        if child == 1 {
            writeln!(journal, "reserve child {d:02x} -> 1")
                .and_then(|_| journal.flush())
                .map_err(|e| e.to_string())?;
            self.child = Some((d, 1));
            set_mode(bus, d, 2)?;
            checked(bus, frame(&[2, d, 9, 0, 0]), 3)?;
        }
        writeln!(journal, "reserve close after acknowledged open {d:02x}")
            .and_then(|_| journal.flush())
            .map_err(|e| e.to_string())?;
        self.uncertain_open = true;
        checked(bus, frame(&[2, d, 0x0d, 0, 0x22]), 0)?;
        self.owned = true;
        self.uncertain_open = false;
        Ok(())
    }
    fn color(&self, bus: &mut impl Bus, c: Colors) -> Result<()> {
        if !self.owned {
            return Err("no lighting endpoint".into());
        }
        checked(bus, color_frame(self.destination, c), 0)?;
        Ok(())
    }
    fn restore(&mut self, bus: &mut impl Bus) -> bool {
        let d = self.destination;
        let mut ok = !self.uncertain_open;
        if self.owned {
            let close = checked(bus, frame(&[2, d, 5, 1, 0]), 0);
            let check = checked(bus, frame(&[2, d, 9, 0, 0]), 3);
            ok &= close.is_ok() && check.is_ok();
            self.owned = false;
        }
        if let Some((d, v)) = self.child.take() {
            ok &= set_mode(bus, d, v).is_ok();
        }
        if let Some(v) = self.receiver.take() {
            ok &= set_mode(bus, 8, v).is_ok();
        }
        ok
    }
}
// File::flush alone is not durable; journal the reservation before sending.
struct Journal(File);
impl Write for Journal {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        self.0.write(b)
    }
    fn flush(&mut self) -> std::io::Result<()> {
        self.0.sync_all()
    }
}
fn set_status(s: &Arc<Mutex<String>>, v: String) {
    if let Ok(mut g) = s.lock() {
        *g = v;
    }
}
pub struct VoidController {
    tx: Option<SyncSender<()>>,
    latest: Arc<Mutex<Colors>>,
    status: Arc<Mutex<String>>,
    connected: Arc<AtomicBool>,
    worker: Option<JoinHandle<()>>,
}
impl VoidController {
    pub fn start() -> Option<Self> {
        if !continuous_requested() {
            return None;
        }
        let (tx, rx) = mpsc::sync_channel(1);
        let latest = Arc::new(Mutex::new([0; 6]));
        let pending = latest.clone();
        let status = Arc::new(Mutex::new("Preparing exclusive control".into()));
        let connected = Arc::new(AtomicBool::new(false));
        let s = status.clone();
        let c = connected.clone();
        let worker = thread::spawn(move || worker(rx, pending, s, c));
        Some(Self {
            tx: Some(tx),
            latest,
            status,
            connected,
            worker: Some(worker),
        })
    }
    pub fn connected(&self) -> bool {
        self.connected.load(Ordering::Acquire)
    }
    pub fn detail(&self) -> String {
        self.status
            .lock()
            .map(|s| s.clone())
            .unwrap_or_else(|_| "status unavailable".into())
    }
    pub fn submit(&self, colors: &[[u8; 3]]) {
        if let (Some(a), Some(b), Some(tx)) = (colors.first(), colors.last(), self.tx.as_ref()) {
            // Coalesce wakeups, but always retain the final static or blackout frame.
            *self.latest.lock().unwrap_or_else(|e| e.into_inner()) =
                [a[0], a[1], a[2], b[0], b[1], b[2]];
            let _ = tx.try_send(());
        }
    }
}
impl Drop for VoidController {
    fn drop(&mut self) {
        drop(self.tx.take());
        if let Some(h) = self.worker.take() {
            let _ = h.join();
        }
    }
}
fn drive_frames(
    bus: &mut impl Bus,
    session: &Session,
    rx: Receiver<()>,
    latest: Arc<Mutex<Colors>>,
) -> Result<()> {
    let mut last = None;
    while rx.recv().is_ok() {
        let c = *latest.lock().unwrap_or_else(|e| e.into_inner());
        if last != Some(c) {
            session.color(bus, c)?;
            last = Some(c);
        }
        thread::sleep(Duration::from_millis(90));
    }
    if last.is_none() {
        return Err("no frame submitted".into());
    }
    Ok(())
}
// Only a completed lighting run with both original modes recorded is eligible.
// Interrupted opens and unrecognized journals must stay on hold.
const UNVERIFIED_RELEASE: &str = concat!(
    "reserve receiver -> 1\n",
    "reserve child 09 -> 1\n",
    "reserve close after acknowledged open 09\n",
    "restore_verified=false; work=Ok(())\n",
);

fn verify_release(bus: &mut impl Bus, record: &[u8]) -> Result<()> {
    if record != UNVERIFIED_RELEASE.as_bytes() {
        return Err("HOLD: incomplete or unknown VOID session".into());
    }
    // USB power loss may have already restored both modes. Query only.
    if get(bus, 8, 3)? != 1
        || get(bus, 8, 0x36)? != 2
        || get(bus, 9, 0x12)? != 0x2a09
        || get(bus, 9, 3)? != 1
    {
        return Err("HOLD: VOID pairing or original modes not confirmed".into());
    }
    checked(bus, frame(&[2, 9, 9, 0, 0]), 3)?;
    Ok(())
}

fn open_ready<B: Bus>(
    mut open: impl FnMut() -> Result<B>,
    prior: Option<&[u8]>,
    mut wait: impl FnMut(Duration),
) -> Result<B> {
    let mut attempt = || -> Result<B> {
        let mut bus = open()?;
        if let Some(record) = prior {
            verify_release(&mut bus, record)?;
        }
        Ok(bus)
    };
    let mut result = attempt();
    for delay in [350, 900, 1800] {
        if result.is_ok() {
            break;
        }
        wait(Duration::from_millis(delay));
        result = attempt();
    }
    result
}

fn worker(
    rx: Receiver<()>,
    latest: Arc<Mutex<Colors>>,
    status: Arc<Mutex<String>>,
    connected: Arc<AtomicBool>,
) {
    let result = (|| -> Result<()> {
        let root = PathBuf::from(std::env::var_os("APPDATA").ok_or("APPDATA")?).join("LumenRGB");
        std::fs::create_dir_all(&root).map_err(|e| e.to_string())?;
        let active = root.join("corsair-session.active");
        let mut prior = Vec::new();
        let mut options = OpenOptions::new();
        options.read(true).write(true).share_mode(0);
        let mut existing = match options.open(&active) {
            Ok(mut file) => {
                Read::by_ref(&mut file)
                    .take(UNVERIFIED_RELEASE.len() as u64 + 1)
                    .read_to_end(&mut prior)
                    .map_err(|e| e.to_string())?;
                Some(file)
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
            Err(e) => return Err(format!("HOLD: {e}")),
        };
        let mut bus = open_ready(
            Native::open,
            existing.as_ref().map(|_| prior.as_slice()),
            thread::sleep,
        )
        .map_err(|e| format!("VOID unavailable: {e}"))?;
        // Retain both exclusive handles between verification and acquisition.
        let mut journal = Journal(match existing.take() {
            Some(mut file) => {
                file.rewind()
                    .and_then(|_| file.set_len(0))
                    .map_err(|e| e.to_string())?;
                file
            }
            None => options
                .create_new(true)
                .open(&active)
                .map_err(|e| e.to_string())?,
        });
        let mut session = Session::default();
        let work = (|| -> Result<()> {
            session.start(&mut bus, &mut journal)?;
            connected.store(true, Ordering::Release);
            set_status(&status, "Exclusive RGB active".into());
            drive_frames(&mut bus, &session, rx, latest)?;
            Ok(())
        })();
        connected.store(false, Ordering::Release);
        let restored = session.restore(&mut bus);
        let _ = writeln!(journal, "restore_verified={restored}; work={work:?}");
        let _ = journal.flush();
        drop(journal);
        if restored {
            std::fs::remove_file(&active).map_err(|e| e.to_string())?;
        } else {
            return Err("HOLD: restore uncertain, manual return required".into());
        }
        work?;
        set_status(
            &status,
            "Session ended; modes restored (verify audio/profile)".into(),
        );
        Ok(())
    })();
    if let Err(e) = result {
        connected.store(false, Ordering::Release);
        set_status(&status, e);
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    struct Fake {
        modes: [u8; 2],
        frames: Vec<Frame>,
        fail_color: bool,
    }
    impl Bus for Fake {
        fn exchange(&mut self, f: Frame) -> Result<Frame> {
            self.frames.push(f);
            let d = f[1];
            let cmd = f[2];
            let mut b = frame(&[1, d - 8, cmd, 0]);
            match cmd {
                1 => self.modes[(d - 8) as usize] = f[5],
                2 => match f[3] {
                    3 => b[4] = self.modes[(d - 8) as usize],
                    0x36 => b[4] = 2,
                    0x12 => {
                        b[4] = 9;
                        b[5] = 0x2a;
                    }
                    2 => {
                        b[4] = 0xe8;
                        b[5] = 3;
                    }
                    _ => panic!("unexpected property"),
                },
                9 => b[3] = 3,
                6 if self.fail_color => return Err("fixture color failure".into()),
                6 | 5 | 0xd => {}
                _ => panic!("unexpected command"),
            }
            Ok(b)
        }
    }
    #[test]
    fn resume_voidv2_invalid_pairing_reports_value_and_restores() {
        struct InvalidPairing(Fake);
        impl Bus for InvalidPairing {
            fn exchange(&mut self, f: Frame) -> Result<Frame> {
                let mut b = self.0.exchange(f)?;
                if f[2] == 2 && f[3] == 0x36 {
                    b[4] = 0;
                }
                Ok(b)
            }
        }
        let mut bus = InvalidPairing(Fake {
            modes: [1, 1],
            frames: vec![],
            fail_color: false,
        });
        let mut s = Session::default();
        let mut j = Vec::new();
        assert_eq!(
            s.start(&mut bus, &mut j).unwrap_err(),
            "single paired child required; bitmap=0x000000"
        );
        assert!(s.restore(&mut bus));
        assert_eq!(bus.0.modes, [1, 1]);
        assert!(!bus.0.frames.iter().any(|f| f[2] == 0xd || f[2] == 6));
        assert_eq!(
            bus.0.frames.iter().filter(|f| f[2..4] == [2, 0x36]).count(),
            4
        );
    }
    #[test]
    fn voidv2_receiver_probe_never_touches_child_or_lights() {
        let mut bus = Fake {
            modes: [1, 1],
            frames: vec![],
            fail_color: false,
        };
        let mut s = Session::default();
        let mut j = Vec::new();
        assert_eq!(s.receiver_bitmap(&mut bus, &mut j).unwrap(), 2);
        assert!(s.restore(&mut bus));
        assert_eq!(bus.modes, [1, 1]);
        assert!(bus
            .frames
            .iter()
            .all(|f| f[1] == 8 && (f[2] == 1 || f[2] == 2)));
    }
    #[test]
    fn voidv2_continuous_drains_and_restores_on_sender_drop() {
        let mut bus = Fake {
            modes: [1, 1],
            frames: vec![],
            fail_color: false,
        };
        let mut session = Session::default();
        let mut j = Vec::new();
        session.start(&mut bus, &mut j).unwrap();
        let (tx, rx) = mpsc::sync_channel(1);
        let latest = Arc::new(Mutex::new([0; 6]));
        let controller = VoidController {
            tx: Some(tx),
            latest: latest.clone(),
            status: Default::default(),
            connected: Default::default(),
            worker: None,
        };
        controller.submit(&[[1, 2, 3]]);
        controller.submit(&[[255, 0, 0], [0, 0, 255]]);
        drop(controller);
        drive_frames(&mut bus, &session, rx, latest).unwrap();
        assert!(session.restore(&mut bus));
        assert_eq!(bus.modes, [1, 1]);
        assert!(bus
            .frames
            .iter()
            .any(|f| f[2] == 6 && f[10..16] == [255, 0, 0, 0, 0, 255]));
        assert!(bus.frames.iter().any(|f| f[2] == 5));
    }
    #[test]
    fn voidv2_exact_frame_and_cooperative_restore() {
        let mut f = Fake {
            modes: [1, 1],
            frames: vec![],
            fail_color: false,
        };
        let mut s = Session::default();
        let mut j = Vec::new();
        s.start(&mut f, &mut j).unwrap();
        s.color(&mut f, [0, 0, 255, 0, 0, 255]).unwrap();
        assert_eq!(
            f.frames.iter().find(|f| f[2] == 6).unwrap()[..16],
            [2, 9, 6, 0, 20, 0, 0, 0, 0x12, 0, 0, 0, 255, 0, 0, 255]
        );
        assert!(s.restore(&mut f));
        assert_eq!(f.modes, [1, 1]);
        assert!(f.frames.iter().any(|f| f[2] == 5));
    }
    #[test]
    fn voidv2_color_failure_still_restores() {
        let mut f = Fake {
            modes: [1, 1],
            frames: vec![],
            fail_color: true,
        };
        let mut s = Session::default();
        let mut j = Vec::new();
        s.start(&mut f, &mut j).unwrap();
        assert!(s.color(&mut f, [1, 2, 3, 4, 5, 6]).is_err());
        assert!(s.restore(&mut f));
        assert_eq!(f.modes, [1, 1]);
        assert_eq!(f.frames.iter().filter(|f| f[2] == 6).count(), 1);
    }

    #[test]
    fn rejects_other_children_and_keeps_uncertain_open_on_hold() {
        struct Fault(Fake, u8);
        impl Bus for Fault {
            fn exchange(&mut self, f: Frame) -> Result<Frame> {
                let mut reply = self.0.exchange(f)?;
                if self.1 == 2 && f[2..4] == [2, 0x12] {
                    reply[4] = 7;
                }
                if self.1 == 0xd && f[2] == 0xd {
                    return Err("lost open ACK".into());
                }
                Ok(reply)
            }
        }
        for cmd in [2, 0xd] {
            let mut bus = Fault(
                Fake {
                    modes: [1, 1],
                    frames: vec![],
                    fail_color: false,
                },
                cmd,
            );
            let mut session = Session::default();
            assert!(session.start(&mut bus, &mut Vec::new()).is_err());
            assert_eq!(session.restore(&mut bus), cmd == 2);
            assert_eq!(bus.0.modes, [1, 1]);
            assert!(!bus.0.frames.iter().any(|f| matches!(f[2], 5 | 6)));
            if cmd == 2 {
                assert!(!bus.0.frames.iter().any(|f| f[2] == 0xd));
            }
        }
    }

    #[test]
    fn resume_rechecks_restoration_after_usb_returns() {
        let mut opens = 0;
        let mut delays = Vec::new();
        let mut bus = open_ready(
            || {
                opens += 1;
                if opens == 1 {
                    return Err("receiver unavailable".into());
                }
                Ok(Fake {
                    modes: if opens == 2 { [1, 2] } else { [1, 1] },
                    frames: vec![],
                    fail_color: false,
                })
            },
            Some(UNVERIFIED_RELEASE.as_bytes()),
            |d| delays.push(d),
        )
        .unwrap();
        assert_eq!(delays.len(), 2);
        assert!(bus.frames.iter().all(|f| matches!(f[2], 2 | 9)));
        let mut session = Session::default();
        session.start(&mut bus, &mut Vec::new()).unwrap();
        session.color(&mut bus, [1, 2, 3, 4, 5, 6]).unwrap();
        assert!(session.restore(&mut bus));
        assert_eq!(bus.modes, [1, 1]);
    }

    #[test]
    fn resume_rejects_unknown_record_busy_endpoint_and_changed_pairing() {
        struct Probe(Fake, u8);
        impl Bus for Probe {
            fn exchange(&mut self, f: Frame) -> Result<Frame> {
                let mut reply = self.0.exchange(f)?;
                match (f[2], f[3], self.1) {
                    (2, 0x36, 1) => reply[4] = 0,
                    (2, 0x12, 2) => reply[4] = 7,
                    (9, _, 3) => reply[3] = 0,
                    _ => {}
                }
                Ok(reply)
            }
        }
        for fault in 0..5 {
            let mut bus = Probe(
                Fake {
                    modes: if fault == 4 { [2, 1] } else { [1, 1] },
                    frames: vec![],
                    fail_color: false,
                },
                fault,
            );
            let record = if fault == 0 {
                "reserve receiver -> 1"
            } else {
                UNVERIFIED_RELEASE
            };
            assert!(verify_release(&mut bus, record.as_bytes()).is_err());
            assert!(bus.0.frames.iter().all(|f| matches!(f[2], 2 | 9)));
            if fault == 0 {
                assert!(bus.0.frames.is_empty());
            }
        }
    }
}
