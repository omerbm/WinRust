//! Run-time compatibility shims for entry points a Windows 7 binary cannot import statically.
//!
//! A static import of a post-Windows 7 function (or of combase.dll, which does not exist there) makes
//! the loader refuse the whole process before `main`, even where the call was optional. These look the
//! function up at run time, like `power_mode` does for the power-overlay calls, and fall back to the
//! Windows 7 equivalent. The `ole32` items are linked to ole32.dll explicitly: since windows-sys 0.61 a
//! few COM functions link to combase.dll (Windows 8+) instead, which breaks Windows 7 (windows-rs#3808).
use std::{ffi::c_void, sync::OnceLock};
use windows_sys::{
    Win32::{
        Foundation::{FILETIME, HANDLE, HMODULE, HWND, ERROR_NOT_SUPPORTED, SetLastError},
        Graphics::Gdi::{GetDC, GetDeviceCaps, HMONITOR, LOGPIXELSX, ReleaseDC},
        Storage::FileSystem::{BY_HANDLE_FILE_INFORMATION, FILE_BASIC_INFO, FILE_ID_INFO, FILE_INFO_BY_HANDLE_CLASS, FileBasicInfo, FileIdInfo, GetFileInformationByHandle},
        System::{
            LibraryLoader::{GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW},
            Threading::PROCESS_INFORMATION_CLASS,
        },
        UI::HiDpi::{DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, MDT_EFFECTIVE_DPI},
    },
    core::GUID,
};

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

fn module(dll: &str, cache: &OnceLock<usize>) -> HMODULE {
    // stays loaded for the process lifetime so repeated lookups do not leak module refcounts
    *cache.get_or_init(|| unsafe { LoadLibraryExW(wide(dll).as_ptr(), std::ptr::null_mut(), LOAD_LIBRARY_SEARCH_SYSTEM32) as usize }) as HMODULE
}

fn user32() -> HMODULE {
    static M: OnceLock<usize> = OnceLock::new();
    module("user32.dll", &M)
}

fn kernel32() -> HMODULE {
    static M: OnceLock<usize> = OnceLock::new();
    module("kernel32.dll", &M)
}

fn shcore() -> HMODULE {
    static M: OnceLock<usize> = OnceLock::new();
    module("shcore.dll", &M)
}

fn proc(m: HMODULE, name: &[u8]) -> Option<usize> {
    if m.is_null() {
        return None;
    }
    unsafe { GetProcAddress(m, name.as_ptr()).map(|f| f as usize) }
}

type DpiForWindowFn = unsafe extern "system" fn(HWND) -> u32;
type DpiForSystemFn = unsafe extern "system" fn() -> u32;
type DpiForMonitorFn = unsafe extern "system" fn(HMONITOR, i32, *mut u32, *mut u32) -> i32;
type SetProcessAwarenessFn = unsafe extern "system" fn(windows_sys::Win32::UI::HiDpi::DPI_AWARENESS_CONTEXT) -> i32;
type SetThreadAwarenessFn = unsafe extern "system" fn(windows_sys::Win32::UI::HiDpi::DPI_AWARENESS_CONTEXT) -> windows_sys::Win32::UI::HiDpi::DPI_AWARENESS_CONTEXT;

/// The display's own device-capability DPI (`LOGPIXELSX` of its DC), as every program sees it before
/// per-monitor awareness existed. 96 when even that fails.
fn system_dpi(hwnd: HWND) -> u32 {
    unsafe {
        let dc = GetDC(hwnd);
        if dc.is_null() {
            return 96;
        }
        let dpi = GetDeviceCaps(dc, LOGPIXELSX as i32);
        ReleaseDC(hwnd, dc);
        if dpi > 0 { dpi as u32 } else { 96 }
    }
}

