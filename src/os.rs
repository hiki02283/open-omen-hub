//! Windows services Open Omen Hub relies on: display, power, scheduled task, processes.

use std::ffi::c_void;
use std::path::PathBuf;

use windows::Win32::Devices::DeviceAndDriverInstallation::*;
use windows::Win32::Devices::Properties::*;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::Security::*;
use windows::Win32::System::Com::*;
use windows::Win32::System::LibraryLoader::*;
use windows::Win32::System::Performance::*;
use windows::Win32::System::Power::*;
use windows::Win32::System::ProcessStatus::*;
use windows::Win32::System::Registry::*;
use windows::Win32::System::Services::*;
use windows::Win32::System::SystemInformation::*;
use windows::Win32::System::TaskScheduler::*;
use windows::Win32::System::Threading::*;
use windows::Win32::System::Variant::VARIANT;
use windows::Win32::UI::ColorSystem::*;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{BOOL, BSTR, HSTRING, Interface, PCSTR, PCWSTR, s, w};

pub const TASK: &str = "OpenOmenHub";

pub fn is_elevated() -> bool {
    unsafe {
        let mut token = HANDLE::default();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token).is_err() {
            return false;
        }
        let mut e = TOKEN_ELEVATION::default();
        let mut n = 0;
        let ok = GetTokenInformation(
            token,
            TokenElevation,
            Some((&raw mut e).cast()),
            size_of::<TOKEN_ELEVATION>() as u32,
            &mut n,
        );
        let _ = CloseHandle(token);
        ok.is_ok() && e.TokenIsElevated != 0
    }
}

/// Restarts this program through the UAC prompt. Returns false if declined.
pub fn relaunch_elevated(args: &str) -> bool {
    let Ok(exe) = std::env::current_exe() else {
        return false;
    };
    shell_run("runas", &exe.to_string_lossy(), args, true)
}

/// `ShellExecute` wrapper; `verb` may be empty.
pub fn shell_run(verb: &str, file: &str, args: &str, show: bool) -> bool {
    let (verb, file, args) = (
        HSTRING::from(verb),
        HSTRING::from(file),
        HSTRING::from(args),
    );
    let cmd = if show {
        SW_SHOWNORMAL
    } else {
        SW_SHOWMINNOACTIVE
    };
    let r = unsafe { ShellExecuteW(None, &verb, &file, &args, PCWSTR::null(), cmd) };
    r.0 as isize > 32
}

/// Gives memory that is no longer needed back to the system.
pub fn trim_memory() {
    unsafe {
        let heap = windows::Win32::System::Memory::GetProcessHeap();
        if let Ok(heap) = heap {
            windows::Win32::System::Memory::HeapCompact(heap, Default::default());
        }
        let _ = EmptyWorkingSet(GetCurrentProcess());
    }
}

// --- Display ---------------------------------------------------------------

fn devmode() -> DEVMODEW {
    DEVMODEW {
        dmSize: size_of::<DEVMODEW>() as u16,
        ..Default::default()
    }
}

pub fn refresh_rate() -> u32 {
    let mut m = devmode();
    let ok = unsafe { EnumDisplaySettingsW(None, ENUM_CURRENT_SETTINGS, &mut m) };
    if ok.as_bool() {
        m.dmDisplayFrequency
    } else {
        0
    }
}

/// Refresh rates of the primary display at its current resolution, ascending.
pub fn refresh_rates() -> Vec<u32> {
    let mut cur = devmode();
    let mut rates = Vec::new();
    unsafe {
        if !EnumDisplaySettingsW(None, ENUM_CURRENT_SETTINGS, &mut cur).as_bool() {
            return rates;
        }
        let mut m = devmode();
        let mut i = 0;
        while EnumDisplaySettingsW(None, ENUM_DISPLAY_SETTINGS_MODE(i), &mut m).as_bool() {
            if m.dmPelsWidth == cur.dmPelsWidth && m.dmPelsHeight == cur.dmPelsHeight {
                rates.push(m.dmDisplayFrequency);
            }
            i += 1;
        }
    }
    rates.sort_unstable();
    rates.dedup();
    rates
}

pub fn set_refresh_rate(hz: u32) -> bool {
    let mut m = devmode();
    unsafe {
        if !EnumDisplaySettingsW(None, ENUM_CURRENT_SETTINGS, &mut m).as_bool() {
            return false;
        }
        m.dmDisplayFrequency = hz;
        m.dmFields = DM_DISPLAYFREQUENCY;
        ChangeDisplaySettingsW(Some(&m), CDS_TEST) == DISP_CHANGE_SUCCESSFUL
            && ChangeDisplaySettingsW(Some(&m), CDS_UPDATEREGISTRY) == DISP_CHANGE_SUCCESSFUL
    }
}

