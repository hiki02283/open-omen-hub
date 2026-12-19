//! HP WMI BIOS interface (`root\wmi`, `hpqBIntM`).
//!
//! Every call goes through a single method, `hpqBIOSInt<N>`, where `N` is the
//! size of the reply. Command numbers and payload layouts follow OmenMon.

use windows::Win32::System::Com::*;
use windows::Win32::System::Ole::*;
use windows::Win32::System::Variant::*;
use windows::Win32::System::Wmi::*;
use windows::core::{BSTR, IUnknown, Interface, PCWSTR, w};

const SIGN: [u8; 4] = *b"SECU";

const DEFAULT: u32 = 0x20008;
const KEYBOARD: u32 = 0x20009;
const LEGACY: u32 = 0x00001;
const GPU_MODE: u32 = 0x00002;
const ZERO: [u8; 4] = [0; 4];

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BiosError {
    /// The WMI call itself failed (not an HP BIOS, no admin rights, ...).
    Wmi(String),
    /// The BIOS answered with a non-zero return code.
    Code(i32),
}

impl std::fmt::Display for BiosError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Wmi(m) => write!(f, "WMI: {m}"),
            Self::Code(3) => write!(f, "BIOS: command not available (3)"),
            Self::Code(5) => write!(f, "BIOS: wrong buffer size (5)"),
            Self::Code(c) => write!(f, "BIOS: error {c}"),
        }
    }
}
impl std::error::Error for BiosError {}
impl From<windows::core::Error> for BiosError {
    fn from(e: windows::core::Error) -> Self {
        Self::Wmi(format!("{} ({:#010x})", e.message(), e.code().0))
    }
}
pub type Result<T> = std::result::Result<T, BiosError>;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct GpuPower {
    pub custom_tgp: bool,
    pub ppab: bool,
    pub dstate: u8,
    pub peak_temp: u8,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SystemData {
    pub status: u16,
    pub thermal_policy: u8,
    pub support: u8,
    pub pl4: u8,
    pub bios_oc: u8,
    pub gpu_switch: u8,
    pub pl_with_gpu: u8,
}

/// Four keyboard zones in BIOS order: right, middle, left, WASD.
pub type Colors = [[u8; 3]; 4];

pub struct Bios {
    svc: IWbemServices,
    data_class: IWbemClassObject,
    method_class: IWbemClassObject,
    /// Object path of the method provider; its name differs between machines.
    instance: BSTR,
}

impl Bios {
    /// Connects to WMI. The calling thread must have COM initialised.
    pub fn open() -> Result<Self> {
        unsafe {
            let svc = connect(w!("root\\wmi"))?;
            let mut data_class = None;
            svc.GetObject(
                &BSTR::from("hpqBDataIn"),
                WBEM_FLAG_RETURN_WBEM_COMPLETE,
                None,
                Some(&mut data_class),
                None,
            )?;
            let mut method_class = None;
            svc.GetObject(
                &BSTR::from("hpqBIntM"),
                WBEM_FLAG_RETURN_WBEM_COMPLETE,
                None,
                Some(&mut method_class),
                None,
            )?;
            let missing = || BiosError::Wmi("hpqBIntM not found".into());
            let rows = svc.CreateInstanceEnum(
                &BSTR::from("hpqBIntM"),
                WBEM_FLAG_FORWARD_ONLY | WBEM_FLAG_RETURN_IMMEDIATELY,
                None,
            )?;
            let (mut row, mut n) = ([None], 0);
            rows.Next(5000, &mut row, &mut n).ok()?;
            let row = row[0].take().ok_or_else(missing)?;
            let instance = BSTR::from(variant_string(&get(&row, w!("__RELPATH"))?));
            Ok(Self {
                svc,
                data_class: data_class.ok_or_else(missing)?,
                method_class: method_class.ok_or_else(missing)?,
                instance,
            })
        }
    }

    /// Sends a raw command. `out` must be 0, 4 or 128.
    pub fn call(&self, cmd: u32, kind: u32, input: Option<&[u8]>, out: usize) -> Result<Vec<u8>> {
        let (code, data) = self.call_raw(cmd, kind, input, out)?;
        if code == 0 {
            Ok(data)
        } else {
            Err(BiosError::Code(code))
        }
    }

    fn call_raw(
        &self,
        cmd: u32,
        kind: u32,
        input: Option<&[u8]>,
        out: usize,
    ) -> Result<(i32, Vec<u8>)> {
        unsafe {
            let method = format!("hpqBIOSInt{out}\0")
                .encode_utf16()
                .collect::<Vec<_>>();
            let data = self.data_class.SpawnInstance(0)?;
            put(&data, w!("Sign"), &bytes_variant(&SIGN)?)?;
            put(&data, w!("Command"), &VARIANT::from(cmd as i32))?;
            put(&data, w!("CommandType"), &VARIANT::from(kind as i32))?;
            put(
                &data,
                w!("Size"),
                &VARIANT::from(input.map_or(0, |b| b.len()) as i32),
            )?;
            if let Some(bytes) = input {
                put(&data, w!("hpqBData"), &bytes_variant(bytes)?)?;
            }

            let mut signature = None;
            self.method_class.GetMethod(
                PCWSTR(method.as_ptr()),
                0,
                &mut signature,
                std::ptr::null_mut(),
            )?;
            let signature = signature.ok_or_else(|| BiosError::Wmi("no method".into()))?;
            let args = signature.SpawnInstance(0)?;
            put(
                &args,
                w!("InData"),
                &VARIANT::from(data.cast::<IUnknown>()?),
            )?;

            let mut reply = None;
            self.svc.ExecMethod(
                &self.instance,
                &BSTR::from(format!("hpqBIOSInt{out}")),
                WBEM_GENERIC_FLAG_TYPE(0),
                None,
                &args,
                Some(&mut reply),
                None,
            )?;
            let reply = reply.ok_or_else(|| BiosError::Wmi("no reply".into()))?;
            let result = get(&reply, w!("OutData"))?;
            let result = IUnknown::try_from(&result)?.cast::<IWbemClassObject>()?;
            let code = i32::try_from(&get(&result, w!("rwReturnCode"))?)?;
            let mut bytes = if out == 0 {
                Vec::new()
            } else {
                variant_bytes(&get(&result, w!("Data"))?)
            };
            // Callers index into the reply, so always hand back the full size.
            bytes.resize(out, 0);
            Ok((code, bytes))
        }
    }

    /// Like `call`, but treats any failure as an all-zero reply.
    fn query(&self, cmd: u32, kind: u32, input: &[u8], out: usize) -> Vec<u8> {
        self.call(cmd, kind, Some(input), out)
            .unwrap_or_else(|_| vec![0; out])
    }

    // --- Thermal -----------------------------------------------------------

    pub fn fan_count(&self) -> Result<u8> {
        Ok(self.call(DEFAULT, 0x10, Some(&ZERO), 4)?[0])
    }
    pub fn fan_type(&self) -> Result<u8> {
        Ok(self.call(DEFAULT, 0x2C, Some(&ZERO), 128)?[0])
    }
    /// CPU and GPU fan levels, in hundreds of rpm.
    pub fn fan_level(&self) -> Result<[u8; 2]> {
        let d = self.call(DEFAULT, 0x2D, Some(&ZERO), 128)?;
        Ok([d[0], d[1]])
    }
    /// `[0xFF, 0xFF]` hands control back to the firmware.
    pub fn set_fan_level(&self, v: [u8; 2]) -> Result<()> {
        self.call(DEFAULT, 0x2E, Some(&[v[0], v[1], 0, 0]), 0)
            .map(drop)
    }
    pub fn set_fan_mode(&self, mode: u8) -> Result<()> {
        self.call(DEFAULT, 0x1A, Some(&[0xFF, mode, 0, 0]), 0)
            .map(drop)
    }
    /// Raw fan table: count, level count, then `(fan1, fan2, temp)` triplets.
    pub fn fan_table(&self) -> Result<Vec<u8>> {
        self.call(DEFAULT, 0x2F, Some(&ZERO), 128)
    }
    pub fn set_fan_table(&self, levels: &[[u8; 3]]) -> Result<()> {
        let mut d = [0u8; 128];
        d[0] = 2;
        d[1] = levels.len().min(14) as u8;
        for (i, l) in levels.iter().take(14).enumerate() {
            d[2 + i * 3..5 + i * 3].copy_from_slice(l);
        }
        self.call(DEFAULT, 0x32, Some(&d), 0).map(drop)
    }
    pub fn max_fan(&self) -> Result<bool> {
        Ok(self.call(DEFAULT, 0x26, Some(&ZERO), 4)?[0] & 1 != 0)
    }
    pub fn set_max_fan(&self, on: bool) -> Result<()> {
        self.call(DEFAULT, 0x27, Some(&[on as u8, 0, 0, 0]), 0)
            .map(drop)
    }
    pub fn temperature(&self) -> Result<u8> {
        Ok(self.call(DEFAULT, 0x23, Some(&[1, 0, 0, 0]), 4)?[0])
    }
    /// 0 = unknown, 1 = throttling, 4 = normal.
    pub fn throttling(&self) -> u8 {
        self.query(DEFAULT, 0x35, &[0, 4, 0, 0], 128)[1]
    }

    // --- Performance -------------------------------------------------------

    pub fn gpu_power(&self) -> Result<GpuPower> {
        let d = self.call(DEFAULT, 0x21, Some(&ZERO), 4)?;
        Ok(GpuPower {
            custom_tgp: d[0] == 1,
            ppab: d[1] == 1,
            dstate: d[2],
            peak_temp: d[3],
        })
    }
    pub fn set_gpu_power(&self, p: GpuPower) -> Result<()> {
        let d = [
            p.custom_tgp as u8,
            p.ppab as u8,
            p.dstate.max(1),
            p.peak_temp,
        ];
        self.call(DEFAULT, 0x22, Some(&d), 0).map(drop)
    }
    /// 0 = hybrid, 1 = discrete, 2 = Optimus.
    pub fn gpu_mode(&self) -> u8 {
        self.call(LEGACY, 0x52, None, 4).map_or(0, |d| d[0])
    }
    /// Takes effect after a reboot.
    pub fn set_gpu_mode(&self, mode: u8) -> Result<()> {
        self.call(GPU_MODE, 0x52, Some(&[mode, 0, 0, 0]), 0)
            .map(drop)
    }
    /// PL1, PL2, PL4, shared-with-GPU limit, in watts. 0xFF leaves a limit as is.
    pub fn set_cpu_power(&self, limits: [u8; 4]) -> Result<()> {
        self.call(DEFAULT, 0x29, Some(&limits), 0).map(drop)
    }
    pub fn set_xmp(&self, on: bool) -> Result<()> {
        self.call(DEFAULT, 0x19, Some(&[on as u8, 0, 0, 0]), 0)
            .map(drop)
    }
    pub fn set_idle(&self, on: bool) -> Result<()> {
        self.call(DEFAULT, 0x31, Some(&[on as u8, 0, 0, 0]), 4)
            .map(drop)
    }

    // --- Capabilities ------------------------------------------------------

    pub fn system(&self) -> Result<SystemData> {
        let d = self.call(DEFAULT, 0x28, None, 128)?;
        Ok(SystemData {
            status: u16::from_le_bytes([d[0], d[1]]),
            thermal_policy: d[3],
            support: d[4],
            pl4: d[5],
            bios_oc: d[6],
            gpu_switch: d[7],
            pl_with_gpu: d[8],
        })
    }
    pub fn born_date(&self) -> Result<String> {
        let d = self.call(LEGACY, 0x10, None, 128)?;
        Ok(d[..8]
            .iter()
            .filter(|b| b.is_ascii_digit())
            .map(|&b| b as char)
            .collect())
    }
    /// Smart adapter: 0 unsupported, 1 ok, 2 underpowered, 3 battery, 4 faulty.
    pub fn adapter(&self) -> Result<u8> {
        Ok(self.call(LEGACY, 0x0F, Some(&ZERO), 4)?[0])
    }
    pub fn has_overclock(&self) -> u8 {
        self.query(DEFAULT, 0x35, &ZERO, 128)[2]
    }
    pub fn has_memory_overclock(&self) -> u8 {
        self.query(DEFAULT, 0x18, &ZERO, 128)[2]
    }

    // --- Keyboard ----------------------------------------------------------

    /// 0 standard, 1 with numpad, 2 tenkeyless, 3 per-key RGB.
    pub fn kbd_type(&self) -> u8 {
        self.query(DEFAULT, 0x2B, &ZERO, 4)[0]
    }
    pub fn has_backlight(&self) -> bool {
        self.query(KEYBOARD, 0x01, &ZERO, 4)[0] & 1 != 0
    }
    pub fn backlight(&self) -> Result<bool> {
        Ok(self.call(KEYBOARD, 0x04, Some(&ZERO), 4)?[0] == 0xE4)
    }
    pub fn set_backlight(&self, on: bool) -> Result<()> {
        let v = if on { 0xE4 } else { 0x64 };
        self.call(KEYBOARD, 0x05, Some(&[v, 0, 0, 0]), 0).map(drop)
    }
    /// `None` when the keyboard does not have four colour zones.
    pub fn colors(&self) -> Result<Option<Colors>> {
        let d = self.call(KEYBOARD, 0x02, Some(&ZERO), 128)?;
        if d[0] != 3 {
            return Ok(None);
        }
        let mut c = Colors::default();
        for (i, zone) in c.iter_mut().enumerate() {
            zone.copy_from_slice(&d[25 + i * 3..28 + i * 3]);
        }
        Ok(Some(c))
    }
    pub fn set_colors(&self, c: &Colors) -> Result<()> {
        let mut d = [0u8; 128];
        d[0] = 3;
        for (i, zone) in c.iter().enumerate() {
            d[25 + i * 3..28 + i * 3].copy_from_slice(zone);
        }
        self.call(KEYBOARD, 0x03, Some(&d), 0).map(drop)
    }
    pub fn anim_table(&self) -> Result<Vec<u8>> {
        self.call(KEYBOARD, 0x06, Some(&ZERO), 128)
    }
    pub fn set_anim_table(&self, bytes: &[u8]) -> Result<()> {
        let mut d = [0u8; 128];
        let n = bytes.len().min(128);
        d[..n].copy_from_slice(&bytes[..n]);
        self.call(KEYBOARD, 0x07, Some(&d), 0).map(drop)
    }
}

// --- WMI plumbing ----------------------------------------------------------

pub(crate) fn connect(namespace: PCWSTR) -> windows::core::Result<IWbemServices> {
    unsafe {
        let locator: IWbemLocator = CoCreateInstance(&WbemLocator, None, CLSCTX_INPROC_SERVER)?;
        let empty = BSTR::new();
        let svc = locator.ConnectServer(
            &BSTR::from_wide(namespace.as_wide()),
            &empty,
            &empty,
            &empty,
            0,
            &empty,
            None,
        )?;
        CoSetProxyBlanket(
            &svc,
            10, // RPC_C_AUTHN_WINNT
            0,  // RPC_C_AUTHZ_NONE
            None,
            RPC_C_AUTHN_LEVEL_CALL,
            RPC_C_IMP_LEVEL_IMPERSONATE,
            None,
            EOAC_NONE,
        )?;
        Ok(svc)
    }
}

unsafe fn put(obj: &IWbemClassObject, name: PCWSTR, v: &VARIANT) -> windows::core::Result<()> {
    unsafe { obj.Put(name, 0, v, 0) }
}

unsafe fn get(obj: &IWbemClassObject, name: PCWSTR) -> windows::core::Result<VARIANT> {
    let mut v = VARIANT::default();
    unsafe { obj.Get(name, 0, &mut v, None, None)? };
    Ok(v)
}

/// Owned `VT_ARRAY | VT_UI1` variant; dropping the `VARIANT` frees the array.
fn bytes_variant(bytes: &[u8]) -> windows::core::Result<VARIANT> {
    unsafe {
        let array = SafeArrayCreateVector(VT_UI1, 0, bytes.len() as u32);
        if array.is_null() {
            return Err(windows::Win32::Foundation::E_OUTOFMEMORY.into());
        }
        let mut data = std::ptr::null_mut();
        SafeArrayAccessData(array, &mut data)?;
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), data.cast(), bytes.len());
        SafeArrayUnaccessData(array)?;
        let mut v = VARIANT::default();
        let inner = &mut *v.Anonymous.Anonymous;
        inner.vt = VARENUM(VT_ARRAY.0 | VT_UI1.0);
        inner.Anonymous.parray = array;
        Ok(v)
    }
}