/// Effective DPI of a window: `GetDpiForWindow` (Windows 10 1607+) when the OS or the loaded user32 has
/// it, else the window's display DC. Safe to call on any Windows.
pub fn dpi_for_window(hwnd: HWND) -> u32 {
    if let Some(f) = proc(user32(), b"GetDpiForWindow\0") {
        let dpi = unsafe { std::mem::transmute::<usize, DpiForWindowFn>(f)(hwnd) };
        if dpi >= 48 {
            return dpi;
        }
    }
    system_dpi(hwnd)
}

/// System DPI: `GetDpiForSystem` (Windows 10 1607+) when present, else the screen DC density.
pub fn dpi_for_system() -> u32 {
    if let Some(f) = proc(user32(), b"GetDpiForSystem\0") {
        let dpi = unsafe { std::mem::transmute::<usize, DpiForSystemFn>(f)() };
        if dpi >= 48 {
            return dpi;
        }
    }
    system_dpi(std::ptr::null_mut())
}

/// Effective DPI of a monitor: `GetDpiForMonitor` (Windows 8.1+, shcore.dll) when present, else the
/// system display DC (a system-aware process sees one DPI on every monitor anyway).
pub fn dpi_for_monitor(hmon: HMONITOR) -> u32 {
    if let Some(f) = proc(shcore(), b"GetDpiForMonitor\0") {
        let (mut x, mut y) = (0u32, 0u32);
        if unsafe { std::mem::transmute::<usize, DpiForMonitorFn>(f)(hmon, MDT_EFFECTIVE_DPI, &mut x, &mut y) } == 0 && x >= 48 {
            return x;
        }
    }
    system_dpi(std::ptr::null_mut())
}

type AdjustRectForDpiFn = unsafe extern "system" fn(*mut windows_sys::Win32::Foundation::RECT, u32, i32, u32, u32) -> i32;
type SystemMetricsForDpiFn = unsafe extern "system" fn(i32, u32) -> i32;

/// `AdjustWindowRectExForDpi` (Windows 10 1607+) when present, else `AdjustWindowRectEx` (the dpi
/// argument is ignored there, like every other metric on a system-aware process).
pub fn adjust_window_rect_ex_for_dpi(rect: *mut windows_sys::Win32::Foundation::RECT, style: u32, has_menu: bool, ex_style: u32, dpi: u32) -> i32 {
    if let Some(f) = proc(user32(), b"AdjustWindowRectExForDpi\0") {
        return unsafe { std::mem::transmute::<usize, AdjustRectForDpiFn>(f)(rect, style, has_menu as i32, ex_style, dpi) };
    }
    unsafe { windows_sys::Win32::UI::WindowsAndMessaging::AdjustWindowRectEx(rect, style, has_menu as i32, ex_style) }
}

/// `GetSystemMetricsForDpi` (Windows 10 1607+) when present, else `GetSystemMetrics`.
pub fn system_metrics_for_dpi(index: i32, dpi: u32) -> i32 {
    if let Some(f) = proc(user32(), b"GetSystemMetricsForDpi\0") {
        return unsafe { std::mem::transmute::<usize, SystemMetricsForDpiFn>(f)(index, dpi) };
    }
    unsafe { windows_sys::Win32::UI::WindowsAndMessaging::GetSystemMetrics(index) }
}

type SpiForDpiFn = unsafe extern "system" fn(u32, u32, *mut c_void, u32, u32) -> i32;

/// `SystemParametersInfoForDpi` (Windows 10 1607+) when present, else `SystemParametersInfoW`
/// (the dpi argument is ignored there).
pub fn system_parameters_info_for_dpi(action: u32, param: u32, data: *mut c_void, win_ini: u32, dpi: u32) -> i32 {
    if let Some(f) = proc(user32(), b"SystemParametersInfoForDpi\0") {
        return unsafe { std::mem::transmute::<usize, SpiForDpiFn>(f)(action, param, data, win_ini, dpi) };
    }
    unsafe { windows_sys::Win32::UI::WindowsAndMessaging::SystemParametersInfoW(action, param, data, win_ini) }
}

