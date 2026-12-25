#[path = "../../src/tap_ipc.rs"]
mod tap_ipc;

use std::collections::{HashMap, HashSet};
use std::ffi::c_void;
use std::fs::OpenOptions;
use std::io::Write;
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock};

use tap_ipc::{
    EVT_READY_NAME, EVT_STOP_NAME, EVT_UPDATE_NAME, MODE_ACRYLIC, MODE_BLUR, MODE_CLEAR,
    MODE_NORMAL, MODE_OPAQUE, SHM_NAME, STATUS_DIAG_FAILED, STATUS_READY, STATUS_STOPPED,
    TAP_IPC_MAGIC, TAP_IPC_VERSION, TapSharedState,
};
use windows_sys::Win32::Foundation::{
    CLASS_E_CLASSNOTAVAILABLE, CLASS_E_NOAGGREGATION, CloseHandle, E_NOINTERFACE, E_POINTER,
    HANDLE, HINSTANCE, HMODULE, HWND, LPARAM, LRESULT, S_OK, SysAllocString, SysFreeString,
    SysStringLen, WAIT_OBJECT_0, WPARAM,
};
use windows_sys::Win32::System::Com::{
    COINIT_MULTITHREADED, CoInitializeEx, CoTaskMemFree, CoUninitialize,
};
use windows_sys::Win32::System::LibraryLoader::{
    DisableThreadLibraryCalls, GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS,
    GET_MODULE_HANDLE_EX_FLAG_PIN, GetModuleFileNameW, GetModuleHandleExW, GetModuleHandleW,
    GetProcAddress,
};
use windows_sys::Win32::System::Memory::{
    FILE_MAP_ALL_ACCESS, MapViewOfFile, OpenFileMappingW, UnmapViewOfFile,
};
use windows_sys::Win32::System::Threading::{
    CreateThread, EVENT_ALL_ACCESS, GetCurrentProcessId, GetExitCodeProcess, OpenEventW,
    OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, SetEvent, WaitForMultipleObjects,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, CreateWindowExW, DefWindowProcW, HWND_MESSAGE, PostMessageW, RegisterClassW,
    WM_APP, WNDCLASSW,
};
use windows_sys::core::GUID;

type Hresult = i32;

const DLL_PROCESS_ATTACH: u32 = 1;
const WM_APP_APPLY: u32 = WM_APP + 42;
const STILL_ACTIVE: u32 = 259;

/// `{7B9F4E2A-61D3-4A88-9C52-E3B10F6A8C14}`
const CLSID_TASKBAR_TAP: GUID = GUID::from_u128(0x7B9F_4E2A_61D3_4A88_9C52_E3B1_0F6A_8C14);
const IID_IUNKNOWN: GUID = GUID::from_u128(0x0000_0000_0000_0000_C000_0000_0000_0046);
const IID_ICLASS_FACTORY: GUID = GUID::from_u128(0x0000_0001_0000_0000_C000_0000_0000_0046);
const IID_IOBJECT_WITH_SITE: GUID = GUID::from_u128(0xFC48_01A3_2BA9_11CF_A229_00AA_003D_7352);
const IID_IXAML_DIAGNOSTICS: GUID = GUID::from_u128(0x18C9_E2B6_3F43_4116_9F2B_FF93_5D77_70D2);
const IID_IVISUAL_TREE_SERVICE2: GUID = GUID::from_u128(0x130F_5136_EC43_4F61_89C7_9801_A36D_2E95);
const IID_IVISUAL_TREE_SERVICE_CALLBACK: GUID =
    GUID::from_u128(0xAA7A_8931_80E4_4FEC_8F3B_553F_87B4_966E);
const IID_IVISUAL_TREE_SERVICE_CALLBACK2: GUID =
    GUID::from_u128(0xBAD9_EB88_AE77_4397_B948_5FA2_DB0A_19EA);

const MUTATION_REMOVE: i32 = 1;

#[repr(C)]
struct PropertyChainSource {
    handle: u64,
    target_type: *mut u16,
    name: *mut u16,
    source: i32,
    src_info: SourceInfo,
}

#[repr(C)]
struct PropertyChainValue {
    index: u32,
    elem_type: *mut u16,
    declaring_type: *mut u16,
    value_type: *mut u16,
    item_type: *mut u16,
    value: *mut u16,
    overridden: i32,
    metadata_bits: i64,
    property_name: *mut u16,
    property_chain_index: u32,
}

#[repr(C)]
struct SourceInfo {
    file_name: *mut u16,
    line_number: u32,
    column_number: u32,
    char_position: u32,
    hash: *mut u16,
}

#[repr(C)]
struct ParentChildRelation {
    parent: u64,
    child: u64,
    child_index: u32,
}

#[repr(C)]
struct VisualElement {
    handle: u64,
    src_info: SourceInfo,
    elem_type: *mut u16,
    name: *mut u16,
    num_children: u32,
}

#[repr(C)]
struct IUnknownVtbl {
    query_interface:
        unsafe extern "system" fn(*mut c_void, *const GUID, *mut *mut c_void) -> Hresult,
    add_ref: unsafe extern "system" fn(*mut c_void) -> u32,
    release: unsafe extern "system" fn(*mut c_void) -> u32,
}

#[repr(C)]
struct IClassFactoryVtbl {
    base: IUnknownVtbl,
    create_instance: unsafe extern "system" fn(
        *mut c_void,
        *mut c_void,
        *const GUID,
        *mut *mut c_void,
    ) -> Hresult,
    lock_server: unsafe extern "system" fn(*mut c_void, i32) -> Hresult,
}

#[repr(C)]
struct IObjectWithSiteVtbl {
    base: IUnknownVtbl,
    set_site: unsafe extern "system" fn(*mut c_void, *mut c_void) -> Hresult,
    get_site: unsafe extern "system" fn(*mut c_void, *const GUID, *mut *mut c_void) -> Hresult,
}

#[repr(C)]
struct IVisualTreeServiceCallback2Vtbl {
    base: IUnknownVtbl,
    on_visual_tree_change: unsafe extern "system" fn(
        *mut c_void,
        *const ParentChildRelation,
        *const VisualElement,
        i32,
    ) -> Hresult,
    on_element_state_changed:
        unsafe extern "system" fn(*mut c_void, u64, i32, *const u16) -> Hresult,
}

#[repr(C)]
struct IXamlDiagnosticsVtbl {
    base: IUnknownVtbl,
    get_dispatcher: unsafe extern "system" fn(*mut c_void, *mut *mut c_void) -> Hresult,
    get_ui_layer: unsafe extern "system" fn(*mut c_void, *mut *mut c_void) -> Hresult,
    get_application: unsafe extern "system" fn(*mut c_void, *mut *mut c_void) -> Hresult,
    get_iinspectable_from_handle:
        unsafe extern "system" fn(*mut c_void, u64, *mut *mut c_void) -> Hresult,
    get_handle_from_iinspectable:
        unsafe extern "system" fn(*mut c_void, *mut c_void, *mut u64) -> Hresult,
    hit_test: unsafe extern "system" fn(*mut c_void, [i32; 4], *mut u32, *mut *mut u64) -> Hresult,
    register_instance: unsafe extern "system" fn(*mut c_void, *mut c_void, *mut u64) -> Hresult,
    get_initialization_data: unsafe extern "system" fn(*mut c_void, *mut *mut u16) -> Hresult,
}

