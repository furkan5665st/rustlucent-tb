#[cfg(windows)]
mod win {
    use crate::color_picker::pick_color;
    use crate::config::{
        AccentState, ConfigError, HexColor, ResolvedAppearance, Settings, TaskbarAppearance,
        WindowSnapshot, load_settings, resolve_live_state, save_settings,
    };
    use crate::fluent_menu::{MenuItem, show_fluent_menu};
    use crate::i18n::{Lang, tr};
    use crate::tap_ipc::{
        EVT_READY_NAME, EVT_STOP_NAME, EVT_UPDATE_NAME, MODE_ACRYLIC, MODE_BLUR, MODE_CLEAR,
        MODE_NORMAL, MODE_OPAQUE, SHM_NAME, STATUS_DIAG_FAILED, STATUS_READY, STATUS_STOPPED,
        TAP_IPC_MAGIC, TAP_IPC_VERSION, TapSharedState,
    };
    use std::ffi::c_void;
    use std::fs::OpenOptions;
    use std::io::Write;
    use std::path::{Path, PathBuf};
    use std::ptr::{null, null_mut};
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
    use std::time::{Duration, Instant, SystemTime};
    use windows_sys::Win32::Foundation::{
        CloseHandle, ERROR_ALREADY_EXISTS, ERROR_SUCCESS, FreeLibrary, GetLastError, HANDLE,
        HMODULE, HWND, INVALID_HANDLE_VALUE, LPARAM, LRESULT, RECT, WPARAM,
    };
    use windows_sys::Win32::Graphics::Dwm::{DWMWA_CLOAKED, DwmGetWindowAttribute};
    use windows_sys::Win32::System::LibraryLoader::{
        GetModuleHandleW, GetProcAddress, LoadLibraryW,
    };
    use windows_sys::Win32::System::Memory::{
        CreateFileMappingW, FILE_MAP_ALL_ACCESS, MEMORY_MAPPED_VIEW_ADDRESS, MapViewOfFile,
        PAGE_READWRITE, SetProcessWorkingSetSizeEx, UnmapViewOfFile,
    };
    use windows_sys::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};
    use windows_sys::Win32::System::Registry::{
        HKEY, HKEY_CURRENT_USER, KEY_READ, KEY_WRITE, REG_SZ, RegCloseKey, RegDeleteValueW,
        RegOpenKeyExW, RegQueryValueExW, RegSetValueExW,
    };
    use windows_sys::Win32::System::Threading::{
        CreateEventW, CreateMutexW, GetCurrentProcess, GetCurrentProcessId, OpenProcess,
        PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW, ResetEvent, SetEvent,
        WaitForSingleObject,
    };
    use windows_sys::Win32::UI::Accessibility::{HWINEVENTHOOK, SetWinEventHook, UnhookWinEvent};
    use windows_sys::Win32::UI::Shell::{
        NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NOTIFYICONDATAW, Shell_NotifyIconW,
        ShellExecuteW,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, EnumWindows,
        FindWindowExW, GWL_EXSTYLE, GetClassNameW, GetForegroundWindow, GetMessageW,
        GetSystemMetrics, GetWindowLongW, GetWindowRect, GetWindowTextW, GetWindowThreadProcessId,
        IDI_APPLICATION, IsIconic, IsWindowVisible, IsZoomed, KillTimer, LoadIconW,
        MB_ICONINFORMATION, MB_OK, MSG, MessageBoxW, PostQuitMessage, RegisterClassW,
        RegisterWindowMessageW, SM_CXSCREEN, SM_CYSCREEN, SW_SHOWNORMAL, SendNotifyMessageW,
        SetTimer, SetWindowsHookExW, TranslateMessage, UnhookWindowsHookEx, WH_CALLWNDPROC, WM_APP,
        WM_DESTROY, WM_LBUTTONUP, WM_NULL, WM_RBUTTONUP, WM_TIMER, WNDCLASSW, WS_EX_TOOLWINDOW,
    };

    const WCA_ACCENT_POLICY: u32 = 19;
    const ACCENT_DISABLED: u32 = 0;
    const ACCENT_ENABLE_GRADIENT: u32 = 1;
    const ACCENT_ENABLE_TRANSPARENTGRADIENT: u32 = 2;
    const ACCENT_ENABLE_BLURBEHIND: u32 = 3;
    const ACCENT_ENABLE_ACRYLICBLURBEHIND: u32 = 4;

    const WM_TRAYICON: u32 = WM_APP + 1;
    const TIMER_ID: usize = 1;
    const TIMER_INTERVAL_MS: u32 = 250;

    // WinEvent constants for instant (<1 ms) window state tracking (zero polling delay).
    const EVENT_SYSTEM_FOREGROUND: u32 = 0x0003;
    const EVENT_SYSTEM_MINIMIZEEND: u32 = 0x0017;
    const EVENT_OBJECT_DESTROY: u32 = 0x8001;
    const EVENT_OBJECT_REORDER: u32 = 0x8004;
    const EVENT_OBJECT_LOCATIONCHANGE: u32 = 0x800B;
    const EVENT_OBJECT_CLOAKED: u32 = 0x8017;
    const EVENT_OBJECT_UNCLOAKED: u32 = 0x8018;
    const WINEVENT_OUTOFCONTEXT: u32 = 0x0000;
    const WINEVENT_SKIPOWNPROCESS: u32 = 0x0002;

    // Menu command encoding:
    // Section s in 0..6 (Desktop, Visible, Maximized, Start, Search, TaskView):
    //   base = 2000 + s * 20
    //   +0: Enabled toggle
    //   +1: Show line toggle
    //   +2: Accent color picker
    //   +3: Normal
    //   +4: Opaque
    //   +5: Clear
    //   +6: Acrylic
    const SECTION_BASE: usize = 2000;
    const SECTION_STRIDE: usize = 20;
    const OFF_ENABLED: usize = 0;
    const OFF_SHOW_LINE: usize = 1;
    const OFF_COLOR: usize = 2;
    const OFF_NORMAL: usize = 3;
    const OFF_OPAQUE: usize = 4;
    const OFF_CLEAR: usize = 5;
    const OFF_ACRYLIC: usize = 6;

    const VERB_BASE: usize = 2500;
    const VERB_KEYS: [&str; 7] = ["off", "critical", "err", "warn", "info", "debug", "trace"];

    const ID_ADV_OPEN_LOG: usize = 3001;
    const ID_ADV_DUMP_STATE: usize = 3002;
    const ID_ADV_EDIT_SETTINGS: usize = 3003;
    const ID_ADV_RESET_DEFAULTS: usize = 3004;
    const ID_ADV_DISABLE_SAVING: usize = 3005;
    const ID_ADV_RESET_DYNAMIC: usize = 3006;

    const ID_RUN_AT_STARTUP: usize = 3101;
    const ID_TIPS: usize = 3102;
    const ID_EXIT: usize = 3103;

    const RUN_SUBKEY: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Run";
    const STARTUP_APPROVED_SUBKEY: &str =
        "Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\StartupApproved\\Run";
    const RUN_VALUE_NAME: &str = "RustlucentTB";

    #[derive(Clone, Copy)]
    enum Section {
        Desktop = 0,
        Visible = 1,
        Maximized = 2,
        Start = 3,
        Search = 4,
        TaskView = 5,
    }

    impl Section {
        const ALL: [Section; 6] = [
            Section::Desktop,
            Section::Visible,
            Section::Maximized,
            Section::Start,
            Section::Search,
            Section::TaskView,
        ];

        fn from_index(idx: usize) -> Option<Self> {
            Self::ALL.get(idx).copied()
        }

        fn icon(self) -> char {
            match self {
                Section::Desktop => '\u{E7F4}',
                Section::Visible => '\u{E737}',
                Section::Maximized => '\u{E740}',
                Section::Start => '\u{F0E2}',
                Section::Search => '\u{E721}',
                Section::TaskView => '\u{E7C4}',
            }
        }

        fn label(self) -> &'static str {
            let t = tr();
            match self {
                Section::Desktop => t.desktop,
                Section::Visible => t.visible_window,
                Section::Maximized => t.maximized_window,
                Section::Start => t.start_opened,
                Section::Search => t.search_opened,
                Section::TaskView => t.task_view_opened,
            }
        }

        fn has_enable_toggle(self) -> bool {
            !matches!(self, Section::Desktop)
        }

        fn is_enabled(self, s: &Settings) -> bool {
            match self {
                Section::Desktop => true,
                Section::Visible => s.visible_window_appearance.enabled,
                Section::Maximized => s.maximized_window_appearance.enabled,
                Section::Start => s.start_opened_appearance.enabled,
                Section::Search => s.search_opened_appearance.enabled,
                Section::TaskView => s.task_view_opened_appearance.enabled,
            }
        }

        fn set_enabled(self, s: &mut Settings, val: bool) {
            match self {
                Section::Desktop => {}
                Section::Visible => s.visible_window_appearance.enabled = val,
                Section::Maximized => s.maximized_window_appearance.enabled = val,
                Section::Start => s.start_opened_appearance.enabled = val,
                Section::Search => s.search_opened_appearance.enabled = val,
                Section::TaskView => s.task_view_opened_appearance.enabled = val,
            }
        }

        fn appearance(self, s: &Settings) -> &TaskbarAppearance {
            match self {
                Section::Desktop => &s.desktop_appearance,
                Section::Visible => &s.visible_window_appearance.appearance,
                Section::Maximized => &s.maximized_window_appearance.appearance,
                Section::Start => &s.start_opened_appearance.appearance,
                Section::Search => &s.search_opened_appearance.appearance,
                Section::TaskView => &s.task_view_opened_appearance.appearance,
            }
        }

        fn appearance_mut(self, s: &mut Settings) -> &mut TaskbarAppearance {
            match self {
                Section::Desktop => &mut s.desktop_appearance,
                Section::Visible => &mut s.visible_window_appearance.appearance,
                Section::Maximized => &mut s.maximized_window_appearance.appearance,
                Section::Start => &mut s.start_opened_appearance.appearance,
                Section::Search => &mut s.search_opened_appearance.appearance,
                Section::TaskView => &mut s.task_view_opened_appearance.appearance,
            }
        }
    }

    #[repr(C)]
    struct AccentPolicy {
        accent_state: u32,
        accent_flags: u32,
        gradient_color: u32,
        animation_id: u32,
    }

    #[repr(C)]
    struct WindowCompositionAttribData {
        attrib: u32,
        pv_data: *mut c_void,
        cb_data: usize,
    }

    // SAFETY: Signature matches user32!SetWindowCompositionAttribute on Windows.
    type SwcaFn = unsafe extern "system" fn(HWND, *mut WindowCompositionAttribData) -> i32;

    // SAFETY: Standard Win32 WH_CALLWNDPROC callback exported by explorer_tap_rs.dll.
    type HookProcFn = unsafe extern "system" fn(i32, WPARAM, LPARAM) -> LRESULT;

    fn trim_working_set() {
        // SAFETY: Asks Windows to trim unused startup/menu pages from our working set.
        unsafe {
            let _ = SetProcessWorkingSetSizeEx(GetCurrentProcess(), usize::MAX, usize::MAX, 0);
        }
    }

    fn is_startup_approved_disabled() -> bool {
        let subkey = wide_null(STARTUP_APPROVED_SUBKEY);
        let val_name = wide_null(RUN_VALUE_NAME);
        let mut hkey: HKEY = null_mut();
        // SAFETY: Reads optional Windows Task Manager startup approval bytes (first byte 3 = disabled).
        unsafe {
            if RegOpenKeyExW(HKEY_CURRENT_USER, subkey.as_ptr(), 0, KEY_READ, &mut hkey)
                != ERROR_SUCCESS
            {
                return false;
            }
            let mut buf = [0u8; 16];
            let mut len = buf.len() as u32;
            let ok = RegQueryValueExW(
                hkey,
                val_name.as_ptr(),
                null_mut(),
                null_mut(),
                buf.as_mut_ptr(),
                &mut len,
            ) == ERROR_SUCCESS;
            RegCloseKey(hkey);
            ok && len > 0 && buf[0] == 3
        }
    }

    fn is_startup_enabled() -> bool {
        let Ok(exe) = std::env::current_exe() else {
            return false;
        };
        let expected = exe.to_string_lossy().to_ascii_lowercase();
        let subkey = wide_null(RUN_SUBKEY);
        let val_name = wide_null(RUN_VALUE_NAME);
        let mut hkey: HKEY = null_mut();
        // SAFETY: Opens HKCU\...\Run read-only and verifies value points to this executable.
        let path_matches = unsafe {
            if RegOpenKeyExW(HKEY_CURRENT_USER, subkey.as_ptr(), 0, KEY_READ, &mut hkey)
                != ERROR_SUCCESS
            {
                return false;
            }
            let mut buf = [0u16; 1024];
            let mut bytes = (buf.len() * std::mem::size_of::<u16>()) as u32;
            let ok = RegQueryValueExW(
                hkey,
                val_name.as_ptr(),
                null_mut(),
                null_mut(),
                buf.as_mut_ptr().cast(),
                &mut bytes,
            ) == ERROR_SUCCESS;
            RegCloseKey(hkey);
            if !ok || bytes < 2 {
                false
            } else {
                let u16_len = (bytes as usize / 2).min(buf.len());
                let raw = String::from_utf16_lossy(&buf[..u16_len]);
                let trimmed = raw.trim_end_matches('\0').trim().trim_matches('"');
                trimmed.to_ascii_lowercase() == expected
            }
        };
        path_matches && !is_startup_approved_disabled()
    }

    fn clear_startup_approved_override() {
        let subkey = wide_null(STARTUP_APPROVED_SUBKEY);
        let val_name = wide_null(RUN_VALUE_NAME);
        let mut hkey: HKEY = null_mut();
        // SAFETY: Removes any Task Manager disabled override so HKCU\...\Run executes on logon.
        unsafe {
            if RegOpenKeyExW(HKEY_CURRENT_USER, subkey.as_ptr(), 0, KEY_WRITE, &mut hkey)
                == ERROR_SUCCESS
            {
                let _ = RegDeleteValueW(hkey, val_name.as_ptr());
                RegCloseKey(hkey);
            }
        }
    }

    fn set_startup_enabled(enable: bool) {
        let subkey = wide_null(RUN_SUBKEY);
        let val_name = wide_null(RUN_VALUE_NAME);
        let mut hkey: HKEY = null_mut();
        // SAFETY: Writes or deletes our HKCU Run startup entry and clears StartupApproved blocks.
        unsafe {
            if RegOpenKeyExW(HKEY_CURRENT_USER, subkey.as_ptr(), 0, KEY_WRITE, &mut hkey)
                != ERROR_SUCCESS
            {
                return;
            }
            if enable {
                if let Ok(exe) = std::env::current_exe() {
                    let cmd = wide_null(&format!("\"{}\"", exe.display()));
                    let bytes = (cmd.len() * std::mem::size_of::<u16>()) as u32;
                    let _ = RegSetValueExW(
                        hkey,
                        val_name.as_ptr(),
                        0,
                        REG_SZ,
                        cmd.as_ptr().cast(),
                        bytes,
                    );
                }
            } else {
                let _ = RegDeleteValueW(hkey, val_name.as_ptr());
            }
            RegCloseKey(hkey);
        }
        clear_startup_approved_override();
    }

    fn tap_log_path() -> PathBuf {
        let mut p = std::env::var("TEMP")
            .map(PathBuf::from)
            .unwrap_or_else(|_| PathBuf::from("."));
        p.push("rustlucent-tb-tap.log");
        p
    }

    struct TapClient {
        h_map: HANDLE,
        view: MEMORY_MAPPED_VIEW_ADDRESS,
        h_update: HANDLE,
        h_ready: HANDLE,
        h_stop: HANDLE,
        injected_pid: u32,
        tap_active: bool,
        seq: u32,
        last_inject_attempt: Option<Instant>,
    }

    // SAFETY: All Win32 handles/view live exclusively inside the `DAEMON` mutex.
    unsafe impl Send for TapClient {}

    impl TapClient {
        fn new() -> Option<Self> {
            let shm_w = wide_null(SHM_NAME);
            let upd_w = wide_null(EVT_UPDATE_NAME);
            let rdy_w = wide_null(EVT_READY_NAME);
            let stp_w = wide_null(EVT_STOP_NAME);

            // SAFETY: Creates or opens named pagefile mapping and auto-reset events.
            unsafe {
                let h_map = CreateFileMappingW(
                    INVALID_HANDLE_VALUE,
                    null(),
                    PAGE_READWRITE,
                    0,
                    std::mem::size_of::<TapSharedState>() as u32,
                    shm_w.as_ptr(),
                );
                if h_map.is_null() {
                    return None;
                }
                let already_existed = GetLastError() == ERROR_ALREADY_EXISTS;
                let view = MapViewOfFile(
                    h_map,
                    FILE_MAP_ALL_ACCESS,
                    0,
                    0,
                    std::mem::size_of::<TapSharedState>(),
                );
                if view.Value.is_null() {
                    CloseHandle(h_map);
                    return None;
                }
                let ptr = view.Value as *mut TapSharedState;
                if !already_existed || (*ptr).magic != TAP_IPC_MAGIC {
                    std::ptr::write_volatile(ptr, TapSharedState::default());
                }
                (*ptr).magic = TAP_IPC_MAGIC;
                (*ptr).version = TAP_IPC_VERSION;
                (*ptr).owner_pid = GetCurrentProcessId();

                let h_update = CreateEventW(null(), 0, 0, upd_w.as_ptr());
                let h_ready = CreateEventW(null(), 0, 0, rdy_w.as_ptr());
                let h_stop = CreateEventW(null(), 0, 0, stp_w.as_ptr());

                let seq = (*ptr).seq;
                Some(Self {
                    h_map,
                    view,
                    h_update,
                    h_ready,
                    h_stop,
                    injected_pid: 0,
                    tap_active: false,
                    seq,
                    last_inject_attempt: None,
                })
            }
        }

        fn state_mut(&mut self) -> &mut TapSharedState {
            // SAFETY: `self.view.Value` is a valid mapped view of `TapSharedState`.
            unsafe { &mut *(self.view.Value as *mut TapSharedState) }
        }

        fn ensure_injected(&mut self) -> bool {
            if let Some(last) = self.last_inject_attempt
                && last.elapsed() < Duration::from_secs(2)
            {
                return false;
            }
            let Some((tray_hwnd, thread_id, explorer_pid)) = primary_taskbar_target() else {
                return false;
            };
            self.last_inject_attempt = Some(Instant::now());

            let (existing_pid, status, _hr, _rects) = {
                let s = self.state_mut();
                (s.explorer_pid, s.status, s.last_hr, s.rect_count)
            };

            if existing_pid == explorer_pid && (status == STATUS_READY || status == STATUS_STOPPED)
            {
                self.injected_pid = explorer_pid;
                self.tap_active = true;
                return true;
            }

            let Ok(exe) = std::env::current_exe() else {
                return false;
            };
            let dll_path = exe.with_file_name("explorer_tap_rs.dll");
            if !dll_path.exists() {
                return false;
            }

            let dll_w = wide_null(&dll_path.to_string_lossy());
            // SAFETY: Temporarily loads companion DLL only to install the hook, then frees it
            // immediately so it does not consume RAM in rustlucent-tb.exe.
            let module = unsafe { LoadLibraryW(dll_w.as_ptr()) };
            if module.is_null() {
                return false;
            }

            // SAFETY: Looks up exported `TapHookProc` symbol inside loaded `explorer_tap_rs.dll`.
            let proc = unsafe { GetProcAddress(module, c"TapHookProc".as_ptr().cast()) };
            let Some(proc) = proc else {
                // SAFETY: Releases local DLL handle on error.
                unsafe {
                    FreeLibrary(module);
                }
                return false;
            };

            // SAFETY: `proc` is the non-null address of `TapHookProc`.
            let hook_fn: HookProcFn = unsafe {
                std::mem::transmute::<unsafe extern "system" fn() -> isize, HookProcFn>(proc)
            };

            let state = self.state_mut();
            state.status = 0;
            state.last_hr = 0;
            state.explorer_pid = 0;
            // SAFETY: Installs hook, pokes taskbar message queue, waits for ready event, unhooks, and unloads local copy.
            unsafe {
                if !self.h_ready.is_null() {
                    ResetEvent(self.h_ready);
                }
                let hhk = SetWindowsHookExW(WH_CALLWNDPROC, Some(hook_fn), module, thread_id);
                if !hhk.is_null() {
                    SendNotifyMessageW(tray_hwnd, WM_NULL, 0, 0);
                    if !self.h_ready.is_null() {
                        let _ = WaitForSingleObject(self.h_ready, 15_000);
                    }
                    UnhookWindowsHookEx(hhk);
                }
                FreeLibrary(module);
            }

            let (status, hr, pid) = {
                let s = self.state_mut();
                (s.status, s.last_hr, s.explorer_pid)
            };
            self.injected_pid = pid;
            self.tap_active = status == STATUS_READY;
            if status == STATUS_DIAG_FAILED {
                eprintln!(
                    "warning: explorer_tap_rs InitializeXamlDiagnosticsEx failed (hr=0x{:08X})",
                    hr as u32
                );
            }
            self.tap_active
        }

        fn push_appearance(
            &mut self,
            accent: AccentState,
            abgr: u32,
            show_line: bool,
            show_peek: bool,
            blur_radius: f32,
        ) {
            if !self.tap_active && !self.ensure_injected() {
                return;
            }
            self.seq = self.seq.wrapping_add(1);
            let mode = match accent {
                AccentState::Normal => MODE_NORMAL,
                AccentState::Opaque => MODE_OPAQUE,
                AccentState::Clear => MODE_CLEAR,
                AccentState::Blur => MODE_BLUR,
                AccentState::Acrylic => MODE_ACRYLIC,
            };
            // SAFETY: Updates shared memory owner/seq/fields and wakes TAP worker thread.
            unsafe {
                let owner_pid = GetCurrentProcessId();
                let s = self.state_mut();
                s.owner_pid = owner_pid;
                s.mode = mode;
                s.color_abgr = abgr;
                s.show_line = u32::from(show_line);
                s.show_peek = u32::from(show_peek);
                s.blur_radius = blur_radius;
                std::ptr::write_volatile(&mut s.seq, self.seq);
                if !self.h_update.is_null() {
                    SetEvent(self.h_update);
                }
            }
        }

        fn stop_and_restore(&mut self) {
            if self.tap_active {
                self.seq = self.seq.wrapping_add(1);
                let s = self.state_mut();
                s.mode = MODE_NORMAL;
                s.color_abgr = 0;
                s.show_line = 1;
                // SAFETY: Writes seq and signals stop event so TAP restores original brushes.
                unsafe {
                    std::ptr::write_volatile(&mut s.seq, self.seq);
                    if !self.h_stop.is_null() {
                        SetEvent(self.h_stop);
                    }
                }
                std::thread::sleep(std::time::Duration::from_millis(120));
            }
        }
    }

    impl Drop for TapClient {
        fn drop(&mut self) {
            // SAFETY: Releases mapped view and event handles.
            unsafe {
                if !self.h_update.is_null() {
                    CloseHandle(self.h_update);
                }
                if !self.h_ready.is_null() {
                    CloseHandle(self.h_ready);
                }
                if !self.h_stop.is_null() {
                    CloseHandle(self.h_stop);
                }
                if !self.view.Value.is_null() {
                    UnmapViewOfFile(self.view);
                }
                if !self.h_map.is_null() {
                    CloseHandle(self.h_map);
                }
            }
        }
    }

    struct DaemonState {
        config_path: PathBuf,
        settings: Settings,
        last_modified: Option<SystemTime>,
        last_applied: Option<(AccentState, u32, bool, bool, u32)>,
        swca: Option<SwcaFn>,
        tap: Option<TapClient>,
    }

    static DAEMON: Mutex<Option<DaemonState>> = Mutex::new(None);
    static WM_TASKBAR_CREATED: AtomicU32 = AtomicU32::new(0);
    static COLOR_PICKER_OPEN: AtomicBool = AtomicBool::new(false);
    static TRAY_ADDED: AtomicBool = AtomicBool::new(false);

    fn add_tray_icon(hwnd: HWND, hinstance: HMODULE) -> bool {
        let mut tip = [0u16; 128];
        let tip_utf16: Vec<u16> = "RustlucentTB".encode_utf16().collect();
        let copy_len = tip_utf16.len().min(tip.len() - 1);
        tip[..copy_len].copy_from_slice(&tip_utf16[..copy_len]);

        // SAFETY: Loads embedded icon resource ID 1, falling back to IDI_APPLICATION, and adds tray icon.
        unsafe {
            let custom_icon = LoadIconW(hinstance, std::ptr::without_provenance(1));
            let h_icon = if custom_icon.is_null() {
                LoadIconW(null_mut(), IDI_APPLICATION)
            } else {
                custom_icon
            };
            let mut nid: NOTIFYICONDATAW = std::mem::zeroed();
            nid.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
            nid.hWnd = hwnd;
            nid.uID = 1;
            nid.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP;
            nid.uCallbackMessage = WM_TRAYICON;
            nid.hIcon = h_icon;
            nid.szTip = tip;
            let ok = Shell_NotifyIconW(NIM_ADD, &nid) != 0;
            TRAY_ADDED.store(ok, Ordering::Relaxed);
            ok
        }
    }

    fn wide_null(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    fn load_swca() -> Option<SwcaFn> {
        let user32 = wide_null("user32.dll");
        // SAFETY: Looks up `SetWindowCompositionAttribute` in loaded `user32.dll`.
        unsafe {
            let module = GetModuleHandleW(user32.as_ptr());
            if module.is_null() {
                return None;
            }
            let proc = GetProcAddress(module, c"SetWindowCompositionAttribute".as_ptr().cast())?;
            Some(std::mem::transmute::<
                // SAFETY: `proc` is a valid non-null pointer from GetProcAddress for SWCA.
                unsafe extern "system" fn() -> isize,
                SwcaFn,
            >(proc))
        }
    }

    fn file_mtime(path: &Path) -> Option<SystemTime> {
        std::fs::metadata(path).ok()?.modified().ok()
    }

    fn primary_taskbar_target() -> Option<(HWND, u32, u32)> {
        let class_w = wide_null("Shell_TrayWnd");
        // SAFETY: Searches for the primary taskbar window.
        let hwnd = unsafe { FindWindowExW(null_mut(), null_mut(), class_w.as_ptr(), null()) };
        if hwnd.is_null() {
            return None;
        }
        // Wait until the XAML taskbar bridge child window exists before injecting at logon.
        let bridge_w = wide_null("Windows.UI.Composition.DesktopWindowContentBridge");
        // SAFETY: Checks whether the XAML taskbar island has finished initializing inside Shell_TrayWnd.
        let bridge = unsafe { FindWindowExW(hwnd, null_mut(), bridge_w.as_ptr(), null()) };
        if bridge.is_null() {
            return None;
        }
        let mut pid = 0u32;
        // SAFETY: Reads owning thread and process ID of `Shell_TrayWnd`.
        let tid = unsafe { GetWindowThreadProcessId(hwnd, &mut pid) };
        if tid == 0 || pid == 0 {
            None
        } else {
            Some((hwnd, tid, pid))
        }
    }

    fn apply_accent_to_window(
        swca: SwcaFn,
        hwnd: HWND,
        accent: AccentState,
        abgr: u32,
        tap_active: bool,
    ) {
        // AccentFlags bit 2 tells DWM to use `gradient_color` instead of the Windows system accent color.
        const FLAG_USE_GRADIENT: u32 = 2;

        let (state_code, adjusted_color, flags) = match accent {
            AccentState::Normal => (ACCENT_DISABLED, 0, 0),
            AccentState::Opaque => (
                if tap_active {
                    ACCENT_DISABLED
                } else {
                    ACCENT_ENABLE_GRADIENT
                },
                abgr | 0xFF00_0000,
                if tap_active { 0 } else { FLAG_USE_GRADIENT },
            ),
            AccentState::Clear => (
                ACCENT_ENABLE_TRANSPARENTGRADIENT,
                if tap_active { 0 } else { abgr },
                FLAG_USE_GRADIENT,
            ),
            AccentState::Blur => {
                if tap_active {
                    (ACCENT_ENABLE_TRANSPARENTGRADIENT, 0, FLAG_USE_GRADIENT)
                } else {
                    (ACCENT_ENABLE_BLURBEHIND, abgr, FLAG_USE_GRADIENT)
                }
            }
            AccentState::Acrylic => {
                if tap_active {
                    (ACCENT_ENABLE_TRANSPARENTGRADIENT, 0, FLAG_USE_GRADIENT)
                } else {
                    let color = if (abgr & 0xFF00_0000) == 0 {
                        abgr | 0x0100_0000
                    } else {
                        abgr
                    };
                    (ACCENT_ENABLE_ACRYLICBLURBEHIND, color, FLAG_USE_GRADIENT)
                }
            }
        };

        let mut policy = AccentPolicy {
            accent_state: state_code,
            accent_flags: flags,
            gradient_color: adjusted_color,
            animation_id: 0,
        };
        let mut data = WindowCompositionAttribData {
            attrib: WCA_ACCENT_POLICY,
            pv_data: (&mut policy as *mut AccentPolicy).cast(),
            cb_data: std::mem::size_of::<AccentPolicy>(),
        };

        // SAFETY: `hwnd` is a taskbar HWND and `data` points to valid stack structs.
        unsafe {
            let _ = swca(hwnd, &mut data);
        }
    }

    fn collect_taskbar_windows() -> Vec<HWND> {
        let mut windows = Vec::with_capacity(2);
        for class_name in ["Shell_TrayWnd", "Shell_SecondaryTrayWnd"] {
            let wide = wide_null(class_name);
            let mut prev: HWND = null_mut();
            loop {
                // SAFETY: `wide` is NUL-terminated UTF-16.
                let hwnd = unsafe { FindWindowExW(null_mut(), prev, wide.as_ptr(), null()) };
                if hwnd.is_null() {
                    break;
                }
                windows.push(hwnd);
                prev = hwnd;
            }
        }
        windows
    }

    fn get_window_class(hwnd: HWND) -> String {
        let mut buf = [0u16; 256];
        // SAFETY: Stack buffer of 256 UTF-16 code units.
        let len = unsafe { GetClassNameW(hwnd, buf.as_mut_ptr(), buf.len() as i32) };
        if len > 0 {
            String::from_utf16_lossy(&buf[..len as usize])
        } else {
            String::new()
        }
    }

    fn get_window_title(hwnd: HWND) -> String {
        let mut buf = [0u16; 256];
        // SAFETY: Stack buffer of 256 UTF-16 code units.
        let len = unsafe { GetWindowTextW(hwnd, buf.as_mut_ptr(), buf.len() as i32) };
        if len > 0 {
            String::from_utf16_lossy(&buf[..len as usize])
        } else {
            String::new()
        }
    }

    fn get_process_name(hwnd: HWND) -> Option<String> {
        let mut pid: u32 = 0;
        // SAFETY: Reads owning PID into stack slot.
        unsafe {
            GetWindowThreadProcessId(hwnd, &mut pid);
        }
        if pid == 0 {
            return None;
        }
        // SAFETY: Opens limited query handle, reads exe basename, closes handle.
        unsafe {
            let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
            if handle.is_null() {
                return None;
            }
            let mut buf = [0u16; 512];
            let mut len = buf.len() as u32;
            let ok = QueryFullProcessImageNameW(handle, 0, buf.as_mut_ptr(), &mut len);
            CloseHandle(handle);
            if ok == 0 || len == 0 {
                return None;
            }
            let path = String::from_utf16_lossy(&buf[..len as usize]);
            path.rsplit('\\').next().map(str::to_owned)
        }
    }

    fn is_cloaked(hwnd: HWND) -> bool {
        let mut cloaked: u32 = 0;
        // SAFETY: Queries DWM cloaked flag into stack `u32`.
        let hr = unsafe {
            DwmGetWindowAttribute(
                hwnd,
                DWMWA_CLOAKED as u32,
                (&mut cloaked as *mut u32).cast(),
                std::mem::size_of::<u32>() as u32,
            )
        };
        hr == 0 && cloaked != 0
    }

    fn is_battery_saver_on() -> bool {
        let mut status = SYSTEM_POWER_STATUS {
            ACLineStatus: 0,
            BatteryFlag: 0,
            BatteryLifePercent: 0,
            SystemStatusFlag: 0,
            BatteryLifeTime: 0,
            BatteryFullLifeTime: 0,
        };
        // SAFETY: Initialized stack struct matching `SYSTEM_POWER_STATUS`.
        let ok = unsafe { GetSystemPowerStatus(&mut status) };
        ok != 0 && status.SystemStatusFlag == 1
    }

    fn is_shell_desktop_class(cls: &str) -> bool {
        matches!(
            cls,
            "Progman"
                | "WorkerW"
                | "Shell_TrayWnd"
                | "Shell_SecondaryTrayWnd"
                | "Windows.UI.Core.CoreWindow"
                | "RustlucentTB_ColorPicker"
                | "RustlucentTB_FluentMenu"
        )
    }

    fn is_fullscreen_like(hwnd: HWND) -> bool {
        let mut rect = RECT {
            left: 0,
            top: 0,
            right: 0,
            bottom: 0,
        };
        // SAFETY: Queries window rect and screen metrics into stack variables.
        let (ok, sw, sh) = unsafe {
            (
                GetWindowRect(hwnd, &mut rect) != 0,
                GetSystemMetrics(SM_CXSCREEN),
                GetSystemMetrics(SM_CYSCREEN),
            )
        };
        if !ok || sw <= 0 || sh <= 0 {
            return false;
        }
        let w = rect.right - rect.left;
        let h = rect.bottom - rect.top;
        w * 10 >= sw * 8 && h * 10 >= sh * 8
    }

    struct EnumState<'a> {
        settings: &'a Settings,
        need_proc_name: bool,
        need_visible: bool,
        maximized: Option<(String, String, Option<String>)>,
        visible: Option<(String, String, Option<String>)>,
    }

    fn is_desktop_host(hwnd: HWND, cls: &str) -> bool {
        if cls != "Progman" && cls != "WorkerW" {
            return false;
        }
        let def_view = wide_null("SHELLDLL_DefView");
        // SAFETY: Checks whether this Progman/WorkerW currently hosts the desktop icons/view.
        unsafe { !FindWindowExW(hwnd, null_mut(), def_view.as_ptr(), null()).is_null() }
    }

    // SAFETY: Invoked synchronously by Win32 `EnumWindows` with a live `EnumState` pointer in `lparam`.
    unsafe extern "system" fn enum_windows_proc(hwnd: HWND, lparam: LPARAM) -> i32 {
        // SAFETY: `lparam` points to the live `EnumState` inside `detect_effective`.
        let state = unsafe { &mut *(lparam as *mut EnumState<'_>) };
        // SAFETY: Querying window visibility/iconic/style state on an enumerated HWND is safe.
        let (visible, ex_style) = unsafe {
            (
                IsWindowVisible(hwnd) != 0 && IsIconic(hwnd) == 0,
                GetWindowLongW(hwnd, GWL_EXSTYLE) as u32,
            )
        };
        if !visible {
            return 1;
        }
        let cls = get_window_class(hwnd);
        if cls.is_empty() {
            return 1;
        }
        // `EnumWindows` walks top-to-bottom in Z-order: on Win+D / Show Desktop, Windows raises
        // the `SHELLDLL_DefView` host above normal windows, so everything below it is hidden behind desktop.
        if is_desktop_host(hwnd, &cls) {
            return 0;
        }
        if (ex_style & WS_EX_TOOLWINDOW) != 0 || is_shell_desktop_class(&cls) {
            return 1;
        }
        // SAFETY: `IsZoomed` is a fast user32 check; skip non-maximized windows immediately when visible state is disabled.
        let zoomed = unsafe { IsZoomed(hwnd) != 0 };
        if !zoomed && (!state.need_visible || state.visible.is_some()) {
            return 1;
        }
        if is_cloaked(hwnd) {
            return 1;
        }
        let title = get_window_title(hwnd);
        if title.is_empty() {
            return 1;
        }
        let proc_name = if state.need_proc_name {
            get_process_name(hwnd)
        } else {
            None
        };
        let snap = WindowSnapshot {
            window_class: Some(&cls),
            window_title: Some(&title),
            process_name: proc_name.as_deref(),
        };
        if state.settings.ignored_windows.matches(&snap) {
            return 1;
        }
        if zoomed && state.maximized.is_none() {
            state.maximized = Some((cls, title, proc_name));
            return 0;
        }
        if state.need_visible && state.visible.is_none() {
            state.visible = Some((cls, title, proc_name));
        }
        1
    }

    fn detect_effective(settings: &Settings) -> ResolvedAppearance {
        let mut task_view_open = false;
        let mut start_open = false;
        let mut search_open = false;

        // SAFETY: Queries current foreground window handle.
        let fg = unsafe { GetForegroundWindow() };
        if !fg.is_null() {
            let fg_cls = get_window_class(fg);
            let fg_proc = get_process_name(fg).unwrap_or_default();
            task_view_open = fg_cls == "MultitaskingViewFrame"
                || (fg_cls == "XamlExplorerHostIslandWindow"
                    && fg_proc.eq_ignore_ascii_case("explorer.exe")
                    && is_fullscreen_like(fg));
            start_open = fg_proc.eq_ignore_ascii_case("StartMenuExperienceHost.exe");
            search_open = fg_proc.eq_ignore_ascii_case("SearchHost.exe")
                || fg_proc.eq_ignore_ascii_case("SearchApp.exe");
        }

        let battery_saver = is_battery_saver_on();

        let need_proc_name = !settings.ignored_windows.process_name.is_empty()
            || settings
                .maximized_window_appearance
                .rules
                .as_ref()
                .is_some_and(|r| !r.process_name.is_empty())
            || settings
                .visible_window_appearance
                .rules
                .as_ref()
                .is_some_and(|r| !r.process_name.is_empty());

        let mut enum_state = EnumState {
            settings,
            need_proc_name,
            need_visible: settings.visible_window_appearance.enabled,
            maximized: None,
            visible: None,
        };
        // SAFETY: `enum_state` lives on the stack for the synchronous `EnumWindows` call.
        unsafe {
            EnumWindows(
                Some(enum_windows_proc),
                (&mut enum_state as *mut EnumState<'_>) as LPARAM,
            );
        }

        let max_snap = enum_state
            .maximized
            .as_ref()
            .map(|(cls, title, proc_name)| WindowSnapshot {
                window_class: Some(cls),
                window_title: Some(title),
                process_name: proc_name.as_deref(),
            });
        let vis_snap = enum_state
            .visible
            .as_ref()
            .map(|(cls, title, proc_name)| WindowSnapshot {
                window_class: Some(cls),
                window_title: Some(title),
                process_name: proc_name.as_deref(),
            });

        resolve_live_state(
            settings,
            task_view_open,
            start_open,
            search_open,
            battery_saver,
            max_snap.as_ref(),
            vis_snap.as_ref(),
        )
    }

    fn apply_direct(
        state: &mut DaemonState,
        accent: AccentState,
        abgr: u32,
        show_line: bool,
        show_peek: bool,
        blur_radius: f32,
        force_tap: bool,
    ) {
        let key = (accent, abgr, show_line, show_peek, blur_radius.to_bits());
        let state_changed = force_tap || state.last_applied != Some(key);
        if state_changed {
            state.last_applied = Some(key);
        }

        let mut tap_active = false;
        if let Some(tap) = state.tap.as_mut() {
            if state_changed || !tap.tap_active {
                tap.push_appearance(accent, abgr, show_line, show_peek, blur_radius);
            }
            tap_active = tap.tap_active;
        }

        let keep_refreshing_swca = matches!(
            accent,
            AccentState::Clear | AccentState::Blur | AccentState::Acrylic
        );
        if (state_changed || keep_refreshing_swca)
            && let Some(swca) = state.swca
        {
            for hwnd in collect_taskbar_windows() {
                apply_accent_to_window(swca, hwnd, accent, abgr, tap_active);
            }
        }
    }

    /// Fast zero-disk-I/O state sync invoked directly from `SetWinEventHook` callbacks (<1 ms).
    fn sync_live_state_fast() {
        if COLOR_PICKER_OPEN.load(Ordering::Relaxed) {
            return;
        }
        let Ok(mut guard) = DAEMON.try_lock() else {
            return;
        };
        let Some(state) = guard.as_mut() else {
            return;
        };
        let resolved = detect_effective(&state.settings);
        let key = (
            resolved.accent,
            resolved.abgr_value(),
            resolved.show_line,
            resolved.show_peek,
            (resolved.blur_radius as f32).to_bits(),
        );
        if state.last_applied == Some(key) {
            return;
        }
        apply_direct(
            state,
            resolved.accent,
            resolved.abgr_value(),
            resolved.show_line,
            resolved.show_peek,
            resolved.blur_radius as f32,
            false,
        );
    }

    // SAFETY: Out-of-context WinEvent callback invoked on our daemon UI thread inside `GetMessageW`.
    unsafe extern "system" fn win_event_proc(
        _hook: HWINEVENTHOOK,
        event: u32,
        hwnd: HWND,
        id_object: i32,
        id_child: i32,
        _event_thread: u32,
        _event_time: u32,
    ) {
        if id_child != 0 {
            return;
        }
        // Filter out noisy child-control/caret/cursor events; react only to top-level window & desktop Z-order events.
        if event >= EVENT_OBJECT_DESTROY && id_object != 0 && event != EVENT_OBJECT_REORDER {
            return;
        }
        if hwnd.is_null() && event != EVENT_SYSTEM_FOREGROUND && event != EVENT_OBJECT_REORDER {
            return;
        }
        sync_live_state_fast();
    }

    fn tick_daemon(force: bool) {
        if !force && COLOR_PICKER_OPEN.load(Ordering::Relaxed) {
            return;
        }
        let Ok(mut guard) = DAEMON.lock() else {
            return;
        };
        let Some(state) = guard.as_mut() else {
            return;
        };

        let current_mtime = file_mtime(&state.config_path);
        if current_mtime.is_some()
            && current_mtime != state.last_modified
            && let Ok(new_settings) = load_settings(&state.config_path)
        {
            state.settings = new_settings;
            state.last_modified = current_mtime;
            state.last_applied = None;
        }

        if let (Some(tap), Some((_, _, pid))) = (state.tap.as_mut(), primary_taskbar_target())
            && tap.injected_pid != pid
        {
            tap.tap_active = false;
            tap.ensure_injected();
            state.last_applied = None;
        }

        let resolved = detect_effective(&state.settings);
        apply_direct(
            state,
            resolved.accent,
            resolved.abgr_value(),
            resolved.show_line,
            resolved.show_peek,
            resolved.blur_radius as f32,
            force,
        );
    }

    fn persist_settings(state: &mut DaemonState) {
        if save_settings(&state.config_path, &state.settings).is_ok() {
            state.last_modified = file_mtime(&state.config_path);
        }
        state.last_applied = None;
    }

    // --- Dark Fluent Tray Menu ---

    fn build_section_items(sec: Section, settings: &Settings) -> Vec<MenuItem> {
        let t = tr();
        let base = SECTION_BASE + (sec as usize) * SECTION_STRIDE;
        let enabled = sec.is_enabled(settings);
        let app = sec.appearance(settings);
        let mut items = Vec::with_capacity(8);

        if sec.has_enable_toggle() {
            items.push(MenuItem::Action {
                id: base + OFF_ENABLED,
                label: t.enabled,
                icon: None,
                checked: enabled,
                radio: false,
                enabled: true,
            });
        }

        items.push(MenuItem::Action {
            id: base + OFF_SHOW_LINE,
            label: t.show_line,
            icon: None,
            checked: app.show_line,
            radio: false,
            enabled,
        });

        items.push(MenuItem::Action {
            id: base + OFF_COLOR,
            label: t.accent_color,
            icon: Some('\u{E790}'),
            checked: false,
            radio: false,
            enabled: enabled && app.accent != AccentState::Normal,
        });

        items.push(MenuItem::Separator);

        for (off, label, variant) in [
            (OFF_NORMAL, t.normal, AccentState::Normal),
            (OFF_OPAQUE, t.opaque, AccentState::Opaque),
            (OFF_CLEAR, t.clear, AccentState::Clear),
            (OFF_ACRYLIC, t.acrylic, AccentState::Acrylic),
        ] {
            let is_cur = app.accent == variant
                || (variant == AccentState::Acrylic && app.accent == AccentState::Blur);
            items.push(MenuItem::Action {
                id: base + off,
                label,
                icon: None,
                checked: is_cur,
                radio: true,
                enabled,
            });
        }
        items
    }

    fn build_advanced_items(settings: &Settings) -> Vec<MenuItem> {
        let t = tr();
        let cur_verb = settings.verbosity.as_deref().unwrap_or("warn");
        let verb_labels = [
            t.verb_off,
            t.verb_critical,
            t.verb_error,
            t.verb_warn,
            t.verb_info,
            t.verb_debug,
            t.verb_trace,
        ];
        let verb_items: Vec<MenuItem> = VERB_KEYS
            .iter()
            .zip(verb_labels)
            .enumerate()
            .map(|(i, (key, label))| MenuItem::Action {
                id: VERB_BASE + i,
                label,
                icon: None,
                checked: cur_verb.eq_ignore_ascii_case(key),
                radio: true,
                enabled: true,
            })
            .collect();

        vec![
            MenuItem::Action {
                id: ID_ADV_OPEN_LOG,
                label: t.open_log,
                icon: Some('\u{E8A5}'),
                checked: false,
                radio: false,
                enabled: tap_log_path().exists(),
            },
            MenuItem::Submenu {
                label: t.log_verbosity,
                icon: Some('\u{E9D9}'),
                enabled: true,
                items: verb_items,
            },
            MenuItem::Action {
                id: ID_ADV_DUMP_STATE,
                label: t.dump_state,
                icon: Some('\u{EBE8}'),
                checked: false,
                radio: false,
                enabled: true,
            },
            MenuItem::Separator,
            MenuItem::Action {
                id: ID_ADV_EDIT_SETTINGS,
                label: t.edit_settings,
                icon: Some('\u{E943}'),
                checked: false,
                radio: false,
                enabled: true,
            },
            MenuItem::Action {
                id: ID_ADV_RESET_DEFAULTS,
                label: t.reset_defaults,
                icon: Some('\u{E777}'),
                checked: false,
                radio: false,
                enabled: true,
            },
            MenuItem::Action {
                id: ID_ADV_DISABLE_SAVING,
                label: t.disable_saving,
                icon: None,
                checked: settings.disable_saving,
                radio: false,
                enabled: true,
            },
            MenuItem::Separator,
            MenuItem::Action {
                id: ID_ADV_RESET_DYNAMIC,
                label: t.reset_dynamic,
                icon: Some('\u{E72C}'),
                checked: false,
                radio: false,
                enabled: true,
            },
        ]
    }

    fn show_tray_menu(hwnd: HWND) {
        let settings = match DAEMON.lock() {
            Ok(g) => match g.as_ref() {
                Some(st) => st.settings.clone(),
                None => return,
            },
            Err(_) => return,
        };
        let startup_on = is_startup_enabled();

        let t = tr();
        let mut items = Vec::with_capacity(12);
        for sec in Section::ALL {
            items.push(MenuItem::Submenu {
                label: sec.label(),
                icon: Some(sec.icon()),
                enabled: true,
                items: build_section_items(sec, &settings),
            });
        }
        items.push(MenuItem::Separator);
        items.push(MenuItem::Submenu {
            label: t.advanced,
            icon: Some('\u{E713}'),
            enabled: true,
            items: build_advanced_items(&settings),
        });
        items.push(MenuItem::Action {
            id: ID_RUN_AT_STARTUP,
            label: t.run_at_boot,
            icon: None,
            checked: startup_on,
            radio: false,
            enabled: true,
        });
        items.push(MenuItem::Separator);
        items.push(MenuItem::Action {
            id: ID_TIPS,
            label: t.tips_and_tricks,
            icon: Some('\u{EA80}'),
            checked: false,
            radio: false,
            enabled: true,
        });
        items.push(MenuItem::Action {
            id: ID_EXIT,
            label: t.exit,
            icon: Some('\u{E7E8}'),
            checked: false,
            radio: false,
            enabled: true,
        });

        if let Some(cmd_id) = show_fluent_menu(hwnd, items) {
            handle_command(hwnd, cmd_id);
        }
        trim_working_set();
    }

    fn open_shell_path(path: &Path) {
        let op = wide_null("open");
        let target = wide_null(&path.to_string_lossy());
        // SAFETY: Opens file with its registered Windows shell handler.
        unsafe {
            ShellExecuteW(
                null_mut(),
                op.as_ptr(),
                target.as_ptr(),
                null(),
                null(),
                SW_SHOWNORMAL,
            );
        }
    }

    fn handle_section_color(hwnd: HWND, sec: Section) {
        let (initial, accent, show_line, show_peek, blur_radius) = match DAEMON.lock() {
            Ok(g) => match g.as_ref() {
                Some(st) => {
                    let app = sec.appearance(&st.settings);
                    (
                        app.color.clone(),
                        app.accent,
                        app.show_line,
                        app.show_peek,
                        app.blur_radius as f32,
                    )
                }
                None => return,
            },
            Err(_) => return,
        };

        let title = format!("{} - {}", sec.label(), tr().accent_color);
        COLOR_PICKER_OPEN.store(true, Ordering::SeqCst);
        let picked = pick_color(hwnd, &title, &initial, move |preview: HexColor| {
            if let Ok(mut g) = DAEMON.lock()
                && let Some(st) = g.as_mut()
            {
                apply_direct(
                    st,
                    accent,
                    preview.to_abgr(),
                    show_line,
                    show_peek,
                    blur_radius,
                    true,
                );
            }
        });
        COLOR_PICKER_OPEN.store(false, Ordering::SeqCst);

        if let Some(new_color) = picked
            && let Ok(mut g) = DAEMON.lock()
            && let Some(st) = g.as_mut()
        {
            sec.appearance_mut(&mut st.settings).color = new_color;
            persist_settings(st);
        }
        tick_daemon(true);
        trim_working_set();
    }

    fn handle_command(hwnd: HWND, id: usize) {
        if (SECTION_BASE..SECTION_BASE + Section::ALL.len() * SECTION_STRIDE).contains(&id) {
            let rel = id - SECTION_BASE;
            let Some(sec) = Section::from_index(rel / SECTION_STRIDE) else {
                return;
            };
            let off = rel % SECTION_STRIDE;
            if off == OFF_COLOR {
                handle_section_color(hwnd, sec);
                return;
            }
            if let Ok(mut g) = DAEMON.lock()
                && let Some(st) = g.as_mut()
            {
                match off {
                    OFF_ENABLED => {
                        let next = !sec.is_enabled(&st.settings);
                        sec.set_enabled(&mut st.settings, next);
                    }
                    OFF_SHOW_LINE => {
                        let app = sec.appearance_mut(&mut st.settings);
                        app.show_line = !app.show_line;
                    }
                    OFF_NORMAL => sec.appearance_mut(&mut st.settings).accent = AccentState::Normal,
                    OFF_OPAQUE => sec.appearance_mut(&mut st.settings).accent = AccentState::Opaque,
                    OFF_CLEAR => sec.appearance_mut(&mut st.settings).accent = AccentState::Clear,
                    OFF_ACRYLIC => {
                        sec.appearance_mut(&mut st.settings).accent = AccentState::Acrylic;
                    }
                    _ => return,
                }
                persist_settings(st);
            }
            tick_daemon(true);
            return;
        }

        if (VERB_BASE..VERB_BASE + VERB_KEYS.len()).contains(&id) {
            let key = VERB_KEYS[id - VERB_BASE];
            if let Ok(mut g) = DAEMON.lock()
                && let Some(st) = g.as_mut()
            {
                st.settings.verbosity = Some(key.to_owned());
                persist_settings(st);
            }
            return;
        }

        match id {
            ID_ADV_OPEN_LOG => open_shell_path(&tap_log_path()),
            ID_ADV_DUMP_STATE => {
                if let Ok(g) = DAEMON.lock()
                    && let Some(st) = g.as_ref()
                {
                    let resolved = detect_effective(&st.settings);
                    if let Ok(mut f) = OpenOptions::new()
                        .create(true)
                        .append(true)
                        .open(tap_log_path())
                    {
                        let _ = writeln!(
                            f,
                            "[daemon] state={} accent={:?} color={} show_line={}",
                            resolved.source, resolved.accent, resolved.color, resolved.show_line
                        );
                    }
                }
            }
            ID_ADV_EDIT_SETTINGS => {
                if let Ok(g) = DAEMON.lock()
                    && let Some(st) = g.as_ref()
                {
                    open_shell_path(&st.config_path);
                }
            }
            ID_ADV_RESET_DEFAULTS => {
                if let Ok(mut g) = DAEMON.lock()
                    && let Some(st) = g.as_mut()
                {
                    st.settings = Settings::default_settings();
                    persist_settings(st);
                }
                tick_daemon(true);
            }
            ID_ADV_DISABLE_SAVING => {
                if let Ok(mut g) = DAEMON.lock()
                    && let Some(st) = g.as_mut()
                {
                    let was_disabled = st.settings.disable_saving;
                    st.settings.disable_saving = !was_disabled;
                    if was_disabled {
                        persist_settings(st);
                    }
                }
            }
            ID_ADV_RESET_DYNAMIC => {
                if let Ok(mut g) = DAEMON.lock()
                    && let Some(st) = g.as_mut()
                {
                    st.last_applied = None;
                }
                tick_daemon(true);
            }
            ID_RUN_AT_STARTUP => {
                set_startup_enabled(!is_startup_enabled());
            }
            ID_TIPS => {
                let title = wide_null(&format!("{} - RustlucentTB", tr().tips_and_tricks));
                let body_text = if Lang::system() == Lang::Tr {
                    "• Masaüstü, Tam ekran, Başlat, Arama ve Görev Görünümü için ayrı görev çubuğu stilleri seçebilirsiniz.\n\
                     • Vurgu Rengi penceresinde rengi sürüklerken görev çubuğu canlı güncellenir.\n\
                     • Buzlu cam (Akrilik) bulanıklığı için Windows Ayarlar → Kişiselleştirme → Renkler → Saydamlık efektleri açık olmalıdır.\n\
                     • Ayarlar doğrudan settings.json dosyasına kaydedilir ve canlı izlenir."
                } else {
                    "• Choose separate taskbar styles for Desktop, Maximized window, Start, Search, and Task View.\n\
                     • The taskbar updates live while dragging in the color picker.\n\
                     • Blurred Acrylic requires Windows Settings > Personalization > Colors > Transparency effects to be turned on.\n\
                     • Settings are saved to settings.json and reloaded automatically."
                };
                let body = wide_null(body_text);
                // SAFETY: Displays standard modal informational MessageBox.
                unsafe {
                    MessageBoxW(
                        hwnd,
                        body.as_ptr(),
                        title.as_ptr(),
                        MB_OK | MB_ICONINFORMATION,
                    );
                }
                trim_working_set();
            }
            ID_EXIT => {
                // SAFETY: Tears down daemon window and exits cleanly.
                unsafe {
                    DestroyWindow(hwnd);
                }
            }
            _ => {}
        }
    }

    // SAFETY: Standard Win32 window procedure for the daemon message window.
    unsafe extern "system" fn wnd_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        let taskbar_created = WM_TASKBAR_CREATED.load(Ordering::Relaxed);
        if taskbar_created != 0 && msg == taskbar_created {
            // SAFETY: Re-adds system tray icon after explorer.exe restarts.
            let hinstance = unsafe { GetModuleHandleW(null()) };
            TRAY_ADDED.store(false, Ordering::Relaxed);
            let _ = add_tray_icon(hwnd, hinstance);
            return 0;
        }
        match msg {
            WM_TIMER => {
                if !TRAY_ADDED.load(Ordering::Relaxed) {
                    // SAFETY: Retries tray icon registration during early Windows logon until explorer accepts it.
                    let hinstance = unsafe { GetModuleHandleW(null()) };
                    let _ = add_tray_icon(hwnd, hinstance);
                }
                tick_daemon(false);
                0
            }
            WM_TRAYICON => {
                let ev = lparam as u32;
                if ev == WM_RBUTTONUP || ev == WM_LBUTTONUP {
                    show_tray_menu(hwnd);
                }
                0
            }
            WM_DESTROY => {
                // SAFETY: Stops polling timer and posts WM_QUIT.
                unsafe {
                    KillTimer(hwnd, TIMER_ID);
                    PostQuitMessage(0);
                }
                0
            }
            // SAFETY: Default window procedure.
            _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
        }
    }

    pub fn run_daemon(config_path: &Path) -> Result<(), String> {
        let mutex_name = wide_null("Local\\RustlucentTB_SingleInstance");
        // SAFETY: Creates single-instance named mutex; closed before exit.
        let mutex = unsafe { CreateMutexW(null(), 1, mutex_name.as_ptr()) };
        if mutex.is_null() {
            return Err("failed to create single-instance mutex".to_owned());
        }
        // SAFETY: Checks whether another instance already holds the mutex.
        if unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
            // SAFETY: Closes duplicate handle.
            unsafe {
                CloseHandle(mutex);
            }
            return Err("rustlucent-tb is already running".to_owned());
        }

        let settings = match load_settings(config_path) {
            Ok(s) => s,
            Err(ConfigError::Io { source, .. })
                if source.kind() == std::io::ErrorKind::NotFound =>
            {
                let defaults = Settings::default_settings();
                let _ = save_settings(config_path, &defaults);
                defaults
            }
            Err(e) => return Err(e.to_string()),
        };
        let last_modified = file_mtime(config_path);
        let swca = load_swca();
        let mut tap = TapClient::new();
        if let Some(ref mut client) = tap {
            let _ = client.ensure_injected();
        }

        if let Ok(mut guard) = DAEMON.lock() {
            *guard = Some(DaemonState {
                config_path: config_path.to_path_buf(),
                settings,
                last_modified,
                last_applied: None,
                swca,
                tap,
            });
        }

        let class_name = wide_null("RustlucentTB_MessageWindow");
        let tb_created_w = wide_null("TaskbarCreated");
        // SAFETY: Registers message window, adds tray icon, and runs standard message loop.
        unsafe {
            WM_TASKBAR_CREATED.store(
                RegisterWindowMessageW(tb_created_w.as_ptr()),
                Ordering::Relaxed,
            );
            let hinstance = GetModuleHandleW(null());
            let app_icon = LoadIconW(hinstance, std::ptr::without_provenance(1));
            let wc = WNDCLASSW {
                style: 0,
                lpfnWndProc: Some(wnd_proc),
                cbClsExtra: 0,
                cbWndExtra: 0,
                hInstance: hinstance,
                hIcon: app_icon,
                hCursor: null_mut(),
                hbrBackground: null_mut(),
                lpszMenuName: null(),
                lpszClassName: class_name.as_ptr(),
            };
            RegisterClassW(&wc);

            let hwnd = CreateWindowExW(
                0,
                class_name.as_ptr(),
                class_name.as_ptr(),
                0,
                0,
                0,
                0,
                0,
                null_mut(),
                null_mut(),
                hinstance,
                null(),
            );
            if hwnd.is_null() {
                CloseHandle(mutex);
                return Err("failed to create message window".to_owned());
            }

            let _ = add_tray_icon(hwnd, hinstance);

            tick_daemon(true);
            trim_working_set();
            SetTimer(hwnd, TIMER_ID, TIMER_INTERVAL_MS, None);

            // Install out-of-context WinEvent hooks for instant (<1 ms) reaction to Win+D,
            // minimize/maximize, foreground switches, Start/Search/Task View, and UWP cloaking.
            let flags = WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS;
            let hooks = [
                SetWinEventHook(
                    EVENT_SYSTEM_FOREGROUND,
                    EVENT_SYSTEM_MINIMIZEEND,
                    null_mut(),
                    Some(win_event_proc),
                    0,
                    0,
                    flags,
                ),
                SetWinEventHook(
                    EVENT_OBJECT_DESTROY,
                    EVENT_OBJECT_LOCATIONCHANGE,
                    null_mut(),
                    Some(win_event_proc),
                    0,
                    0,
                    flags,
                ),
                SetWinEventHook(
                    EVENT_OBJECT_CLOAKED,
                    EVENT_OBJECT_UNCLOAKED,
                    null_mut(),
                    Some(win_event_proc),
                    0,
                    0,
                    flags,
                ),
            ];

            let mut msg: MSG = std::mem::zeroed();
            while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }

            for h in hooks {
                if !h.is_null() {
                    UnhookWinEvent(h);
                }
            }

            let mut nid: NOTIFYICONDATAW = std::mem::zeroed();
            nid.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
            nid.hWnd = hwnd;
            nid.uID = 1;
            Shell_NotifyIconW(NIM_DELETE, &nid);
            if let Ok(mut guard) = DAEMON.lock()
                && let Some(mut state) = guard.take()
            {
                if let Some(ref mut tap) = state.tap {
                    tap.stop_and_restore();
                }
                if let Some(swca) = state.swca {
                    for tb in collect_taskbar_windows() {
                        apply_accent_to_window(swca, tb, AccentState::Normal, 0, false);
                    }
                }
            }
            CloseHandle(mutex);
        }

        Ok(())
    }
}

#[cfg(windows)]
pub use win::run_daemon;

#[cfg(not(windows))]
pub fn run_daemon(_config_path: &std::path::Path) -> Result<(), String> {
    Err("desktop taskbar mode is only supported on Windows".to_owned())
}