/// `hwnd` is any window of ours; its default handler carries out the request.
pub fn display_off(hwnd: HWND) {
    unsafe {
        let _ = PostMessageW(
            Some(hwnd),
            WM_SYSCOMMAND,
            WPARAM(SC_MONITORPOWER as usize),
            LPARAM(2),
        );
    }
}

pub fn reload_color_profile() {
    unsafe {
        let _ = WcsSetCalibrationManagementState(false);
        let _ = WcsSetCalibrationManagementState(true);
    }
}

// --- Power and load ---------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Power {
    pub on_ac: bool,
    pub battery: Option<u8>,
    pub charging: bool,
}

pub fn power() -> Power {
    let mut s = SYSTEM_POWER_STATUS::default();
    if unsafe { GetSystemPowerStatus(&mut s) }.is_err() {
        return Power {
            on_ac: true,
            ..Default::default()
        };
    }
    Power {
        // 255 means unknown; assume mains so programs are not switched.
        on_ac: s.ACLineStatus != 0,
        battery: (s.BatteryLifePercent <= 100).then_some(s.BatteryLifePercent),
        charging: s.BatteryFlag != 255 && s.BatteryFlag & 8 != 0,
    }
}

/// CPU load between successive calls.
#[derive(Default)]
pub struct CpuLoad {
    last: Option<(u64, u64)>,
}
impl CpuLoad {
    pub fn sample(&mut self) -> Option<u8> {
        let (mut idle, mut kernel, mut user) = Default::default();
        unsafe { GetSystemTimes(Some(&mut idle), Some(&mut kernel), Some(&mut user)).ok()? };
        let n = |f: FILETIME| (f.dwHighDateTime as u64) << 32 | f.dwLowDateTime as u64;
        let now = (n(idle), n(kernel) + n(user)); // kernel time includes idle
        let prev = self.last.replace(now)?;
        let total = now.1.checked_sub(prev.1).filter(|t| *t > 0)?;
        let idle = now.0.saturating_sub(prev.0).min(total);
        Some(((total - idle) * 100 / total) as u8)
    }
    pub fn reset(&mut self) {
        self.last = None;
    }
}

/// Used physical memory, percent.
pub fn memory_load() -> u8 {
    let mut m = MEMORYSTATUSEX {
        dwLength: size_of::<MEMORYSTATUSEX>() as u32,
        ..Default::default()
    };
    unsafe {
        let _ = GlobalMemoryStatusEx(&mut m);
    }
    m.dwMemoryLoad as u8
}

/// Returns `(used_bytes, total_bytes)` of physical RAM.
pub fn memory_usage() -> (u64, u64) {
    let mut m = MEMORYSTATUSEX {
        dwLength: size_of::<MEMORYSTATUSEX>() as u32,
        ..Default::default()
    };
    unsafe {
        let _ = GlobalMemoryStatusEx(&mut m);
    }
    (
        m.ullTotalPhys.saturating_sub(m.ullAvailPhys),
        m.ullTotalPhys,
    )
}

// --- Temperatures without the Embedded Controller ---------------------------

/// Hottest ACPI thermal zone, through the performance counters.
pub struct ThermalZone {
    query: PDH_HQUERY,
    counter: PDH_HCOUNTER,
}
unsafe impl Send for ThermalZone {}
impl ThermalZone {
    pub fn open() -> Option<Self> {
        unsafe {
            let mut query = PDH_HQUERY::default();
            if PdhOpenQueryW(None, 0, &mut query) != 0 {
                return None;
            }
            let mut z = Self {
                query,
                counter: PDH_HCOUNTER::default(),
            };
            let path = w!(r"\Thermal Zone Information(*)\High Precision Temperature");
            (PdhAddEnglishCounterW(query, path, 0, &mut z.counter) == 0).then_some(z)
        }
    }
    pub fn read(&self) -> Option<u8> {
        unsafe {
            if PdhCollectQueryData(self.query) != 0 {
                return None;
            }
            let (mut size, mut count) = (0u32, 0u32);
            PdhGetFormattedCounterArrayW(self.counter, PDH_FMT_LONG, &mut size, &mut count, None);
            if size == 0 {
                return None;
            }
            // u64 storage keeps the items aligned.
            let mut buf = vec![0u64; (size as usize).div_ceil(8)];
            let items = buf.as_mut_ptr().cast::<PDH_FMT_COUNTERVALUE_ITEM_W>();
            if PdhGetFormattedCounterArrayW(
                self.counter,
                PDH_FMT_LONG,
                &mut size,
                &mut count,
                Some(items),
            ) != 0
            {
                return None;
            }
            std::slice::from_raw_parts(items, count as usize)
                .iter()
                .map(|i| (i.FmtValue.Anonymous.longValue as f32 / 10.0 - 273.15).round())
                .filter(|t| (1.0..=110.0).contains(t))
                .map(|t| t as u8)
                .max()
        }
    }
}
impl Drop for ThermalZone {
    fn drop(&mut self) {
        unsafe {
            PdhCloseQuery(self.query);
        }
    }
}