type IsProcessCriticalFn = unsafe extern "system" fn(HANDLE, *mut i32) -> i32;

/// `IsProcessCritical` (Windows 8.1+) resolved at run time. Where it does not exist the query
/// reports failure, so callers that treat failure as "not eligible" stay conservative.
pub fn is_process_critical(handle: HANDLE, critical: *mut i32) -> bool {
    match proc(kernel32(), b"IsProcessCritical\0") {
        Some(f) => unsafe { std::mem::transmute::<usize, IsProcessCriticalFn>(f)(handle, critical) != 0 },
        None => false,
    }
}

type GetThreadDpiContextFn = unsafe extern "system" fn() -> *mut c_void;
type AreDpiContextsEqualFn = unsafe extern "system" fn(*mut c_void, *mut c_void) -> i32;

/// Whether this thread's DPI awareness context is per-monitor aware V2 (Windows 10 1607+ queries;
/// false where they do not exist, which is also the answer before Windows 10).
pub fn thread_dpi_is_per_monitor_v2() -> bool {
    let (Some(g), Some(a)) = (proc(user32(), b"GetThreadDpiAwarenessContext\0"), proc(user32(), b"AreDpiAwarenessContextsEqual\0")) else { return false };
    unsafe {
        let cur = std::mem::transmute::<usize, GetThreadDpiContextFn>(g)();
        std::mem::transmute::<usize, AreDpiContextsEqualFn>(a)(cur, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) != 0
    }
}

/// `SetProcessDpiAwarenessContext(PER_MONITOR_AWARE_V2)` (Windows 10 1703+) when present.
pub fn set_process_per_monitor_v2() -> bool {
    proc(user32(), b"SetProcessDpiAwarenessContext\0")
        .is_some_and(|f| unsafe { std::mem::transmute::<usize, SetProcessAwarenessFn>(f)(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) } != 0)
}

/// Returned by `thread_dpi_v2_enter` where the call does not exist (before Windows 10): restoring it is a no-op.
pub const NO_THREAD_CONTEXT: usize = usize::MAX;

/// Switches this thread to per-monitor-aware V2 and returns the previous context for `thread_dpi_restore`.
pub fn thread_dpi_v2_enter() -> usize {
    match proc(user32(), b"SetThreadDpiAwarenessContext\0") {
        Some(f) => unsafe { std::mem::transmute::<usize, SetThreadAwarenessFn>(f)(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) as usize },
        None => NO_THREAD_CONTEXT,
    }
}

/// Puts back the context `thread_dpi_v2_enter` returned (no-op where there was none).
pub fn thread_dpi_restore(prev: usize) {
    if prev == NO_THREAD_CONTEXT {
        return;
    }
    if let Some(f) = proc(user32(), b"SetThreadDpiAwarenessContext\0") {
        unsafe { std::mem::transmute::<usize, SetThreadAwarenessFn>(f)(prev as windows_sys::Win32::UI::HiDpi::DPI_AWARENESS_CONTEXT) };
    }
}

type FileInfoExFn = unsafe extern "system" fn(HANDLE, FILE_INFO_BY_HANDLE_CLASS, *mut c_void, u32) -> i32;
type ProcessInfoFn = unsafe extern "system" fn(HANDLE, PROCESS_INFORMATION_CLASS, *mut c_void, u32) -> i32;
type SetProcessInfoFn = unsafe extern "system" fn(HANDLE, PROCESS_INFORMATION_CLASS, *const c_void, u32) -> i32;

fn ft_i64(ft: &FILETIME) -> i64 {
    (((ft.dwHighDateTime as u64) << 32) | ft.dwLowDateTime as u64) as i64
}