#[repr(C)]
struct IVisualTreeService2Vtbl {
    base: IUnknownVtbl,
    advise_visual_tree_change: unsafe extern "system" fn(*mut c_void, *mut c_void) -> Hresult,
    unadvise_visual_tree_change: unsafe extern "system" fn(*mut c_void, *mut c_void) -> Hresult,
    get_enums: unsafe extern "system" fn(*mut c_void, *mut u32, *mut *mut c_void) -> Hresult,
    create_instance:
        unsafe extern "system" fn(*mut c_void, *mut u16, *mut u16, *mut u64) -> Hresult,
    get_property_values_chain: unsafe extern "system" fn(
        *mut c_void,
        u64,
        *mut u32,
        *mut *mut c_void,
        *mut u32,
        *mut *mut c_void,
    ) -> Hresult,
    set_property: unsafe extern "system" fn(*mut c_void, u64, u64, u32) -> Hresult,
    clear_property: unsafe extern "system" fn(*mut c_void, u64, u32) -> Hresult,
    get_collection_count: unsafe extern "system" fn(*mut c_void, u64, *mut u32) -> Hresult,
    get_collection_elements:
        unsafe extern "system" fn(*mut c_void, u64, u32, *mut u32, *mut *mut c_void) -> Hresult,
    add_child: unsafe extern "system" fn(*mut c_void, u64, u64, u32) -> Hresult,
    remove_child: unsafe extern "system" fn(*mut c_void, u64, u32) -> Hresult,
    clear_children: unsafe extern "system" fn(*mut c_void, u64) -> Hresult,
    get_property_index:
        unsafe extern "system" fn(*mut c_void, u64, *const u16, *mut u32) -> Hresult,
    get_property: unsafe extern "system" fn(*mut c_void, u64, u32, *mut u64) -> Hresult,
    replace_resource: unsafe extern "system" fn(*mut c_void, u64, u64, u64) -> Hresult,
    render_target_bitmap:
        unsafe extern "system" fn(*mut c_void, u64, i32, u32, u32, *mut *mut c_void) -> Hresult,
}

#[repr(C)]
struct ComObject {
    vtbl: *const IClassFactoryVtbl,
    refs: AtomicU32,
}

#[repr(C)]
struct TapSiteObject {
    site_vtbl: *const IObjectWithSiteVtbl,
    cb_vtbl: *const IVisualTreeServiceCallback2Vtbl,
    refs: AtomicU32,
}

// SAFETY: `InitializeXamlDiagnosticsEx` ABI from Windows SDK 26100.0 `xamlOM.h`.
type InitXamlDiagExFn =
    unsafe extern "system" fn(*const u16, u32, *const u16, *const u16, GUID, *const u16) -> Hresult;

static FACTORY_VTBL: IClassFactoryVtbl = IClassFactoryVtbl {
    base: IUnknownVtbl {
        query_interface: factory_qi,
        add_ref: factory_add_ref,
        release: factory_release,
    },
    create_instance: factory_create_instance,
    lock_server: factory_lock_server,
};

static SITE_VTBL: IObjectWithSiteVtbl = IObjectWithSiteVtbl {
    base: IUnknownVtbl {
        query_interface: site_qi,
        add_ref: site_add_ref,
        release: site_release,
    },
    set_site: site_set_site,
    get_site: site_get_site,
};

static CB_VTBL: IVisualTreeServiceCallback2Vtbl = IVisualTreeServiceCallback2Vtbl {
    base: IUnknownVtbl {
        query_interface: cb_qi,
        add_ref: cb_add_ref,
        release: cb_release,
    },
    on_visual_tree_change: cb_on_visual_tree_change,
    on_element_state_changed: cb_on_element_state_changed,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RectKind {
    Fill,
    Stroke,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct DesiredAppearance {
    mode: u32,
    color_abgr: u32,
    show_line: bool,
}

impl DesiredAppearance {
    fn from_shm(s: &TapSharedState) -> Self {
        Self {
            mode: s.mode,
            color_abgr: s.color_abgr,
            show_line: s.show_line != 0,
        }
    }

    fn rgba(self) -> (u8, u8, u8, u8) {
        let r = (self.color_abgr & 0xFF) as u8;
        let g = ((self.color_abgr >> 8) & 0xFF) as u8;
        let b = ((self.color_abgr >> 16) & 0xFF) as u8;
        let a = ((self.color_abgr >> 24) & 0xFF) as u8;
        (r, g, b, a)
    }

    fn xaml_argb(self, alpha_override: Option<u8>) -> String {
        let (r, g, b, a) = self.rgba();
        let a = alpha_override.unwrap_or(a);
        format!("#{a:02X}{r:02X}{g:02X}{b:02X}")
    }
}

#[derive(Clone, Copy)]
struct TrackedElement {
    handle: u64,
    kind: RectKind,
    fill_prop: Option<u32>,
    opacity_prop: Option<u32>,
    visibility_prop: Option<u32>,
    /// AddRef'd IInspectable* of the original Fill brush so MODE_NORMAL restores stock Win11 100%.
    orig_fill_insp: usize,
}

struct TapRuntime {
    xaml_diag: usize,   // *mut c_void holding IXamlDiagnostics (AddRef'd)
    visual_tree: usize, // *mut c_void holding IVisualTreeService2 (AddRef'd)
    parent_map: HashMap<u64, u64>,
    taskbar_roots: HashSet<u64>,
    excluded_roots: HashSet<u64>,
    pending_candidates: Vec<(u64, RectKind)>,
    tracked: Vec<TrackedElement>,
    current: DesiredAppearance,
    logged_candidates: usize,
}

impl TapRuntime {
    fn new() -> Self {
        Self {
            xaml_diag: 0,
            visual_tree: 0,
            parent_map: HashMap::new(),
            taskbar_roots: HashSet::new(),
            excluded_roots: HashSet::new(),
            pending_candidates: Vec::new(),
            tracked: Vec::new(),
            current: DesiredAppearance {
                mode: MODE_NORMAL,
                color_abgr: 0,
                show_line: true,
            },
            logged_candidates: 0,
        }
    }
}

static INITIALIZED: AtomicBool = AtomicBool::new(false);
static UI_WINDOW_INIT: AtomicBool = AtomicBool::new(false);
static UI_HWND: AtomicUsize = AtomicUsize::new(0);
static PINNED_MODULE: AtomicUsize = AtomicUsize::new(0);
static SHM_PTR: AtomicUsize = AtomicUsize::new(0);
static RUNTIME: OnceLock<Mutex<TapRuntime>> = OnceLock::new();

fn runtime() -> &'static Mutex<TapRuntime> {
    RUNTIME.get_or_init(|| Mutex::new(TapRuntime::new()))
}

fn log_line(msg: &str) {
    let Ok(mut path) = std::env::var("TEMP").map(std::path::PathBuf::from) else {
        return;
    };
    path.push("rustlucent-tb-tap.log");
    if let Ok(mut file) = OpenOptions::new().create(true).append(true).open(path) {
        let _ = writeln!(file, "[pid={}] {msg}", std::process::id());
    }
}

fn wide_null(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn guid_eq(a: &GUID, b: &GUID) -> bool {
    a.data1 == b.data1 && a.data2 == b.data2 && a.data3 == b.data3 && a.data4 == b.data4
}

fn bstr_to_string(bstr: *const u16) -> String {
    if bstr.is_null() {
        return String::new();
    }
    // SAFETY: `bstr` is a valid non-null BSTR passed by `Windows.UI.Xaml.dll`.
    let len = unsafe { SysStringLen(bstr) } as usize;
    if len == 0 {
        return String::new();
    }
    // SAFETY: `bstr` points to `len` UTF-16 code units.
    let slice = unsafe { std::slice::from_raw_parts(bstr, len) };
    String::from_utf16_lossy(slice)
}

struct OwnedBstr(*mut u16);

impl OwnedBstr {
    fn new(s: &str) -> Self {
        let w = wide_null(s);
        // SAFETY: `w` is NUL-terminated UTF-16; `SysAllocString` returns an owned BSTR.
        let ptr = unsafe { SysAllocString(w.as_ptr()) };
        Self(ptr as *mut u16)
    }

    fn as_raw(&self) -> *mut u16 {
        self.0
    }
}

impl Drop for OwnedBstr {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: Frees BSTR allocated by `SysAllocString`.
            unsafe {
                SysFreeString(self.0);
            }
        }
    }
}