#[repr(C)]
struct Utilization {
    gpu: u32,
    memory: u32,
}

/// NVIDIA GPU temperature and utilization. Never touches a GPU that is powered down,
/// since asking for its metrics would wake it up and drain the battery.
pub struct Nvml {
    init: unsafe extern "C" fn() -> i32,
    shutdown: unsafe extern "C" fn() -> i32,
    device: unsafe extern "C" fn(u32, *mut *mut c_void) -> i32,
    temp: unsafe extern "C" fn(*mut c_void, u32, *mut u32) -> i32,
    util: Option<unsafe extern "C" fn(*mut c_void, *mut Utilization) -> i32>,
    power: Option<unsafe extern "C" fn(*mut c_void, *mut u32) -> i32>,
    power_default: Option<unsafe extern "C" fn(*mut c_void, *mut u32) -> i32>,
    power_enforced: Option<unsafe extern "C" fn(*mut c_void, *mut u32) -> i32>,
    power_constraints: Option<unsafe extern "C" fn(*mut c_void, *mut u32, *mut u32) -> i32>,
    node: u32,
}
impl Nvml {
    pub fn open() -> Option<Self> {
        let node = nvidia_node()?;
        unsafe {
            let lib = LoadLibraryExW(w!("nvml.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32).ok()?;
            let f = |n: PCSTR| GetProcAddress(lib, n);
            let util = f(s!("nvmlDeviceGetUtilizationRates")).map(|p| {
                std::mem::transmute::<_, unsafe extern "C" fn(*mut c_void, *mut Utilization) -> i32>(
                    p,
                )
            });
            let power = f(s!("nvmlDeviceGetPowerUsage")).map(|p| {
                std::mem::transmute::<_, unsafe extern "C" fn(*mut c_void, *mut u32) -> i32>(p)
            });
            let power_default = f(s!("nvmlDeviceGetPowerManagementDefaultLimit")).map(|p| {
                std::mem::transmute::<_, unsafe extern "C" fn(*mut c_void, *mut u32) -> i32>(p)
            });
            let power_enforced = f(s!("nvmlDeviceGetEnforcedPowerLimit")).map(|p| {
                std::mem::transmute::<_, unsafe extern "C" fn(*mut c_void, *mut u32) -> i32>(p)
            });
            let power_constraints =
                f(s!("nvmlDeviceGetPowerManagementLimitConstraints")).map(|p| {
                    std::mem::transmute::<
                        _,
                        unsafe extern "C" fn(*mut c_void, *mut u32, *mut u32) -> i32,
                    >(p)
                });
            Some(Self {
                init: std::mem::transmute::<_, unsafe extern "C" fn() -> i32>(f(s!(
                    "nvmlInit_v2"
                ))?),
                shutdown: std::mem::transmute::<_, unsafe extern "C" fn() -> i32>(f(s!(
                    "nvmlShutdown"
                ))?),
                device: std::mem::transmute::<_, unsafe extern "C" fn(u32, *mut *mut c_void) -> i32>(
                    f(s!("nvmlDeviceGetHandleByIndex_v2"))?,
                ),
                temp: std::mem::transmute::<
                    _,
                    unsafe extern "C" fn(*mut c_void, u32, *mut u32) -> i32,
                >(f(s!("nvmlDeviceGetTemperature"))?),
                util,
                power,
                power_default,
                power_enforced,
                power_constraints,
                node,
            })
        }
    }
    pub fn read(&self) -> Option<u8> {
        if !device_awake(self.node) {
            return None;
        }
        unsafe {
            if (self.init)() != 0 {
                return None;
            }
            let (mut dev, mut t) = (std::ptr::null_mut(), 0);
            let ok = (self.device)(0, &mut dev) == 0 && (self.temp)(dev, 0, &mut t) == 0;
            (self.shutdown)();
            (ok && (1..=110).contains(&t)).then_some(t as u8)
        }
    }
    pub fn utilization(&self) -> Option<u8> {
        let util = self.util?;
        if !device_awake(self.node) {
            return None;
        }
        unsafe {
            if (self.init)() != 0 {
                return None;
            }
            let mut dev = std::ptr::null_mut();
            let mut u = Utilization { gpu: 0, memory: 0 };
            let ok = (self.device)(0, &mut dev) == 0 && util(dev, &mut u) == 0;
            (self.shutdown)();
            (ok && u.gpu <= 100).then_some(u.gpu as u8)
        }
    }
    /// Current GPU power draw in watts.
    pub fn power_watts(&self) -> Option<f32> {
        let power = self.power?;
        if !device_awake(self.node) {
            return None;
        }
        unsafe {
            if (self.init)() != 0 {
                return None;
            }
            let (mut dev, mut mw) = (std::ptr::null_mut(), 0u32);
            let ok = (self.device)(0, &mut dev) == 0 && power(dev, &mut mw) == 0;
            (self.shutdown)();
            (ok && mw > 0 && mw <= 500_000).then_some(mw as f32 / 1000.0)
        }
    }
    /// Verified GPU power limits `(default_w, enforced_w, max_w)` from NVML.
    pub fn power_limits(&self) -> Option<[f32; 3]> {
        if !device_awake(self.node) {
            return None;
        }
        unsafe {
            if (self.init)() != 0 {
                return None;
            }
            let mut dev = std::ptr::null_mut();
            if (self.device)(0, &mut dev) != 0 {
                (self.shutdown)();
                return None;
            }
            let mut def_mw = 0u32;
            let mut enf_mw = 0u32;
            let mut min_mw = 0u32;
            let mut max_mw = 0u32;
            let ok_def = self.power_default.is_some_and(|f| f(dev, &mut def_mw) == 0);
            let ok_enf = self
                .power_enforced
                .is_some_and(|f| f(dev, &mut enf_mw) == 0);
            let ok_max = self
                .power_constraints
                .is_some_and(|f| f(dev, &mut min_mw, &mut max_mw) == 0);
            (self.shutdown)();
            let def = ok_def.then_some(def_mw as f32 / 1000.0).filter(|&v| v > 0.0);
            let enf = ok_enf.then_some(enf_mw as f32 / 1000.0).filter(|&v| v > 0.0);
            let max = ok_max.then_some(max_mw as f32 / 1000.0).filter(|&v| v > 0.0);
            let d = def.or(enf).or(max)?;
            let e = enf.or(def).or(max)?;
            let m = max.or(enf).or(def)?;
            Some([d, e, m])
        }
    }
}

fn nvidia_node() -> Option<u32> {
    // Display adapters: {4d36e968-e325-11ce-bfc1-08002be10318}
    let class = w!("{4d36e968-e325-11ce-bfc1-08002be10318}");
    let flags = CM_GETIDLIST_FILTER_CLASS | CM_GETIDLIST_FILTER_PRESENT;
    unsafe {
        let mut len = 0;
        if CM_Get_Device_ID_List_SizeW(&mut len, class, flags) != CR_SUCCESS {
            return None;
        }
        let mut buf = vec![0u16; len as usize];
        if CM_Get_Device_ID_ListW(class, &mut buf, flags) != CR_SUCCESS {
            return None;
        }
        let id = buf.split(|c| *c == 0).find(|s| {
            String::from_utf16_lossy(s)
                .to_uppercase()
                .contains("VEN_10DE")
        })?;
        let id: Vec<u16> = id.iter().copied().chain([0]).collect();
        let mut node = 0;
        (CM_Locate_DevNodeW(&mut node, PCWSTR(id.as_ptr()), CM_LOCATE_DEVNODE_NORMAL) == CR_SUCCESS)
            .then_some(node)
    }
}

fn device_awake(node: u32) -> bool {
    unsafe {
        let mut data = CM_POWER_DATA::default();
        let mut kind = DEVPROPTYPE::default();
        let mut size = size_of::<CM_POWER_DATA>() as u32;
        let r = CM_Get_DevNode_PropertyW(
            node,
            &DEVPKEY_Device_PowerData,
            &mut kind,
            Some((&raw mut data).cast()),
            &mut size,
            0,
        );
        r == CR_SUCCESS && data.PD_MostRecentPowerState == PowerDeviceD0
    }
}

// --- Scheduled task ----------------------------------------------------------

fn task_folder() -> windows::core::Result<ITaskFolder> {
    unsafe {
        let svc: ITaskService = CoCreateInstance(&TaskScheduler, None, CLSCTX_INPROC_SERVER)?;
        let none = VARIANT::default();
        svc.Connect(&none, &none, &none, &none)?;
        svc.GetFolder(&BSTR::from("\\"))
    }
}

/// The program a root-folder task starts, if the task exists.
pub fn task_executable(name: &str) -> Option<PathBuf> {
    unsafe {
        let def = task_folder()
            .ok()?
            .GetTask(&BSTR::from(name))
            .ok()?
            .Definition()
            .ok()?;
        let exec: IExecAction = def.Actions().ok()?.get_Item(1).ok()?.cast().ok()?;
        let mut path = BSTR::new();
        exec.Path(&mut path).ok()?;
        Some(PathBuf::from(path.to_string().trim_matches('"')))
    }
}

pub fn autostart_enabled() -> bool {
    task_executable(TASK).is_some()
}

/// Registers (or removes) an elevated logon task, so that starting with
/// Windows needs no UAC prompt.
pub fn set_autostart(on: bool) -> Result<(), String> {
    if on {
        return set_autostart_for(&std::env::current_exe().map_err(|e| e.to_string())?);
    }
    let gone = ERROR_FILE_NOT_FOUND.to_hresult();
    match task_folder().and_then(|f| unsafe { f.DeleteTask(&BSTR::from(TASK), 0) }) {
        Err(e) if e.code() != gone => Err(e.message()),
        _ => Ok(()),
    }
}

pub fn set_autostart_for(exe: &std::path::Path) -> Result<(), String> {
    let none = VARIANT::default();
    let xml = task_xml(&exe.to_string_lossy(), &current_user());
    task_folder()
        .and_then(|f| unsafe {
            f.RegisterTask(
                &BSTR::from(TASK),
                &BSTR::from(xml),
                TASK_CREATE_OR_UPDATE.0,
                &none,
                &none,
                TASK_LOGON_INTERACTIVE_TOKEN,
                &none,
            )
        })
        .map(drop)
        .map_err(|e| e.message())
}

fn current_user() -> String {
    let v = |n| std::env::var(n).unwrap_or_default();
    format!("{}\\{}", v("USERDOMAIN"), v("USERNAME"))
}

fn task_xml(exe: &str, user: &str) -> String {
    let esc = |s: &str| {
        s.replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;")
    };
    let (exe, user) = (esc(exe), esc(user));
    format!(
        r#"<?xml version="1.0"?>
<Task version="1.2" xmlns="http://schemas.microsoft.com/windows/2004/02/mit/task">
  <RegistrationInfo><Description>Starts Open Omen Hub at logon.</Description></RegistrationInfo>
  <Triggers><LogonTrigger><Enabled>true</Enabled><UserId>{user}</UserId></LogonTrigger></Triggers>
  <Principals><Principal id="Author"><UserId>{user}</UserId><LogonType>InteractiveToken</LogonType><RunLevel>HighestAvailable</RunLevel></Principal></Principals>
  <Settings>
    <MultipleInstancesPolicy>IgnoreNew</MultipleInstancesPolicy>
    <DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries>
    <StopIfGoingOnBatteries>false</StopIfGoingOnBatteries>
    <ExecutionTimeLimit>PT0S</ExecutionTimeLimit>
    <Priority>5</Priority>
  </Settings>
  <Actions Context="Author"><Exec><Command>{exe}</Command><Arguments>--background</Arguments></Exec></Actions>
</Task>"#
    )
}

// --- OmenMon hand-over --------------------------------------------------------

fn processes(name: &str) -> Vec<u32> {
    use windows::Win32::System::RemoteDesktop::*;
    let mut out = Vec::new();
    unsafe {
        let mut list = std::ptr::null_mut();
        let mut n = 0;
        if WTSEnumerateProcessesW(None, 0, 1, &mut list, &mut n).is_ok() {
            for p in std::slice::from_raw_parts(list, n as usize) {
                if !p.pProcessName.is_null()
                    && p.pProcessName
                        .to_string()
                        .is_ok_and(|s| s.eq_ignore_ascii_case(name))
                {
                    out.push(p.ProcessId);
                }
            }
            WTSFreeMemory(list.cast());
        }
    }
    out
}

pub fn omenmon_running() -> bool {
    !processes("OmenMon.exe").is_empty()
}

/// Closes OmenMon and disables (does not delete) its scheduled tasks.
pub fn retire_omenmon() {
    unsafe {
        if let Ok(folder) = task_folder() {
            for t in ["OmenMon", "OmenMon Key", "OmenMon Mux"] {
                if let Ok(task) = folder.GetTask(&BSTR::from(t)) {
                    let _ = task.SetEnabled(VARIANT_FALSE);
                }
            }
        }
        for pid in processes("OmenMon.exe") {
            if let Ok(h) = OpenProcess(PROCESS_TERMINATE, false, pid) {
                let _ = TerminateProcess(h, 0);
                let _ = CloseHandle(h);
            }
        }
    }
}

// --- Advanced Optimus workaround ------------------------------------------------

const MUX_KEY: PCWSTR =
    w!(r"SYSTEM\CurrentControlSet\Services\nvlddmkm\Global\NvHybrid\Persistence\ACE");

fn mux_state() -> Option<u32> {
    let (mut v, mut n) = (0u32, 4u32);
    unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            MUX_KEY,
            w!("InternalMuxState"),
            RRF_RT_REG_DWORD,
            None,
            Some((&raw mut v).cast()),
            Some(&mut n),
        )
        .ok()
        .ok()?;
    }
    Some(v)
}

