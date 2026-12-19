//! Embedded Controller access over the ACPI ports 0x62/0x66.
//!
//! Port I/O needs a kernel driver. Open Omen Hub never installs one by itself:
//! 1. PawnIO, if installed. Signed, and its module only allows these two ports.
//! 2. WinRing0, only if another program (such as OmenMon) already loaded it.
//! 3. Otherwise the EC is unavailable and Open Omen Hub runs on the BIOS alone.

use std::time::{Duration, Instant};

use windows::Win32::Foundation::*;
use windows::Win32::Security::Authorization::*;
use windows::Win32::Security::*;
use windows::Win32::Storage::FileSystem::*;
use windows::Win32::System::IO::DeviceIoControl;
use windows::Win32::System::Threading::*;
use windows::core::{HSTRING, PCWSTR, w};

static PAWNIO_MODULE: &[u8] = include_bytes!("../assets/pawnio/LpcACPIEC.bin");
static AMD_FAMILY17_MODULE: &[u8] = include_bytes!("../assets/pawnio/AMDFamily17.bin");

const PORT_CMD: u8 = 0x66;
const PORT_DATA: u8 = 0x62;
const CMD_READ: u8 = 0x80;
const CMD_WRITE: u8 = 0x81;
const OUT_FULL: u8 = 0x01;
const IN_FULL: u8 = 0x02;

/// Known registers (names from the ACPI DSDT and OmenMon's research).
pub mod reg {
    pub const XSS1: u8 = 0x2C;
    pub const XSS2: u8 = 0x2D;
    pub const XGS1: u8 = 0x2E;
    pub const XGS2: u8 = 0x2F;
    pub const SRP1: u8 = 0x34;
    pub const SRP2: u8 = 0x35;
    pub const OMCC: u8 = 0x62;
    pub const XFCD: u8 = 0x63;
    pub const HPCM: u8 = 0x95;
    pub const RPM1: u8 = 0xB0;
    pub const RPM3: u8 = 0xB2;
    pub const SFAN: u8 = 0xF4;

    /// Names accepted in the configuration and by `openomenhubctl ec`.
    pub const NAMES: &[(&str, u8)] = &[
        ("XSS1", XSS1),
        ("XSS2", XSS2),
        ("XGS1", XGS1),
        ("XGS2", XGS2),
        ("SRP1", SRP1),
        ("SRP2", SRP2),
        ("TNT2", 0x47),
        ("TNT3", 0x48),
        ("TNT4", 0x49),
        ("IRSN", 0x4A),
        ("TNT5", 0x4B),
        ("CPUT", 0x57),
        ("RTMP", 0x58),
        ("TMP1", 0x59),
        ("XHID", 0x5F),
        ("OMCC", OMCC),
        ("XFCD", XFCD),
        ("HPCM", HPCM),
        ("XBCH", 0x96),
        ("QBHK", 0xA0),
        ("QBBB", 0xA2),
        ("RPM1", RPM1),
        ("RPM2", 0xB1),
        ("RPM3", RPM3),
        ("RPM4", 0xB3),
        ("GPTM", 0xB7),
        ("CLOW", 0xBA),
        ("CMAX", 0xBB),
        ("FFFF", 0xEC),
        ("SFAN", SFAN),
        ("FTHM", 0xF9),
    ];

    /// Resolves a name, `0x..` hex or decimal register number.
    pub fn parse(s: &str) -> Option<u8> {
        if let Some((_, r)) = NAMES.iter().find(|(n, _)| n.eq_ignore_ascii_case(s)) {
            return Some(*r);
        }
        match s.strip_prefix("0x").or_else(|| s.strip_prefix("0X")) {
            Some(h) => u8::from_str_radix(h, 16).ok(),
            None => s.parse().ok(),
        }
    }
    pub fn name(r: u8) -> Option<&'static str> {
        NAMES.iter().find(|(_, v)| *v == r).map(|(n, _)| *n)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Driver {
    None,
    PawnIo,
    WinRing0,
}

/// The two port operations everything else is built on.
trait Ports: Send {
    fn read(&self, port: u8) -> Option<u8>;
    fn write(&self, port: u8, value: u8) -> bool;
}

struct Handle(HANDLE);
unsafe impl Send for Handle {}
impl Drop for Handle {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}

fn open_device(path: PCWSTR) -> Option<Handle> {
    unsafe {
        CreateFileW(
            path,
            (GENERIC_READ | GENERIC_WRITE).0,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            None,
            OPEN_EXISTING,
            FILE_ATTRIBUTE_NORMAL,
            None,
        )
        .ok()
        .map(Handle)
    }
}

fn ioctl(h: &Handle, code: u32, input: &[u8], output: &mut [u8]) -> Option<usize> {
    let mut n = 0u32;
    unsafe {
        DeviceIoControl(
            h.0,
            code,
            Some(input.as_ptr().cast()),
            input.len() as u32,
            (!output.is_empty()).then_some(output.as_mut_ptr().cast()),
            output.len() as u32,
            Some(&mut n),
            None,
        )
        .ok()?;
    }
    Some(n as usize)
}

struct PawnIo(Handle);
impl PawnIo {
    const LOAD: u32 = (41394 << 16) | (0x821 << 2);
    const EXEC: u32 = (41394 << 16) | (0x841 << 2);

