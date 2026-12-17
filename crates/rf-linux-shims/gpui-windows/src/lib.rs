//! Linux stand-ins for the parts of `gpui_windows` (gpui-pre-windows) rf-app uses.
#![cfg(target_os = "linux")]
#![allow(dead_code, unused_variables)]

use std::sync::atomic::AtomicBool;

/// Keep the window active while a popup menu is open (no-ops on Linux: GPUI handles activation).
pub static KEEP_ACTIVE_LOOK: AtomicBool = AtomicBool::new(false);
/// Smooth scrolling preference.
pub static SMOOTH_SCROLL: AtomicBool = AtomicBool::new(false);

pub fn set_frame_dark(_dark: Option<bool>) {}

pub mod dnd_hint {
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU32, Ordering};

    pub const NONE: u32 = 0;
    pub const COPY: u32 = 1;
    pub const MOVE: u32 = 2;
    pub const LINK: u32 = 4;

    static ALLOWED: AtomicU32 = AtomicU32::new(COPY | MOVE | LINK);

    pub fn set(effect: u32) {
        ALLOWED.store(if effect == 0 { COPY | MOVE | LINK } else { effect }, Ordering::Relaxed);
    }
    pub fn allowed() -> u32 {
        ALLOWED.load(Ordering::Relaxed)
    }
    pub fn right_button() -> bool {
        false
    }
    pub fn set_virtual_reader(_f: fn(*mut std::ffi::c_void, bool) -> Option<Vec<PathBuf>>) {}
    pub fn set_drop_keeper(_f: fn(Vec<PathBuf>) -> Vec<PathBuf>) {}
}

pub mod hybrid {
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum RendererMode {
        Auto,
        Gpu,
        Cpu,
    }

    #[derive(Debug, Clone, Copy, Default)]
    pub struct Snapshot {
        pub gpu_percent: Option<f32>,
        pub cpu_percent: Option<f32>,
        pub last_frame_ms: f32,
    }

    pub fn switch_count() -> u64 {
        0
    }
    pub fn mode() -> RendererMode {
        RendererMode::Auto
    }
    pub fn set_mode(_mode: RendererMode) {}
    pub fn set_fast_start(_on: bool) {}
    pub fn gpu_device_ms() -> Option<u32> {
        None
    }
    pub fn current_backend_label() -> &'static str {
        "GPU"
    }
    pub fn load_snapshot() -> Snapshot {
        Snapshot::default()
    }
}