pub fn has_advanced_optimus() -> bool {
    mux_state().is_some()
}

/// Waits for switches to the discrete GPU and calls `f` after each one.
pub fn watch_mux(mut f: impl FnMut()) {
    unsafe {
        let mut key = HKEY::default();
        if RegOpenKeyExW(HKEY_LOCAL_MACHINE, MUX_KEY, None, KEY_NOTIFY, &mut key).is_err() {
            return;
        }
        let mut last = mux_state();
        while RegNotifyChangeKeyValue(key, false, REG_NOTIFY_CHANGE_LAST_SET, None, false).is_ok() {
            let now = mux_state();
            if now != last && now == Some(2) {
                f();
            }
            last = now;
        }
        let _ = RegCloseKey(key);
    }
}

/// Reloads the colour profile and restarts Explorer and the NVIDIA display
/// container, which is what brings brightness and colours back.
pub fn fix_optimus_colors() {
    reload_color_profile();
    unsafe {
        if let Ok(tray) = FindWindowW(w!("Shell_TrayWnd"), None) {
            // Explorer's own "Exit Explorer" message; winlogon restarts it.
            let _ = PostMessageW(Some(tray), WM_USER + 436, WPARAM(0), LPARAM(0));
            for _ in 0..20 {
                std::thread::sleep(std::time::Duration::from_millis(250));
                if FindWindowW(w!("Shell_TrayWnd"), None).is_err() {
                    break;
                }
            }
            if FindWindowW(w!("Shell_TrayWnd"), None).is_err() {
                // Through the existing shell token would be ideal; explorer
                // drops elevation itself when started as the shell.
                shell_run("", "explorer.exe", "", true);
            }
        }
    }
    restart_service(w!("NVDisplay.ContainerLocalSystem"));
}