/// `GetFileInformationByHandleEx` resolved at run time. The function itself is Windows Vista+, but
/// some classes are not (`FileIdInfo` is Windows 8+): where the call fails or the function is missing,
/// the two classes this crate asks for by handle are filled from `GetFileInformationByHandle` (Vista+):
/// `FileBasicInfo` gets the write time as its change time, `FileIdInfo` the volume serial and the file
/// index as the identifier. Other classes fail with `ERROR_NOT_SUPPORTED` in the last error.
pub fn get_file_information_by_handle_ex(handle: HANDLE, info_class: FILE_INFO_BY_HANDLE_CLASS, buffer: *mut c_void, len: u32) -> bool {
    if let Some(f) = proc(kernel32(), b"GetFileInformationByHandleEx\0") {
        if unsafe { std::mem::transmute::<usize, FileInfoExFn>(f)(handle, info_class, buffer, len) } != 0 {
            return true;
        }
    }
    let mut bi: BY_HANDLE_FILE_INFORMATION = unsafe { std::mem::zeroed() };
    let basic = |bi: &BY_HANDLE_FILE_INFORMATION, buffer: *mut c_void| unsafe {
        let out = &mut *buffer.cast::<FILE_BASIC_INFO>();
        out.CreationTime = ft_i64(&bi.ftCreationTime);
        out.LastAccessTime = ft_i64(&bi.ftLastAccessTime);
        out.LastWriteTime = ft_i64(&bi.ftLastWriteTime);
        out.ChangeTime = out.LastWriteTime; // BY_HANDLE_FILE_INFORMATION has no change time of its own
        out.FileAttributes = bi.dwFileAttributes;
    };
    let identified = |bi: &BY_HANDLE_FILE_INFORMATION, buffer: *mut c_void| unsafe {
        let out = &mut *buffer.cast::<FILE_ID_INFO>();
        *out = std::mem::zeroed();
        out.VolumeSerialNumber = bi.dwVolumeSerialNumber as u64;
        out.FileId.Identifier[..4].copy_from_slice(&bi.nFileIndexLow.to_le_bytes());
        out.FileId.Identifier[4..8].copy_from_slice(&bi.nFileIndexHigh.to_le_bytes());
    };
    let fill = match info_class {
        x if x == FileBasicInfo => Some(&basic as &dyn Fn(&BY_HANDLE_FILE_INFORMATION, *mut c_void)),
        x if x == FileIdInfo => Some(&identified as &dyn Fn(&BY_HANDLE_FILE_INFORMATION, *mut c_void)),
        _ => None,
    };
    if let Some(fill) = fill {
        if unsafe { GetFileInformationByHandle(handle, &mut bi) } != 0 {
            fill(&bi, buffer);
            return true;
        }
    } else {
        let _ = len;
    }
    unsafe { SetLastError(ERROR_NOT_SUPPORTED) };
    false
}

/// `GetProcessInformation` (Windows 10+) resolved at run time; missing means the class is unsupported,
/// which the caller already treats like Windows refusing the query (`ERROR_NOT_SUPPORTED` left behind).
pub fn get_process_information(handle: HANDLE, info_class: PROCESS_INFORMATION_CLASS, buffer: *mut c_void, size: u32) -> bool {
    match proc(kernel32(), b"GetProcessInformation\0") {
        Some(f) => unsafe { std::mem::transmute::<usize, ProcessInfoFn>(f)(handle, info_class, buffer, size) != 0 },
        None => {
            unsafe { SetLastError(ERROR_NOT_SUPPORTED) };
            false
        }
    }
}

/// `SetProcessInformation` (Windows 10+) resolved at run time; see `get_process_information`.
pub fn set_process_information(handle: HANDLE, info_class: PROCESS_INFORMATION_CLASS, buffer: *const c_void, size: u32) -> bool {
    match proc(kernel32(), b"SetProcessInformation\0") {
        Some(f) => unsafe { std::mem::transmute::<usize, SetProcessInfoFn>(f)(handle, info_class, buffer, size) != 0 },
        None => {
            unsafe { SetLastError(ERROR_NOT_SUPPORTED) };
            false
        }
    }
}