fn shm_mut() -> Option<&'static mut TapSharedState> {
    let ptr = SHM_PTR.load(Ordering::Acquire) as *mut TapSharedState;
    if ptr.is_null() {
        None
    } else {
        // SAFETY: Points to mapped shared-memory view kept alive for worker loop.
        Some(unsafe { &mut *ptr })
    }
}

fn read_shm_snapshot() -> Option<TapSharedState> {
    let ptr = SHM_PTR.load(Ordering::Acquire) as *const TapSharedState;
    if ptr.is_null() {
        return None;
    }
    // SAFETY: Volatile read of aligned `Copy` struct from active shared memory.
    let snap = unsafe { std::ptr::read_volatile(ptr) };
    if snap.magic != TAP_IPC_MAGIC || snap.version != TAP_IPC_VERSION {
        return None;
    }
    Some(snap)
}

fn is_owner_alive(pid: u32) -> bool {
    if pid == 0 {
        return false;
    }
    // SAFETY: Opens query-only handle to check whether owner process is still active.
    unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if handle.is_null() {
            return false;
        }
        let mut code = 0u32;
        let ok = GetExitCodeProcess(handle, &mut code);
        CloseHandle(handle);
        ok != 0 && code == STILL_ACTIVE
    }
}

fn is_explorer_process() -> bool {
    let mut buf = [0u16; 1024];
    // SAFETY: Reads current executable path into stack buffer.
    let len = unsafe { GetModuleFileNameW(null_mut(), buf.as_mut_ptr(), buf.len() as u32) };
    if len == 0 {
        return false;
    }
    let path = String::from_utf16_lossy(&buf[..len as usize]);
    path.rsplit('\\')
        .next()
        .is_some_and(|name| name.eq_ignore_ascii_case("explorer.exe"))
}

fn vtbl_of<'a>(vt_ptr: *mut c_void) -> &'a IVisualTreeService2Vtbl {
    // SAFETY: `vt_ptr` is a valid non-null `IVisualTreeService2` COM interface pointer.
    unsafe { &*(*(vt_ptr as *const *const IVisualTreeService2Vtbl)) }
}

fn vt_create_instance(
    vt_ptr: *mut c_void,
    type_name: &str,
    value: Option<&str>,
) -> Result<u64, Hresult> {
    let t = OwnedBstr::new(type_name);
    let v = value.map(OwnedBstr::new);
    let v_raw = v.as_ref().map_or(null_mut(), OwnedBstr::as_raw);
    let mut handle = 0u64;
    // SAFETY: Called exclusively on the XAML UI thread with owned BSTR args.
    let hr = unsafe { (vtbl_of(vt_ptr).create_instance)(vt_ptr, t.as_raw(), v_raw, &mut handle) };
    if hr >= 0 { Ok(handle) } else { Err(hr) }
}

fn diag_vtbl_of<'a>(diag_ptr: *mut c_void) -> &'a IXamlDiagnosticsVtbl {
    // SAFETY: `diag_ptr` is a valid non-null `IXamlDiagnostics` COM interface pointer.
    unsafe { &*(*(diag_ptr as *const *const IXamlDiagnosticsVtbl)) }
}

fn vt_get_prop(vt_ptr: *mut c_void, handle: u64, prop: u32) -> Option<u64> {
    let mut val = 0u64;
    // SAFETY: Called on XAML UI thread reading property handle into stack slot.
    let hr = unsafe { (vtbl_of(vt_ptr).get_property)(vt_ptr, handle, prop, &mut val) };
    if hr >= 0 && val != 0 { Some(val) } else { None }
}

fn diag_get_inspectable(diag_ptr: *mut c_void, handle: u64) -> Option<*mut c_void> {
    if diag_ptr.is_null() {
        return None;
    }
    let mut insp: *mut c_void = null_mut();
    // SAFETY: Calls `IXamlDiagnostics::GetIInspectableFromHandle` on XAML UI thread.
    let hr = unsafe {
        (diag_vtbl_of(diag_ptr).get_iinspectable_from_handle)(diag_ptr, handle, &mut insp)
    };
    if hr >= 0 && !insp.is_null() {
        Some(insp)
    } else {
        None
    }
}

fn diag_register_instance(diag_ptr: *mut c_void, insp: *mut c_void) -> Option<u64> {
    if diag_ptr.is_null() || insp.is_null() {
        return None;
    }
    let mut handle = 0u64;
    // SAFETY: Calls `IXamlDiagnostics::RegisterInstance` on XAML UI thread to get a live handle.
    let hr = unsafe { (diag_vtbl_of(diag_ptr).register_instance)(diag_ptr, insp, &mut handle) };
    if hr >= 0 && handle != 0 {
        Some(handle)
    } else {
        None
    }
}

fn vt_set_prop(vt_ptr: *mut c_void, handle: u64, val: u64, prop: u32) -> Hresult {
    // SAFETY: Called on XAML UI thread setting property handle on live XAML instance.
    unsafe { (vtbl_of(vt_ptr).set_property)(vt_ptr, handle, val, prop) }
}

fn vt_clear_prop(vt_ptr: *mut c_void, handle: u64, prop: u32) -> Hresult {
    // SAFETY: Called on XAML UI thread restoring default style/template value.
    unsafe { (vtbl_of(vt_ptr).clear_property)(vt_ptr, handle, prop) }
}

fn vt_get_prop_chain(vt_ptr: *mut c_void, handle: u64) -> Vec<(String, u32)> {
    let mut src_count = 0u32;
    let mut srcs: *mut c_void = null_mut();
    let mut prop_count = 0u32;
    let mut props: *mut c_void = null_mut();
    // SAFETY: Called on XAML UI thread querying property chain on live handle.
    let hr = unsafe {
        (vtbl_of(vt_ptr).get_property_values_chain)(
            vt_ptr,
            handle,
            &mut src_count,
            &mut srcs,
            &mut prop_count,
            &mut props,
        )
    };
    if hr < 0 || props.is_null() {
        log_line(&format!(
            "GetPropertyValuesChain(handle={handle}) hr=0x{:08X}",
            hr as u32
        ));
        return Vec::new();
    }
    let mut out = Vec::with_capacity(prop_count as usize);
    // SAFETY: Reads COM-allocated arrays then frees all owned BSTRs and buffers per xamlOM.h.
    unsafe {
        let slice =
            std::slice::from_raw_parts(props as *const PropertyChainValue, prop_count as usize);
        for p in slice {
            out.push((bstr_to_string(p.property_name), p.index));
            if !p.elem_type.is_null() {
                SysFreeString(p.elem_type);
            }
            if !p.declaring_type.is_null() {
                SysFreeString(p.declaring_type);
            }
            if !p.value_type.is_null() {
                SysFreeString(p.value_type);
            }
            if !p.item_type.is_null() {
                SysFreeString(p.item_type);
            }
            if !p.value.is_null() {
                SysFreeString(p.value);
            }
            if !p.property_name.is_null() {
                SysFreeString(p.property_name);
            }
        }
        CoTaskMemFree(props);
        if !srcs.is_null() {
            let src_slice =
                std::slice::from_raw_parts(srcs as *const PropertyChainSource, src_count as usize);
            for s in src_slice {
                if !s.target_type.is_null() {
                    SysFreeString(s.target_type);
                }
                if !s.name.is_null() {
                    SysFreeString(s.name);
                }
                if !s.src_info.file_name.is_null() {
                    SysFreeString(s.src_info.file_name);
                }
                if !s.src_info.hash.is_null() {
                    SysFreeString(s.src_info.hash);
                }
            }
            CoTaskMemFree(srcs);
        }
    }
    out
}