fn restart_service(name: PCWSTR) {
    unsafe {
        let Ok(scm) = OpenSCManagerW(None, None, SC_MANAGER_CONNECT) else {
            return;
        };
        let access = SERVICE_STOP | SERVICE_START | SERVICE_QUERY_STATUS;
        if let Ok(svc) = OpenServiceW(scm, name, access) {
            let mut st = SERVICE_STATUS::default();
            let _ = ControlService(svc, SERVICE_CONTROL_STOP, &mut st);
            for _ in 0..40 {
                if QueryServiceStatus(svc, &mut st).is_err() || st.dwCurrentState == SERVICE_STOPPED
                {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(250));
            }
            let _ = StartServiceW(svc, None);
            let _ = CloseServiceHandle(svc);
        }
        let _ = CloseServiceHandle(scm);
    }
}

// --- Tray icon visibility -----------------------------------------------------------

/// Windows 11 puts new tray icons into the overflow flyout. Shows ours next to
/// the clock instead, unless the user has already decided about it.
/// Returns false while Explorer does not know the icon yet.
pub fn pin_tray_icon() -> bool {
    let Ok(exe) = std::env::current_exe() else {
        return true;
    };
    let exe = exe.to_string_lossy().to_lowercase();
    // Explorer may write known folders as "{GUID}\\OpenOmenHub\\OpenOmenHub.exe".
    let tail = exe.rsplitn(3, '\\').take(2).collect::<Vec<_>>();
    let tail = format!("}}\\{}\\{}", tail.get(1).unwrap_or(&""), tail[0]);
    let mut known = false;
    unsafe {
        let mut root = HKEY::default();
        let path = w!(r"Control Panel\NotifyIconSettings");
        if RegOpenKeyExW(HKEY_CURRENT_USER, path, None, KEY_READ, &mut root).is_err() {
            return true; // Windows 10: no such setting.
        }
        for i in 0.. {
            let (mut name, mut len) = ([0u16; 256], 256);
            let out = Some(windows::core::PWSTR(name.as_mut_ptr()));
            if RegEnumKeyExW(root, i, out, &mut len, None, None, None, None).is_err() {
                break;
            }
            let sub = PCWSTR(name.as_ptr());
            let (mut buf, mut size) = ([0u16; 1024], 2048u32);
            let data = Some(buf.as_mut_ptr().cast());
            let value = w!("ExecutablePath");
            if RegGetValueW(root, sub, value, RRF_RT_REG_SZ, None, data, Some(&mut size)).is_err() {
                continue;
            }
            let text = String::from_utf16_lossy(&buf[..(size as usize / 2).saturating_sub(1)]);
            let text = text.to_lowercase();
            if text != exe && !text.ends_with(&tail) {
                continue;
            }
            known = true;
            let value = w!("IsPromoted");
            if RegGetValueW(root, sub, value, RRF_RT_REG_DWORD, None, None, None).is_err() {
                let on = 1u32;
                let data = Some((&raw const on).cast());
                let _ = RegSetKeyValueW(root, sub, value, REG_DWORD.0, data, 4);
            }
        }
        let _ = RegCloseKey(root);
    }
    known
}