fn variant_bytes(v: &VARIANT) -> Vec<u8> {
    unsafe {
        let inner = &v.Anonymous.Anonymous;
        if inner.vt.0 != VT_ARRAY.0 | VT_UI1.0 {
            return Vec::new();
        }
        let array = inner.Anonymous.parray;
        let (Ok(lo), Ok(hi)) = (SafeArrayGetLBound(array, 1), SafeArrayGetUBound(array, 1)) else {
            return Vec::new();
        };
        let mut data = std::ptr::null_mut();
        if hi < lo || SafeArrayAccessData(array, &mut data).is_err() {
            return Vec::new();
        }
        let bytes = std::slice::from_raw_parts(data.cast::<u8>(), (hi - lo + 1) as usize).to_vec();
        let _ = SafeArrayUnaccessData(array);
        bytes
    }
}

/// Reads string properties of the first instance of a `root\cimv2` class.
pub fn cimv2_strings<const N: usize>(class: &str, props: [&str; N]) -> [String; N] {
    let read = || -> windows::core::Result<[String; N]> {
        unsafe {
            let svc = connect(w!("root\\cimv2"))?;
            let rows = svc.ExecQuery(
                &BSTR::from("WQL"),
                &BSTR::from(format!("SELECT {} FROM {class}", props.join(","))),
                WBEM_FLAG_FORWARD_ONLY | WBEM_FLAG_RETURN_IMMEDIATELY,
                None,
            )?;
            let mut row = [None];
            let mut n = 0;
            rows.Next(5000, &mut row, &mut n).ok()?;
            let row = row[0].take().ok_or(windows::Win32::Foundation::E_FAIL)?;
            Ok(props.map(|p| {
                let name: Vec<u16> = p.encode_utf16().chain([0]).collect();
                get(&row, PCWSTR(name.as_ptr()))
                    .ok()
                    .map(|v| variant_string(&v))
                    .map(|s| s.trim().to_owned())
                    .unwrap_or_default()
            }))
        }
    };
    read().unwrap_or_else(|_| std::array::from_fn(|_| String::new()))
}