    fn open() -> Option<Self> {
        let h = open_device(w!(r"\\?\GLOBALROOT\Device\PawnIO"))?;
        ioctl(&h, Self::LOAD, PAWNIO_MODULE, &mut [])?;
        Some(Self(h))
    }
    fn exec(&self, name: &str, args: &[i64], out: &mut [u8]) -> Option<usize> {
        let mut buf = [0u8; 32 + 16];
        buf[..name.len()].copy_from_slice(name.as_bytes());
        for (i, a) in args.iter().enumerate() {
            buf[32 + i * 8..40 + i * 8].copy_from_slice(&a.to_le_bytes());
        }
        ioctl(&self.0, Self::EXEC, &buf[..32 + args.len() * 8], out)
    }
}
impl Ports for PawnIo {
    fn read(&self, port: u8) -> Option<u8> {
        let mut out = [0u8; 8];
        (self.exec("ioctl_pio_read", &[port as i64], &mut out)? >= 1).then_some(out[0])
    }
    fn write(&self, port: u8, value: u8) -> bool {
        self.exec("ioctl_pio_write", &[port as i64, value as i64], &mut [])
            .is_some()
    }
}

struct WinRing0(Handle);
impl WinRing0 {
    // CTL_CODE(40000, fn, METHOD_BUFFERED, access)
    const READ: u32 = (40000 << 16) | (1 << 14) | (0x833 << 2);
    const WRITE: u32 = (40000 << 16) | (2 << 14) | (0x836 << 2);

    fn open() -> Option<Self> {
        open_device(w!(r"\\.\WinRing0_1_2_0")).map(Self)
    }
}
impl Ports for WinRing0 {
    fn read(&self, port: u8) -> Option<u8> {
        let mut out = [0u8; 4];
        ioctl(&self.0, Self::READ, &(port as u32).to_le_bytes(), &mut out)?;
        Some(out[0])
    }
    fn write(&self, port: u8, value: u8) -> bool {
        ioctl(&self.0, Self::WRITE, &[port, 0, 0, 0, value], &mut []).is_some()
    }
}

/// Machine-wide lock shared with HWiNFO, LibreHardwareMonitor, OmenMon, ...
struct EcLock(Handle);
impl EcLock {
    fn open() -> Option<Self> {
        unsafe {
            let mut sd = PSECURITY_DESCRIPTOR::default();
            // Everyone: full access, as other tools may run at any level.
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                w!("D:(A;;GA;;;WD)"),
                SDDL_REVISION_1,
                &mut sd,
                None,
            )
            .ok()?;
            let attrs = SECURITY_ATTRIBUTES {
                nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
                lpSecurityDescriptor: sd.0,
                bInheritHandle: FALSE,
            };
            let name = HSTRING::from("Global\\Access_EC");
            let h = CreateMutexW(Some(&attrs), false, &name)
                .or_else(|_| OpenMutexW(SYNCHRONIZATION_SYNCHRONIZE, false, &name));
            LocalFree(Some(HLOCAL(sd.0)));
            h.ok().map(|h| Self(Handle(h)))
        }
    }
    fn acquire(&self, timeout: u32) -> Option<EcLockGuard<'_>> {
        let r = unsafe { WaitForSingleObject(self.0.0, timeout) };
        (r == WAIT_OBJECT_0 || r == WAIT_ABANDONED).then_some(EcLockGuard(self))
    }
}
struct EcLockGuard<'a>(&'a EcLock);
impl Drop for EcLockGuard<'_> {
    fn drop(&mut self) {
        unsafe {
            let _ = ReleaseMutex(self.0.0.0);
        }
    }
}

pub struct Ec {
    ports: Box<dyn Ports>,
    lock: EcLock,
    driver: Driver,
}

impl Ec {
    pub fn open() -> Option<Self> {
        let (ports, driver): (Box<dyn Ports>, _) = if let Some(p) = PawnIo::open() {
            (Box::new(p), Driver::PawnIo)
        } else {
            (Box::new(WinRing0::open()?), Driver::WinRing0)
        };
        let ec = Self {
            ports,
            lock: EcLock::open()?,
            driver,
        };
        // A dead EC floats at 0xFF; make sure something sane answers.
        ec.read(reg::HPCM)?;
        Some(ec)
    }

    pub fn driver(&self) -> Driver {
        self.driver
    }