// --- Misc -------------------------------------------------------------------------

pub fn restart_windows() {
    let _ = std::process::Command::new("shutdown.exe")
        .args(["/r", "/t", "0"])
        .spawn();
}

/// Code of the language Windows is shown in, among those Open Omen Hub has.
pub fn ui_language() -> String {
    let id = unsafe { windows::Win32::Globalization::GetUserDefaultUILanguage() } & 0x3FF;
    crate::ui::language_for(id).to_owned()
}

fn personalize(name: PCWSTR) -> Option<u32> {
    let (mut v, mut n) = (0u32, 4u32);
    unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            w!(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize"),
            name,
            RRF_RT_REG_DWORD,
            None,
            Some((&raw mut v).cast()),
            Some(&mut n),
        )
        .ok()
        .ok()?;
    }
    Some(v)
}
pub fn apps_use_light() -> bool {
    personalize(w!("AppsUseLightTheme")) == Some(1)
}
pub fn taskbar_uses_light() -> bool {
    personalize(w!("SystemUsesLightTheme")) == Some(1)
}

pub fn animations_enabled() -> bool {
    let mut on = BOOL(1);
    unsafe {
        let _ = SystemParametersInfoW(
            SPI_GETCLIENTAREAANIMATION,
            0,
            Some((&raw mut on).cast()),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        );
    }
    on.as_bool()
}