fn set_visibility(vt_ptr: *mut c_void, handle: u64, vis_prop: Option<u32>, visible: bool) {
    let Some(idx) = vis_prop else {
        return;
    };
    let val_str = if visible { "Visible" } else { "Collapsed" };
    match vt_create_instance(vt_ptr, "Windows.UI.Xaml.Visibility", Some(val_str)) {
        Ok(val) => {
            let hr = vt_set_prop(vt_ptr, handle, val, idx);
            if hr < 0 {
                log_line(&format!("SetVisibility({val_str}) hr=0x{:08X}", hr as u32));
            }
        }
        Err(hr) => {
            log_line(&format!(
                "CreateInstance(Visibility={val_str}) hr=0x{:08X}",
                hr as u32
            ));
        }
    }
}

fn set_opacity(vt_ptr: *mut c_void, handle: u64, opacity_prop: Option<u32>, opacity: &str) {
    let Some(idx) = opacity_prop else {
        return;
    };
    match vt_create_instance(vt_ptr, "Double", Some(opacity)) {
        Ok(val) => {
            let hr = vt_set_prop(vt_ptr, handle, val, idx);
            if hr < 0 {
                log_line(&format!("SetOpacity({opacity}) hr=0x{:08X}", hr as u32));
            }
        }
        Err(hr) => {
            log_line(&format!(
                "CreateInstance(Double={opacity}) hr=0x{:08X}",
                hr as u32
            ));
        }
    }
}

fn set_solid_fill(vt_ptr: *mut c_void, el: &TrackedElement, argb: &str, label: &str) {
    let Some(prop) = el.fill_prop else {
        return;
    };
    match vt_create_instance(vt_ptr, "Windows.UI.Xaml.Media.SolidColorBrush", Some(argb)) {
        Ok(brush) => {
            let hr = vt_set_prop(vt_ptr, el.handle, brush, prop);
            if hr < 0 {
                log_line(&format!("{label} SetProperty(Fill) hr=0x{:08X}", hr as u32));
            } else {
                log_line(&format!(
                    "{label} SetProperty(Fill={argb}) handle={} OK",
                    el.handle
                ));
            }
        }
        Err(hr) => {
            log_line(&format!(
                "{label} CreateInstance(SolidColorBrush={argb}) hr=0x{:08X}",
                hr as u32
            ));
        }
    }
}

fn set_acrylic_fill(vt_ptr: *mut c_void, el: &TrackedElement, desired: DesiredAppearance) {
    let Some(prop) = el.fill_prop else {
        return;
    };
    let (r, g, b, a) = desired.rgba();
    let tint_argb = format!("#FF{r:02X}{g:02X}{b:02X}");
    let fallback_argb = format!("#{a:02X}{r:02X}{g:02X}{b:02X}");
    let opacity_str = format!("{:.4}", f64::from(a) / 255.0);

    match vt_create_instance(vt_ptr, "Windows.UI.Xaml.Media.AcrylicBrush", None) {
        Ok(brush) => {
            let chain = vt_get_prop_chain(vt_ptr, brush);
            let idx_of = |name: &str| chain.iter().find(|(n, _)| n == name).map(|(_, idx)| *idx);
            let set_sub = |name: &str, ty: &str, val: &str| {
                let Some(idx) = idx_of(name) else {
                    log_line(&format!("AcrylicBrush prop '{name}' not in chain"));
                    return;
                };
                match vt_create_instance(vt_ptr, ty, Some(val)) {
                    Ok(h) => {
                        let hr = vt_set_prop(vt_ptr, brush, h, idx);
                        if hr < 0 {
                            log_line(&format!(
                                "AcrylicBrush.{name} SetProperty hr=0x{:08X}",
                                hr as u32
                            ));
                        }
                    }
                    Err(hr) => {
                        log_line(&format!(
                            "AcrylicBrush.{name} CreateInstance({ty}={val}) hr=0x{:08X}",
                            hr as u32
                        ));
                    }
                }
            };
            set_sub(
                "BackgroundSource",
                "Windows.UI.Xaml.Media.AcrylicBackgroundSource",
                "HostBackdrop",
            );
            set_sub("TintColor", "Windows.UI.Color", &tint_argb);
            set_sub("TintOpacity", "Double", &opacity_str);
            set_sub("TintLuminosityOpacity", "Double", &opacity_str);
            set_sub("FallbackColor", "Windows.UI.Color", &fallback_argb);
            set_sub("AlwaysUseFallback", "Boolean", "False");

            let hr = vt_set_prop(vt_ptr, el.handle, brush, prop);
            log_line(&format!(
                "ACRYLIC SetProperty(Fill) handle={} hr=0x{:08X}",
                el.handle, hr as u32
            ));
        }
        Err(hr) => {
            log_line(&format!(
                "ACRYLIC CreateInstance failed hr=0x{:08X}",
                hr as u32
            ));
        }
    }
}

fn apply_to_element_ui(
    diag_ptr: *mut c_void,
    vt_ptr: *mut c_void,
    el: &TrackedElement,
    desired: DesiredAppearance,
) {
    match desired.mode {
        MODE_NORMAL => {
            if let Some(prop) = el.fill_prop {
                let restored = if el.orig_fill_insp != 0 {
                    diag_register_instance(diag_ptr, el.orig_fill_insp as *mut c_void)
                        .map(|h| vt_set_prop(vt_ptr, el.handle, h, prop))
                } else {
                    None
                };
                let hr = restored.unwrap_or_else(|| vt_clear_prop(vt_ptr, el.handle, prop));
                log_line(&format!(
                    "NORMAL restore Fill handle={} hr=0x{:08X} (from_orig={})",
                    el.handle,
                    hr as u32,
                    restored.is_some()
                ));
            }
            set_opacity(vt_ptr, el.handle, el.opacity_prop, "1");
            set_visibility(vt_ptr, el.handle, el.visibility_prop, true);
        }
        MODE_OPAQUE => match el.kind {
            RectKind::Fill => {
                let argb = desired.xaml_argb(Some(0xFF));
                set_solid_fill(vt_ptr, el, &argb, "OPAQUE");
                set_opacity(vt_ptr, el.handle, el.opacity_prop, "1");
                set_visibility(vt_ptr, el.handle, el.visibility_prop, true);
            }
            RectKind::Stroke => {
                set_visibility(vt_ptr, el.handle, el.visibility_prop, desired.show_line);
                set_opacity(
                    vt_ptr,
                    el.handle,
                    el.opacity_prop,
                    if desired.show_line { "1" } else { "0" },
                );
            }
        },
        MODE_CLEAR => match el.kind {
            RectKind::Fill => {
                let argb = desired.xaml_argb(None);
                set_solid_fill(vt_ptr, el, &argb, "CLEAR");
                set_opacity(vt_ptr, el.handle, el.opacity_prop, "1");
                set_visibility(vt_ptr, el.handle, el.visibility_prop, true);
            }
            RectKind::Stroke => {
                set_visibility(vt_ptr, el.handle, el.visibility_prop, desired.show_line);
                set_opacity(
                    vt_ptr,
                    el.handle,
                    el.opacity_prop,
                    if desired.show_line { "1" } else { "0" },
                );
            }
        },
        MODE_ACRYLIC | MODE_BLUR => match el.kind {
            RectKind::Fill => {
                set_acrylic_fill(vt_ptr, el, desired);
                set_opacity(vt_ptr, el.handle, el.opacity_prop, "1");
                set_visibility(vt_ptr, el.handle, el.visibility_prop, true);
            }
            RectKind::Stroke => {
                set_visibility(vt_ptr, el.handle, el.visibility_prop, desired.show_line);
                set_opacity(
                    vt_ptr,
                    el.handle,
                    el.opacity_prop,
                    if desired.show_line { "1" } else { "0" },
                );
            }
        },
        _ => {}
    }
}