    pub fn read(&self, r: u8) -> Option<u8> {
        let _g = self.lock.acquire(200)?;
        (0..3).find_map(|_| self.read_once(r))
    }
    pub fn read_word(&self, r: u8) -> Option<u16> {
        let _g = self.lock.acquire(200)?;
        (0..3).find_map(|_| {
            let lo = self.read_once(r)?;
            let hi = self.read_once(r.wrapping_add(1))?;
            // The word may roll over between the two reads.
            (self.read_once(r)?.abs_diff(lo) < 0x80).then(|| u16::from_le_bytes([lo, hi]))
        })
    }
    pub fn write(&self, r: u8, v: u8) -> bool {
        let Some(_g) = self.lock.acquire(200) else {
            return false;
        };
        (0..3).any(|_| self.write_once(r, v))
    }
    pub fn write_word(&self, r: u8, v: u16) -> bool {
        let [lo, hi] = v.to_le_bytes();
        self.write(r, lo) && self.write(r.wrapping_add(1), hi)
    }
    /// Reads all 256 registers under one lock.
    pub fn dump(&self) -> Option<[u8; 256]> {
        let mut out = [0u8; 256];
        for (r, v) in out.iter_mut().enumerate() {
            *v = self.read(r as u8)?;
        }
        Some(out)
    }

    fn read_once(&self, r: u8) -> Option<u8> {
        self.wait(IN_FULL, false)?;
        self.ports.write(PORT_CMD, CMD_READ).then_some(())?;
        self.wait(IN_FULL, false)?;
        self.ports.write(PORT_DATA, r).then_some(())?;
        self.wait(IN_FULL, false)?;
        self.wait(OUT_FULL, true)?;
        self.ports.read(PORT_DATA)
    }
    fn write_once(&self, r: u8, v: u8) -> bool {
        self.wait(IN_FULL, false).is_some()
            && self.ports.write(PORT_CMD, CMD_WRITE)
            && self.wait(IN_FULL, false).is_some()
            && self.ports.write(PORT_DATA, r)
            && self.wait(IN_FULL, false).is_some()
            && self.ports.write(PORT_DATA, v)
    }
    /// Polls the status port for up to 10 ms. Time-based, so a busy EC does not
    /// make reads fail the way a fixed iteration count does.
    fn wait(&self, bit: u8, set: bool) -> Option<()> {
        let start = Instant::now();
        let mut spins = 0u32;
        loop {
            if (self.ports.read(PORT_CMD)? & bit != 0) == set {
                return Some(());
            }
            if start.elapsed() > Duration::from_millis(10) {
                return None;
            }
            spins += 1;
            if spins > 50 {
                std::thread::yield_now();
            }
        }
    }
}

/// True if the PawnIO driver is installed (whether or not it opened).
pub fn pawnio_installed() -> bool {
    std::path::Path::new(r"C:\Program Files\PawnIO").exists()
        || open_device(w!(r"\\?\GLOBALROOT\Device\PawnIO")).is_some()
}

/// AMD Ryzen package power (RAPL MSR `0xC0010299` / `0xC001029B`) via PawnIO `AMDFamily17.bin`.
pub struct AmdPower {
    h: Handle,
    energy_unit: f64,
    prev: Option<(u32, Instant)>,
    last_watts: Option<f32>,
}
impl AmdPower {
    const MSR_RAPL_PWR_UNIT: i64 = 0xC001_0299;
    const MSR_PKG_ENERGY_STAT: i64 = 0xC001_029B;

    pub fn open() -> Option<Self> {
        let h = open_device(w!(r"\\?\GLOBALROOT\Device\PawnIO"))?;
        ioctl(&h, PawnIo::LOAD, AMD_FAMILY17_MODULE, &mut [])?;
        let unit = Self::read_msr(&h, Self::MSR_RAPL_PWR_UNIT)?;
        let esu = ((unit >> 8) & 0x1F) as i32;
        if esu == 0 || esu > 24 {
            return None;
        }
        let energy_unit = 0.5_f64.powi(esu);
        let init_e =
            Self::read_msr(&h, Self::MSR_PKG_ENERGY_STAT).map(|v| (v as u32, Instant::now()));
        Some(Self {
            h,
            energy_unit,
            prev: init_e,
            last_watts: None,
        })
    }
    fn read_msr(h: &Handle, msr: i64) -> Option<u64> {
        let mut buf = [0u8; 32 + 8];
        let name = b"ioctl_read_msr";
        buf[..name.len()].copy_from_slice(name);
        buf[32..40].copy_from_slice(&msr.to_le_bytes());
        let mut out = [0u8; 8];
        (ioctl(h, PawnIo::EXEC, &buf, &mut out)? >= 8).then(|| u64::from_le_bytes(out))
    }
    /// Current CPU package power in watts, averaged since the previous sample.
    pub fn sample(&mut self) -> Option<f32> {
        let now = Instant::now();
        let e = Self::read_msr(&self.h, Self::MSR_PKG_ENERGY_STAT)? as u32;
        if let Some((prev_e, prev_t)) = self.prev {
            let dt = now.duration_since(prev_t).as_secs_f64();
            if dt >= 0.25 {
                let de = e.wrapping_sub(prev_e) as f64 * self.energy_unit;
                let w = de / dt;
                self.prev = Some((e, now));
                if w.is_finite() && (0.0..=300.0).contains(&w) {
                    self.last_watts = Some(w as f32);
                }
            }
        } else {
            self.prev = Some((e, now));
        }
        self.last_watts
    }
}