/// Returns live `(download_bytes_per_sec, upload_bytes_per_sec)` across non-loopback interfaces.
pub fn network_speed() -> Option<(f32, f32)> {
    #[repr(C)]
    struct MibIfRow {
        name: [u16; 256],
        index: u32,
        if_type: u32,
        mtu: u32,
        speed: u32,
        phys_addr_len: u32,
        phys_addr: [u8; 8],
        admin_status: u32,
        oper_status: u32,
        last_change: u32,
        in_octets: u32,
        in_ucast: u32,
        in_nucast: u32,
        in_discards: u32,
        in_errors: u32,
        in_unknown: u32,
        out_octets: u32,
        out_ucast: u32,
        out_nucast: u32,
        out_discards: u32,
        out_errors: u32,
        out_qlen: u32,
        descr_len: u32,
        descr: [u8; 256],
    }
    #[link(name = "iphlpapi")]
    unsafe extern "system" {
        fn GetIfTable(table: *mut u8, size: *mut u32, order: i32) -> u32;
    }
    static PREV: std::sync::Mutex<Option<(u64, u64, std::time::Instant)>> =
        std::sync::Mutex::new(None);
    static LAST: std::sync::Mutex<Option<(f32, f32)>> = std::sync::Mutex::new(None);

    let mut size = 0u32;
    unsafe {
        let r = GetIfTable(std::ptr::null_mut(), &mut size, 0);
        if r != 122 && r != 0 {
            return None;
        }
    }
    if size < 4 {
        return None;
    }
    let mut buf = vec![0u8; size as usize + 64];
    let mut actual = buf.len() as u32;
    let ok = unsafe { GetIfTable(buf.as_mut_ptr(), &mut actual, 0) == 0 };
    if !ok {
        return None;
    }
    let count = u32::from_le_bytes([buf[0], buf[1], buf[2], buf[3]]) as usize;
    let row_size = size_of::<MibIfRow>();
    let mut rx = 0u64;
    let mut tx = 0u64;
    for i in 0..count {
        let off = 4 + i * row_size;
        if off + row_size > actual as usize {
            break;
        }
        let row = unsafe { &*(buf.as_ptr().add(off) as *const MibIfRow) };
        // Skip software loopback (24) and inactive interfaces (oper_status != 5 / operational).
        if row.if_type == 24 || row.oper_status < 4 {
            continue;
        }
        rx = rx.wrapping_add(row.in_octets as u64);
        tx = tx.wrapping_add(row.out_octets as u64);
    }
    let now = std::time::Instant::now();
    let mut prev = PREV.lock().ok()?;
    let mut last = LAST.lock().ok()?;
    if let Some((prx, ptx, pt)) = *prev {
        let dt = now.duration_since(pt).as_secs_f32();
        if dt >= 0.35 {
            let drx = rx.wrapping_sub(prx) as f32 / dt;
            let dtx = tx.wrapping_sub(ptx) as f32 / dt;
            *prev = Some((rx, tx, now));
            if drx.is_finite() && dtx.is_finite() {
                *last = Some((drx.max(0.0), dtx.max(0.0)));
            }
        }
    } else {
        *prev = Some((rx, tx, now));
        *last = Some((0.0, 0.0));
    }
    *last
}