/// Blocks on the Omen key WMI event; calls `f` for each press until it returns false.
pub fn watch_omen_key(mut f: impl FnMut() -> bool) -> windows::core::Result<()> {
    unsafe {
        let svc = connect(w!("root\\wmi"))?;
        let events = svc.ExecNotificationQuery(
            &BSTR::from("WQL"),
            &BSTR::from("SELECT * FROM hpqBEvnt WHERE eventData = 8613 AND eventId = 29"),
            WBEM_FLAG_FORWARD_ONLY | WBEM_FLAG_RETURN_IMMEDIATELY,
            None,
        )?;
        loop {
            let mut row = [None];
            let mut n = 0;
            events.Next(WBEM_INFINITE, &mut row, &mut n).ok()?;
            if n > 0 && !f() {
                return Ok(());
            }
        }
    }
}

/// Joins the multithreaded COM apartment for the lifetime of the value.
pub struct ComGuard;
impl ComGuard {
    pub fn new() -> Self {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        }
        Self
    }
}
impl Default for ComGuard {
    fn default() -> Self {
        Self::new()
    }
}
impl Drop for ComGuard {
    fn drop(&mut self) {
        unsafe { CoUninitialize() }
    }
}

fn variant_string(v: &VARIANT) -> String {
    unsafe {
        let inner = &v.Anonymous.Anonymous;
        if inner.vt == VT_BSTR {
            inner.Anonymous.bstrVal.to_string()
        } else {
            String::new()
        }
    }
}