fn is_valid_taskbar_rect(
    parent_map: &HashMap<u64, u64>,
    roots: &HashSet<u64>,
    excluded: &HashSet<u64>,
    handle: u64,
) -> bool {
    let mut current = handle;
    for _ in 0..32 {
        if excluded.contains(&current) {
            return false;
        }
        if roots.contains(&current) {
            return true;
        }
        let Some(&parent) = parent_map.get(&current) else {
            return false;
        };
        if parent == 0 || parent == current {
            return false;
        }
        current = parent;
    }
    false
}

fn resolve_pending_and_apply_ui() {
    let (diag_raw, vt_raw, to_track, desired) = {
        let Ok(mut rt) = runtime().lock() else {
            return;
        };
        let mut ready = Vec::new();
        let mut keep = Vec::new();
        let pending = std::mem::take(&mut rt.pending_candidates);
        for (h, k) in pending {
            if is_valid_taskbar_rect(&rt.parent_map, &rt.taskbar_roots, &rt.excluded_roots, h) {
                ready.push((h, k));
            } else {
                keep.push((h, k));
            }
        }
        rt.pending_candidates = keep;
        (rt.xaml_diag, rt.visual_tree, ready, rt.current)
    };

    if vt_raw == 0 {
        return;
    }
    let diag_ptr = diag_raw as *mut c_void;
    let vt_ptr = vt_raw as *mut c_void;

    for (h, k) in to_track {
        track_and_apply_ui(diag_ptr, vt_ptr, h, k, desired);
    }

    let copy = {
        let Ok(rt) = runtime().lock() else {
            return;
        };
        rt.tracked.clone()
    };
    if let Some(shm) = shm_mut() {
        shm.rect_count = copy.len() as u32;
    }
    for el in &copy {
        apply_to_element_ui(diag_ptr, vt_ptr, el, desired);
        if let Some(shm) = shm_mut() {
            shm.applied_count = shm.applied_count.wrapping_add(1);
        }
    }
}

fn track_and_apply_ui(
    diag_ptr: *mut c_void,
    vt_ptr: *mut c_void,
    handle: u64,
    kind: RectKind,
    desired: DesiredAppearance,
) {
    if let Ok(rt) = runtime().lock()
        && rt.tracked.iter().any(|t| t.handle == handle)
    {
        return;
    }

    let chain = vt_get_prop_chain(vt_ptr, handle);
    let find_idx = |target: &str| {
        chain
            .iter()
            .find(|(name, _)| name == target)
            .map(|(_, idx)| *idx)
    };
    let fill_prop = find_idx("Fill");
    let opacity_prop = find_idx("Opacity");
    let visibility_prop = find_idx("Visibility");
    let orig_fill_insp = fill_prop
        .and_then(|p| vt_get_prop(vt_ptr, handle, p))
        .and_then(|h| diag_get_inspectable(diag_ptr, h))
        .map_or(0, |ptr| ptr as usize);

    let tracked = TrackedElement {
        handle,
        kind,
        fill_prop,
        opacity_prop,
        visibility_prop,
        orig_fill_insp,
    };

    log_line(&format!(
        "tracked {kind:?} handle={handle} fill_prop={fill_prop:?} opacity_prop={opacity_prop:?} vis_prop={visibility_prop:?} orig_fill_insp=0x{orig_fill_insp:X}"
    ));

    apply_to_element_ui(diag_ptr, vt_ptr, &tracked, desired);

    if let Ok(mut rt) = runtime().lock() {
        if !rt.tracked.iter().any(|t| t.handle == handle) {
            rt.tracked.push(tracked);
        }
        if let Some(shm) = shm_mut() {
            shm.rect_count = rt.tracked.len() as u32;
            shm.applied_count = shm.applied_count.wrapping_add(1);
        }
    }
}

// --- UI-thread message window (marshals all IVisualTreeService2 mutations onto XAML UI thread) ---

// SAFETY: Runs exclusively on the XAML UI thread that registered the message window.
unsafe extern "system" fn ui_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if msg == WM_APP_APPLY {
        resolve_pending_and_apply_ui();
        return 0;
    }
    // SAFETY: Standard fallback to default Win32 window procedure.
    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}

fn ensure_ui_dispatch_window() {
    if UI_WINDOW_INIT
        .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
        .is_err()
    {
        return;
    }
    let class_w = wide_null("RustlucentTB_TAP_UI");
    let hinst = PINNED_MODULE.load(Ordering::Acquire) as HINSTANCE;
    // SAFETY: Creates a message-only window owned by the XAML UI thread.
    unsafe {
        let wc = WNDCLASSW {
            style: 0,
            lpfnWndProc: Some(ui_wnd_proc),
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: hinst,
            hIcon: null_mut(),
            hCursor: null_mut(),
            hbrBackground: null_mut(),
            lpszMenuName: null(),
            lpszClassName: class_w.as_ptr(),
        };
        RegisterClassW(&wc);
        let hwnd = CreateWindowExW(
            0,
            class_w.as_ptr(),
            class_w.as_ptr(),
            0,
            0,
            0,
            0,
            0,
            HWND_MESSAGE,
            null_mut(),
            hinst,
            null(),
        );
        UI_HWND.store(hwnd as usize, Ordering::Release);
        log_line(&format!("ui_dispatch_window created hwnd={hwnd:?}"));
    }
}

fn request_apply_on_ui_thread(desired: DesiredAppearance) {
    if let Ok(mut rt) = runtime().lock() {
        rt.current = desired;
    }
    let hwnd = UI_HWND.load(Ordering::Acquire) as HWND;
    if !hwnd.is_null() {
        // SAFETY: Posts asynchronous custom message to our UI-thread message window.
        unsafe {
            PostMessageW(hwnd, WM_APP_APPLY, 0, 0);
        }
    }
}

// --- IClassFactory COM implementation ---

// SAFETY: Standard COM QueryInterface for `TapClassFactory`.
unsafe extern "system" fn factory_qi(
    this: *mut c_void,
    riid: *const GUID,
    ppv: *mut *mut c_void,
) -> Hresult {
    if riid.is_null() || ppv.is_null() {
        return E_POINTER;
    }
    // SAFETY: Pointers checked non-null.
    unsafe {
        *ppv = null_mut();
        if guid_eq(&*riid, &IID_IUNKNOWN) || guid_eq(&*riid, &IID_ICLASS_FACTORY) {
            *ppv = this;
            factory_add_ref(this);
            S_OK
        } else {
            E_NOINTERFACE
        }
    }
}