fn wstr(p: *const u16) -> String {
    if p.is_null() {
        return String::new();
    }
    let mut n = 0;
    while n < 32768 && unsafe { *p.add(n) } != 0 {
        n += 1;
    }
    String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(p, n) })
}

type GetOverlappedResultExFn = unsafe extern "system" fn(HANDLE, *mut windows_sys::Win32::System::IO::OVERLAPPED, *mut u32, u32, usize) -> i32;

/// `GetOverlappedResultEx` (Windows 8+) resolved at run time, with the caller's timeout in
/// milliseconds. Where it does not exist (Windows 7) this polls `GetOverlappedResult` (Vista+)
/// until the same deadline; on timeout the last error is `WAIT_TIMEOUT`, as with the real one.
pub fn get_overlapped_result_ex(handle: HANDLE, overlapped: *mut windows_sys::Win32::System::IO::OVERLAPPED, transferred: *mut u32, timeout_ms: u32) -> bool {
    if let Some(f) = proc(kernel32(), b"GetOverlappedResultEx\0") {
        return unsafe { std::mem::transmute::<usize, GetOverlappedResultExFn>(f)(handle, overlapped, transferred, timeout_ms, 0) } != 0;
    }
    use windows_sys::Win32::{Foundation::{GetLastError, SetLastError, WAIT_TIMEOUT}, System::IO::GetOverlappedResult};
    let deadline = std::time::Instant::now() + std::time::Duration::from_millis(timeout_ms as u64);
    loop {
        if unsafe { GetOverlappedResult(handle, overlapped, transferred, 0) } != 0 {
            return true;
        }
        if unsafe { GetLastError() } != 997 {
            return false; // ERROR_IO_INCOMPLETE is the only "not yet" outcome here
        }
        if std::time::Instant::now() >= deadline {
            unsafe { SetLastError(WAIT_TIMEOUT) };
            return false;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
}

type GetPackagesByFamilyFn = unsafe extern "system" fn(*const u16, *mut u32, *mut *mut u16, *mut u32, *mut u16) -> i32;
type GetPackagePathFn = unsafe extern "system" fn(*const u16, *mut u32, *mut u16) -> i32;
type GetAppUserModelIdFn = unsafe extern "system" fn(HANDLE, *mut u32, *mut u16) -> i32;

/// Full names of a package family (kernel32 Appx APIs, Windows 8+), resolved at run time:
/// empty where they do not exist (Windows 7 has no Appx packages at all).
pub fn package_full_names_by_family(family: &str) -> Vec<String> {
    let Some(f) = proc(kernel32(), b"GetPackagesByPackageFamily\0") else { return Vec::new() };
    let func: GetPackagesByFamilyFn = unsafe { std::mem::transmute(f) };
    let fam = wide(family);
    unsafe {
        let (mut count, mut len) = (0u32, 0u32);
        if func(fam.as_ptr(), &mut count, std::ptr::null_mut(), &mut len, std::ptr::null_mut()) != 0 || count == 0 {
            return Vec::new();
        }
        let mut names = vec![std::ptr::null_mut::<u16>(); count as usize];
        let mut buf = vec![0u16; len as usize];
        if func(fam.as_ptr(), &mut count, names.as_mut_ptr(), &mut len, buf.as_mut_ptr()) != 0 {
            return Vec::new();
        }
        names.iter().map(|p| wstr(*p)).collect()
    }
}

/// Install folder of a package by full name (see `package_full_names_by_family`).
pub fn package_path_by_full_name(full_name: &str) -> Option<String> {
    let f = proc(kernel32(), b"GetPackagePathByFullName\0")?;
    let func: GetPackagePathFn = unsafe { std::mem::transmute(f) };
    let name = wide(full_name);
    unsafe {
        let mut len = 0u32;
        if func(name.as_ptr(), &mut len, std::ptr::null_mut()) != 0 || len == 0 {
            return None;
        }
        let mut buf = vec![0u16; len as usize];
        (func(name.as_ptr(), &mut len, buf.as_mut_ptr()) == 0).then(|| wstr(buf.as_ptr()))
    }
}

/// App-user-model ID of a process (kernel32 Appx API, Windows 8+), resolved at run time:
/// None where it does not exist or the process has none.
pub fn application_user_model_id(process: HANDLE) -> Option<String> {
    let f = proc(kernel32(), b"GetApplicationUserModelId\0")?;
    let func: GetAppUserModelIdFn = unsafe { std::mem::transmute(f) };
    unsafe {
        let mut len = 0u32;
        let _ = func(process, &mut len, std::ptr::null_mut()); // sizes only: fails with the needed length
        if len == 0 || len > 32768 {
            return None;
        }
        let mut buf = vec![0u16; len as usize];
        (func(process, &mut len, buf.as_mut_ptr()) == 0).then(|| wstr(buf.as_ptr()))
    }
}

/// COM entry points linked to ole32.dll explicitly. windows-sys 0.61 links a few of them to
/// combase.dll (Windows 8+), so through windows-sys they make a Windows 7 binary unloadable.
pub mod ole32 {
    mod raw {
        use windows_sys::core::GUID;
        windows_link::link!("ole32.dll" "system" fn CoInitializeEx(pv_reserved: *const core::ffi::c_void, dw_co_init: u32) -> i32);
        windows_link::link!("ole32.dll" "system" fn CoUninitialize());
        windows_link::link!("ole32.dll" "system" fn CoCreateInstance(rclsid: *const GUID, punk_outer: *const core::ffi::c_void, dw_cls_context: u32, riid: *const GUID, ppv: *mut *mut core::ffi::c_void) -> i32);
        windows_link::link!("ole32.dll" "system" fn CoTaskMemFree(pv: *const core::ffi::c_void));
    }
    pub use raw::{CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize};
}

/// GUID equality through the fields, for the tests (GUID has no derived PartialEq in windows-sys).
fn same_guid(a: &GUID, b: &GUID) -> bool {
    (a.data1, a.data2, a.data3, a.data4) == (b.data1, b.data2, b.data3, b.data4)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filetimes_convert_to_the_i64_the_basic_info_holds() {
        let ft = FILETIME { dwLowDateTime: 0xAAAA_AAAA, dwHighDateTime: 0x1111_2222 };
        assert_eq!(ft_i64(&ft), 0x1111_2222AAAA_AAAA_u64 as i64);
        assert_eq!(ft_i64(&FILETIME { dwLowDateTime: 0, dwHighDateTime: 0 }), 0);
    }

    #[test]
    fn dpi_lookups_answer_on_this_windows() {
        assert!(dpi_for_window(std::ptr::null_mut()) >= 48);
        assert!(dpi_for_monitor(std::ptr::null_mut()) >= 48);
        let prev = thread_dpi_v2_enter();
        thread_dpi_restore(prev);
        thread_dpi_restore(NO_THREAD_CONTEXT);
    }

    #[test]
    fn missing_process_information_is_a_refusal_not_a_crash() {
        let mut buf = [0u8; 16];
        assert!(!get_process_information(std::ptr::null_mut(), 0, buf.as_mut_ptr().cast(), buf.len() as u32));
        assert!(!set_process_information(std::ptr::null_mut(), 0, buf.as_mut_ptr().cast(), buf.len() as u32));
    }

    #[test]
    fn unsupported_file_info_class_reports_not_supported() {
        let mut buf = [0u8; 16];
        assert!(!get_file_information_by_handle_ex(std::ptr::null_mut(), -1, buf.as_mut_ptr().cast(), buf.len() as u32));
    }

    #[test]
    fn ole32_guids_round_trip() {
        let g = GUID::from_u128(0x89bcb740_6119_101a_bcb7_00dd010655af);
        assert!(same_guid(&g, &g));
        assert!(!same_guid(&g, &GUID::from_u128(1)));
    }
}