/// Detects the primary storage drive type (`"NVMe"`, `"SSD"`, or `"HDD"`), cached once.
pub fn storage_label() -> &'static str {
    static LABEL: std::sync::OnceLock<&'static str> = std::sync::OnceLock::new();
    LABEL.get_or_init(|| {
        use windows::Win32::Storage::FileSystem::*;
        use windows::Win32::System::IO::DeviceIoControl;
        const IOCTL_STORAGE_QUERY_PROPERTY: u32 = 0x002D_1400;
        #[repr(C)]
        struct Query {
            property_id: u32,
            query_type: u32,
            additional: [u8; 4],
        }
        unsafe {
            let Ok(h) = CreateFileW(
                w!(r"\\.\PhysicalDrive0"),
                0,
                FILE_SHARE_READ | FILE_SHARE_WRITE,
                None,
                OPEN_EXISTING,
                FILE_FLAGS_AND_ATTRIBUTES(0),
                None,
            ) else {
                return "Storage";
            };
            // StorageDeviceProperty (0) -> BusType at offset 28 (u32).
            let q = Query {
                property_id: 0,
                query_type: 0,
                additional: [0; 4],
            };
            let mut buf = [0u8; 512];
            let mut ret = 0u32;
            let ok = DeviceIoControl(
                h,
                IOCTL_STORAGE_QUERY_PROPERTY,
                Some((&raw const q).cast()),
                size_of::<Query>() as u32,
                Some(buf.as_mut_ptr().cast()),
                buf.len() as u32,
                Some(&mut ret),
                None,
            )
            .is_ok();
            let mut label = "Storage";
            if ok && ret as usize >= 32 {
                let bus = u32::from_le_bytes([buf[28], buf[29], buf[30], buf[31]]);
                if bus == 17 {
                    // BusTypeNvme
                    label = "NVMe";
                } else {
                    // StorageDeviceSeekPenaltyProperty (7) -> IncursSeekPenalty at offset 8 (u8).
                    let q2 = Query {
                        property_id: 7,
                        query_type: 0,
                        additional: [0; 4],
                    };
                    let mut pbuf = [0u8; 16];
                    let mut pret = 0u32;
                    let ok2 = DeviceIoControl(
                        h,
                        IOCTL_STORAGE_QUERY_PROPERTY,
                        Some((&raw const q2).cast()),
                        size_of::<Query>() as u32,
                        Some(pbuf.as_mut_ptr().cast()),
                        pbuf.len() as u32,
                        Some(&mut pret),
                        None,
                    )
                    .is_ok();
                    if ok2 && pret as usize >= 9 {
                        label = if pbuf[8] == 0 { "SSD" } else { "HDD" };
                    }
                }
            }
            let _ = CloseHandle(h);
            label
        }
    })
}

/// Verified max configurable TDP (watts) for known CPUs from the registry.
pub fn cpu_max_watts() -> Option<f32> {
    static MAX_W: std::sync::OnceLock<Option<f32>> = std::sync::OnceLock::new();
    *MAX_W.get_or_init(|| {
        let mut buf = [0u16; 128];
        let mut len = (buf.len() * 2) as u32;
        let ok = unsafe {
            RegGetValueW(
                HKEY_LOCAL_MACHINE,
                w!(r"HARDWARE\DESCRIPTION\System\CentralProcessor\0"),
                w!("ProcessorNameString"),
                RRF_RT_REG_SZ,
                None,
                Some(buf.as_mut_ptr().cast()),
                Some(&mut len),
            )
            .is_ok()
        };
        if !ok {
            return None;
        }
        let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        let name = String::from_utf16_lossy(&buf[..end]);
        if name.contains("Ryzen 7 260") {
            Some(54.0) // AMD official spec: 45W default TDP, 35-54W cTDP
        } else {
            None
        }
    })
}