// SAFETY: Increments atomic COM reference count on `ComObject`.
unsafe extern "system" fn factory_add_ref(this: *mut c_void) -> u32 {
    // SAFETY: `this` is a valid heap-allocated `ComObject`.
    unsafe {
        (*(this as *mut ComObject))
            .refs
            .fetch_add(1, Ordering::Relaxed)
            + 1
    }
}

// SAFETY: Decrements atomic COM reference count and frees when it reaches zero.
unsafe extern "system" fn factory_release(this: *mut c_void) -> u32 {
    // SAFETY: `this` is a valid heap-allocated `ComObject`.
    unsafe {
        let prev = (*(this as *mut ComObject))
            .refs
            .fetch_sub(1, Ordering::Release);
        if prev == 1 {
            std::sync::atomic::fence(Ordering::Acquire);
            drop(Box::from_raw(this as *mut ComObject));
        }
        prev - 1
    }
}

// SAFETY: Creates a new `TapSiteObject` implementing `IObjectWithSite` + `IVisualTreeServiceCallback2`.
unsafe extern "system" fn factory_create_instance(
    _this: *mut c_void,
    outer: *mut c_void,
    riid: *const GUID,
    ppv: *mut *mut c_void,
) -> Hresult {
    if !outer.is_null() {
        return CLASS_E_NOAGGREGATION;
    }
    if riid.is_null() || ppv.is_null() {
        return E_POINTER;
    }
    let obj = Box::into_raw(Box::new(TapSiteObject {
        site_vtbl: &SITE_VTBL,
        cb_vtbl: &CB_VTBL,
        refs: AtomicU32::new(1),
    }));
    // SAFETY: Queries requested interface, then releases initial reference.
    unsafe {
        let hr = site_qi(obj as *mut c_void, riid, ppv);
        site_release(obj as *mut c_void);
        hr
    }
}

// SAFETY: No-op LockServer per COM spec (module stays pinned while active).
unsafe extern "system" fn factory_lock_server(_this: *mut c_void, _lock: i32) -> Hresult {
    S_OK
}

// --- IObjectWithSite + IVisualTreeServiceCallback2 COM implementation ---

// SAFETY: Returns `site_vtbl` for IUnknown/IObjectWithSite or `cb_vtbl` for callback interfaces.
unsafe extern "system" fn site_qi(
    this: *mut c_void,
    riid: *const GUID,
    ppv: *mut *mut c_void,
) -> Hresult {
    if riid.is_null() || ppv.is_null() {
        return E_POINTER;
    }
    // SAFETY: Pointers checked non-null; `cb_vtbl` immediately follows `site_vtbl`.
    unsafe {
        *ppv = null_mut();
        let id = &*riid;
        if guid_eq(id, &IID_IUNKNOWN) || guid_eq(id, &IID_IOBJECT_WITH_SITE) {
            *ppv = this;
            site_add_ref(this);
            S_OK
        } else if guid_eq(id, &IID_IVISUAL_TREE_SERVICE_CALLBACK)
            || guid_eq(id, &IID_IVISUAL_TREE_SERVICE_CALLBACK2)
        {
            let obj = this as *mut TapSiteObject;
            *ppv = std::ptr::addr_of_mut!((*obj).cb_vtbl) as *mut c_void;
            site_add_ref(this);
            S_OK
        } else {
            E_NOINTERFACE
        }
    }
}

// SAFETY: Increments atomic COM reference count on `TapSiteObject`.
unsafe extern "system" fn site_add_ref(this: *mut c_void) -> u32 {
    // SAFETY: `this` points to offset 0 of a valid `TapSiteObject`.
    unsafe {
        (*(this as *mut TapSiteObject))
            .refs
            .fetch_add(1, Ordering::Relaxed)
            + 1
    }
}

// SAFETY: Decrements atomic COM reference count and frees when it reaches zero.
unsafe extern "system" fn site_release(this: *mut c_void) -> u32 {
    // SAFETY: `this` points to offset 0 of a valid `TapSiteObject`.
    unsafe {
        let prev = (*(this as *mut TapSiteObject))
            .refs
            .fetch_sub(1, Ordering::Release);
        if prev == 1 {
            std::sync::atomic::fence(Ordering::Acquire);
            drop(Box::from_raw(this as *mut TapSiteObject));
        }
        prev - 1
    }
}

// SAFETY: Receives the XAML diagnostics site, queries `IVisualTreeService2`, registers callback.
unsafe extern "system" fn site_set_site(this: *mut c_void, site: *mut c_void) -> Hresult {
    log_line("SetSite called");
    if site.is_null() {
        return S_OK;
    }

    let mut diag_ptr: *mut c_void = null_mut();
    let mut vt_ptr: *mut c_void = null_mut();
    // SAFETY: Calls `IUnknown::QueryInterface` on non-null `site`.
    let hr = unsafe {
        let unk_vtbl = &*(*(site as *const *const IUnknownVtbl));
        let _ = (unk_vtbl.query_interface)(site, &IID_IXAML_DIAGNOSTICS, &mut diag_ptr);
        (unk_vtbl.query_interface)(site, &IID_IVISUAL_TREE_SERVICE2, &mut vt_ptr)
    };
    if hr < 0 || vt_ptr.is_null() {
        log_line(&format!(
            "QueryInterface(IVisualTreeService2) failed hr=0x{:08X}",
            hr as u32
        ));
        return hr;
    }

    if let Ok(mut rt) = runtime().lock() {
        rt.xaml_diag = diag_ptr as usize;
        rt.visual_tree = vt_ptr as usize;
        if let Some(snap) = read_shm_snapshot() {
            rt.current = DesiredAppearance::from_shm(&snap);
        }
    }

    // SAFETY: Secondary callback interface pointer inside `TapSiteObject`.
    let cb_ptr = unsafe {
        let obj = this as *mut TapSiteObject;
        std::ptr::addr_of_mut!((*obj).cb_vtbl) as *mut c_void
    };
    // SAFETY: Registers our `IVisualTreeServiceCallback2` to receive taskbar XAML tree nodes.
    let adv_hr = unsafe { (vtbl_of(vt_ptr).advise_visual_tree_change)(vt_ptr, cb_ptr) };
    log_line(&format!(
        "AdviseVisualTreeChange hr=0x{:08X}",
        adv_hr as u32
    ));
    adv_hr
}

// SAFETY: Returns null site pointer (unused by XAML diagnostics host).
unsafe extern "system" fn site_get_site(
    _this: *mut c_void,
    _riid: *const GUID,
    ppv: *mut *mut c_void,
) -> Hresult {
    if ppv.is_null() {
        return E_POINTER;
    }
    // SAFETY: Checked non-null.
    unsafe {
        *ppv = null_mut();
    }
    E_NOINTERFACE
}

// SAFETY: Adjusts `cb_vtbl` pointer back to `TapSiteObject` base address.
unsafe fn cb_to_base(cb_this: *mut c_void) -> *mut c_void {
    // SAFETY: `cb_vtbl` is immediately after `site_vtbl` in `#[repr(C)] TapSiteObject`.
    unsafe { cb_this.byte_sub(std::mem::size_of::<*const IObjectWithSiteVtbl>()) }
}

