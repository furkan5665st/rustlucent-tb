pub const TAP_IPC_MAGIC: u32 = 0x5454_4252; // "TTBR"
pub const TAP_IPC_VERSION: u32 = 1;

pub const SHM_NAME: &str = "Local\\RustlucentTB_TAP_State_v1";
pub const EVT_UPDATE_NAME: &str = "Local\\RustlucentTB_TAP_Update_v1";
pub const EVT_READY_NAME: &str = "Local\\RustlucentTB_TAP_Ready_v1";
pub const EVT_STOP_NAME: &str = "Local\\RustlucentTB_TAP_Stop_v1";

pub const MODE_NORMAL: u32 = 0;
pub const MODE_OPAQUE: u32 = 1;
pub const MODE_CLEAR: u32 = 2;
pub const MODE_BLUR: u32 = 3;
pub const MODE_ACRYLIC: u32 = 4;

pub const STATUS_INIT: u32 = 0;
pub const STATUS_READY: u32 = 1;
pub const STATUS_DIAG_FAILED: u32 = 2;
pub const STATUS_STOPPED: u32 = 3;

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct TapSharedState {
    pub magic: u32,
    pub version: u32,
    pub seq: u32,
    pub mode: u32,
    pub color_abgr: u32,
    pub show_line: u32,
    pub show_peek: u32,
    pub blur_radius: f32,
    pub owner_pid: u32,
    pub explorer_pid: u32,
    pub applied_count: u32,
    pub status: u32,
    pub last_hr: i32,
    pub rect_count: u32,
}

impl Default for TapSharedState {
    fn default() -> Self {
        Self {
            magic: TAP_IPC_MAGIC,
            version: TAP_IPC_VERSION,
            seq: 0,
            mode: MODE_NORMAL,
            color_abgr: 0,
            show_line: 1,
            show_peek: 1,
            blur_radius: 9.0,
            owner_pid: 0,
            explorer_pid: 0,
            applied_count: 0,
            status: STATUS_INIT,
            last_hr: 0,
            rect_count: 0,
        }
    }
}
