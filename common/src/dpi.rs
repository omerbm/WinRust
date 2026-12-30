//! Per-monitor DPI helpers shared by the WinRust programs that draw their own windows. The calls are
//! resolved at run time in `compat` (they are Windows 8.1/10 and would keep a Windows 7 binary from
//! loading at all); before Windows 10 a program is system-aware at best, so every monitor reports the
//! same display DC density there.
pub use crate::compat::{dpi_for_monitor, dpi_for_system, dpi_for_window, thread_dpi_restore, thread_dpi_v2_enter};

/// Makes the calling process per-monitor DPI aware (V2): Windows then sends `WM_DPICHANGED` when the display scale
/// changes and does not bitmap-stretch the windows. Call it before any window is created.
pub fn per_monitor_aware_v2() -> bool {
    unsafe {
        // if the V2 context cannot be set (old Windows, or awareness was already fixed), fall back to the legacy
        // system-aware call rather than leaving the process completely DPI-unaware and bitmap-stretched
        crate::compat::set_process_per_monitor_v2()
            || windows_sys::Win32::UI::WindowsAndMessaging::SetProcessDPIAware() != 0
    }
}