// SAFETY: Delegates callback QI to base object QI.
unsafe extern "system" fn cb_qi(
    this: *mut c_void,
    riid: *const GUID,
    ppv: *mut *mut c_void,
) -> Hresult {
    // SAFETY: `this` points to `cb_vtbl` inside `TapSiteObject`.
    unsafe { site_qi(cb_to_base(this), riid, ppv) }
}

// SAFETY: Delegates callback AddRef to base object AddRef.
unsafe extern "system" fn cb_add_ref(this: *mut c_void) -> u32 {
    // SAFETY: `this` points to `cb_vtbl` inside `TapSiteObject`.
    unsafe { site_add_ref(cb_to_base(this)) }
}

// SAFETY: Delegates callback Release to base object Release.
unsafe extern "system" fn cb_release(this: *mut c_void) -> u32 {
    // SAFETY: `this` points to `cb_vtbl` inside `TapSiteObject`.
    unsafe { site_release(cb_to_base(this)) }
}

// SAFETY: Callback invoked by `Windows.UI.Xaml.dll` on the XAML UI thread.
unsafe extern "system" fn cb_on_visual_tree_change(
    _this: *mut c_void,
    relation: *const ParentChildRelation,
    element: *const VisualElement,
    mutation_type: i32,
) -> Hresult {
    ensure_ui_dispatch_window();

    if relation.is_null() || element.is_null() {
        return S_OK;
    }
    // SAFETY: Non-null pointers passed by XAML Diagnostics for the callback duration.
    let (parent, handle, elem_type, elem_name) = unsafe {
        let rel = &*relation;
        let el = &*element;
        (
            rel.parent,
            el.handle,
            bstr_to_string(el.elem_type),
            bstr_to_string(el.name),
        )
    };

    if mutation_type == MUTATION_REMOVE {
        if let Ok(mut rt) = runtime().lock() {
            rt.parent_map.remove(&handle);
            rt.taskbar_roots.remove(&handle);
            rt.excluded_roots.remove(&handle);
            rt.pending_candidates.retain(|(h, _)| *h != handle);
            rt.tracked.retain(|t| t.handle != handle);
            if let Some(shm) = shm_mut() {
                shm.rect_count = rt.tracked.len() as u32;
            }
        }
        return S_OK;
    }

    let action = {
        let Ok(mut rt) = runtime().lock() else {
            return S_OK;
        };
        rt.parent_map.insert(handle, parent);

        if elem_name == "HoverFlyoutBackgroundControl" {
            rt.excluded_roots.insert(handle);
            log_line(&format!(
                "excluded root handle={handle} type='{elem_type}' name='{elem_name}'"
            ));
        } else if elem_type == "Taskbar.TaskbarFrame"
            || elem_type == "Taskbar.TaskbarBackground"
            || elem_name == "TaskbarFrame"
        {
            rt.taskbar_roots.insert(handle);
            log_line(&format!(
                "root handle={handle} type='{elem_type}' name='{elem_name}' parent={parent}"
            ));
        }

        let interesting = elem_name == "BackgroundFill" || elem_name == "BackgroundStroke";
        if interesting && (elem_type.contains("Rectangle") || elem_type.contains("Shape")) {
            let kind = if elem_name == "BackgroundStroke" {
                RectKind::Stroke
            } else {
                RectKind::Fill
            };
            let valid = is_valid_taskbar_rect(
                &rt.parent_map,
                &rt.taskbar_roots,
                &rt.excluded_roots,
                handle,
            );
            if rt.logged_candidates < 40 {
                rt.logged_candidates += 1;
                log_line(&format!(
                    "cand handle={handle} type='{elem_type}' name='{elem_name}' parent={parent} in_tb={valid}"
                ));
            }
            if valid {
                Some((handle, kind, rt.xaml_diag, rt.visual_tree, rt.current))
            } else {
                if !rt.pending_candidates.iter().any(|(h, _)| *h == handle) {
                    rt.pending_candidates.push((handle, kind));
                }
                None
            }
        } else {
            None
        }
    };

    if let Some((h, kind, diag_raw, vt_raw, desired)) = action
        && vt_raw != 0
    {
        track_and_apply_ui(
            diag_raw as *mut c_void,
            vt_raw as *mut c_void,
            h,
            kind,
            desired,
        );
    }
    S_OK
}

// SAFETY: Unused element-state callback required by `IVisualTreeServiceCallback2`.
unsafe extern "system" fn cb_on_element_state_changed(
    _this: *mut c_void,
    _element: u64,
    _state: i32,
    _context: *const u16,
) -> Hresult {
    S_OK
}

// --- DLL exports ---

/// Exported COM entry point invoked by `InitializeXamlDiagnosticsEx`.
///
/// # Safety
/// Caller must pass valid pointers matching the Windows `DllGetClassObject` contract.
#[unsafe(no_mangle)]
// SAFETY: Standard COM DLL export called with valid CLSID/IID/out pointers.
pub unsafe extern "system" fn DllGetClassObject(
    rclsid: *const GUID,
    riid: *const GUID,
    ppv: *mut *mut c_void,
) -> Hresult {
    if rclsid.is_null() || riid.is_null() || ppv.is_null() {
        return E_POINTER;
    }
    // SAFETY: Pointers validated non-null.
    unsafe {
        *ppv = null_mut();
        if !guid_eq(&*rclsid, &CLSID_TASKBAR_TAP) {
            return CLASS_E_CLASSNOTAVAILABLE;
        }
        let factory = Box::into_raw(Box::new(ComObject {
            vtbl: &FACTORY_VTBL,
            refs: AtomicU32::new(1),
        }));
        let hr = factory_qi(factory as *mut c_void, riid, ppv);
        factory_release(factory as *mut c_void);
        hr
    }
}

/// Exported `WH_CALLWNDPROC` hook callback whose sole role is loading this DLL into `explorer.exe`.
///
/// # Safety
/// Called by the Windows hook subsystem per the `CallWndProc` contract.
#[unsafe(no_mangle)]
// SAFETY: Standard Win32 hook callback forwarding unchanged parameters to `CallNextHookEx`.
pub unsafe extern "system" fn TapHookProc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    // SAFETY: Forwarding unchanged hook parameters per MSDN.
    unsafe { CallNextHookEx(null_mut(), code, wparam, lparam) }
}

fn initialize_xaml_diagnostics(dll_path: &str) -> Hresult {
    let xaml_dll = wide_null("Windows.UI.Xaml.dll");
    let mut proc_ptr = None;
    for _ in 0..20 {
        // SAFETY: Looks up `InitializeXamlDiagnosticsEx` inside `Windows.UI.Xaml.dll`.
        let found = unsafe {
            let h = GetModuleHandleW(xaml_dll.as_ptr());
            if h.is_null() {
                None
            } else {
                GetProcAddress(h, c"InitializeXamlDiagnosticsEx".as_ptr().cast())
            }
        };
        if let Some(p) = found {
            proc_ptr = Some(p);
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(250));
    }

    let Some(proc) = proc_ptr else {
        log_line("InitializeXamlDiagnosticsEx not found in Windows.UI.Xaml.dll");
        return -1;
    };

    let init_fn: InitXamlDiagExFn = unsafe {
        // SAFETY: `proc` is the non-null address of `InitializeXamlDiagnosticsEx`.
        std::mem::transmute::<unsafe extern "system" fn() -> isize, InitXamlDiagExFn>(proc)
    };
    let dll_path_w = wide_null(dll_path);
    let empty_w = wide_null("");

    let mut last_hr = -1;
    for idx in 1..=100 {
        let ep = wide_null(&format!("VisualDiagConnection{idx}"));
        // SAFETY: All NUL-terminated UTF-16 buffers stay live for the call duration.
        let hr = unsafe {
            init_fn(
                ep.as_ptr(),
                GetCurrentProcessId(),
                empty_w.as_ptr(),
                dll_path_w.as_ptr(),
                CLSID_TASKBAR_TAP,
                empty_w.as_ptr(),
            )
        };
        log_line(&format!(
            "InitializeXamlDiagnosticsEx(VisualDiagConnection{idx}) -> 0x{:08X}",
            hr as u32
        ));
        last_hr = hr;
        if hr >= 0 {
            return hr;
        }
    }
    last_hr
}

// SAFETY: Background worker thread spawned via `CreateThread` after `DllMain` returns.
unsafe extern "system" fn worker_thread(_param: *mut c_void) -> u32 {
    log_line("worker_thread started");
    // SAFETY: Initialize COM MTA on dedicated worker thread.
    let _ = unsafe { CoInitializeEx(null(), COINIT_MULTITHREADED as u32) };

    let shm_name_w = wide_null(SHM_NAME);
    let evt_update_w = wide_null(EVT_UPDATE_NAME);
    let evt_ready_w = wide_null(EVT_READY_NAME);
    let evt_stop_w = wide_null(EVT_STOP_NAME);

    // SAFETY: Opens named IPC objects created by `rustlucent-tb.exe` before hook injection.
    let (h_map, view, h_update, h_ready, h_stop) = unsafe {
        let h_map = OpenFileMappingW(FILE_MAP_ALL_ACCESS, 0, shm_name_w.as_ptr());
        if h_map.is_null() {
            log_line("OpenFileMappingW failed");
            CoUninitialize();
            return 1;
        }
        let view = MapViewOfFile(
            h_map,
            FILE_MAP_ALL_ACCESS,
            0,
            0,
            std::mem::size_of::<TapSharedState>(),
        );
        if view.Value.is_null() {
            log_line("MapViewOfFile failed");
            CloseHandle(h_map);
            CoUninitialize();
            return 1;
        }
        let h_update = OpenEventW(EVENT_ALL_ACCESS, 0, evt_update_w.as_ptr());
        let h_ready = OpenEventW(EVENT_ALL_ACCESS, 0, evt_ready_w.as_ptr());
        let h_stop = OpenEventW(EVENT_ALL_ACCESS, 0, evt_stop_w.as_ptr());
        (h_map, view, h_update, h_ready, h_stop)
    };

    SHM_PTR.store(view.Value as usize, Ordering::Release);

    if let Some(shm) = shm_mut() {
        // SAFETY: Current process ID of explorer.exe.
        shm.explorer_pid = unsafe { GetCurrentProcessId() };
    }

    let pinned = PINNED_MODULE.load(Ordering::Acquire) as HMODULE;
    let mut path_buf = [0u16; 1024];
    // SAFETY: Reads our own DLL's absolute path.
    let path_len =
        unsafe { GetModuleFileNameW(pinned, path_buf.as_mut_ptr(), path_buf.len() as u32) };
    let dll_path = String::from_utf16_lossy(&path_buf[..path_len as usize]);
    log_line(&format!("dll_path='{dll_path}'"));

    let hr = initialize_xaml_diagnostics(&dll_path);
    if let Some(shm) = shm_mut() {
        shm.last_hr = hr;
        shm.status = if hr >= 0 {
            STATUS_READY
        } else {
            STATUS_DIAG_FAILED
        };
    }

    if !h_ready.is_null() {
        // SAFETY: Signals the injector that TAP initialization finished.
        unsafe {
            SetEvent(h_ready);
        }
    }

    if hr >= 0 {
        let mut last_seq = 0u32;
        let mut active = true;
        let mut waits: Vec<HANDLE> = Vec::with_capacity(2);
        if !h_update.is_null() {
            waits.push(h_update);
        }
        if !h_stop.is_null() {
            waits.push(h_stop);
        }

        loop {
            // SAFETY: Waits on auto-reset events with 500ms owner-liveness poll.
            let wait_res =
                unsafe { WaitForMultipleObjects(waits.len() as u32, waits.as_ptr(), 0, 500) };
            let stop_signaled =
                !h_stop.is_null() && waits.len() == 2 && wait_res == WAIT_OBJECT_0 + 1;

            let snap = read_shm_snapshot();
            let owner_dead = snap
                .map(|s| s.owner_pid != 0 && !is_owner_alive(s.owner_pid))
                .unwrap_or(false);

            if stop_signaled || owner_dead {
                if active {
                    log_line(if stop_signaled {
                        "stop signaled -> restoring taskbar"
                    } else {
                        "owner exited -> restoring taskbar"
                    });
                    request_apply_on_ui_thread(DesiredAppearance {
                        mode: MODE_NORMAL,
                        color_abgr: 0,
                        show_line: true,
                    });
                    if let Some(shm) = shm_mut() {
                        shm.status = STATUS_STOPPED;
                        shm.owner_pid = 0;
                    }
                    active = false;
                }
                continue;
            }

            if let Some(s) = snap
                && s.owner_pid != 0
                && (s.seq != last_seq || !active)
            {
                active = true;
                last_seq = s.seq;
                if let Some(shm) = shm_mut() {
                    shm.status = STATUS_READY;
                }
                request_apply_on_ui_thread(DesiredAppearance::from_shm(&s));
            }
        }
    }

    SHM_PTR.store(0, Ordering::Release);
    // SAFETY: Unmaps and closes all handles opened by this thread.
    unsafe {
        if !h_update.is_null() {
            CloseHandle(h_update);
        }
        if !h_ready.is_null() {
            CloseHandle(h_ready);
        }
        if !h_stop.is_null() {
            CloseHandle(h_stop);
        }
        UnmapViewOfFile(view);
        CloseHandle(h_map);
        CoUninitialize();
    }
    0
}

/// DLL entry point invoked by the Windows loader.
///
/// # Safety
/// Must only be invoked by the Windows loader with a valid module handle.
#[unsafe(no_mangle)]
// SAFETY: Minimal DllMain: checks exe name, pins DLL, spawns worker thread via CreateThread.
pub unsafe extern "system" fn DllMain(
    hinst: HINSTANCE,
    reason: u32,
    _reserved: *mut c_void,
) -> i32 {
    if reason == DLL_PROCESS_ATTACH {
        // SAFETY: Disables per-thread attach/detach notifications.
        unsafe {
            DisableThreadLibraryCalls(hinst);
        }
        if !is_explorer_process() {
            return 1;
        }
        if INITIALIZED
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .is_err()
        {
            return 1;
        }
        let mut pinned: HMODULE = null_mut();
        // SAFETY: Pins this DLL inside explorer.exe so UnhookWindowsHookEx won't unload active COM callbacks.
        unsafe {
            GetModuleHandleExW(
                GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_PIN,
                DllMain as *const () as *const u16,
                &mut pinned,
            );
        }
        PINNED_MODULE.store(pinned as usize, Ordering::Release);
        // SAFETY: Spawns background initialization thread without holding loader lock inside init code.
        let thread = unsafe { CreateThread(null(), 0, Some(worker_thread), null(), 0, null_mut()) };
        if !thread.is_null() {
            // SAFETY: Thread runs independently; close handle so it does not leak.
            unsafe {
                CloseHandle(thread);
            }
        }
    }
    1
}
