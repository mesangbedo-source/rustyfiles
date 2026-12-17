//! Linux stubs for the Windows dock API (`rf_win::dock`).

pub use layout::{Islands, Rect, Widths};
pub use model::{ClickAction, DockApp, DockItem, HiddenPlaces, IconSource, Launch, PinnedApp, Place};
pub use system::{DockSystem, MonitorInfo, SystemEvent, primary_monitor};

/// The window in front, as the X server names it (`_NET_ACTIVE_WINDOW`), 0 when there is none
/// or no X11 session answers (Wayland: the helpers below keep their stub answers).
pub fn foreground_root() -> isize {
    x11::active_window() as isize
}

/// Live X11 reads for the pop-up watch (`fluent_menu::watch_orphaned`): the pointer, its buttons
/// and the window in front. GPUI's `PopUp` windows are `override_redirect`, so the window manager
/// never focuses them and `observe_window_activation` never fires — the watch polls the server
/// instead. Only an X11 session answers: GPUI picks Wayland first when `WAYLAND_DISPLAY` is set,
/// so the same check keeps these helpers stubbed there (Wayland pop-ups are managed toplevels
/// that do get focus events).
mod x11 {
    use std::sync::{Mutex, OnceLock};
    use x11rb::connection::Connection;
    use x11rb::protocol::xproto::{AtomEnum, ConnectionExt as _};
    use x11rb::rust_connection::RustConnection;

    /// The pointer buttons `panel::any_button_down` counts — X11's KeyButMask BUTTON1-3 (bits
    /// 8-10 of the pointer mask: the same three the Windows check reads, left/middle/right; not
    /// the wheel buttons 4-5 at bits 11-12).
    pub const MAIN_BUTTONS: u16 = 0x0700;

    struct Session {
        conn: RustConnection,
        root: u32,
        active_atom: u32,
        pid_atom: u32,
    }

    fn slot() -> Option<&'static Mutex<Option<Session>>> {
        static SLOT: OnceLock<Mutex<Option<Session>>> = OnceLock::new();
        let set = |v: Option<std::ffi::OsString>| v.is_some_and(|v| !v.is_empty());
        if set(std::env::var_os("WAYLAND_DISPLAY")) || !set(std::env::var_os("DISPLAY")) {
            return None;
        }
        Some(SLOT.get_or_init(|| Mutex::new(open())))
    }

    fn open() -> Option<Session> {
        let (conn, screen) = RustConnection::connect(None).ok()?;
        let root = conn.setup().roots.get(screen)?.root;
        let atom = |name: &[u8]| conn.intern_atom(false, name).ok()?.reply().ok().map(|r| r.atom);
        let active_atom = atom(b"_NET_ACTIVE_WINDOW")?;
        let pid_atom = atom(b"_NET_WM_PID")?;
        Some(Session { conn, root, active_atom, pid_atom })
    }

    fn with<R>(read: impl FnOnce(&Session) -> Option<R>) -> Option<R> {
        let session = slot()?.lock().ok()?;
        session.as_ref().and_then(read)
    }

    /// One 32-bit property value (`_NET_ACTIVE_WINDOW`, `_NET_WM_PID`), 0 bytes means none.
    fn cardial(session: &Session, window: u32, property: u32, kind: AtomEnum) -> Option<u32> {
        let r = session.conn.get_property(false, window, property, kind, 0, 1).ok()?.reply().ok()?;
        if r.format != 32 {
            return None;
        }
        Some(u32::from_ne_bytes(r.value.get(..4)?.try_into().ok()?))
    }

    /// The pointer in root coordinates (device px) and its buttons' state mask.
    pub fn pointer() -> Option<(i32, i32, u16)> {
        with(|s| {
            let qp = s.conn.query_pointer(s.root).ok()?.reply().ok()?;
            Some((i32::from(qp.root_x), i32::from(qp.root_y), u16::from(qp.mask)))
        })
    }

    /// The `_NET_ACTIVE_WINDOW` toplevel's XID.
    pub fn active_window() -> u32 {
        with(|s| cardial(s, s.root, s.active_atom, AtomEnum::WINDOW)).unwrap_or(0)
    }

    /// The `_NET_WM_PID` a window carries, when it does.
    pub fn window_pid(window: u32) -> Option<u32> {
        with(|s| cardial(s, window, s.pid_atom, AtomEnum::CARDINAL))
    }
}

pub mod spring {
    use std::f32::consts::TAU;

    pub const MAX_BOUNCE: f32 = 0.6;

    #[derive(Clone, Copy, Debug, PartialEq)]
    pub struct Spring {
        omega: f32,
        zeta: f32,
    }

    impl Spring {
        pub fn new(duration_ms: f32, bounce: f32) -> Spring {
            let d = if duration_ms.is_finite() { duration_ms.max(1.0) } else { 1.0 };
            let b = if bounce.is_finite() { bounce.clamp(0.0, MAX_BOUNCE) } else { 0.0 };
            Spring { omega: TAU / d, zeta: 1.0 - b }
        }

        pub fn smooth(duration_ms: f32) -> Spring {
            Spring::new(duration_ms, 0.0)
        }

        pub fn at(&self, e0: f32, v0: f32, t_ms: f32) -> (f32, f32) {
            let t = if t_ms.is_finite() { t_ms.max(0.0) } else { 0.0 };
            let (w, z) = (self.omega, self.zeta);
            if z >= 1.0 {
                let c = v0 + w * e0;
                let decay = (-w * t).exp();
                return ((e0 + c * t) * decay, (v0 - w * c * t) * decay);
            }
            let wd = w * (1.0 - z * z).sqrt();
            let decay = (-z * w * t).exp();
            let (s, c) = (wd * t).sin_cos();
            let b = (v0 + z * w * e0) / wd;
            (decay * (e0 * c + b * s), decay * (v0 * c - (w * w * e0 + z * w * v0) / wd * s))
        }

        pub fn settle_ms(&self, e0: f32, v0: f32, eps: f32) -> f32 {
            let eps = eps.abs().max(1e-6);
            let (w, z) = (self.omega, self.zeta);
            if z >= 1.0 {
                let c = (v0 + w * e0).abs();
                let a = e0.abs();
                if a < eps && c * (1.0 / w) * (-1.0f32).exp() < eps {
                    return 0.0;
                }
                let step = 0.2 / w;
                let mut t = 0.0f32;
                for _ in 0..400 {
                    t += step;
                    if t * w >= 1.0 && (a + c * t) * (-w * t).exp() < eps {
                        break;
                    }
                }
                return t;
            }
            let wd = w * (1.0 - z * z).sqrt();
            let amp = (e0 * e0 + ((v0 + z * w * e0) / wd).powi(2)).sqrt();
            if amp <= eps { 0.0 } else { (amp / eps).ln() / (z * w) }
        }
    }

    pub const CURVE_REACH: f32 = 7.854;

    pub fn curve_with(x: f32, bounce: f32) -> f32 {
        if !x.is_finite() || x <= 0.0 {
            return 0.0;
        }
        if x >= 1.0 {
            return 1.0;
        }
        let s = Spring::new(1.0, bounce);
        let reach = CURVE_REACH / s.omega;
        let at = |x: f32| 1.0 + s.at(-1.0, 0.0, reach * x).0;
        at(x) / at(1.0)
    }

    pub fn curve(x: f32) -> f32 {
        curve_with(x, 0.0)
    }
}

pub mod layout {
    #[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
    #[serde(rename_all = "lowercase")]
    pub enum DockEdge {
        #[default]
        Bottom,
        Right,
    }

    #[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
    pub struct Rect {
        pub left: i32,
        pub top: i32,
        pub right: i32,
        pub bottom: i32,
    }

    impl Rect {
        pub const fn new(left: i32, top: i32, right: i32, bottom: i32) -> Rect {
            Rect { left, top, right, bottom }
        }

        pub const fn from_xywh(x: i32, y: i32, w: i32, h: i32) -> Rect {
            Rect { left: x, top: y, right: x + w, bottom: y + h }
        }

        pub const fn width(&self) -> i32 {
            self.right - self.left
        }

        pub const fn height(&self) -> i32 {
            self.bottom - self.top
        }

        pub const fn covers(&self, other: &Rect) -> bool {
            self.left <= other.left && self.top <= other.top && self.right >= other.right && self.bottom >= other.bottom
        }

        pub const fn contains(&self, x: i32, y: i32) -> bool {
            x >= self.left && x < self.right && y >= self.top && y < self.bottom
        }
    }

    pub fn edge_axes(rect: Rect, edge: DockEdge) -> Rect {
        match edge {
            DockEdge::Bottom => rect,
            DockEdge::Right => Rect::new(rect.top, rect.left, rect.bottom, rect.right),
        }
    }

    pub const MARGIN_BOTTOM: f32 = 4.0;
    pub const MARGIN_SIDE: f32 = 12.0;
    pub const MIN_GAP: f32 = 8.0;
    pub const MIDDLE_HEIGHT: f32 = 72.0;
    pub const SIDE_HEIGHT: f32 = 48.0;
    pub const DEFAULT_RADIUS: f32 = 24.0;

    static RADIUS_BITS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0x41C0_0000);

    pub fn radius() -> f32 {
        f32::from_bits(RADIUS_BITS.load(std::sync::atomic::Ordering::Relaxed))
    }

    pub fn set_radius(r: f32) {
        RADIUS_BITS.store(r.clamp(0.0, 32.0).to_bits(), std::sync::atomic::Ordering::Relaxed);
    }

    pub const ICON_REST: f32 = 44.0;
    pub const DOCK_PADDING: f32 = 12.0;
    pub const ICON_GAP: f32 = 10.0;
    pub const SEPARATOR_WIDTH: f32 = 1.0;
    pub const RESERVED_HEIGHT: f32 = MIDDLE_HEIGHT + 2.0 * MARGIN_BOTTOM;
    pub const EDGE_MARGIN: f32 = 4.0;
    pub const HEADROOM: f32 = 12.0;
    pub const WINDOW_HEADROOM: f32 = 34.0;
    pub const SHADOW_MARGIN: f32 = 28.0;
    pub const MIDDLE_RESERVE: f32 = 40.0;
    pub const LEFT_CENTRE_SPACE: f32 = MIN_GAP + MIDDLE_RESERVE;

    pub fn window_headroom(shadow: bool) -> f32 {
        if shadow { SHADOW_MARGIN.max(WINDOW_HEADROOM) } else { WINDOW_HEADROOM }
    }

    pub fn shadow_on() -> bool {
        false
    }

    pub fn px(logical: f32, scale: f32) -> i32 {
        (logical * scale).round() as i32
    }

    #[derive(Clone, Copy, Debug, PartialEq)]
    pub struct Widths {
        pub left: f32,
        pub middle: f32,
        pub right: f32,
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub struct Islands {
        pub left: Rect,
        pub middle: Rect,
        pub right: Rect,
    }

    pub fn islands(work: Rect, scale: f32, widths: Widths) -> Islands {
        islands_with(work, scale, widths, SIDE_HEIGHT)
    }

    pub fn side_height(tall: bool) -> f32 {
        if tall { MIDDLE_HEIGHT } else { SIDE_HEIGHT }
    }

    pub fn islands_with(work: Rect, scale: f32, widths: Widths, side_height: f32) -> Islands {
        let bottom = work.bottom - px(MARGIN_BOTTOM, scale);
        let (lw, mw, rw) = (px(widths.left, scale).max(0), px(widths.middle, scale).max(0), px(widths.right, scale).max(0));
        let (sh, mh) = (px(side_height, scale), px(MIDDLE_HEIGHT, scale));
        let side = px(MARGIN_SIDE, scale);
        let gap = px(MIN_GAP, scale);
        let left = Rect::from_xywh(work.left + side, bottom - sh, lw, sh);
        let right = Rect::from_xywh(work.right - side - rw, bottom - sh, rw, sh);
        let room_l = left.right + gap;
        let room_r = right.left - gap;
        let room = (room_r - room_l).max(0);
        let w = mw.min(room);
        let centred = work.left + (work.width() - w) / 2;
        let x = centred.clamp(room_l, (room_r - w).max(room_l));
        let middle = Rect::from_xywh(x, bottom - mh, w, mh);
        Islands { left, middle, right }
    }

    pub fn islands_sized(work: Rect, scale: f32, side_scale: f32, widths: Widths, side_tall: bool) -> Islands {
        islands_sized_on_edge(work, scale, side_scale, widths, side_tall, DockEdge::Bottom, false, None)
    }

    pub fn islands_on_edge(work: Rect, scale: f32, widths: Widths, side_height: f32, edge: DockEdge) -> Islands {
        let l = islands_with(edge_axes(work, edge), scale, widths, side_height);
        Islands { left: edge_axes(l.left, edge), middle: edge_axes(l.middle, edge), right: edge_axes(l.right, edge) }
    }

    pub fn islands_sized_on_edge(work: Rect, scale: f32, side_scale: f32, widths: Widths, side_tall: bool, edge: DockEdge, _apps_left: bool, _left_centred: Option<f32>) -> Islands {
        let bottom = edge_axes(work, edge).bottom - px(MARGIN_BOTTOM, scale);
        let (lw, mw, rw) = (px(widths.left, side_scale).max(0), px(widths.middle, scale).max(0), px(widths.right, side_scale).max(0));
        let mh = px(MIDDLE_HEIGHT, scale);
        let side_base = if edge == DockEdge::Right && side_tall { MIDDLE_HEIGHT } else { SIDE_HEIGHT };
        let own_sh = px(side_base, side_scale);
        let sh = if side_tall && edge != DockEdge::Right { own_sh.max(mh) } else { own_sh };
        let side = px(MARGIN_SIDE, scale);
        let gap = px(MIN_GAP, scale);
        let wwork = edge_axes(work, edge);
        let left = Rect::from_xywh(wwork.left + side, bottom - sh, lw, sh);
        let right = Rect::from_xywh(wwork.right - side - rw, bottom - sh, rw, sh);
        let room_l = left.right + gap;
        let room_r = right.left - gap;
        let room = (room_r - room_l).max(0);
        let w = mw.min(room);
        let centred = wwork.left + (wwork.width() - w) / 2;
        let x = centred.clamp(room_l, (room_r - w).max(room_l));
        let middle = Rect::from_xywh(x, bottom - mh, w, mh);
        Islands { left: edge_axes(left, edge), middle: edge_axes(middle, edge), right: edge_axes(right, edge) }
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub struct Placement {
        pub window: Rect,
        pub glass: Rect,
    }

    impl Placement {
        pub fn margins(&self) -> [i32; 4] {
            [self.glass.left - self.window.left, self.glass.top - self.window.top, self.window.right - self.glass.right, self.window.bottom - self.glass.bottom]
        }

        pub fn glass_in_window(&self) -> [f32; 4] {
            let [l, t, ..] = self.margins();
            [l as f32, t as f32, self.glass.width() as f32, self.glass.height() as f32]
        }
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub struct Placements {
        pub left: Placement,
        pub middle: Placement,
        pub right: Placement,
    }

    fn inflate_within(glass: Rect, left: i32, right: i32, top: i32, bottom: i32, monitor: Rect) -> Rect {
        Rect {
            left: (glass.left - left).max(monitor.left.min(glass.left)),
            top: (glass.top - top).max(monitor.top.min(glass.top)),
            right: (glass.right + right).min(monitor.right.max(glass.right)),
            bottom: (glass.bottom + bottom).min(monitor.bottom.max(glass.bottom)),
        }
    }

    pub fn placements(islands: &Islands, monitor: Rect, scale: f32, shadow: bool) -> Placements {
        let edge = px(if shadow { SHADOW_MARGIN } else { EDGE_MARGIN }, scale);
        let (head, reserve) = (px(window_headroom(shadow), scale), px(MIDDLE_RESERVE, scale));
        let make = |glass: Rect, side: i32, top: i32| Placement { window: inflate_within(glass, side, side, top, edge, monitor), glass };
        Placements { left: make(islands.left, edge, edge), middle: make(islands.middle, edge + reserve, head), right: make(islands.right, edge, edge) }
    }

    pub fn placements_on_edge(islands: &Islands, monitor: Rect, scale: f32, shadow: bool, edge: DockEdge) -> Placements {
        let logical = Islands {
            left: edge_axes(islands.left, edge),
            middle: edge_axes(islands.middle, edge),
            right: edge_axes(islands.right, edge),
        };
        let p = placements(&logical, edge_axes(monitor, edge), scale, shadow);
        let physical = |p: Placement| Placement { window: edge_axes(p.window, edge), glass: edge_axes(p.glass, edge) };
        Placements { left: physical(p.left), middle: physical(p.middle), right: physical(p.right) }
    }

    pub fn growth_room(islands: &Islands, scale: f32) -> i32 {
        let reserve = px(MIDDLE_RESERVE, scale);
        let gap = px(MIN_GAP, scale);
        let (to_left, to_right) = (islands.middle.left - (islands.left.right + gap), (islands.right.left - gap) - islands.middle.right);
        reserve.min(to_left).min(to_right).max(0)
    }

    pub fn growth_room_on_edge(islands: &Islands, scale: f32, edge: DockEdge) -> i32 {
        growth_room(&Islands {
            left: edge_axes(islands.left, edge),
            middle: edge_axes(islands.middle, edge),
            right: edge_axes(islands.right, edge),
        }, scale)
    }

    pub fn middle_width(icon_sizes: &[f32], separators: usize) -> f32 {
        let items = icon_sizes.len() + separators;
        if items == 0 {
            return 2.0 * DOCK_PADDING;
        }
        2.0 * DOCK_PADDING + icon_sizes.iter().sum::<f32>() + separators as f32 * SEPARATOR_WIDTH + (items - 1) as f32 * ICON_GAP
    }

    pub fn reserved_thickness(scale: f32) -> i32 {
        px(RESERVED_HEIGHT, scale)
    }

    pub fn placement_area(work: Rect, band: Option<Rect>, monitor: Rect) -> Rect {
        match band {
            Some(b) if b.bottom > work.bottom && b.bottom <= monitor.bottom => Rect { bottom: b.bottom, ..work },
            _ => work,
        }
    }

    pub fn placement_area_on_edge(work: Rect, band: Option<Rect>, monitor: Rect, edge: DockEdge) -> Rect {
        edge_axes(placement_area(edge_axes(work, edge), band.map(|b| edge_axes(b, edge)), edge_axes(monitor, edge)), edge)
    }
}

pub mod model {
    use std::path::{Path, PathBuf};
    use crate::tasklist::Task;

    #[derive(Clone, Debug, PartialEq, Eq)]
    pub enum Launch {
        Link(PathBuf),
        Exe { path: PathBuf, args: String },
        Packaged(String),
    }

    impl Launch {
        pub fn file(&self) -> Option<&Path> {
            match self {
                Launch::Link(p) | Launch::Exe { path: p, .. } => Some(p),
                Launch::Packaged(_) => None,
            }
        }
    }

    #[derive(Clone, Debug, PartialEq, Eq)]
    pub enum IconSource {
        File(PathBuf),
        Resource { file: PathBuf, index: i32 },
        Packaged(String),
        Shell(String),
        Window(isize),
    }

    #[derive(Clone, Debug, PartialEq, Eq)]
    pub struct PinnedApp {
        pub name: String,
        pub aumid: Option<String>,
        pub exe: Option<String>,
        pub launch: Launch,
        pub icon: IconSource,
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum Place {
        RecycleBin,
        Downloads,
        TaskManager,
    }

    pub fn recycle_bin_icon(_full: bool) -> Option<IconSource> {
        Some(IconSource::Shell("shell:RecycleBinFolder".into()))
    }

    impl Place {
        pub fn icon_source(self) -> IconSource {
            match self {
                Place::RecycleBin => IconSource::Shell("shell:RecycleBinFolder".into()),
                Place::Downloads => IconSource::Shell("shell:Downloads".into()),
                Place::TaskManager => IconSource::File(PathBuf::from("taskmgr.exe")),
            }
        }

        pub fn open_argument(self) -> String {
            match self {
                Place::RecycleBin => "shell:RecycleBinFolder".into(),
                Place::Downloads => "shell:Downloads".into(),
                Place::TaskManager => "taskmgr".into(),
            }
        }
    }

    #[derive(Clone, Debug, PartialEq, Eq)]
    pub struct DockApp {
        pub key: String,
        pub name: String,
        pub pinned: bool,
        pub launch: Option<Launch>,
        pub icon: IconSource,
        pub windows: Vec<isize>,
        pub active: bool,
    }

    impl DockApp {
        pub fn running(&self) -> bool {
            !self.windows.is_empty()
        }

        pub fn icon_chain(&self) -> Vec<IconSource> {
            let mut chain = vec![self.icon.clone()];
            for &w in self.windows.iter().take(3) {
                let src = IconSource::Window(w);
                if !chain.contains(&src) {
                    chain.push(src);
                }
            }
            chain
        }
    }

    #[derive(Clone, Debug, PartialEq, Eq)]
    pub enum DockItem {
        App(DockApp),
        Separator,
        Place(Place),
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum ClickAction {
        Start,
        Raise(isize),
        Minimize(isize),
    }

    pub fn click_action(windows: &[isize], foreground: isize, foreground_minimized: bool) -> ClickAction {
        match windows.first() {
            None => ClickAction::Start,
            Some(&first) => {
                if windows.contains(&foreground) && !foreground_minimized {
                    ClickAction::Minimize(foreground)
                } else if windows.contains(&foreground) {
                    ClickAction::Raise(foreground)
                } else {
                    ClickAction::Raise(first)
                }
            }
        }
    }

    pub fn middle_click_action() -> ClickAction {
        ClickAction::Start
    }

    pub fn pin_matches(pin: &PinnedApp, group: &str, tasks: &[Task]) -> bool {
        if let Some(id) = &pin.aumid
            && id == group
        {
            return true;
        }
        if let Some(exe) = &pin.exe {
            if exe == group {
                return true;
            }
            let same = |p: &Path| p.to_string_lossy().to_lowercase() == *exe;
            return tasks.iter().any(|t| t.exe.as_deref().is_some_and(same) || t.relaunch.as_ref().is_some_and(|r| same(&r.program)));
        }
        false
    }

    pub fn is_web_app(aumid: &str) -> bool {
        aumid.contains("._crx_") || aumid.contains(":taskbartab")
    }

    pub fn looks_packaged(aumid: &str) -> bool {
        let Some((family, app)) = aumid.split_once('!') else { return false };
        !app.is_empty() && family.contains('_') && !aumid.contains(char::is_whitespace) && !aumid.contains(['\\', '/', ':'])
    }

    pub fn jump_identity(app: &DockApp) -> (Option<String>, Option<PathBuf>) {
        let aumid = match &app.launch {
            Some(Launch::Packaged(id)) => Some(id.clone()),
            _ if looks_packaged(&app.key) => Some(app.key.clone()),
            _ => None,
        };
        let exe = match &app.launch {
            Some(Launch::Exe { path, .. }) => Some(path.clone()),
            _ => match &app.icon {
                IconSource::File(p) if p.extension().is_some_and(|e| e.eq_ignore_ascii_case("exe")) => Some(p.clone()),
                _ => None,
            },
        };
        (aumid, exe)
    }

    pub fn fallback_name(tasks: &[Task]) -> String {
        let t = tasks.first();
        if let Some(name) = t.and_then(|t| t.relaunch.as_ref()).and_then(|r| r.name.clone()) {
            return name;
        }
        let program = t.and_then(|t| t.relaunch.as_ref().map(|r| &r.program).or(t.exe.as_ref()));
        if let Some(stem) = program.and_then(|p| p.file_stem()).map(|s| s.to_string_lossy().into_owned()) {
            let mut c = stem.chars();
            return match c.next() {
                Some(f) => f.to_uppercase().collect::<String>() + c.as_str(),
                None => stem,
            };
        }
        if let Some(t) = t {
            if !t.title.is_empty() {
                return t.title.clone();
            }
            if let Some(id) = &t.app_id {
                return id.clone();
            }
        }
        String::new()
    }

    fn running_app(group: &str, tasks: &[Task], foreground: isize) -> DockApp {
        let first = &tasks[0];
        let active = foreground != 0 && tasks.iter().any(|t| t.hwnd == foreground && !t.minimized);
        let windows: Vec<isize> = tasks.iter().map(|t| t.hwnd).collect();
        let launch = match &first.exe {
            Some(exe) => Some(Launch::Exe { path: exe.clone(), args: String::new() }),
            None => None,
        };
        let icon = match &first.exe {
            Some(exe) => IconSource::File(exe.clone()),
            None => IconSource::Window(first.hwnd),
        };
        DockApp { key: group.to_string(), name: fallback_name(tasks), pinned: false, launch, icon, active, windows }
    }

    pub fn merge(pins: &[PinnedApp], groups: Vec<(String, Vec<Task>)>, foreground: isize) -> Vec<DockItem> {
        let mut groups: Vec<Option<(String, Vec<Task>)>> = groups.into_iter().filter(|(_, t)| !t.is_empty()).map(Some).collect();
        let mut items = Vec::new();
        for pin in pins {
            let hit = groups.iter().position(|g| g.as_ref().is_some_and(|(k, t)| pin_matches(pin, k, t)));
            let (key, windows, active, icon) = match hit {
                Some(i) => {
                    let (k, t) = groups[i].take().unwrap_or_default();
                    if t.is_empty() {
                        (k, Vec::new(), false, pin.icon.clone())
                    } else {
                        let app = running_app(&k, &t, foreground);
                        (k, app.windows, app.active, pin.icon.clone())
                    }
                }
                None => (pin.aumid.clone().or_else(|| pin.exe.clone()).unwrap_or_else(|| pin.name.to_lowercase()), Vec::new(), false, pin.icon.clone()),
            };
            items.push(DockItem::App(DockApp { key, name: pin.name.clone(), pinned: true, launch: Some(pin.launch.clone()), icon, active, windows }));
        }
        for (k, t) in groups.into_iter().flatten() {
            items.push(DockItem::App(running_app(&k, &t, foreground)));
        }
        items.push(DockItem::Separator);
        items.push(DockItem::Place(Place::RecycleBin));
        items.push(DockItem::Place(Place::Downloads));
        drop_lone_separator(&mut items);
        items
    }

    #[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
    pub struct HiddenPlaces {
        pub recycle_bin: bool,
        pub downloads: bool,
    }

    impl HiddenPlaces {
        pub const NONE: Self = Self { recycle_bin: false, downloads: false };
        pub const ALL: Self = Self { recycle_bin: true, downloads: true };

        pub fn hides(self, place: Place) -> bool {
            match place {
                Place::RecycleBin => self.recycle_bin,
                Place::Downloads => self.downloads,
                Place::TaskManager => false,
            }
        }
    }

    pub fn shape(items: Vec<DockItem>, hidden_places: HiddenPlaces, ignored: &str, divider: bool, show_task_manager: bool) -> Vec<DockItem> {
        let ignored: Vec<String> = ignored.split([',', ';']).map(|s| s.trim().to_lowercase()).filter(|s| !s.is_empty()).collect();
        let is_ignored = |a: &DockApp| {
            let file = match &a.launch {
                Some(Launch::Exe { path, .. }) => path.file_name().map(|n| n.to_string_lossy().to_lowercase()),
                Some(Launch::Link(path)) => path.file_stem().map(|n| n.to_string_lossy().to_lowercase()),
                _ => None,
            };
            let name = a.name.to_lowercase();
            ignored.iter().any(|i| {
                *i == name
                    || i.strip_suffix(".exe") == Some(name.as_str())
                    || file.as_deref().is_some_and(|f| f == i || f.strip_suffix(".exe") == Some(i.as_str()))
                    || a.key.ends_with(&format!("\\{i}"))
                    || a.key.ends_with(&format!("\\{i}.exe"))
            })
        };
        let mut out: Vec<DockItem> = items
            .into_iter()
            .filter(|i| match i {
                DockItem::Place(p) => !hidden_places.hides(*p),
                DockItem::App(a) => !is_ignored(a),
                DockItem::Separator => true,
            })
            .collect();
        if !out.iter().any(|i| matches!(i, DockItem::Place(_))) {
            while matches!(out.last(), Some(DockItem::Separator)) {
                out.pop();
            }
        }
        if show_task_manager && !out.iter().any(|i| matches!(i, DockItem::Place(Place::TaskManager))) {
            if !out.is_empty() && !out.iter().any(|i| matches!(i, DockItem::Place(_))) && !matches!(out.last(), Some(DockItem::Separator)) {
                out.push(DockItem::Separator);
            }
            out.push(DockItem::Place(Place::TaskManager));
        }
        drop_lone_separator(&mut out);
        if divider {
            let last_pinned = out.iter().rposition(|i| matches!(i, DockItem::App(a) if a.pinned));
            let first_running = out.iter().position(|i| matches!(i, DockItem::App(a) if !a.pinned));
            if let (Some(lp), Some(fr)) = (last_pinned, first_running)
                && fr == lp + 1
            {
                out.insert(fr, DockItem::Separator);
            }
        }
        out
    }

    pub fn drop_lone_separator(items: &mut Vec<DockItem>) {
        if !items.iter().any(|i| matches!(i, DockItem::App(_))) {
            items.retain(|i| !matches!(i, DockItem::Separator));
        }
    }

    pub fn keep_order(seen: &mut Vec<String>, groups: Vec<(String, Vec<Task>)>) -> Vec<(String, Vec<Task>)> {
        seen.retain(|k| groups.iter().any(|(g, t)| g == k && !t.is_empty()));
        for (k, t) in &groups {
            if !t.is_empty() && !seen.contains(k) {
                seen.push(k.clone());
            }
        }
        let place = |k: &str| seen.iter().position(|s| s == k).unwrap_or(usize::MAX);
        let mut groups = groups;
        groups.sort_by_key(|(k, _)| place(k));
        groups
    }

    pub fn slots(items: &[DockItem]) -> Vec<super::hover::Slot> {
        items.iter().map(|i| if matches!(i, DockItem::Separator) { super::hover::Slot::Separator } else { super::hover::Slot::Icon }).collect()
    }
}

pub mod launch {
    use super::model::{ClickAction, IconSource, Launch};

    pub fn start(_launch: &Launch) -> anyhow::Result<()> {
        Ok(())
    }

    pub fn open_files(_launch: &Launch, _files: &[std::path::PathBuf]) -> anyhow::Result<()> {
        Ok(())
    }

    pub fn program_of_window(_hwnd: isize) -> Option<std::path::PathBuf> {
        None
    }

    pub fn start_packaged_with(_aumid: &str, _args: &str) -> anyhow::Result<()> {
        Ok(())
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum Way {
        AltTab,
        Front,
    }

    pub fn way(minimized: bool, restore_taken: bool) -> Way {
        if minimized && !restore_taken { Way::AltTab } else { Way::Front }
    }

    pub fn activate(_hwnd: isize) {}

    pub fn minimize(_hwnd: isize) {}

    pub fn perform(_action: ClickAction, _launch: Option<&Launch>) -> anyhow::Result<()> {
        Ok(())
    }

    pub fn friendly_name(_icon: &IconSource) -> Option<String> {
        None
    }

    #[derive(Clone, Debug, Default, PartialEq, Eq)]
    pub struct KnownNames {
        pub display: Option<String>,
        pub description: Option<String>,
    }

    pub fn known_names(_packaged: Option<&str>, _exe: Option<&std::path::Path>) -> KnownNames {
        KnownNames::default()
    }

    pub fn packaged_id(aumid: Option<&str>) -> Option<&str> {
        aumid.filter(|a| super::model::looks_packaged(a))
    }
}

pub mod hover {
    use super::layout::{DOCK_PADDING, ICON_GAP, ICON_REST, SEPARATOR_WIDTH};

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum Slot {
        Icon,
        Separator,
    }

    pub fn slot_spans(slots: &[Slot], icon_sizes: &[f32]) -> Vec<(f32, f32)> {
        let mut x = DOCK_PADDING;
        let mut icon = 0usize;
        let mut out = Vec::with_capacity(slots.len());
        for (i, s) in slots.iter().enumerate() {
            if i > 0 {
                x += ICON_GAP;
            }
            let w = match s {
                Slot::Icon => {
                    let w = icon_sizes.get(icon).copied().unwrap_or(ICON_REST);
                    icon += 1;
                    w
                }
                Slot::Separator => SEPARATOR_WIDTH,
            };
            out.push((x, w));
            x += w;
        }
        out
    }

    pub fn icon_at(x: f32, slots: &[Slot], icon_sizes: &[f32]) -> Option<usize> {
        icon_at_spans(x, slots, &slot_spans(slots, icon_sizes))
    }

    pub fn icon_at_spans(_x: f32, _slots: &[Slot], _spans: &[(f32, f32)]) -> Option<usize> {
        None
    }
}

pub mod hit {
    use super::layout::Rect;

    pub const EDGE_SLACK: i32 = 1;

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub struct RoundRect {
        pub rect: Rect,
        pub radius: i32,
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum Part {
        Round(RoundRect),
        Rect(Rect),
    }

    pub fn parts(glass: [f32; 4], radius: f32, icons: &[[f32; 4]], window_w: i32, window_h: i32) -> Vec<Part> {
        let window = Rect::new(0, 0, window_w.max(0), window_h.max(0));
        let grown = |r: [f32; 4]| -> Option<Rect> {
            if !r.iter().all(|v| v.is_finite()) || r[2] <= 0.0 || r[3] <= 0.0 {
                return None;
            }
            let g = Rect::new(
                r[0].floor() as i32 - EDGE_SLACK,
                r[1].floor() as i32 - EDGE_SLACK,
                (r[0] + r[2]).ceil() as i32 + EDGE_SLACK,
                (r[1] + r[3]).ceil() as i32 + EDGE_SLACK,
            );
            let c = Rect::new(g.left.max(window.left), g.top.max(window.top), g.right.min(window.right), g.bottom.min(window.bottom));
            (c.width() > 0 && c.height() > 0).then_some(c)
        };
        let mut out = Vec::with_capacity(1 + icons.len());
        if let Some(r) = grown(glass) {
            let max = (r.width().min(r.height()) / 2).max(0);
            let radius = if radius.is_finite() { (radius.max(0.0).round() as i32 + EDGE_SLACK).min(max) } else { 0 };
            out.push(Part::Round(RoundRect { rect: r, radius }));
        }
        out.extend(icons.iter().filter_map(|&i| grown(i)).map(Part::Rect));
        out
    }

    pub fn takes_pointer(_parts: &[Part], _x: i32, _y: i32) -> bool {
        false
    }

    pub fn bounds(parts: &[Part]) -> Option<Rect> {
        parts
            .iter()
            .map(|p| match p {
                Part::Rect(r) => *r,
                Part::Round(rr) => rr.rect,
            })
            .reduce(|a, b| Rect::new(a.left.min(b.left), a.top.min(b.top), a.right.max(b.right), a.bottom.max(b.bottom)))
    }

    pub fn set_region(_hwnd: isize, _parts: &[Part]) -> bool {
        false
    }

    pub fn client_origin_in_window(_hwnd: isize) -> (i32, i32) {
        (0, 0)
    }
}

pub mod magnify {
    use super::hover::Slot;
    use super::layout::{DOCK_PADDING, ICON_GAP, ICON_REST, SEPARATOR_WIDTH};

    pub const REACH_SLOTS: f32 = 2.5;
    pub const REACH: f32 = REACH_SLOTS * (ICON_REST + ICON_GAP);
    pub const FADE_MS: u32 = 160;
    pub const MIN_GAP: f32 = 2.0;

    #[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
    pub enum Strength {
        Off,
        Subtle,
        #[default]
        Full,
    }

    impl Strength {
        pub const fn peak(self) -> f32 {
            match self {
                Strength::Off => 1.0,
                Strength::Subtle => 1.25,
                Strength::Full => 1.55,
            }
        }
    }

    pub const MAX_PEAK: f32 = Strength::Full.peak();

    pub fn bell(distance: f32) -> f32 {
        let u = (distance.abs() / REACH).min(1.0);
        0.5 * (1.0 + (std::f32::consts::PI * u).cos())
    }

    pub fn factor(distance: f32, strength: Strength, presence: f32) -> f32 {
        1.0 + (strength.peak() - 1.0) * presence.clamp(0.0, 1.0) * bell(distance)
    }

    pub fn natural_width(slots: &[Slot], icon_sizes: &[f32]) -> f32 {
        if slots.is_empty() {
            return 2.0 * DOCK_PADDING;
        }
        let seps = slots.iter().filter(|s| **s == Slot::Separator).count();
        2.0 * DOCK_PADDING + icon_sizes.iter().sum::<f32>() + seps as f32 * SEPARATOR_WIDTH + (slots.len() - 1) as f32 * ICON_GAP
    }

    pub fn fit(slots: &[Slot], icon_sizes: &[f32], width: f32) -> Vec<(f32, f32)> {
        if slots.is_empty() {
            return Vec::new();
        }
        let inner = (width - 2.0 * DOCK_PADDING).max(0.0);
        let separators = slots.iter().filter(|s| **s == Slot::Separator).count();
        let icon_total: f32 = icon_sizes.iter().sum();
        let gaps = slots.len() - 1;
        let fixed = icon_total + separators as f32 * SEPARATOR_WIDTH;
        let (gap, k) = if gaps == 0 {
            (0.0, if icon_total > inner && icon_total > 0.0 { inner / icon_total } else { 1.0 })
        } else {
            let gap = ((inner - fixed) / gaps as f32).min(ICON_GAP);
            if gap >= MIN_GAP {
                (gap, 1.0)
            } else {
                let room = inner - separators as f32 * SEPARATOR_WIDTH - gaps as f32 * MIN_GAP;
                (MIN_GAP, if icon_total > 0.0 { (room / icon_total).clamp(0.0, 1.0) } else { 1.0 })
            }
        };
        let mut x = DOCK_PADDING;
        let mut icon = 0usize;
        let mut out = Vec::with_capacity(slots.len());
        for (i, s) in slots.iter().enumerate() {
            if i > 0 {
                x += gap;
            }
            let w = match s {
                Slot::Icon => {
                    let w = icon_sizes.get(icon).copied().unwrap_or(ICON_REST) * k;
                    icon += 1;
                    w
                }
                Slot::Separator => SEPARATOR_WIDTH,
            };
            out.push((x, w));
            x += w;
        }
        out
    }

    #[derive(Clone, Debug, PartialEq)]
    pub struct Frame {
        pub spans: Vec<(f32, f32)>,
        pub left: f32,
        pub width: f32,
    }

    impl Frame {
        pub fn at_rest(rest: &[(f32, f32)], rest_width: f32) -> Frame {
            Frame { spans: rest.to_vec(), left: 0.0, width: rest_width }
        }
    }

    pub fn frame(slots: &[Slot], rest: &[(f32, f32)], rest_width: f32, pointer_x: f32, presence: f32, strength: Strength, max_width: f32) -> Frame {
        if slots.is_empty() || rest.len() != slots.len() {
            return Frame::at_rest(rest, rest_width);
        }
        let sizes: Vec<f32> = slots
            .iter()
            .zip(rest)
            .filter(|(s, _)| **s == Slot::Icon)
            .map(|(_, &(x, w))| w * factor(pointer_x - (x + w / 2.0), strength, presence))
            .collect();
        let max_width = max_width.max(rest_width);
        let grown: f32 = slots.iter().zip(rest).filter(|(s, _)| **s == Slot::Icon).map(|(_, &(_, w))| w).zip(sizes.iter().copied()).map(|(rest_w, now)| now - rest_w).sum();
        let width = (rest_width + grown.max(0.0)).clamp(rest_width, max_width);
        let left = (rest_width - width) / 2.0;
        let spans = fit(slots, &sizes, width).into_iter().map(|(x, w)| (x + left, w)).collect();
        Frame { spans, left, width }
    }

    #[derive(Clone, Copy, Debug, PartialEq)]
    pub struct Presence {
        from: f32,
        vel: f32,
        to: f32,
        started_ms: u64,
        duration_ms: u32,
        bounce: f32,
        settle_ms: u32,
    }

    pub const PRESENCE_SPRING: f32 = 1.5;
    pub const PRESENCE_EPS: f32 = 0.001;

    pub fn ease_in_out(t: f32) -> f32 {
        let t = t.clamp(0.0, 1.0);
        t * t * (3.0 - 2.0 * t)
    }

    impl Presence {
        pub fn new(duration_ms: u32) -> Presence {
            Presence { from: 0.0, vel: 0.0, to: 0.0, started_ms: 0, duration_ms, bounce: 0.0, settle_ms: 0 }
        }

        pub fn set_duration(&mut self, duration_ms: u32) {
            if self.duration_ms != duration_ms {
                self.duration_ms = duration_ms;
                self.settle_ms = 0;
            }
        }

        pub fn set_bounce(&mut self, bounce: f32, now_ms: u64) {
            if self.bounce == bounce {
                return;
            }
            let (x, v) = self.state(now_ms);
            self.bounce = bounce;
            (self.from, self.vel, self.started_ms) = (x, v, now_ms);
            self.settle_ms = if self.duration_ms == 0 { 0 } else { self.spring().settle_ms(x - self.to, v, PRESENCE_EPS).ceil().min(10_000.0) as u32 };
        }

        fn spring(&self) -> super::spring::Spring {
            let bounce = if self.to >= 1.0 { self.bounce } else { 0.0 };
            super::spring::Spring::new(self.duration_ms as f32 * PRESENCE_SPRING, bounce)
        }

        fn state(&self, now_ms: u64) -> (f32, f32) {
            let elapsed = now_ms.saturating_sub(self.started_ms);
            if self.duration_ms == 0 || elapsed >= u64::from(self.settle_ms) {
                return (self.to, 0.0);
            }
            let (e, v) = self.spring().at(self.from - self.to, self.vel, elapsed as f32);
            (self.to + e, v)
        }

        pub fn value(&self, now_ms: u64) -> f32 {
            self.state(now_ms).0
        }

        fn go(&mut self, to: f32, now_ms: u64) {
            if self.to == to {
                return;
            }
            let (x, v) = self.state(now_ms);
            (self.from, self.vel, self.to, self.started_ms) = (x, v, to, now_ms);
            self.settle_ms = if self.duration_ms == 0 { 0 } else { self.spring().settle_ms(x - to, v, PRESENCE_EPS).ceil().min(10_000.0) as u32 };
        }

        pub fn enter(&mut self, now_ms: u64) {
            self.go(1.0, now_ms);
        }

        pub fn leave(&mut self, now_ms: u64) {
            self.go(0.0, now_ms);
        }

        pub fn is_in(&self) -> bool {
            self.to == 1.0
        }

        pub fn settled(&self, now_ms: u64) -> bool {
            self.duration_ms == 0 || now_ms.saturating_sub(self.started_ms) >= u64::from(self.settle_ms)
        }

        pub fn at_rest(&self, now_ms: u64) -> bool {
            self.to == 0.0 && self.settled(now_ms)
        }
    }

    pub fn widening_room(reserve: f32, gap_left: f32, gap_right: f32) -> f32 {
        2.0 * reserve.min(gap_left).min(gap_right).max(0.0)
    }
}

pub mod preview {
    use super::layout::{Rect, px};

    pub const DWELL_MS: u64 = 80;
    pub const GRACE_MS: u64 = 300;
    pub const SWAP_MS: u64 = 200;

    #[derive(Clone, Debug, PartialEq, Eq)]
    pub enum Input<K> {
        Icon(Option<K>),
        Preview(bool),
        Click,
        Block(bool),
    }

    #[derive(Clone, Debug, PartialEq, Eq)]
    pub enum Output<K> {
        Nothing,
        Open(K),
        Swap(K),
        Close,
    }

    #[derive(Clone, Debug)]
    pub struct Machine<K> {
        shown: Option<K>,
        blocked: bool,
    }

    impl<K> Default for Machine<K> {
        fn default() -> Self {
            Machine { shown: None, blocked: false }
        }
    }

    impl<K: Clone + PartialEq> Machine<K> {
        pub fn new() -> Self {
            Self::default()
        }

        pub fn shown(&self) -> Option<&K> {
            self.shown.as_ref()
        }

        pub fn is_blocked(&self) -> bool {
            self.blocked
        }

        pub fn dismiss(&mut self) -> Output<K> {
            if self.shown.take().is_some() { Output::Close } else { Output::Nothing }
        }

        pub fn input(&mut self, _now_ms: u64, input: Input<K>) -> Output<K> {
            match input {
                Input::Block(on) => {
                    self.blocked = on;
                    if on { self.dismiss() } else { Output::Nothing }
                }
                Input::Click => self.dismiss(),
                _ => Output::Nothing,
            }
        }

        pub fn tick(&mut self, _now_ms: u64) -> Output<K> {
            Output::Nothing
        }

        pub fn deadline(&self) -> Option<u64> {
            None
        }
    }

    pub const ICON_GAP: f32 = 16.0;
    pub const ICON_GROW: f32 = 8.0;

    pub fn icon_gap(dock: f32) -> f32 {
        ICON_GROW * super::size::sane(dock) + (ICON_GAP - ICON_GROW)
    }

    pub fn above_icon(icon_center: i32, glass_top: i32, size: (f32, f32), scale: f32, dock: f32, work: Rect) -> Rect {
        let w = px(size.0, scale).clamp(1, work.width().max(1));
        let gap = px(icon_gap(dock), scale);
        let room = (glass_top - gap - work.top).max(1);
        let h = px(size.1, scale).clamp(1, room);
        let bottom = glass_top - gap;
        let top = (bottom - h).max(work.top);
        let left = (icon_center - w / 2).clamp(work.left, (work.right - w).max(work.left));
        Rect::from_xywh(left, top, w, h)
    }

    pub fn beside_icon(icon_center: i32, glass_left: i32, size: (f32, f32), scale: f32, dock: f32, work: Rect) -> Rect {
        let right = (glass_left - px(icon_gap(dock), scale)).min(work.right).max(work.left + 1);
        let w = px(size.0, scale).clamp(1, right - work.left);
        let h = px(size.1, scale).clamp(1, work.height().max(1));
        let top = (icon_center - h / 2).clamp(work.top, (work.bottom - h).max(work.top));
        Rect::from_xywh(right - w, top, w, h)
    }

    pub fn at_pointer(cursor: (i32, i32), size: (f32, f32), scale: f32, work: Rect) -> Rect {
        let w = px(size.0, scale).clamp(1, work.width().max(1));
        let bottom = cursor.1.max(work.top + 1);
        let h = px(size.1, scale).clamp(1, bottom - work.top);
        let left = if cursor.0 + w <= work.right { cursor.0 } else { cursor.0 - w };
        let left = left.clamp(work.left, (work.right - w).max(work.left));
        Rect::from_xywh(left, bottom - h, w, h)
    }

    pub fn room_above(glass_top: i32, scale: f32, dock: f32, work: Rect) -> f32 {
        let room = (glass_top - px(icon_gap(dock), scale) - work.top).max(1);
        room as f32 / scale.max(0.01)
    }

    pub fn pointer_away(cursor: (i32, i32), preview: Rect, glass: Rect, scale: f32, dock: f32) -> bool {
        let dock = Rect::new(glass.left, glass.top - px(ICON_GROW * super::size::sane(dock), scale), glass.right, glass.bottom);
        !preview.contains(cursor.0, cursor.1) && !dock.contains(cursor.0, cursor.1)
    }

    pub const BASE_CARD_W: f32 = 196.0;
    static SIZE_BITS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0x3F80_0000);

    pub fn set_size(factor: f32) {
        SIZE_BITS.store(factor.clamp(0.6, 2.0).to_bits(), std::sync::atomic::Ordering::Relaxed);
    }

    pub fn card_w() -> f32 {
        (BASE_CARD_W * f32::from_bits(SIZE_BITS.load(std::sync::atomic::Ordering::Relaxed))).round()
    }

    pub const CARD_PAD: f32 = 3.0;
    pub const CARD_GAP: f32 = 4.0;
    pub const OUTER_PAD: f32 = 4.0;
    pub const TITLE_H: f32 = 28.0;

    pub fn pic_w() -> f32 {
        card_w() - 2.0 * CARD_PAD
    }

    pub const MIN_PIC_RATIO: f32 = 1.0 / 3.0;
    pub const MAX_PIC_RATIO: f32 = 1.1;
    pub const UNKNOWN_PIC_RATIO: f32 = 0.625;
    pub const MAX_COLS: usize = 6;
    pub const MAX_ROWS: usize = 3;
    pub const CLOSE_SIZE: f32 = 22.0;

    pub fn pic_height(source: Option<(i32, i32)>) -> f32 {
        let ratio = match source {
            Some((w, h)) if w > 0 && h > 0 => (h as f32 / w as f32).clamp(MIN_PIC_RATIO, MAX_PIC_RATIO),
            _ => UNKNOWN_PIC_RATIO,
        };
        (pic_w() * ratio).round()
    }

    fn card_height(pic_h: f32) -> f32 {
        CARD_PAD + pic_h + TITLE_H + CARD_PAD
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub struct Grid {
        pub cols: usize,
        pub rows: usize,
        pub shown: usize,
        pub hidden: usize,
    }

    pub fn grid(windows: usize, room_w: f32) -> Grid {
        let fit = (((room_w - 2.0 * OUTER_PAD + CARD_GAP) / (card_w() + CARD_GAP)).floor() as usize).clamp(1, MAX_COLS);
        let capacity = fit * MAX_ROWS;
        let shown = windows.min(capacity);
        let rows = shown.div_ceil(fit).max(1);
        let cols = shown.div_ceil(rows).max(1);
        Grid { cols, rows, shown, hidden: windows - shown }
    }

    #[derive(Clone, Copy, Debug, PartialEq)]
    pub struct CardBox {
        pub card: [f32; 4],
        pub picture: [f32; 4],
        pub title: [f32; 4],
        pub picture_in_card: [f32; 4],
        pub title_in_card: [f32; 4],
    }

    #[derive(Clone, Debug, PartialEq)]
    pub struct Layout {
        grid: Grid,
        pic_h: Vec<f32>,
    }

    pub fn layout(sources: &[Option<(i32, i32)>], room_w: f32) -> Layout {
        layout_in(sources, room_w, f32::INFINITY)
    }

    pub fn layout_in(sources: &[Option<(i32, i32)>], room_w: f32, _room_h: f32) -> Layout {
        let g = grid(sources.len(), room_w);
        let pic_h = (0..g.rows)
            .map(|r| {
                let row = &sources[(r * g.cols).min(g.shown)..((r + 1) * g.cols).min(g.shown)];
                row.iter().map(|s| pic_height(*s)).fold(None::<f32>, |a, h| Some(a.map_or(h, |a| a.max(h)))).unwrap_or_else(|| pic_height(None))
            })
            .collect();
        Layout { grid: g, pic_h }
    }

    impl Layout {
        pub fn grid(&self) -> &Grid {
            &self.grid
        }

        pub fn row_pic_height(&self, row: usize) -> f32 {
            self.pic_h.get(row).copied().unwrap_or_else(|| pic_height(None))
        }

        pub fn size(&self) -> (f32, f32) {
            let g = &self.grid;
            let w = 2.0 * OUTER_PAD + g.cols as f32 * card_w() + (g.cols.saturating_sub(1)) as f32 * CARD_GAP;
            let h = 2.0 * OUTER_PAD + (0..g.rows).map(|r| card_height(self.row_pic_height(r))).sum::<f32>() + g.rows.saturating_sub(1) as f32 * CARD_GAP;
            (w, h)
        }

        pub fn card(&self, i: usize) -> CardBox {
            let g = &self.grid;
            let (row, col) = (i / g.cols.max(1), i % g.cols.max(1));
            let in_row = if row + 1 == g.rows { g.shown.saturating_sub(row * g.cols) } else { g.cols };
            let full = g.cols as f32 * card_w() + (g.cols.saturating_sub(1)) as f32 * CARD_GAP;
            let this = in_row as f32 * card_w() + (in_row.saturating_sub(1)) as f32 * CARD_GAP;
            let x = OUTER_PAD + (full - this) / 2.0 + col as f32 * (card_w() + CARD_GAP);
            let y = OUTER_PAD + (0..row).map(|r| card_height(self.row_pic_height(r)) + CARD_GAP).sum::<f32>();
            let pic_h = self.row_pic_height(row);
            CardBox {
                card: [x, y, card_w(), card_height(pic_h)],
                picture: [x + CARD_PAD, y + CARD_PAD + TITLE_H, pic_w(), pic_h],
                title: [x + CARD_PAD, y + CARD_PAD, pic_w(), TITLE_H],
                picture_in_card: [CARD_PAD, CARD_PAD + TITLE_H, pic_w(), pic_h],
                title_in_card: [CARD_PAD, CARD_PAD, pic_w(), TITLE_H],
            }
        }

        pub fn card_at(&self, point: (f32, f32)) -> Option<usize> {
            (0..self.grid.shown).find(|&i| {
                let [x, y, w, h] = self.card(i).card;
                point.0 >= x && point.0 < x + w && point.1 >= y && point.1 < y + h
            })
        }
    }

    pub fn keep_order(remembered: &mut Vec<isize>, now: &[isize]) -> Vec<isize> {
        remembered.retain(|h| now.contains(h));
        for h in now {
            if !remembered.contains(h) {
                remembered.push(*h);
            }
        }
        remembered.clone()
    }

    pub fn to_device(r: [f32; 4], scale: f32) -> Rect {
        let (l, t) = (px(r[0], scale), px(r[1], scale));
        Rect::new(l, t, px(r[0] + r[2], scale), px(r[1] + r[3], scale))
    }
}

pub mod monitors {
    use super::layout::{MARGIN_SIDE, MIN_GAP, Rect};
    use super::system::MonitorInfo;

    #[derive(Clone, Debug, PartialEq, Eq)]
    pub struct Display {
        pub name: String,
        pub info: MonitorInfo,
        pub primary: bool,
    }

    pub fn displays() -> Vec<Display> {
        super::system::primary_monitor().map(|info| vec![Display { name: r"\\.\DISPLAY1".into(), info, primary: true }]).unwrap_or_default()
    }

    pub fn monitor_of_window(_hwnd: isize) -> Option<isize> {
        None
    }

    pub fn order(list: &mut [Display]) {
        list.sort_by(|a, b| b.primary.cmp(&a.primary).then(a.info.rect.left.cmp(&b.info.rect.left)).then(a.info.rect.top.cmp(&b.info.rect.top)).then(a.name.cmp(&b.name)));
    }

    #[derive(Clone, Debug, PartialEq, Eq)]
    pub enum Change {
        Close(String),
        Refresh(String),
        Open(String),
    }

    pub fn usable(displays: &[Display]) -> bool {
        displays.iter().any(|d| d.primary)
    }

    pub fn watch_ticks(switch_on: bool, have_secondary: bool, displays: &[Display]) -> bool {
        have_secondary || (switch_on && displays.len() > 1)
    }

    pub fn wanted(switch_on: bool, displays: &[Display]) -> Vec<&Display> {
        if !switch_on {
            return Vec::new();
        }
        displays.iter().filter(|d| !d.primary).collect()
    }

    pub fn reopen_delay_ms(attempt: u32) -> Option<u64> {
        const DELAYS: [u64; 6] = [1_000, 2_000, 4_000, 8_000, 15_000, 30_000];
        DELAYS.get(attempt as usize).copied()
    }

    pub fn reconcile(current: &[(String, MonitorInfo)], displays: &[Display], switch_on: bool) -> Vec<Change> {
        if switch_on && !usable(displays) {
            return Vec::new();
        }
        let want = wanted(switch_on, displays);
        let mut out: Vec<Change> = current.iter().filter(|(n, _)| !want.iter().any(|d| &d.name == n)).map(|(n, _)| Change::Close(n.clone())).collect();
        for (name, seen) in current {
            if let Some(d) = want.iter().find(|d| &d.name == name)
                && d.info != *seen
            {
                out.push(Change::Refresh(name.clone()));
            }
        }
        out.extend(want.iter().filter(|d| !current.iter().any(|(n, _)| n == &d.name)).map(|d| Change::Open(d.name.clone())));
        out
    }

    pub const TOLD_KEPT: usize = 3;

    pub fn remember_band(told: &mut Vec<i32>, band: i32) {
        told.retain(|t| *t != band);
        told.insert(0, band);
        told.truncate(TOLD_KEPT);
    }

    pub fn placement_area(rect: Rect, work: Rect, told: &[i32]) -> Rect {
        let below = rect.bottom - work.bottom;
        let sides = work.left == rect.left && work.right == rect.right && work.top == rect.top;
        if sides && below > 0 && told.iter().any(|t| (*t - below).abs() <= 1) { Rect::new(work.left, work.top, work.right, rect.bottom) } else { work }
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum Search {
        Field,
        Button,
    }

    #[derive(Clone, Copy, Debug, PartialEq)]
    pub struct Wants {
        pub area: f32,
        pub left_field: f32,
        pub left_button: f32,
        pub right_with_bell: f32,
        pub middle: f32,
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub struct Content {
        pub primary: bool,
        pub search: Search,
        pub bell: bool,
    }

    impl Content {
        pub fn weather(&self) -> bool {
            self.primary
        }

        pub fn system_controls(&self) -> bool {
            self.primary
        }

        pub const HOME: Content = Content { primary: true, search: Search::Field, bell: true };
    }

    pub fn content(primary: bool, w: &Wants) -> Content {
        if primary {
            return Content::HOME;
        }
        let others = 2.0 * MARGIN_SIDE + 2.0 * MIN_GAP;
        let need_middle = w.middle;
        let fits = |left: f32, right: f32| w.area - others - left - right >= need_middle;
        if fits(w.left_field, w.right_with_bell) {
            return Content { primary: false, search: Search::Field, bell: true };
        }
        if fits(w.left_button, w.right_with_bell) {
            return Content { primary: false, search: Search::Button, bell: true };
        }
        Content { primary: false, search: Search::Button, bell: false }
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
    pub enum AppsWhere {
        #[default]
        Everywhere,
        WindowMonitor,
    }

    pub fn rule_for(docks: usize, setting: AppsWhere, monitor_handle: isize) -> (AppsWhere, isize) {
        if docks <= 1 { (AppsWhere::Everywhere, 0) } else { (setting, monitor_handle) }
    }

    pub fn new_ids<K: PartialEq + Clone>(have: &[K], want: &[K]) -> Vec<K> {
        want.iter().filter(|k| !have.contains(k)).cloned().collect()
    }

    pub fn keep_window(mode: AppsWhere, window_monitor: Option<isize>, this: isize) -> bool {
        match mode {
            AppsWhere::Everywhere => true,
            AppsWhere::WindowMonitor => window_monitor.is_none_or(|m| m == this),
        }
    }

    pub fn filter_groups<T>(mode: AppsWhere, this: isize, groups: Vec<(String, Vec<T>)>, monitor_of: impl Fn(&T) -> Option<isize>) -> Vec<(String, Vec<T>)> {
        if mode == AppsWhere::Everywhere {
            return groups;
        }
        groups
            .into_iter()
            .filter_map(|(key, windows)| {
                let kept: Vec<T> = windows.into_iter().filter(|w| keep_window(mode, monitor_of(w), this)).collect();
                (!kept.is_empty()).then_some((key, kept))
            })
            .collect()
    }

    pub fn panel_target<K: Clone + PartialEq>(pressed: Option<&K>, pointer: Option<(i32, i32)>, rects: &[(K, Rect)], home: &K) -> K {
        if let Some(k) = pressed
            && rects.iter().any(|(r, _)| r == k)
        {
            return k.clone();
        }
        if let Some((x, y)) = pointer
            && let Some((k, _)) = rects.iter().find(|(_, r)| r.contains(x, y))
        {
            return k.clone();
        }
        home.clone()
    }

    pub fn key_target<K>(start_open_on: Option<K>, pointer: K) -> K {
        start_open_on.unwrap_or(pointer)
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum PanelAction {
        Open,
        Close,
        MoveTo,
    }

    pub fn panel_request<P: PartialEq, K: PartialEq>(open: Option<(&P, &K)>, want: (&P, &K)) -> PanelAction {
        match open {
            Some((p, k)) if p == want.0 && k == want.1 => PanelAction::Close,
            Some((p, _)) if p == want.0 => PanelAction::MoveTo,
            _ => PanelAction::Open,
        }
    }
}

pub mod panel {
    use super::layout::{DockEdge, Rect, px};

    pub const GAP: f32 = 8.0;
    pub const ANIM_MS: u32 = 120;
    pub const RISE_PX: f32 = 6.0;
    pub const FOREGROUND_GRACE_MS: u64 = 1_200;

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum Side {
        Left,
        Right,
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
    pub struct PanelId(pub &'static str);

    impl PanelId {
        pub const START: PanelId = PanelId("start");
        pub const CONTROL_CENTRE: PanelId = PanelId("control-centre");
    }

    pub fn place(glass: Rect, size: (f32, f32), scale: f32, side: Side, work: Rect) -> Rect {
        let w = px(size.0, scale).clamp(1, work.width().max(1));
        let room = (glass.top - px(GAP, scale) - work.top).max(1);
        let h = px(size.1, scale).clamp(1, room);
        let bottom = glass.top - px(GAP, scale);
        let top = (bottom - h).max(work.top);
        let wanted = match side {
            Side::Left => glass.left,
            Side::Right => glass.right - w,
        };
        let left = wanted.clamp(work.left, (work.right - w).max(work.left));
        Rect::from_xywh(left, top, w, h)
    }

    pub fn place_on_edge(glass: Rect, size: (f32, f32), scale: f32, side: Side, work: Rect, edge: DockEdge) -> Rect {
        match edge {
            DockEdge::Bottom => place(glass, size, scale, side, work),
            DockEdge::Right => {
                let right = (glass.left - px(GAP, scale)).min(work.right).max(work.left + 1);
                let w = px(size.0, scale).clamp(1, right - work.left);
                let h = px(size.1, scale).clamp(1, work.height().max(1));
                let wanted = match side {
                    Side::Left => glass.top,
                    Side::Right => glass.bottom - h,
                };
                let top = wanted.clamp(work.top, (work.bottom - h).max(work.top));
                Rect::from_xywh(right - w, top, w, h)
            }
        }
    }

    /// The panel `rect` moved sideways to the middle of `work`, kept inside it (Start in the middle, as Windows 11's).
    pub fn centred_in(rect: Rect, work: Rect) -> Rect {
        let w = rect.width();
        let left = (work.left + (work.width() - w) / 2).clamp(work.left, (work.right - w).max(work.left));
        Rect::from_xywh(left, rect.top, w, rect.height())
    }

    pub fn clear_of_islands(panel: Rect, others: &[Rect], scale: f32, work: Rect, edge: DockEdge) -> Rect {
        let gap = px(GAP, scale);
        match edge {
            DockEdge::Bottom => {
                let bottom = others
                    .iter()
                    .filter(|o| o.width() > 0 && o.height() > 0 && o.left < panel.right && o.right > panel.left)
                    .map(|o| o.top - gap)
                    .fold(panel.bottom, i32::min)
                    .max(work.top + 1);
                let top = (bottom - panel.height()).max(work.top);
                Rect::from_xywh(panel.left, top, panel.width(), (bottom - top).max(1))
            }
            DockEdge::Right => {
                let right = others
                    .iter()
                    .filter(|o| o.width() > 0 && o.height() > 0 && o.top < panel.bottom && o.bottom > panel.top)
                    .map(|o| o.left - gap)
                    .fold(panel.right, i32::min)
                    .max(work.left + 1);
                let left = (right - panel.width()).max(work.left);
                Rect::from_xywh(left, panel.top, (right - left).max(1), panel.height())
            }
        }
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum Toggle {
        Open,
        Close,
        Switch,
    }

    pub fn toggle(open: Option<PanelId>, asked: PanelId) -> Toggle {
        match open {
            None => Toggle::Open,
            Some(o) if o == asked => Toggle::Close,
            Some(_) => Toggle::Switch,
        }
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum CloseCause {
        Escape,
        ClickOutside,
        ForegroundLost,
        FullScreen,
        Button,
        Chosen,
        LayoutChanged,
        WindowClose,
    }

    impl CloseCause {
        pub fn restores_foreground(self) -> bool {
            matches!(self, CloseCause::Escape | CloseCause::Button | CloseCause::WindowClose)
        }
    }

    pub fn lost_foreground(panel: isize, foreground: isize, been_front: bool, since_open_ms: u64) -> bool {
        if foreground == 0 || foreground == panel {
            return false;
        }
        been_front || since_open_ms >= FOREGROUND_GRACE_MS
    }

    pub const MENU_FRONT_GRACE_MS: u64 = 700;

    pub fn menu_orphaned(outside: bool, front_is_ours: bool, open_ms: u64) -> bool {
        outside || (!front_is_ours && open_ms >= MENU_FRONT_GRACE_MS)
    }

    pub const MENU_WAIT_MS: u64 = 1_500;

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum HoldStep {
        Waiting,
        Held(isize),
        MenuDone,
        Over,
    }

    pub fn menu_hold(panel: isize, foreground: isize, held: isize, waited_ms: u64, seen_menu: bool, in_menu: bool, moved_to_menu: bool) -> HoldStep {
        if held == 0 {
            if foreground == 0 || foreground == panel {
                return if waited_ms < MENU_WAIT_MS { HoldStep::Waiting } else { HoldStep::Over };
            }
            return HoldStep::Held(foreground);
        }
        if foreground == 0 {
            return HoldStep::Held(held);
        }
        if foreground != held {
            return if moved_to_menu && foreground != panel { HoldStep::Held(foreground) } else { HoldStep::Over };
        }
        if seen_menu && !in_menu { HoldStep::MenuDone } else { HoldStep::Held(held) }
    }

    pub fn menu_like_styles(style: u32, ex_style: u32) -> bool {
        const WS_POPUP: u32 = 0x8000_0000;
        const WS_CAPTION: u32 = 0x00C0_0000;
        const WS_EX_TOOLWINDOW: u32 = 0x0000_0080;
        const WS_EX_APPWINDOW: u32 = 0x0004_0000;
        style & WS_CAPTION != WS_CAPTION && (style & WS_POPUP != 0 || ex_style & WS_EX_TOOLWINDOW != 0) && ex_style & WS_EX_APPWINDOW == 0
    }

    pub fn is_menu_like(_hwnd: isize) -> bool {
        false
    }

    pub fn is_left_click_menu(_hwnd: isize) -> bool {
        false
    }

    pub fn in_menu_mode(_hwnd: isize) -> bool {
        false
    }

    pub fn outside_click(was_down: bool, down: bool, cursor: (i32, i32), panel: Rect, keep: Rect) -> bool {
        down && !was_down && !panel.contains(cursor.0, cursor.1) && !keep.contains(cursor.0, cursor.1)
    }

    pub fn is_minimized(_panel: isize) -> bool {
        false
    }

    pub fn restore_to(previous: isize, foreground_now: isize, panel: isize, previous_exists: bool) -> Option<isize> {
        if previous == 0 || previous == panel || !previous_exists {
            return None;
        }
        (foreground_now == panel || foreground_now == 0).then_some(previous)
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum FrontIs {
        Other,
        PanelSlot,
        Island,
    }

    pub const PREVIOUS_HINT_MS: u64 = 2_000;

    pub fn previous_on_open(front: isize, whose: FrontIs, hint: Option<(isize, u64)>) -> Option<isize> {
        if let Some((window, age_ms)) = hint
            && age_ms <= PREVIOUS_HINT_MS
        {
            return Some(window);
        }
        match whose {
            FrontIs::Other => Some(front),
            FrontIs::PanelSlot => None,
            FrontIs::Island => Some(0),
        }
    }

    #[derive(Clone, Copy, Debug, PartialEq)]
    pub struct Frame {
        pub opacity: f32,
        pub drop_px: f32,
        pub done: bool,
    }

    pub fn frame(elapsed_ms: u32, opening: bool, animate: bool) -> Frame {
        if !animate || elapsed_ms >= ANIM_MS {
            return Frame { opacity: if opening { 1.0 } else { 0.0 }, drop_px: if opening { 0.0 } else { RISE_PX }, done: true };
        }
        let e = super::spring::curve(elapsed_ms as f32 / ANIM_MS as f32);
        if opening { Frame { opacity: e, drop_px: RISE_PX * (1.0 - e), done: false } } else { Frame { opacity: 1.0 - e, drop_px: RISE_PX * e, done: false } }
    }

    /// The pointer, device px, screen coordinates (the Windows `GetCursorPos` reading).
    pub fn cursor() -> Option<(i32, i32)> {
        super::x11::pointer().map(|(x, y, _)| (x, y))
    }

    /// Whether any of the three main mouse buttons is down (the Windows `GetAsyncKeyState` check).
    pub fn any_button_down() -> bool {
        super::x11::pointer().is_some_and(|(_, _, mask)| mask & super::x11::MAIN_BUTTONS != 0)
    }

    /// The `_NET_WM_PID` of the window `hwnd` names (its XID on X11), when it carries one.
    pub fn window_pid(hwnd: isize) -> Option<u32> {
        u32::try_from(hwnd).ok().and_then(super::x11::window_pid)
    }

    pub fn exists(_hwnd: isize) -> bool {
        false
    }

    pub fn insets_from(window: Rect, client_origin: (i32, i32), client_size: (i32, i32)) -> [i32; 4] {
        [
            (client_origin.0 - window.left).max(0),
            (client_origin.1 - window.top).max(0),
            (window.right - (client_origin.0 + client_size.0)).max(0),
            (window.bottom - (client_origin.1 + client_size.1)).max(0),
        ]
    }

    pub fn outer_for_client(client: Rect, insets: [i32; 4]) -> Rect {
        Rect::new(client.left - insets[0], client.top - insets[1], client.right + insets[2], client.bottom + insets[3])
    }

    pub fn frame_insets(_hwnd: isize) -> [i32; 4] {
        [0; 4]
    }

    pub fn client_origin_in_window(_hwnd: isize) -> (i32, i32) {
        (0, 0)
    }

    pub fn show_at(_hwnd: isize, _r: Rect) -> bool {
        false
    }

    pub fn give_back(_hwnd: isize) {}

    pub fn hide(_hwnd: isize) {}
}

pub mod system {
    use super::layout::{DockEdge, Rect, placement_area_on_edge};

    #[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
    pub struct MonitorInfo {
        pub handle: isize,
        pub rect: Rect,
        pub work: Rect,
        pub dpi: u32,
    }

    impl MonitorInfo {
        pub fn scale(&self) -> f32 {
            self.dpi as f32 / 96.0
        }
    }

    pub fn primary_monitor() -> Option<MonitorInfo> {
        Some(MonitorInfo { handle: 1, rect: Rect::new(0, 0, 1920, 1080), work: Rect::new(0, 0, 1920, 1040), dpi: 96 })
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum SystemEvent {
        LayoutChanged,
        ThemeChanged,
        Fullscreen(bool),
        FullscreenHint,
        TimeChanged,
        ShellChanged(crate::shellhost::ShellMode),
    }

    #[derive(Default)]
    pub struct DockSystem;

    pub fn set_own_band(_band: Option<Rect>) {}
    pub fn watch_all_monitors(_on: bool) {}
    pub fn check_fullscreen_now() {}
    pub fn take_edge(_band: Rect) {}
    pub fn give_back_edge() {}
    pub fn appbar_held() -> bool { false }
    pub fn set_other_bands(_bands: Vec<(String, i32)>) {}

    impl DockSystem {
        pub fn start(_on_event: impl Fn(SystemEvent) + Send + 'static) -> anyhow::Result<DockSystem> {
            Ok(DockSystem)
        }

        pub fn reserve(&self, _thickness_px: i32) {}

        pub fn reserve_on(&self, _thickness_px: Option<i32>, _edge: DockEdge) {}

        pub fn release(&self) {}

        pub fn band(&self) -> Option<Rect> {
            None
        }

        pub fn placement_area(&self) -> Option<(MonitorInfo, Rect)> {
            let m = primary_monitor()?;
            Some((m, placement_area_on_edge(m.work, None, m.rect, DockEdge::Bottom)))
        }

        pub fn fullscreen(&self) -> bool {
            false
        }
    }
}

pub mod island {
    use super::layout::Rect;

    pub fn make_island(_hwnd: isize) -> anyhow::Result<()> { Ok(()) }
    pub fn make_popup(_hwnd: isize) -> anyhow::Result<()> { Ok(()) }
    pub fn make_click_through(_hwnd: isize) -> anyhow::Result<()> { Ok(()) }
    pub fn place(_hwnd: isize, _r: Rect) -> bool { false }
    pub fn raise(_hwnd: isize) {}
    pub fn is_above(_above: isize, _below: isize) -> bool { false }
    pub fn set_visible(_hwnd: isize, _visible: bool) {}
    pub fn rect(_hwnd: isize) -> Option<Rect> { None }
    pub fn remember(_hwnd: isize, _client: Rect) {}
    pub fn remembered(_hwnd: isize) -> Option<Rect> { None }
}

pub mod size {
    #[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
    pub enum DockSize {
        Small,
        #[default]
        Medium,
        Large,
        XLarge,
    }

    impl DockSize {
        pub const ALL: [DockSize; 4] = [DockSize::Small, DockSize::Medium, DockSize::Large, DockSize::XLarge];

        pub const fn factor(self) -> f32 {
            match self {
                DockSize::Small => 0.85,
                DockSize::Medium => 1.0,
                DockSize::Large => 1.2,
                DockSize::XLarge => 1.4,
            }
        }
    }

    pub fn sane(factor: f32) -> f32 {
        if factor.is_finite() && factor > 0.0 { factor.clamp(0.5, 3.0) } else { 1.0 }
    }

    pub fn unit(dpi_scale: f32, factor: f32) -> f32 {
        let dpi = if dpi_scale.is_finite() && dpi_scale > 0.0 { dpi_scale } else { 1.0 };
        dpi * sane(factor)
    }
}

pub mod size_live {
    use std::collections::VecDeque;
    use std::time::{Duration, Instant};

    pub const MIN: u16 = 500;
    pub const MAX: u16 = 1500;
    pub const STEP: u16 = 50;
    pub const DEFAULT: u16 = 1000;
    pub const POSITIONS: u8 = ((MAX - MIN) / STEP) as u8;

    pub fn factor(permille: u16) -> f32 {
        f32::from(permille) / 1000.0
    }

    pub fn from_number(v: f64) -> u16 {
        if v.is_nan() {
            return DEFAULT;
        }
        (v * 1000.0).round().clamp(f64::from(MIN), f64::from(MAX)) as u16
    }

    pub fn clamp(permille: u16) -> u16 {
        permille.clamp(MIN, MAX)
    }

    pub fn from_legacy_name(name: &str) -> Option<u16> {
        match name.trim().to_ascii_lowercase().as_str() {
            "small" => Some(850),
            "medium" => Some(DEFAULT),
            "large" => Some(1200),
            "xlarge" => Some(1400),
            _ => None,
        }
    }

    pub fn legacy_name(permille: u16) -> Option<&'static str> {
        match permille {
            850 => Some("small"),
            DEFAULT => Some("medium"),
            1200 => Some("large"),
            1400 => Some("xlarge"),
            _ => None,
        }
    }

    pub fn position_of(permille: u16) -> u8 {
        ((clamp(permille) - MIN + STEP / 2) / STEP) as u8
    }

    pub fn at_position(position: u8) -> u16 {
        MIN + STEP * u16::from(position.min(POSITIONS))
    }

    pub fn percent_text(permille: u16, turkish: bool) -> String {
        let percent = (u32::from(permille) + 5) / 10;
        if turkish { format!("%{percent}") } else { format!("{percent}%") }
    }

    pub fn fit_to_width(permille: u16, _work_width_logical: f32) -> u16 {
        clamp(permille)
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub struct Msg {
        pub stamp: u64,
        pub permille: u16,
        pub released: bool,
    }

    pub fn message(m: Msg) -> String {
        format!("size {} {} {}", m.stamp, m.permille, u8::from(m.released))
    }

    pub fn parse_message(line: &str) -> Option<Msg> {
        let mut it = line.split_whitespace();
        if it.next()? != "size" {
            return None;
        }
        let stamp = it.next()?.parse::<u64>().ok()?;
        let permille = clamp(it.next()?.parse::<u16>().ok()?);
        let released = match it.next()? {
            "0" => false,
            "1" => true,
            _ => return None,
        };
        it.next().is_none().then_some(Msg { stamp, permille, released })
    }

    #[derive(Default)]
    pub struct Outbox {
        queue: VecDeque<Msg>,
    }

    impl Outbox {
        pub const fn new() -> Outbox {
            Outbox { queue: VecDeque::new() }
        }

        pub fn push(&mut self, m: Msg) {
            if self.queue.back().is_some_and(|last| !last.released) {
                self.queue.pop_back();
            }
            self.queue.push_back(m);
        }

        pub fn pop(&mut self) -> Option<Msg> {
            self.queue.pop_front()
        }

        pub fn len(&self) -> usize {
            self.queue.len()
        }

        pub fn is_empty(&self) -> bool {
            self.queue.is_empty()
        }
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub struct Redo {
        pub environment: bool,
        pub windows: bool,
        pub close_panels: bool,
        pub tray_strip: bool,
        pub reserved_band: bool,
        pub icons: bool,
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum Step {
        Environment,
        ClosePanels,
        TrayStrip,
        Windows,
        ReservedBand,
        Icons,
    }

    impl Redo {
        pub fn steps(self) -> Vec<Step> {
            [
                (self.environment, Step::Environment),
                (self.close_panels, Step::ClosePanels),
                (self.tray_strip, Step::TrayStrip),
                (self.windows, Step::Windows),
                (self.reserved_band, Step::ReservedBand),
                (self.icons, Step::Icons),
            ]
            .into_iter()
            .filter_map(|(on, step)| on.then_some(step))
            .collect()
        }
    }

    pub const WHILE_DRAGGING: Redo = Redo { environment: true, windows: true, close_panels: true, tray_strip: true, reserved_band: false, icons: false };
    pub const AT_REST: Redo = Redo { environment: false, windows: false, close_panels: false, tray_strip: false, reserved_band: true, icons: true };
    pub const FROM_FILE: Redo = Redo {
        environment: WHILE_DRAGGING.environment || AT_REST.environment,
        windows: WHILE_DRAGGING.windows || AT_REST.windows,
        close_panels: WHILE_DRAGGING.close_panels || AT_REST.close_panels,
        tray_strip: WHILE_DRAGGING.tray_strip || AT_REST.tray_strip,
        reserved_band: WHILE_DRAGGING.reserved_band || AT_REST.reserved_band,
        icons: WHILE_DRAGGING.icons || AT_REST.icons,
    };
    pub const FRAME: Duration = Duration::from_millis(16);
    pub const IDLE: Duration = Duration::from_millis(600);
    pub const HOLD: Duration = Duration::from_millis(1500);
    pub const STAMP_SKEW: u64 = 5_000;

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum Act {
        Layout(u16),
        Settle(u16),
    }

    impl Act {
        pub fn redo(self) -> Redo {
            match self {
                Act::Layout(_) => WHILE_DRAGGING,
                Act::Settle(_) => AT_REST,
            }
        }
    }

    #[derive(Clone, Debug, PartialEq, Eq, Default)]
    pub struct Out {
        pub acts: Vec<Act>,
        pub wake: Option<Duration>,
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum File {
        Keep { recheck: Option<Duration> },
        Take { settle: bool },
    }

    pub struct Live {
        stamp: u64,
        wanted: u16,
        laid_at: u16,
        dirty: bool,
        last_layout: Option<Instant>,
        idle_at: Option<Instant>,
        last_msg: Option<Instant>,
        armed: Option<Instant>,
        recheck_asked: bool,
    }

    impl Live {
        pub fn new(at: u16) -> Live {
            let at = clamp(at);
            Live { stamp: 0, wanted: at, laid_at: at, dirty: false, last_layout: None, idle_at: None, last_msg: None, armed: None, recheck_asked: false }
        }

        pub fn laid_at(&self) -> u16 {
            self.laid_at
        }

        pub fn message(&mut self, now: Instant, m: Msg) -> Out {
            if m.stamp <= self.stamp && self.stamp - m.stamp <= STAMP_SKEW {
                return Out::default();
            }
            self.stamp = m.stamp;
            self.wanted = clamp(m.permille);
            self.last_msg = Some(now);
            let mut acts = Vec::new();
            if m.released {
                self.idle_at = None;
                self.lay_out(now, &mut acts);
                self.settle(&mut acts);
                return Out { acts, wake: None };
            }
            self.idle_at = Some(now + IDLE);
            if self.layout_due(now) {
                self.lay_out(now, &mut acts);
            }
            Out { acts, wake: None }
        }

        pub fn tick(&mut self, now: Instant) -> Out {
            self.armed = None;
            let mut acts = Vec::new();
            if self.layout_due(now) {
                self.lay_out(now, &mut acts);
            }
            if self.idle_at.is_some_and(|i| now >= i) && self.laid_at == self.wanted {
                self.idle_at = None;
                self.settle(&mut acts);
            }
            Out { acts, wake: None }
        }

        pub fn file(&mut self, now: Instant, from_file: u16) -> File {
            if let Some(since) = self.last_msg.map(|t| now.saturating_duration_since(t)).filter(|since| *since < HOLD) {
                let recheck = (!self.recheck_asked).then(|| {
                    self.recheck_asked = true;
                    HOLD - since + Duration::from_millis(50)
                });
                return File::Keep { recheck };
            }
            let from_file = clamp(from_file);
            let settle = self.laid_at == from_file && self.dirty;
            self.wanted = from_file;
            self.laid_at = from_file;
            self.dirty = false;
            self.idle_at = None;
            File::Take { settle }
        }

        pub fn recheck_fired(&mut self) {
            self.recheck_asked = false;
        }

        pub fn dragging(&self) -> bool {
            self.dirty
        }

        fn layout_due(&self, now: Instant) -> bool {
            self.laid_at != self.wanted && self.last_layout.is_none_or(|t| now.saturating_duration_since(t) >= FRAME)
        }

        fn lay_out(&mut self, now: Instant, acts: &mut Vec<Act>) {
            if self.laid_at != self.wanted {
                acts.push(Act::Layout(self.wanted));
                self.laid_at = self.wanted;
                self.dirty = true;
                self.last_layout = Some(now);
            }
        }

        fn settle(&mut self, acts: &mut Vec<Act>) {
            if self.dirty {
                acts.push(Act::Settle(self.wanted));
                self.dirty = false;
            }
        }
    }
}

pub mod startlist {
    use std::cmp::Ordering;
    use crate::apps::App;

    const TURKISH: &str = "abcçdefgğhıijklmnoöpqrsştuüvwxyz";

    fn rank(c: char, turkish: bool) -> u32 {
        let lower = fold_case(c, turkish);
        if let Some(i) = if turkish { TURKISH.chars().position(|a| a == lower) } else { None } {
            return 1_000 + i as u32;
        }
        if lower.is_ascii_digit() {
            return 500 + lower as u32 - '0' as u32;
        }
        if lower.is_alphabetic() {
            let base = strip_accent(lower);
            if base.is_ascii_lowercase() {
                let i = if turkish { TURKISH.chars().position(|a| a == base).unwrap_or(0) } else { base as usize - 'a' as usize };
                return 1_000 + i as u32;
            }
            return 2_000 + lower as u32;
        }
        (lower as u32).min(499)
    }

    fn fold_case(c: char, turkish: bool) -> char {
        match (c, turkish) {
            ('I', true) => 'ı',
            ('İ', _) => 'i',
            _ => c.to_lowercase().next().unwrap_or(c),
        }
    }

    fn strip_accent(c: char) -> char {
        match c {
            'à' | 'á' | 'â' | 'ã' | 'ä' | 'å' => 'a',
            'ç' => 'c',
            'è' | 'é' | 'ê' | 'ë' => 'e',
            'ì' | 'í' | 'î' | 'ï' | 'ı' => 'i',
            'ñ' => 'n',
            'ò' | 'ó' | 'ô' | 'õ' | 'ö' | 'ø' => 'o',
            'ù' | 'ú' | 'û' | 'ü' => 'u',
            'ý' | 'ÿ' => 'y',
            'ş' => 's',
            'ğ' => 'g',
            other => other,
        }
    }

    pub fn key(name: &str, turkish: bool) -> Vec<u32> {
        name.trim().chars().map(|c| rank(c, turkish)).collect()
    }

    pub fn compare(a: &str, b: &str, turkish: bool) -> Ordering {
        key(a, turkish)
            .cmp(&key(b, turkish))
            .then_with(|| a.to_lowercase().cmp(&b.to_lowercase()))
            .then_with(|| a.cmp(b))
    }

    pub fn sort_apps(apps: &mut [App], turkish: bool) {
        apps.sort_by_cached_key(|a| (key(&a.name, turkish), a.name.to_lowercase(), a.name.clone()));
    }

    pub fn header_of(name: &str, turkish: bool) -> String {
        let Some(c) = name.trim().chars().next() else { return "&".into() };
        let r = rank(c, turkish);
        if (1_000..2_000).contains(&r) {
            let letter = if turkish { TURKISH.chars().nth((r - 1_000) as usize).unwrap_or(c) } else { char::from_u32('a' as u32 + r - 1_000).unwrap_or(c) };
            return upper(letter, turkish).to_string();
        }
        if r >= 2_000 {
            return c.to_uppercase().next().unwrap_or(c).to_string();
        }
        if (500..510).contains(&r) { "#".into() } else { "&".into() }
    }

    fn upper(c: char, turkish: bool) -> char {
        match (c, turkish) {
            ('i', true) => 'İ',
            ('ı', _) => 'I',
            _ => c.to_uppercase().next().unwrap_or(c),
        }
    }

    #[derive(Clone, Debug, PartialEq, Eq)]
    pub enum Row {
        Header(String),
        App(usize),
    }

    pub fn rows(sorted: &[App], turkish: bool) -> Vec<Row> {
        let mut out = Vec::with_capacity(sorted.len() + 32);
        let mut last: Option<String> = None;
        for (i, a) in sorted.iter().enumerate() {
            let h = header_of(&a.name, turkish);
            if last.as_ref() != Some(&h) {
                out.push(Row::Header(h.clone()));
                last = Some(h);
            }
            out.push(Row::App(i));
        }
        out
    }

    /// Index cells point to actual list rows, including the first non-Latin group.
    pub fn jump_index(rows: &[Row], turkish: bool) -> Vec<(char, Option<usize>)> {
        let letters = if turkish { "ABCÇDEFGĞHIİJKLMNOÖPRSŞTUÜVYZ" } else { "ABCDEFGHIJKLMNOPQRSTUVWXYZ" };
        let mut cells: Vec<_> = "&#".chars().chain(letters.chars()).chain(['🌐']).map(|c| (c, None)).collect();
        let other = cells.len() - 1;
        for (i, row) in rows.iter().enumerate() {
            if let Row::Header(header) = row {
                let slot = cells[..other].iter().position(|(c, _)| header.starts_with(*c)).unwrap_or(other);
                cells[slot].1.get_or_insert(i);
            }
        }
        cells
    }

    pub fn row_of_app(rows: &[Row], app: usize) -> Option<usize> {
        rows.iter().position(|r| *r == Row::App(app))
    }

    pub fn last_visible_app(rows: &[Row], top_px: f32, viewport_px: f32, row_px: f32) -> Option<usize> {
        if !(row_px > 0.0 && viewport_px >= row_px && top_px.is_finite() && viewport_px.is_finite()) || rows.is_empty() {
            return None;
        }
        let n = (((top_px.max(0.0) + viewport_px) / row_px + 1e-3).floor() as usize).min(rows.len());
        rows[..n].iter().rev().find_map(|r| match r {
            Row::App(j) => Some(*j),
            Row::Header(_) => None,
        })
    }

    pub const GRID_COLS: usize = 6;

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum Cursor {
        Pin(usize),
        App(usize),
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum Move {
        Left,
        Right,
        Up,
        Down,
        PageUp,
        PageDown,
    }

    pub const PAGE: usize = 8;

    pub fn step(cur: Option<Cursor>, mv: Move, pins: usize, apps: usize) -> Option<Cursor> {
        let first = || if pins > 0 { Some(Cursor::Pin(0)) } else if apps > 0 { Some(Cursor::App(0)) } else { None };
        let Some(cur) = cur else {
            return match mv {
                Move::Down | Move::Right | Move::PageDown => first(),
                _ => None,
            };
        };
        match cur {
            Cursor::Pin(i) => {
                let i = i.min(pins.saturating_sub(1));
                Some(match mv {
                    Move::Left => Cursor::Pin(i.saturating_sub(1)),
                    Move::Right => Cursor::Pin((i + 1).min(pins.saturating_sub(1))),
                    Move::Up | Move::PageUp => Cursor::Pin(if i >= GRID_COLS { i - GRID_COLS } else { i }),
                    Move::Down | Move::PageDown => {
                        if (i / GRID_COLS + 1) * GRID_COLS < pins {
                            Cursor::Pin((i + GRID_COLS).min(pins - 1))
                        } else if apps > 0 {
                            Cursor::App(0)
                        } else {
                            Cursor::Pin(i)
                        }
                    }
                })
            }
            Cursor::App(j) => {
                let j = j.min(apps.saturating_sub(1));
                Some(match mv {
                    Move::Left | Move::Right => Cursor::App(j),
                    Move::Up => {
                        if j > 0 {
                            Cursor::App(j - 1)
                        } else if pins > 0 {
                            Cursor::Pin(pins - 1)
                        } else {
                            Cursor::App(0)
                        }
                    }
                    Move::Down => Cursor::App((j + 1).min(apps.saturating_sub(1))),
                    Move::PageUp => Cursor::App(j.saturating_sub(PAGE)),
                    Move::PageDown => Cursor::App((j + PAGE).min(apps.saturating_sub(1))),
                })
            }
        }
    }

    pub fn step_results(selected: usize, up: bool, n: usize) -> usize {
        if n == 0 {
            0
        } else if up {
            (selected + n - 1) % n
        } else {
            (selected + 1) % n
        }
    }
}

pub mod startrecent {
    use std::path::{Path, PathBuf};
    use crate::toasts::Ago;

    pub const LIMIT: usize = 6;
    pub const SCAN: usize = 40;

    #[derive(Clone, Debug, PartialEq, Eq)]
    pub enum Source {
        File(PathBuf),
        App(String),
    }

    #[derive(Clone, Debug, PartialEq, Eq)]
    pub struct Candidate {
        pub name: String,
        pub source: Source,
        pub at_ms: i64,
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum When {
        Ago(Ago),
        Added,
    }

    #[derive(Clone, Debug, PartialEq, Eq)]
    pub struct Pick {
        pub name: String,
        pub source: Source,
        pub at_ms: i64,
        pub when: When,
    }

    pub fn choose(mut candidates: Vec<Candidate>, now_ms: i64, limit: usize, day_of: impl Fn(i64) -> i64, exists: impl Fn(&Candidate) -> bool) -> Vec<Pick> {
        candidates.sort_by(|a, b| b.at_ms.cmp(&a.at_ms).then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase())));
        let today = day_of(now_ms);
        let mut out: Vec<Pick> = Vec::new();
        for c in candidates {
            if out.len() >= limit {
                break;
            }
            if c.name.trim().is_empty() || c.at_ms <= 0 || !exists(&c) {
                continue;
            }
            let when = match c.source {
                Source::App(_) => When::Added,
                Source::File(_) => When::Ago(crate::toasts::ago((now_ms - c.at_ms) / 1000, today, day_of(c.at_ms))),
            };
            out.push(Pick { name: c.name, source: c.source, at_ms: c.at_ms, when });
        }
        out
    }

    pub fn list_links(dir: &Path, scan: usize) -> Vec<(i64, PathBuf)> {
        let Ok(rd) = std::fs::read_dir(dir) else { return Vec::new() };
        let mut links: Vec<(i64, PathBuf)> = rd
            .filter_map(Result::ok)
            .filter(|e| e.path().extension().is_some_and(|x| x.eq_ignore_ascii_case("lnk")))
            .filter_map(|e| {
                let t = e.metadata().ok()?.modified().ok()?.duration_since(std::time::UNIX_EPOCH).ok()?;
                Some((t.as_millis() as i64, e.path()))
            })
            .collect();
        links.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
        links.truncate(scan);
        links
    }

    pub fn candidates_from(links: &[(i64, PathBuf)], mut resolve: impl FnMut(&Path) -> Option<PathBuf>) -> Vec<Candidate> {
        let mut out: Vec<Candidate> = Vec::new();
        for (at_ms, link) in links {
            let Some(target) = resolve(link).filter(|t| !t.as_os_str().is_empty()) else { continue };
            let Some(name) = target.file_name().map(|n| n.to_string_lossy().into_owned()) else { continue };
            let source = Source::File(target);
            if out.iter().any(|c| c.source == source) {
                continue;
            }
            out.push(Candidate { name, source, at_ms: *at_ms });
        }
        out
    }

    pub fn is_local(_path: &Path) -> bool {
        false
    }

    pub fn still_there(c: &Candidate) -> bool {
        match &c.source {
            Source::File(p) => is_local(p) && std::fs::metadata(p).is_ok_and(|m| m.is_file()),
            Source::App(_) => true,
        }
    }

    pub fn recent_dir() -> Option<PathBuf> {
        std::env::var_os("APPDATA").map(|a| PathBuf::from(a).join("Microsoft").join("Windows").join("Recent"))
    }

    pub fn recent_tracking_on() -> bool {
        false
    }

    pub const BATCH: usize = 6;

    pub fn gather(links: &[(i64, PathBuf)], batch: usize, want: usize, mut resolve_batch: impl FnMut(&[(i64, PathBuf)]) -> Option<Vec<Candidate>>, exists: impl Fn(&Candidate) -> bool) -> Vec<Candidate> {
        let mut found: Vec<Candidate> = Vec::new();
        let mut there = 0usize;
        for chunk in links.chunks(batch.max(1)) {
            let Some(got) = resolve_batch(chunk) else { break };
            for c in got {
                if found.iter().any(|f| f.source == c.source) {
                    continue;
                }
                if exists(&c) {
                    there += 1;
                }
                found.push(c);
            }
            if there >= want {
                break;
            }
        }
        found
    }

    pub fn recent_candidates() -> Vec<Candidate> {
        Vec::new()
    }
}

pub mod status_order {
    pub const DEFAULT: &[&str] = &[];

    #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
    pub enum Status {
        Eject,
        Security,
        Language,
        Network,
        Volume,
        Battery,
        ImeMode,
    }

    impl Status {
        pub const ALL: [Status; 6] = [Status::Eject, Status::Security, Status::Language, Status::Network, Status::Volume, Status::Battery];

        pub fn key(self) -> &'static str {
            match self {
                Status::Eject => "eject",
                Status::Security => "security",
                Status::Language => "language",
                Status::Network => "network",
                Status::Volume => "volume",
                Status::Battery => "battery",
                Status::ImeMode => "ime-mode",
            }
        }

        pub fn from_key(key: &str) -> Option<Status> {
            Status::ALL.into_iter().find(|s| s.key() == key.trim())
        }
    }

    pub fn order(saved: &[String]) -> [Status; 6] {
        let mut out: Vec<Status> = Vec::with_capacity(6);
        for s in saved.iter().filter_map(|k| Status::from_key(k)).chain(Status::ALL) {
            if !out.contains(&s) {
                out.push(s);
            }
        }
        [out[0], out[1], out[2], out[3], out[4], out[5]]
    }

    pub fn is_hidden(hidden: &[String], which: Status) -> bool {
        hidden.iter().any(|k| Status::from_key(k) == Some(which))
    }

    pub fn shown(saved: &[String], hidden: &[String], removable: bool, languages: bool, battery: bool) -> Vec<Status> {
        order(saved)
            .into_iter()
            .filter(|s| !is_hidden(hidden, *s) && (*s != Status::Eject || removable) && (*s != Status::Language || languages) && (*s != Status::Battery || battery))
            .collect()
    }

    pub fn drawn(saved: &[String], hidden: &[String], removable: bool, languages: bool, mode: bool, battery: bool) -> Vec<Status> {
        let mut out = shown(saved, hidden, removable, languages || mode, battery);
        if let Some(at) = out.iter().position(|s| *s == Status::Language) {
            match (mode, languages) {
                (true, true) => out.insert(at, Status::ImeMode),
                (true, false) => out[at] = Status::ImeMode,
                (false, _) => {}
            }
        }
        out
    }

    pub fn moved(saved: &[String], which: Status, by: i32) -> Vec<String> {
        let mut all = order(saved).to_vec();
        if let Some(i) = all.iter().position(|s| *s == which) {
            let j = (i as i32 + by.signum()).clamp(0, all.len() as i32 - 1) as usize;
            all.swap(i, j);
        }
        all.into_iter().map(|s| s.key().to_string()).collect()
    }

    pub fn placed(saved: &[String], which: Status, to: usize) -> Vec<String> {
        let mut all: Vec<Status> = order(saved).into_iter().filter(|s| *s != which).collect();
        all.insert(to.min(all.len()), which);
        all.into_iter().map(|s| s.key().to_string()).collect()
    }

    pub fn drop_index(n: usize, first_left: i32, step: i32, button: i32, x: i32) -> usize {
        (0..n).filter(|&i| x > first_left + i as i32 * step + button / 2).count()
    }

    pub fn drop_moves(at: usize, insert: usize) -> bool {
        insert != at && insert != at + 1
    }

    pub fn dropped(saved: &[String], shown: &[Status], which: Status, insert: usize) -> Option<Vec<String>> {
        if shown.contains(&Status::ImeMode) {
            let pair = shown.contains(&Status::Language);
            let insert = if pair { shown[..insert.min(shown.len())].iter().filter(|s| **s != Status::ImeMode).count() } else { insert };
            let which = if which == Status::ImeMode { Status::Language } else { which };
            let shown: Vec<Status> = shown.iter().filter(|s| !pair || **s != Status::ImeMode).map(|s| if *s == Status::ImeMode { Status::Language } else { *s }).collect();
            return dropped(saved, &shown, which, insert);
        }
        let at = shown.iter().position(|s| *s == which)?;
        if !drop_moves(at, insert) {
            return None;
        }
        let before = order(saved).to_vec();
        let mut all: Vec<Status> = before.iter().copied().filter(|s| *s != which).collect();
        let pos = match shown.get(insert) {
            Some(next) => all.iter().position(|s| s == next)?,
            None => {
                let last = shown.iter().rev().find(|s| **s != which)?;
                all.iter().position(|s| s == last)? + 1
            }
        };
        all.insert(pos, which);
        (all != before).then(|| all.into_iter().map(|s| s.key().to_string()).collect())
    }

    pub fn with_hidden(hidden: &[String], which: Status, show: bool) -> Vec<String> {
        Status::ALL.into_iter().filter(|s| if *s == which { !show } else { is_hidden(hidden, *s) }).map(|s| s.key().to_string()).collect()
    }
}

pub mod startuser {
    use crate::thumbs::Bgra;

    pub const SIZES: [u32; 11] = [32, 40, 48, 64, 96, 192, 208, 240, 424, 448, 1080];

    pub fn key_path(sid: &str) -> String {
        format!(r"SOFTWARE\Microsoft\Windows\CurrentVersion\AccountPicture\Users\{sid}")
    }

    pub fn value_name(size: u32) -> String {
        format!("Image{size}")
    }

    pub fn order(available: &[u32], want: u32) -> Vec<u32> {
        let mut out: Vec<u32> = Vec::new();
        let mut up: Vec<u32> = available.iter().copied().filter(|s| *s >= want).collect();
        up.sort_unstable();
        up.dedup();
        out.extend(up);
        let mut down: Vec<u32> = available.iter().copied().filter(|s| *s < want).collect();
        down.sort_unstable_by(|a, b| b.cmp(a));
        down.dedup();
        out.extend(down);
        out
    }

    pub fn is_picture_name(path: &str) -> bool {
        let lower = path.to_ascii_lowercase();
        [".jpg", ".jpeg", ".png", ".bmp"].iter().any(|e| lower.ends_with(e))
    }

    pub fn square_crop(w: u32, h: u32) -> (u32, u32, u32) {
        let side = w.min(h);
        ((w - side) / 2, (h - side) / 2, side)
    }

    pub fn decode_square(_bytes: &[u8], _px: u32) -> Option<Bgra> {
        None
    }

    pub fn current_sid() -> Option<String> {
        None
    }

    pub fn account_picture(_px: u32) -> Option<Bgra> {
        None
    }
}

pub mod clock {
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub struct ClockTime {
        pub year: u16,
        pub month: u8,
        pub day: u8,
        pub hour: u8,
        pub minute: u8,
        pub second: u8,
        pub millisecond: u16,
    }

    #[derive(Clone, Debug, PartialEq, Eq)]
    pub struct ClockLines {
        pub time: String,
        pub date: String,
    }

    #[derive(Clone, Debug, PartialEq, Eq)]
    pub struct ClockFormats {
        pub time: String,
        pub date: String,
        pub am: String,
        pub pm: String,
    }

    impl Default for ClockFormats {
        fn default() -> Self {
            ClockFormats { time: "HH:mm".into(), date: "dd.MM.yyyy".into(), am: "AM".into(), pm: "PM".into() }
        }
    }

    #[derive(Clone, Debug, PartialEq, Eq)]
    pub struct LocaleNames {
        pub days_full: [String; 7],
        pub days_short: [String; 7],
        pub months_full: [String; 12],
        pub months_short: [String; 12],
    }

    impl Default for LocaleNames {
        fn default() -> Self {
            Self {
                days_full: ["Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday", "Sunday"].map(String::from),
                days_short: ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"].map(String::from),
                months_full: ["January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December"].map(String::from),
                months_short: ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"].map(String::from),
            }
        }
    }

    pub fn weekday_mon0(year: u16, month: u8, day: u8) -> usize {
        const T: [i32; 12] = [0, 3, 2, 5, 0, 3, 5, 1, 4, 6, 2, 4];
        let m = (month as usize).clamp(1, 12);
        let d = i32::from(day.clamp(1, 31));
        let mut y = i32::from(year);
        if m < 3 {
            y -= 1;
        }
        let sun0 = (y + y / 4 - y / 100 + y / 400 + T[m - 1] + d).rem_euclid(7) as usize;
        (sun0 + 6) % 7
    }

    pub fn format_pattern(pattern: &str, t: &ClockTime, am: &str, pm: &str) -> String {
        format_pattern_named(pattern, t, am, pm, None)
    }

    pub fn format_pattern_named(pattern: &str, t: &ClockTime, am: &str, pm: &str, names: Option<&LocaleNames>) -> String {
        let chars: Vec<char> = pattern.chars().collect();
        let mut out = String::new();
        let mut i = 0;
        while i < chars.len() {
            let c = chars[i];
            if c == '\'' {
                i += 1;
                while i < chars.len() {
                    if chars[i] == '\'' {
                        if chars.get(i + 1) == Some(&'\'') {
                            out.push('\'');
                            i += 2;
                            continue;
                        }
                        i += 1;
                        break;
                    }
                    out.push(chars[i]);
                    i += 1;
                }
                continue;
            }
            if !matches!(c, 'd' | 'M' | 'y' | 'h' | 'H' | 'm' | 's' | 't') {
                out.push(c);
                i += 1;
                continue;
            }
            let mut n = 1;
            while chars.get(i + n) == Some(&c) {
                n += 1;
            }
            let hour12 = if t.hour.is_multiple_of(12) { 12 } else { t.hour % 12 };
            let two = |v: u32| format!("{v:02}");
            match c {
                'd' => match (n, names) {
                    (1, _) => out.push_str(&t.day.to_string()),
                    (3, Some(ln)) => out.push_str(&ln.days_short[weekday_mon0(t.year, t.month, t.day)]),
                    (4.., Some(ln)) => out.push_str(&ln.days_full[weekday_mon0(t.year, t.month, t.day)]),
                    _ => out.push_str(&two(t.day as u32)),
                },
                'M' => match (n, names) {
                    (1, _) => out.push_str(&t.month.to_string()),
                    (3, Some(ln)) => out.push_str(&ln.months_short[(t.month as usize).clamp(1, 12) - 1]),
                    (4.., Some(ln)) => out.push_str(&ln.months_full[(t.month as usize).clamp(1, 12) - 1]),
                    _ => out.push_str(&two(t.month as u32)),
                },
                'y' => match n {
                    1 => out.push_str(&(t.year % 100).to_string()),
                    2 => out.push_str(&two((t.year % 100) as u32)),
                    _ => out.push_str(&format!("{:04}", t.year)),
                },
                'h' => out.push_str(&if n == 1 { hour12.to_string() } else { two(hour12 as u32) }),
                'H' => out.push_str(&if n == 1 { t.hour.to_string() } else { two(t.hour as u32) }),
                'm' => out.push_str(&if n == 1 { t.minute.to_string() } else { two(t.minute as u32) }),
                's' => out.push_str(&if n == 1 { t.second.to_string() } else { two(t.second as u32) }),
                't' => {
                    let word = if t.hour < 12 { am } else { pm };
                    if n == 1 {
                        out.extend(word.chars().next());
                    } else {
                        out.push_str(word);
                    }
                }
                _ => {}
            }
            i += n;
        }
        out
    }

    pub fn lines(t: &ClockTime, f: &ClockFormats) -> ClockLines {
        ClockLines { time: format_pattern(&f.time, t, &f.am, &f.pm), date: format_pattern(&f.date, t, &f.am, &f.pm) }
    }

    pub fn ms_until_next_minute(t: &ClockTime) -> u32 {
        let into = t.second as u32 * 1000 + t.millisecond as u32;
        (60_000 - into.min(59_999)).max(1)
    }

    #[derive(Clone)]
    pub struct OtherClock {
        pub name: String,
    }

    pub fn other_clocks() -> Vec<OtherClock> {
        Vec::new()
    }

    impl OtherClock {
        pub fn now(&self) -> Option<ClockTime> {
            None
        }
    }

    pub fn local_time() -> ClockTime {
        use chrono::{Datelike, Local, Timelike};
        let now = Local::now();
        ClockTime {
            year: now.year().clamp(0, u16::MAX as i32) as u16,
            month: now.month() as u8,
            day: now.day() as u8,
            hour: now.hour() as u8,
            minute: now.minute() as u8,
            second: now.second() as u8,
            millisecond: (now.nanosecond() / 1_000_000) as u16,
        }
    }

    pub fn system_formats() -> ClockFormats {
        ClockFormats::default()
    }

    pub fn long_date() -> Option<String> {
        None
    }

    pub fn locale_names() -> LocaleNames {
        LocaleNames::default()
    }

    pub fn system_lines(seconds: bool) -> ClockLines {
        let mut f = system_formats();
        if seconds {
            f.time = "HH:mm:ss".into();
        }
        lines(&local_time(), &f)
    }
}

pub mod calendar {
    pub const MIN_YEAR: i32 = 1900;
    pub const MAX_YEAR: i32 = 2100;

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum Lang {
        Tr,
        En,
        Es,
        Locale(&'static str),
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
    pub struct Date {
        pub year: i32,
        pub month: u8,
        pub day: u8,
    }

    pub fn is_leap(year: i32) -> bool {
        (year % 4 == 0 && year % 100 != 0) || year % 400 == 0
    }

    pub fn days_in_month(year: i32, month: u8) -> u8 {
        match month {
            1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
            4 | 6 | 9 | 11 => 30,
            2 if is_leap(year) => 29,
            2 => 28,
            _ => 0,
        }
    }

    pub fn days_from_civil(year: i32, month: u8, day: u8) -> i64 {
        let y = i64::from(year) - i64::from(month <= 2);
        let era = y.div_euclid(400);
        let yoe = y.rem_euclid(400);
        let m = i64::from(month);
        let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + i64::from(day) - 1;
        let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
        era * 146_097 + doe - 719_468
    }

    pub fn civil_from_days(days: i64) -> (i32, u8, u8) {
        let z = days + 719_468;
        let era = z.div_euclid(146_097);
        let doe = z.rem_euclid(146_097);
        let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
        let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
        let mp = (5 * doy + 2) / 153;
        let day = (doy - (153 * mp + 2) / 5 + 1) as u8;
        let month = (if mp < 10 { mp + 3 } else { mp - 9 }) as u8;
        let year = (yoe + era * 400 + i64::from(month <= 2)) as i32;
        (year, month, day)
    }

    impl Date {
        pub fn new(year: i32, month: u8, day: u8) -> Option<Date> {
            ((1..=12).contains(&month) && day >= 1 && day <= days_in_month(year, month)).then_some(Date { year, month, day })
        }

        pub fn first() -> Date {
            Date { year: MIN_YEAR, month: 1, day: 1 }
        }

        pub fn last() -> Date {
            Date { year: MAX_YEAR, month: 12, day: 31 }
        }

        pub fn days(self) -> i64 {
            days_from_civil(self.year, self.month, self.day)
        }

        pub fn from_days(days: i64) -> Date {
            let (year, month, day) = civil_from_days(days);
            Date { year, month, day }
        }

        pub fn weekday(self) -> u8 {
            (self.days() + 3).rem_euclid(7) as u8
        }

        pub fn add_days(self, n: i64) -> Date {
            Date::from_days(self.days() + n).clamped()
        }

        pub fn add_months(self, n: i32) -> Date {
            let index = self.year * 12 + i32::from(self.month) - 1 + n;
            let (year, month) = (index.div_euclid(12), (index.rem_euclid(12) + 1) as u8);
            let day = self.day.min(days_in_month(year, month));
            Date { year, month, day }.clamped()
        }

        pub fn clamped(self) -> Date {
            if self < Date::first() {
                Date::first()
            } else if self > Date::last() {
                Date::last()
            } else {
                self
            }
        }
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub struct Cell {
        pub date: Date,
        pub in_month: bool,
        pub today: bool,
    }

    pub type Grid = [[Cell; 7]; 6];

    pub fn month_grid(year: i32, month: u8, first_dow: u8, today: Option<Date>) -> Grid {
        let month = month.clamp(1, 12);
        let first = Date { year, month, day: 1 };
        let back = i64::from((first.weekday() + 7 - first_dow % 7) % 7);
        let start = first.days() - back;
        std::array::from_fn(|row| {
            std::array::from_fn(|col| {
                let date = Date::from_days(start + (row * 7 + col) as i64);
                Cell { date, in_month: date.year == year && date.month == month, today: today == Some(date) }
            })
        })
    }

    pub fn parse_first_dow(text: &str) -> u8 {
        text.trim().parse::<u8>().ok().filter(|n| *n <= 6).unwrap_or(0)
    }

    pub fn column_weekdays(first_dow: u8) -> [u8; 7] {
        std::array::from_fn(|i| (first_dow % 7 + i as u8) % 7)
    }

    const MONTHS_TR: [&str; 12] = ["Ocak", "Şubat", "Mart", "Nisan", "Mayıs", "Haziran", "Temmuz", "Ağustos", "Eylül", "Ekim", "Kasım", "Aralık"];
    const MONTHS_EN: [&str; 12] = ["January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December"];
    const DAYS_TR: [&str; 7] = ["Pazartesi", "Salı", "Çarşamba", "Perşembe", "Cuma", "Cumartesi", "Pazar"];
    const DAYS_EN: [&str; 7] = ["Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday", "Sunday"];
    const DAYS_SHORT_TR: [&str; 7] = ["Pt", "Sa", "Ça", "Pe", "Cu", "Ct", "Pz"];
    const DAYS_SHORT_EN: [&str; 7] = ["Mo", "Tu", "We", "Th", "Fr", "Sa", "Su"];
    const MONTHS_ES: [&str; 12] = ["Enero", "Febrero", "Marzo", "Abril", "Mayo", "Junio", "Julio", "Agosto", "Septiembre", "Octubre", "Noviembre", "Diciembre"];
    const DAYS_ES: [&str; 7] = ["Lunes", "Martes", "Miércoles", "Jueves", "Viernes", "Sábado", "Domingo"];
    const DAYS_SHORT_ES: [&str; 7] = ["Lu", "Ma", "Mi", "Ju", "Vi", "Sá", "Do"];

    pub fn month_name(month: u8, lang: Lang) -> &'static str {
        let table = match lang {
            Lang::Tr => &MONTHS_TR,
            Lang::Es => &MONTHS_ES,
            Lang::En | Lang::Locale(_) => &MONTHS_EN,
        };
        table.get(usize::from(month).wrapping_sub(1)).copied().unwrap_or("")
    }

    pub fn day_name(weekday: u8, lang: Lang) -> &'static str {
        let table = match lang {
            Lang::Tr => &DAYS_TR,
            Lang::Es => &DAYS_ES,
            Lang::En | Lang::Locale(_) => &DAYS_EN,
        };
        table.get(usize::from(weekday)).copied().unwrap_or("")
    }

    pub fn day_short(weekday: u8, lang: Lang) -> &'static str {
        let table = match lang {
            Lang::Tr => &DAYS_SHORT_TR,
            Lang::Es => &DAYS_SHORT_ES,
            Lang::En | Lang::Locale(_) => &DAYS_SHORT_EN,
        };
        table.get(usize::from(weekday)).copied().unwrap_or("")
    }

    pub fn month_title(year: i32, month: u8, lang: Lang) -> String {
        format!("{} {}", month_name(month, lang), year)
    }

    pub fn long_date(d: Date, lang: Lang) -> String {
        match lang {
            Lang::Tr => format!("{} {} {} {}", d.day, month_name(d.month, lang), d.year, day_name(d.weekday(), lang)),
            Lang::En | Lang::Locale(_) => format!("{}, {} {}, {}", day_name(d.weekday(), lang), month_name(d.month, lang), d.day, d.year),
            Lang::Es => format!("{}, {} de {} de {}", day_name(d.weekday(), lang), d.day, month_name(d.month, lang).to_lowercase(), d.year),
        }
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum Key {
        Left,
        Right,
        Up,
        Down,
        PageUp,
        PageDown,
        Home,
    }

    impl Key {
        pub fn from_name(name: &str) -> Option<Key> {
            Some(match name {
                "left" => Key::Left,
                "right" => Key::Right,
                "up" => Key::Up,
                "down" => Key::Down,
                "pageup" => Key::PageUp,
                "pagedown" => Key::PageDown,
                "home" => Key::Home,
                _ => return None,
            })
        }
    }

    pub fn key_target(chosen: Date, key: Key, today: Date) -> Date {
        match key {
            Key::Left => chosen.add_days(-1),
            Key::Right => chosen.add_days(1),
            Key::Up => chosen.add_days(-7),
            Key::Down => chosen.add_days(7),
            Key::PageUp => chosen.add_months(-1),
            Key::PageDown => chosen.add_months(1),
            Key::Home => today.clamped(),
        }
    }

    pub fn first_day_of_week() -> u8 {
        0
    }

    pub fn with_seconds(pattern: &str) -> String {
        if pattern.contains('s') {
            return pattern.to_string();
        }
        let Some(at) = pattern.find("mm") else { return "HH:mm:ss".to_string() };
        let sep: String = pattern[..at].chars().rev().take_while(|c| !c.is_alphabetic()).collect::<Vec<_>>().into_iter().rev().collect();
        let sep = if sep.is_empty() { ":" } else { sep.as_str() };
        let end = at + 2;
        format!("{}{sep}ss{}", &pattern[..end], &pattern[end..])
    }

    pub fn long_time_pattern() -> String {
        "HH:mm:ss".to_string()
    }

    pub fn today() -> Date {
        let t = super::clock::local_time();
        Date { year: i32::from(t.year), month: t.month, day: t.day }.clamped()
    }
}

pub mod attention {
    use std::collections::HashSet;

    pub fn apply(set: &mut HashSet<isize>, code: usize, hwnd: isize, foreground: isize) -> bool {
        match code {
            0x8006 if hwnd != 0 && hwnd != foreground => set.insert(hwnd),
            2 | 4 | 0x8004 => set.remove(&hwnd),
            _ => false,
        }
    }

    pub fn wants(_hwnd: isize) -> bool {
        false
    }

    pub fn suppress_min_rect(_on: bool) {}

    pub fn start(_changed: impl Fn() + Send + Sync + 'static) {}
}

pub mod badges {
    use std::sync::Arc;
    use crate::trayhost::IconBitmap;

    pub const MSG_OVERLAY: u32 = 0x0400 + 79;

    #[derive(Clone, Debug)]
    pub struct Badge {
        pub picture: Arc<IconBitmap>,
        pub generation: u64,
    }

    pub fn taskband(wanted: bool, ours: isize, explorers: isize) -> isize {
        if wanted && ours != 0 { ours } else { explorers }
    }

    pub fn apply(badges: &mut std::collections::HashMap<isize, Badge>, hwnd: isize, picture: Option<IconBitmap>, generation: u64, alive: impl Fn(isize) -> bool) -> bool {
        let before = badges.len();
        badges.retain(|h, _| alive(*h));
        let mut changed = badges.len() != before;
        if hwnd == 0 {
            return changed;
        }
        match picture {
            Some(p) => {
                badges.insert(hwnd, Badge { picture: Arc::new(p), generation });
                changed = true;
            }
            None => changed |= badges.remove(&hwnd).is_some(),
        }
        changed
    }

    pub fn set_enabled(_on: bool) {}
    pub fn enabled() -> bool { false }
    pub fn on_change(_changed: impl Fn() + Send + Sync + 'static) {}
    pub fn overlay(_hwnd: isize, _picture: Option<IconBitmap>, _alive: impl Fn(isize) -> bool) {}
    pub fn clear() {}

    pub const MAX_SHARE: f32 = 0.75;
    pub const REDUCED_SHARE: f32 = 2.0 / 3.0;
    pub const MAX_FACTOR: u32 = 2;

    pub fn drawn(src: u32, icon_px: f32, available: u32) -> (u32, f32) {
        if src == 0 || !icon_px.is_finite() || icon_px <= 0.0 {
            return (1, src as f32);
        }
        let fits = (icon_px * MAX_SHARE / src as f32).floor() as u32;
        if fits == 0 {
            return (0, (icon_px * REDUCED_SHARE).round().max(1.0));
        }
        let k = fits.min(available.max(1));
        (k, (k * src) as f32)
    }

    pub fn repeated(p: &IconBitmap, k: u32) -> Option<IconBitmap> {
        let (w, h) = (p.width.checked_mul(k)?, p.height.checked_mul(k)?);
        let mut out = Vec::with_capacity((w * h * 4) as usize);
        for y in 0..h {
            let row = ((y / k) * p.width * 4) as usize;
            for x in 0..w {
                let o = row + ((x / k) * 4) as usize;
                out.extend_from_slice(p.bgra.get(o..o + 4)?);
            }
        }
        IconBitmap::new(w, h, out)
    }

    /// The picture `k` times larger, drawn smoothly (Catmull-Rom), for a badge shown on an icon that has grown (issue 3051).
    pub fn enlarged(p: &IconBitmap, k: u32) -> Option<IconBitmap> {
        if k <= 1 {
            return repeated(p, 1);
        }
        let (w, h) = (p.width.checked_mul(k)?, p.height.checked_mul(k)?);
        let mut pre = p.bgra.clone();
        for px in pre.chunks_exact_mut(4) {
            let a = px[3] as u32;
            for c in &mut px[..3] {
                *c = ((*c as u32 * a + 127) / 255) as u8;
            }
        }
        let src = image::RgbaImage::from_raw(p.width, p.height, pre)?;
        let mut out = image::imageops::resize(&src, w, h, image::imageops::FilterType::CatmullRom).into_raw();
        for px in out.chunks_exact_mut(4) {
            let a = px[3] as u32;
            if a == 0 {
                px[..3].fill(0);
            } else {
                for c in &mut px[..3] {
                    *c = ((*c as u32 * 255 + a / 2) / a).min(255) as u8;
                }
            }
        }
        IconBitmap::new(w, h, out)
    }

    pub fn of(_windows: &[isize]) -> Option<Badge> {
        None
    }
}

pub mod appmenu {
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum Fixed {
        Open,
        RunAsAdmin,
        OpenLocation,
        Pin,
        Unpin,
        PinStart,
        UnpinStart,
        Properties,
        MoveToMonitor(u32),
        FitToScreen,
        CloseWindow,
        CloseAll(usize),
        EndTask,
    }

    pub fn fixed_rows(can_start: bool, on_disk: bool, can_pin: bool, pinned: bool, windows: usize, can_end: bool) -> Vec<Fixed> {
        let mut rows = Vec::new();
        if can_start {
            rows.push(Fixed::Open);
        }
        if can_start && on_disk {
            rows.push(Fixed::RunAsAdmin);
        }
        if on_disk {
            rows.push(Fixed::OpenLocation);
        }
        if pinned {
            rows.push(Fixed::Unpin);
        } else if can_pin {
            rows.push(Fixed::Pin);
        }
        if on_disk {
            rows.push(Fixed::Properties);
        }
        match windows {
            0 => {}
            1 => rows.push(Fixed::CloseWindow),
            n => rows.push(Fixed::CloseAll(n)),
        }
        if windows > 0 && can_end {
            rows.push(Fixed::EndTask);
        }
        rows
    }

    pub fn with_start_row(mut rows: Vec<Fixed>, start: Option<bool>) -> Vec<Fixed> {
        let Some(pinned) = start else { return rows };
        let row = if pinned { Fixed::UnpinStart } else { Fixed::PinStart };
        let at = rows.iter().position(|r| matches!(r, Fixed::Pin | Fixed::Unpin)).or_else(|| rows.iter().position(|r| matches!(r, Fixed::Open)));
        rows.insert(at.map_or(0, |i| i + 1), row);
        rows
    }

    pub fn with_window_rows(mut rows: Vec<Fixed>, monitors: &[u32]) -> Vec<Fixed> {
        let on_monitors = monitors.iter().map(|n| Fixed::MoveToMonitor(*n));
        match rows.iter().position(|r| matches!(r, Fixed::CloseWindow | Fixed::CloseAll(_))) {
            Some(at) => {
                rows.splice(at..at, on_monitors.chain(std::iter::once(Fixed::FitToScreen)));
            }
            None if rows.contains(&Fixed::Open) => rows.extend(on_monitors),
            None => {}
        }
        rows
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum RowId {
        Entry(usize, usize),
        Fixed(Fixed),
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub struct Shape {
        pub titled: bool,
        pub entries: usize,
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum Item {
        Header(usize),
        Row(RowId),
        Separator,
    }

    pub const WIDTH: f32 = 272.0;
    pub const ROW_H: f32 = 32.0;
    pub const HEADER_H: f32 = 26.0;
    pub const SEPARATOR_H: f32 = 9.0;
    pub const PAD: f32 = 6.0;
    pub const MAX_ENTRIES: usize = 10;

    pub fn fit_entries(sections: &[Shape], fixed: &[Fixed], room: f32) -> Vec<usize> {
        let mut counts: Vec<usize> = sections.iter().map(|s| s.entries.min(MAX_ENTRIES)).collect();
        let height = |counts: &[usize]| {
            let mut m = Menu::new(fixed.to_vec());
            m.set_sections(sections.iter().zip(counts).map(|(s, &n)| Shape { titled: s.titled, entries: n }).collect());
            m.height()
        };
        while height(&counts) > room {
            match counts.iter().rposition(|&n| n > 0) {
                Some(i) => counts[i] -= 1,
                None => break,
            }
        }
        counts
    }

    #[derive(Clone, Debug, PartialEq, Eq)]
    pub struct Menu {
        shapes: Vec<Shape>,
        fixed: Vec<Fixed>,
        hi: Option<RowId>,
    }

    impl Menu {
        pub fn new(fixed: Vec<Fixed>) -> Menu {
            Menu { shapes: Vec::new(), fixed, hi: None }
        }

        pub fn set_sections(&mut self, shapes: Vec<Shape>) {
            self.shapes = shapes.into_iter().filter(|s| s.entries > 0).collect();
            if matches!(self.hi, Some(RowId::Entry(..))) {
                self.hi = None;
            }
        }

        pub fn fixed(&self) -> &[Fixed] {
            &self.fixed
        }

        pub fn sections(&self) -> usize {
            self.shapes.len()
        }

        pub fn highlighted(&self) -> Option<RowId> {
            self.hi
        }

        pub fn rows(&self) -> Vec<RowId> {
            let mut rows = Vec::new();
            for (s, shape) in self.shapes.iter().enumerate() {
                rows.extend((0..shape.entries).map(|e| RowId::Entry(s, e)));
            }
            rows.extend(self.fixed.iter().map(|f| RowId::Fixed(*f)));
            rows
        }

        pub fn items(&self) -> Vec<Item> {
            let mut items = Vec::new();
            for (s, shape) in self.shapes.iter().enumerate() {
                if s > 0 {
                    items.push(Item::Separator);
                }
                if shape.titled {
                    items.push(Item::Header(s));
                }
                items.extend((0..shape.entries).map(|e| Item::Row(RowId::Entry(s, e))));
            }
            if !self.shapes.is_empty() && !self.fixed.is_empty() {
                items.push(Item::Separator);
            }
            items.extend(self.fixed.iter().map(|f| Item::Row(RowId::Fixed(*f))));
            items
        }

        pub fn height(&self) -> f32 {
            2.0 * PAD
                + self
                    .items()
                    .iter()
                    .map(|i| match i {
                        Item::Header(_) => HEADER_H,
                        Item::Row(_) => ROW_H,
                        Item::Separator => SEPARATOR_H,
                    })
                    .sum::<f32>()
        }

        pub fn step(&mut self, dir: i32) {
            let rows = self.rows();
            if rows.is_empty() {
                self.hi = None;
                return;
            }
            let n = rows.len() as i32;
            let at = self.hi.and_then(|h| rows.iter().position(|r| *r == h));
            let next = match (at, dir.signum()) {
                (None, d) if d < 0 => n - 1,
                (None, _) => 0,
                (Some(i), d) => (i as i32 + d).rem_euclid(n),
            };
            self.hi = Some(rows[next as usize]);
        }

        pub fn home(&mut self) {
            self.hi = self.rows().first().copied();
        }

        pub fn end(&mut self) {
            self.hi = self.rows().last().copied();
        }

        pub fn hover(&mut self, row: Option<RowId>) {
            if row.is_some() || self.hi.is_some() {
                self.hi = row.filter(|r| self.rows().contains(r));
            }
        }
    }

    pub const MAX_DESCRIPTION_NAME: usize = 40;

    pub fn menu_name(pinned: bool, current: &str, display: Option<&str>, description: Option<&str>) -> String {
        if pinned && !current.trim().is_empty() {
            return current.to_string();
        }
        let usable = |s: Option<&str>, max: usize| s.map(str::trim).filter(|s| !s.is_empty() && s.chars().count() <= max).map(str::to_string);
        usable(display, 80).or_else(|| usable(description, MAX_DESCRIPTION_NAME)).unwrap_or_else(|| current.to_string())
    }

    pub fn better_name(pinned: bool, current: &str, display: Option<&str>, description: Option<&str>) -> Option<String> {
        let name = menu_name(pinned, current, display, description);
        (name != current).then_some(name)
    }
}

pub mod empty_spot {
    pub type Box4 = [f32; 4];

    pub fn contains(r: Box4, point: (f32, f32)) -> bool {
        point.0 >= r[0] && point.0 < r[0] + r[2] && point.1 >= r[1] && point.1 < r[1] + r[3]
    }

    pub fn in_glass(_glass: Box4, _radius: f32, _point: (f32, f32)) -> bool {
        false
    }

    pub fn is_empty(glass: Box4, radius: f32, controls: &[Box4], point: (f32, f32)) -> bool {
        in_glass(glass, radius, point) && !controls.iter().any(|c| contains(*c, point))
    }
}

pub mod covered {
    use super::layout::Rect;

    pub fn meets(a: Rect, b: Rect) -> bool {
        a.left < b.right && a.right > b.left && a.top < b.bottom && a.bottom > b.top
    }

    pub fn window_over(_areas: &[Rect]) -> bool {
        false
    }
}

pub mod dragkeys {
    pub fn escape_down() -> bool {
        false
    }
}

pub mod fullscreen {
    use super::layout::Rect;

    pub fn parse_ignored(list: &str) -> Vec<String> {
        list.split([',', ';'])
            .map(|s| s.trim().to_ascii_lowercase())
            .filter(|s| !s.is_empty())
            .map(|s| if s.ends_with(".exe") { s } else { format!("{s}.exe") })
            .collect()
    }

    pub fn set_ignored_apps(_list: &str) {}

    #[derive(Clone, Debug, PartialEq, Eq)]
    pub struct Foreground {
        pub rect: Rect,
        pub ignored: bool,
        pub shell: bool,
        pub own: bool,
        pub caption: bool,
        pub maximized_frame: bool,
        pub borderless_popup: bool,
        pub uwp_frame: bool,
        pub capture: bool,
    }

    pub const CAPTURE_EXES: [&str; 8] = [
        "SnippingTool.exe",
        "ScreenClippingHost.exe",
        "ScreenSketch.exe",
        "PSExpressCore.exe",
        "ShareX.exe",
        "Greenshot.exe",
        "Lightshot.exe",
        "flameshot.exe",
    ];

    pub fn is_capture_exe(path: &str) -> bool {
        let name = path.rsplit(['\\', '/']).next().unwrap_or(path);
        CAPTURE_EXES.iter().any(|e| e.eq_ignore_ascii_case(name))
    }

    pub fn is_capture_window(_hwnd: isize) -> bool {
        false
    }

    pub fn is_capture_overlay(_hwnd: isize) -> bool {
        false
    }

    pub const UWP_FRAME_CLASS: &str = "ApplicationFrameWindow";
    pub const SHELL_CLASSES: [&str; 9] = [
        "Shell_LightDismissOverlay",
        "Progman",
        "WorkerW",
        "Shell_TrayWnd",
        "Shell_SecondaryTrayWnd",
        "Windows.UI.Core.CoreWindow",
        "XamlExplorerHostIslandWindow",
        "MultitaskingViewFrame",
        "TaskListThumbnailWnd",
    ];

    pub fn is_shell_class(class: &str) -> bool {
        SHELL_CLASSES.iter().any(|c| c.eq_ignore_ascii_case(class))
    }

    pub fn is_fullscreen(fg: Option<&Foreground>, monitor: Rect) -> bool {
        let Some(fg) = fg else { return false };
        if fg.shell || fg.own || fg.ignored || fg.maximized_frame || fg.capture {
            return false;
        }
        if monitor.width() <= 0 || monitor.height() <= 0 || !fg.rect.covers(&monitor) {
            return false;
        }
        !fg.caption || (fg.uwp_frame && fg.rect == monitor) || fg.borderless_popup
    }

    pub const WS_CAPTION_BITS: u32 = 0x00C0_0000;

    pub fn has_caption(style: u32) -> bool {
        style & WS_CAPTION_BITS == WS_CAPTION_BITS
    }

    pub fn has_maximized_frame(style: u32) -> bool {
        style & (0x0100_0000 | 0x0004_0000) == (0x0100_0000 | 0x0004_0000)
    }

    pub fn is_borderless_popup(style: u32) -> bool {
        (style & 0x8000_0000) != 0 && (style & 0x0004_0000) == 0
    }

    pub fn is_auxiliary_window(class: &str, style: u32, ex_style: u32, has_owner: bool) -> bool {
        if !has_owner && class.eq_ignore_ascii_case(UWP_FRAME_CLASS) {
            return false;
        }
        if class == "#32770" {
            return true;
        }
        if ex_style & (0x0000_0001 | 0x0000_0080) != 0 {
            return true;
        }
        if style & 0x8000_0000 != 0 {
            return true;
        }
        if ex_style & 0x0004_0000 != 0 {
            return false;
        }
        has_owner || (style & 0x0001_0000) == 0
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum BehindWindow {
        SameAppFullscreen,
        SameAppOther,
        OtherBlocker,
    }

    pub fn same_app_fullscreen_behind(behind: &[BehindWindow]) -> bool {
        for &w in behind {
            match w {
                BehindWindow::SameAppFullscreen => return true,
                BehindWindow::SameAppOther => continue,
                BehindWindow::OtherBlocker => return false,
            }
        }
        false
    }

    pub fn foreground() -> Option<Foreground> {
        None
    }

    pub fn on_monitor(_monitor: Rect) -> bool {
        false
    }

    pub fn exclusive_d3d() -> bool {
        false
    }

    pub fn on_primary() -> bool {
        false
    }
}

pub mod corners {
    use super::layout::{Rect, px};

    pub const ZONE: f32 = 6.0;

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum Corner {
        Start,
        Desktop,
    }

    pub fn wanted(taskbar_hidden: bool, fullscreen: bool) -> bool {
        taskbar_hidden && !fullscreen
    }

    pub fn zone(monitor: Rect, scale: f32, corner: Corner) -> Rect {
        let s = px(ZONE, scale).max(2);
        let x = match corner {
            Corner::Start => monitor.left,
            Corner::Desktop => monitor.right - s,
        };
        Rect::from_xywh(x, monitor.bottom - s, s, s)
    }

    pub fn on_click(_handler: impl Fn(u32, Corner) + Send + 'static) {}
    pub fn hit(_mon: u32, _corner: Corner, _x: i32, _y: i32) -> bool { false }
    pub fn sync(_want: &[(u32, Rect, f32)]) {}
    pub fn clear() {}
}

pub mod gaps {
    use super::layout::{DockEdge, Rect, edge_axes};

    pub fn between(glass: &[Rect], edge: DockEdge) -> Vec<Rect> {
        let mut along: Vec<Rect> = glass.iter().map(|g| edge_axes(*g, edge)).collect();
        along.sort_by_key(|r| r.left);
        along
            .windows(2)
            .map(|pair| Rect::new(pair[0].right, pair[0].top.max(pair[1].top), pair[1].left, pair[0].bottom.min(pair[1].bottom)))
            .filter(|r| r.width() > 0 && r.height() > 0)
            .map(|r| edge_axes(r, edge))
            .collect()
    }

    pub fn under(glass: &[Rect], area: Rect, edge: DockEdge) -> Option<Rect> {
        let along: Vec<Rect> = glass.iter().map(|g| edge_axes(*g, edge)).collect();
        let (first, last) = (along.iter().map(|r| r.left).min()?, along.iter().map(|r| r.right).max()?);
        let top = along.iter().map(|r| r.bottom).min()?;
        let strip = Rect::new(first, top, last, edge_axes(area, edge).bottom);
        (strip.width() > 0 && strip.height() > 0).then(|| edge_axes(strip, edge))
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub struct Gap {
        pub mon: u32,
        pub slot: usize,
        pub rect: Rect,
        pub behind: isize,
    }

    pub fn on_right_click(_handler: impl Fn(u32, i32, i32) + Send + 'static) {}
    pub fn clear_right_click() {}
    pub fn sync(_want: &[Gap]) {}

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum Hold {
        Free,
        Wait,
        Ours,
        Through,
    }

    pub fn hold_next(was: Hold, down: bool, pressed_here: bool, over_gap: bool) -> Hold {
        match was {
            _ if !down => Hold::Free,
            Hold::Through => Hold::Through,
            _ if pressed_here => Hold::Ours,
            Hold::Ours => Hold::Ours,
            Hold::Free if over_gap => Hold::Wait,
            Hold::Free | Hold::Wait => Hold::Through,
        }
    }

    pub fn follow_buttons() {}
    pub fn clear() {}
}

pub mod power {
    #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
    pub enum Action {
        Lock,
        Sleep,
        Hibernate,
        SignOut,
        Restart,
        Shutdown,
    }

    impl Action {
        pub const ALL: [Action; 6] = [Action::Lock, Action::Sleep, Action::Hibernate, Action::SignOut, Action::Restart, Action::Shutdown];

        pub fn needs_confirmation(self) -> bool {
            matches!(self, Action::Restart | Action::Shutdown)
        }
    }

    pub fn items(hibernate: bool) -> Vec<Action> {
        Action::ALL.into_iter().filter(|a| hibernate || *a != Action::Hibernate).collect()
    }

    pub fn hibernate_offered() -> bool {
        false
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
    pub enum Menu {
        #[default]
        Closed,
        Open,
        Confirming(Action),
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum Step {
        Run(Action),
        Asking,
    }

    pub const CONFIRM_GRACE_MS: u64 = 600;

    pub fn yes_counts(shown_for_ms: u64) -> bool {
        shown_for_ms >= CONFIRM_GRACE_MS
    }

    impl Menu {
        pub fn toggled(self) -> Menu {
            match self {
                Menu::Closed => Menu::Open,
                Menu::Open | Menu::Confirming(_) => Menu::Closed,
            }
        }

        pub fn choose(self, action: Action) -> (Menu, Step) {
            match self {
                Menu::Closed => (Menu::Closed, Step::Asking),
                Menu::Open if action.needs_confirmation() => (Menu::Confirming(action), Step::Asking),
                Menu::Open => (Menu::Closed, Step::Run(action)),
                Menu::Confirming(_) if action.needs_confirmation() => (Menu::Confirming(action), Step::Asking),
                Menu::Confirming(_) => (Menu::Closed, Step::Run(action)),
            }
        }

        pub fn answer(self, yes: bool) -> (Menu, Step) {
            match self {
                Menu::Confirming(a) if yes => (Menu::Closed, Step::Run(a)),
                Menu::Confirming(_) => (Menu::Open, Step::Asking),
                other => (other, Step::Asking),
            }
        }

        pub fn escape(self) -> (Menu, bool) {
            match self {
                Menu::Closed => (Menu::Closed, false),
                Menu::Open => (Menu::Closed, true),
                Menu::Confirming(_) => (Menu::Open, true),
            }
        }
    }

    pub fn perform(_action: Action) -> anyhow::Result<()> {
        Ok(())
    }

    pub fn display_name() -> String {
        std::env::var("USER").unwrap_or_default()
    }
}

pub mod taskmgr {
    use std::path::{Path, PathBuf};
    use super::model::Launch;

    pub const PROGRAM: &str = "taskmgr.exe";

    pub fn system_dir() -> PathBuf {
        PathBuf::from("/usr/bin")
    }

    pub fn launch_in(system_dir: &Path) -> Launch {
        Launch::Exe { path: system_dir.join(PROGRAM), args: String::new() }
    }

    pub fn launch() -> Launch {
        launch_in(&system_dir())
    }

    pub fn was_cancelled(_e: &anyhow::Error) -> bool {
        false
    }

    pub const MAX_BUSY_MS: u64 = 300_000;
    pub const COOLDOWN_MS: u64 = 2_000;

    #[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
    pub struct StartGate {
        busy_since: Option<u64>,
        quiet_until: u64,
    }

    impl StartGate {
        pub const fn new() -> StartGate {
            StartGate { busy_since: None, quiet_until: 0 }
        }

        pub fn begin(&mut self, now: u64) -> bool {
            if let Some(since) = self.busy_since
                && now.saturating_sub(since) < MAX_BUSY_MS
            {
                return false;
            }
            if now < self.quiet_until {
                return false;
            }
            self.busy_since = Some(now);
            true
        }

        pub fn finished(&mut self, now: u64) {
            self.busy_since = None;
            self.quiet_until = now + COOLDOWN_MS;
        }
    }
}

pub mod triggers {
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub struct KeyStep {
        pub vk: u16,
        pub up: bool,
    }

    pub const VK_LWIN: u16 = 0x5B;
    pub const VK_A: u16 = 0x41;
    pub const VK_N: u16 = 0x4E;

    pub fn win_chord(key: Option<u16>) -> Vec<KeyStep> {
        let mut v = vec![KeyStep { vk: VK_LWIN, up: false }];
        if let Some(k) = key {
            v.push(KeyStep { vk: k, up: false });
            v.push(KeyStep { vk: k, up: true });
        }
        v.push(KeyStep { vk: VK_LWIN, up: true });
        v
    }

    pub fn is_balanced(steps: &[KeyStep]) -> bool {
        let mut held: Vec<u16> = Vec::new();
        for s in steps {
            if s.up {
                match held.iter().rposition(|&k| k == s.vk) {
                    Some(i) => {
                        held.remove(i);
                    }
                    None => return false,
                }
            } else {
                held.push(s.vk);
            }
        }
        held.is_empty()
    }

    pub fn start_menu_steps() -> Vec<KeyStep> {
        win_chord(None)
    }

    pub fn quick_settings_steps() -> Vec<KeyStep> {
        win_chord(Some(VK_A))
    }

    pub fn notification_center_steps() -> Vec<KeyStep> {
        win_chord(Some(VK_N))
    }

    pub fn send(_steps: &[KeyStep]) -> bool {
        false
    }

    pub fn start_menu() -> bool { false }
    pub fn power_user_menu() -> bool { false }
    pub fn quick_settings() -> bool { false }
    pub fn notification_center() -> bool { false }
}

pub mod toastpos {
    pub fn start() {}
}

pub mod lang_hint {
    use super::layout::{Rect, px};
    use super::system::MonitorInfo;

    pub const SETTLE_MS: u64 = 400;
    pub const PICKUP_MS: u64 = 2_000;
    pub const HOLD_MS: u64 = 900;
    pub const FADE_MS: u64 = 250;
    pub const TEXT: f32 = 13.0;
    pub const PAD_X: f32 = 10.0;
    pub const HEIGHT: f32 = 26.0;
    pub const GAP: f32 = 6.0;

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub struct Reading {
        pub window: isize,
        pub layout: isize,
        pub passing: bool,
    }

    #[derive(Clone, Debug, Default)]
    pub struct SwitchWatch {
        layouts: usize,
    }

    impl SwitchWatch {
        pub fn new() -> Self {
            Self::default()
        }

        pub fn see(&mut self, _now_ms: u64, layouts: usize, _reading: Option<Reading>) -> Option<isize> {
            self.layouts = layouts;
            None
        }
    }

    pub fn opacity_at(ms: u64, animate: bool) -> Option<f32> {
        if ms < HOLD_MS {
            return Some(1.0);
        }
        if !animate || ms >= HOLD_MS + FADE_MS {
            return None;
        }
        let t = (ms - HOLD_MS) as f32 / FADE_MS as f32;
        Some(1.0 - t * t)
    }

    pub fn size(code: &str) -> (f32, f32) {
        let n = code.chars().count().max(2) as f32;
        (n * 9.0 + 2.0 * PAD_X, HEIGHT)
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum Anchor {
        Caret(Rect),
        Pointer(i32, i32),
    }

    impl Anchor {
        pub fn point(&self) -> (i32, i32) {
            match *self {
                Anchor::Caret(r) => (r.left, r.top + r.height() / 2),
                Anchor::Pointer(x, y) => (x, y),
            }
        }
    }

    pub fn place(anchor: Anchor, size: (f32, f32), scale: f32, work: Rect) -> Rect {
        let w = px(size.0, scale).clamp(1, work.width().max(1));
        let h = px(size.1, scale).clamp(1, work.height().max(1));
        let (x, y) = anchor.point();
        let left = x.clamp(work.left, (work.right - w).max(work.left));
        let top = (y + px(GAP, scale)).clamp(work.top, (work.bottom - h).max(work.top));
        Rect::from_xywh(left, top, w, h)
    }

    pub fn caret_believable(caret: Rect, window: Rect) -> bool {
        caret.height() > 0 && caret.right >= caret.left && window.width() > 0 && window.contains(caret.left, caret.top + caret.height() / 2)
    }

    pub fn passing_style(ex_style: u32) -> bool {
        ex_style & 0x80 != 0 && ex_style & 0x8 != 0
    }

    pub fn read() -> Option<Reading> {
        None
    }

    pub fn caret(_window: isize) -> Option<Rect> {
        None
    }

    pub fn wakes_accessibility(_class: &str) -> bool {
        false
    }

    pub fn monitor_at(_x: i32, _y: i32) -> Option<MonitorInfo> {
        super::system::primary_monitor()
    }
}

pub mod winops {
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub struct WinRef {
        pub hwnd: isize,
        pub pid: u32,
    }

    pub trait WinApi {
        fn owner(&self, hwnd: isize) -> Option<u32>;
        fn visible(&self, hwnd: isize) -> bool;
        fn post_close(&self, hwnd: isize) -> bool;
    }

    pub struct Win32;

    impl WinApi for Win32 {
        fn owner(&self, _hwnd: isize) -> Option<u32> {
            None
        }
        fn visible(&self, _hwnd: isize) -> bool {
            false
        }
        fn post_close(&self, _hwnd: isize) -> bool {
            false
        }
    }

    pub fn window_title(_hwnd: isize) -> String {
        String::new()
    }

    pub fn is_minimized(_hwnd: isize) -> bool {
        false
    }

    impl WinRef {
        pub fn of_with(api: &dyn WinApi, hwnd: isize) -> Option<WinRef> {
            api.owner(hwnd).map(|pid| WinRef { hwnd, pid })
        }

        pub fn of(hwnd: isize) -> Option<WinRef> {
            Self::of_with(&Win32, hwnd)
        }

        pub fn is_still_with(&self, api: &dyn WinApi) -> bool {
            api.owner(self.hwnd) == Some(self.pid) && api.visible(self.hwnd)
        }

        pub fn is_still(&self) -> bool {
            self.is_still_with(&Win32)
        }
    }

    pub fn refs(hwnds: &[isize]) -> Vec<WinRef> {
        hwnds.iter().filter_map(|&w| WinRef::of(w)).collect()
    }

    pub fn close_window_with(api: &dyn WinApi, w: WinRef) -> bool {
        w.is_still_with(api) && api.post_close(w.hwnd)
    }

    pub fn close_window(_w: WinRef) -> bool {
        false
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub struct TaskOwner {
        pub pid: u32,
        pub frame: bool,
        pub inner: Option<u32>,
    }

    impl TaskOwner {
        pub fn app_pid(&self) -> Option<u32> {
            if self.frame { self.inner.filter(|&p| p != self.pid) } else { Some(self.pid) }
        }
    }

    pub fn end_targets(owners: &[TaskOwner], own: u32, shell: Option<u32>) -> Vec<u32> {
        let mut out: Vec<u32> = Vec::new();
        for o in owners {
            if let Some(pid) = o.app_pid().filter(|&p| p > 4 && p != own && Some(p) != shell && !out.contains(&p)) {
                out.push(pid);
            }
        }
        out
    }

    pub fn task_owner(_w: WinRef) -> Option<TaskOwner> {
        None
    }

    pub fn shell_pid() -> Option<u32> {
        None
    }

    pub fn end_task_processes(_windows: &[WinRef]) -> Vec<u32> {
        Vec::new()
    }

    pub fn end_task(_windows: &[WinRef]) -> (usize, usize) {
        (0, 0)
    }
}

pub mod winmove {
    use std::collections::HashSet;
    use std::path::{Path, PathBuf};
    use std::time::Duration;
    use super::layout::Rect;
    use super::model::Launch;
    use super::monitors::{self, Display};
    use super::winops::WinRef;

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub struct Screen {
        pub number: u32,
        pub handle: isize,
        pub rect: Rect,
        pub work: Rect,
        pub primary: bool,
    }

    pub fn display_number(name: &str) -> Option<u32> {
        let digits = name.len() - name.trim_end_matches(|c: char| c.is_ascii_digit()).len();
        name[name.len() - digits..].parse().ok().filter(|n| *n > 0)
    }

    pub fn numbered(displays: &[Display]) -> Vec<Screen> {
        let mut v: Vec<Screen> = displays
            .iter()
            .enumerate()
            .map(|(i, d)| Screen { number: display_number(&d.name).unwrap_or(i as u32 + 1), handle: d.info.handle, rect: d.info.rect, work: d.info.work, primary: d.primary })
            .collect();
        v.sort_by_key(|s| s.number);
        v
    }

    pub fn screens() -> Vec<Screen> {
        numbered(&monitors::displays())
    }

    pub fn targets(screens: &[Screen], on: Option<isize>) -> Vec<u32> {
        if screens.len() < 2 {
            return Vec::new();
        }
        screens.iter().filter(|s| Some(s.handle) != on).map(|s| s.number).collect()
    }

    pub fn moved_rect(win: Rect, from: Rect, to: Rect) -> Rect {
        let w = win.width().min(to.width());
        let h = win.height().min(to.height());
        let x = win.left.clamp(to.left, (to.right - w).max(to.left));
        let y = win.top.clamp(to.top, (to.bottom - h).max(to.top));
        Rect::new(x, y, x + w, y + h)
    }

    pub fn fitted_rect(win: Rect, work: Rect) -> Rect {
        let (w, h) = (win.width().min(work.width()), win.height().min(work.height()));
        let x = win.left.clamp(work.left, (work.right - w).max(work.left));
        let y = win.top.clamp(work.top, (work.bottom - h).max(work.top));
        Rect::new(x, y, x + w, y + h)
    }

    pub fn program_of(launch: &Launch) -> Option<PathBuf> {
        let is_exe = |p: &Path| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("exe"));
        match launch {
            Launch::Exe { path, .. } => is_exe(path).then(|| path.clone()),
            Launch::Link(link) => is_exe(link).then(|| link.clone()),
            Launch::Packaged(_) => None,
        }
    }

    pub fn new_window_of(tasks: &[(isize, u32, Option<PathBuf>)], known: &HashSet<isize>, program: &Path) -> Option<WinRef> {
        let same = |p: &Path| p.as_os_str().to_string_lossy().eq_ignore_ascii_case(&program.as_os_str().to_string_lossy());
        tasks.iter().find(|(hwnd, _, exe)| !known.contains(hwnd) && exe.as_deref().is_some_and(same)).map(|(hwnd, pid, _)| WinRef { hwnd: *hwnd, pid: *pid })
    }

    pub fn known_windows() -> HashSet<isize> {
        HashSet::new()
    }

    pub fn wait_for_new_window(_program: &Path, _known: &HashSet<isize>, _limit: Duration) -> Option<WinRef> {
        None
    }

    pub fn workspace_to_screen(r: Rect, monitor_rect: Rect, monitor_work: Rect) -> Rect {
        let dx = monitor_work.left - monitor_rect.left;
        let dy = monitor_work.top - monitor_rect.top;
        Rect::new(r.left + dx, r.top + dy, r.right + dx, r.bottom + dy)
    }

    pub fn screen_to_workspace(r: Rect, monitor_rect: Rect, monitor_work: Rect) -> Rect {
        let dx = monitor_work.left - monitor_rect.left;
        let dy = monitor_work.top - monitor_rect.top;
        Rect::new(r.left - dx, r.top - dy, r.right - dx, r.bottom - dy)
    }

    pub fn moved_minimized_rect(normal_wp: Rect, from_rect: Rect, from_work: Rect, to_rect: Rect, to_work: Rect) -> Rect {
        let screen = if normal_wp.width() > 0 && normal_wp.height() > 0 {
            moved_rect(workspace_to_screen(normal_wp, from_rect, from_work), from_work, to_work)
        } else {
            let w = (to_work.width() / 2).max(1);
            let h = (to_work.height() / 2).max(1);
            Rect::from_xywh(to_work.left + (to_work.width() - w) / 2, to_work.top + (to_work.height() - h) / 2, w, h)
        };
        screen_to_workspace(screen, to_rect, to_work)
    }

    pub fn move_to_screen(_w: WinRef, _number: u32) -> bool {
        false
    }

    pub fn fit_to_screen(_w: WinRef) -> bool {
        false
    }
}

pub mod zoomwatch {
    use std::sync::atomic::AtomicU64;
    use std::sync::Arc;
    use super::layout::{DockEdge, Rect};

    #[derive(Debug, Default)]
    pub struct Stats {
        pub seen: AtomicU64,
        pub windows: AtomicU64,
        pub style_reads: AtomicU64,
        pub passed: AtomicU64,
        pub told: AtomicU64,
    }

    #[derive(Debug, Default)]
    pub struct ZoomSet {
        zoomed: std::collections::HashMap<isize, isize>,
    }

    impl ZoomSet {
        pub fn seed(&mut self, windows: impl IntoIterator<Item = (isize, isize)>) {
            for (w, m) in windows {
                self.zoomed.insert(w, m);
            }
        }

        pub fn moved(&mut self, window: isize, maximized: bool, monitor: isize) -> bool {
            match (self.zoomed.get(&window).copied(), maximized) {
                (None, true) => {
                    self.zoomed.insert(window, monitor);
                    true
                }
                (Some(_), false) => self.zoomed.remove(&window).is_some(),
                (Some(was), true) if was != monitor => {
                    self.zoomed.insert(window, monitor);
                    true
                }
                _ => false,
            }
        }

        pub fn destroyed(&mut self, window: isize) -> bool {
            self.zoomed.remove(&window).is_some()
        }

        pub fn len(&self) -> usize {
            self.zoomed.len()
        }

        pub fn is_empty(&self) -> bool {
            self.zoomed.is_empty()
        }
    }

    pub struct ZoomWatch {
        stats: Arc<Stats>,
    }

    impl ZoomWatch {
        pub fn start(_on_change: impl Fn() + Send + 'static) -> anyhow::Result<ZoomWatch> {
            Ok(ZoomWatch { stats: Arc::new(Stats::default()) })
        }

        pub fn stats(&self) -> Arc<Stats> {
            self.stats.clone()
        }
    }

    pub fn maximized_on(_monitor: isize) -> bool {
        false
    }

    pub fn stands_on_band(monitor: isize, glass: Option<Rect>) -> bool {
        stands_on_edge(monitor, glass, DockEdge::Bottom)
    }

    pub fn stands_on_edge(monitor: isize, glass: Option<Rect>, position: DockEdge) -> bool {
        band_on_edge(monitor, glass, position).0
    }

    pub fn band_on_edge(_monitor: isize, _glass: Option<Rect>, _position: DockEdge) -> (bool, bool) {
        (false, false)
    }

    pub fn pointer() -> Option<(i32, i32, bool)> {
        None
    }
}

pub mod icon_shadow {
    use crate::thumbs::Bgra;

    pub const STRENGTH: f32 = 0.35;

    pub fn shadow(src: &Bgra) -> Bgra {
        Bgra { width: src.width, height: src.height, data: vec![0; src.data.len()] }
    }
}

pub mod iconpick {
    use super::layout::ICON_REST;

    pub const MIN_PX: u32 = 16;
    pub const MAX_PX: u32 = 512;
    pub const MAX_STEP: f32 = 1.3;

    fn sane(v: f32) -> f32 {
        if v.is_finite() && v > 0.0 { v } else { 1.0 }
    }

    pub fn rest_px(unit: f32) -> u32 {
        ((ICON_REST * sane(unit)).round() as u32).clamp(MIN_PX, MAX_PX)
    }

    pub fn peak_px(unit: f32, peak: f32) -> u32 {
        let peak = if peak.is_finite() { peak.max(1.0) } else { 1.0 };
        ((ICON_REST * peak * sane(unit)).ceil() as u32).clamp(rest_px(unit), MAX_PX)
    }

    pub fn level_sizes(rest: u32, peak: u32) -> Vec<u32> {
        let rest = rest.clamp(MIN_PX, MAX_PX);
        let peak = peak.clamp(rest, MAX_PX);
        if peak == rest {
            return vec![rest];
        }
        let ratio = peak as f32 / rest as f32;
        let steps = ((ratio.ln() / MAX_STEP.ln()).ceil().max(1.0) as u32).min(5);
        let mut sizes: Vec<u32> = (0..=steps).map(|i| (rest as f32 * ratio.powf(i as f32 / steps as f32)).round() as u32).collect();
        sizes[0] = rest;
        sizes[steps as usize] = peak;
        sizes.dedup();
        sizes
    }

    pub fn pick_level(sizes: &[u32], drawn: f32) -> usize {
        sizes.iter().position(|&s| s as f32 + 0.75 >= drawn).unwrap_or(sizes.len().saturating_sub(1))
    }

    #[derive(Clone, Debug, PartialEq, Eq)]
    pub struct AssetVariant {
        pub px: u32,
        pub unplated: bool,
    }

    pub fn parse_asset(file_name: &str, stem: &str, ext: &str, base_px: u32) -> Option<AssetVariant> {
        let lower = file_name.to_ascii_lowercase();
        let stem = stem.to_ascii_lowercase();
        let ext = format!(".{}", ext.to_ascii_lowercase());
        let middle = lower.strip_prefix(stem.as_str())?.strip_suffix(ext.as_str())?;
        if middle.is_empty() {
            return Some(AssetVariant { px: base_px, unplated: false });
        }
        let (mut scale, mut target, mut unplated) = (None, None, false);
        for q in middle.strip_prefix('.')?.split('_') {
            let (key, value) = q.split_once('-')?;
            match (key, value) {
                ("scale", v) => scale = Some(v.parse::<u32>().ok().filter(|s| (1..=1000).contains(s))?),
                ("targetsize", v) => target = Some(v.parse::<u32>().ok().filter(|s| (1..=1024).contains(s))?),
                ("altform", "unplated") => unplated = true,
                ("contrast", "standard") => {}
                _ => return None,
            }
        }
        let px = match (target, scale) {
            (Some(t), _) => t,
            (None, Some(s)) => (base_px * s).div_ceil(100),
            (None, None) => base_px,
        };
        Some(AssetVariant { px, unplated })
    }

    pub const UNPLATED_ENOUGH_PX: u32 = 128;

    pub fn choose_asset(v: &[AssetVariant], need: u32) -> Option<usize> {
        let best_of = |pool: &[usize]| -> Option<usize> {
            let enough = pool.iter().copied().filter(|&i| v[i].px >= need).min_by_key(|&i| v[i].px);
            enough.or_else(|| pool.iter().copied().max_by_key(|&i| v[i].px))
        };
        let all: Vec<usize> = (0..v.len()).collect();
        let unplated: Vec<usize> = all.iter().copied().filter(|&i| v[i].unplated).collect();
        let top = |pool: &[usize]| pool.iter().map(|&i| v[i].px).max().unwrap_or(0);
        if !unplated.is_empty() && (top(&unplated) >= UNPLATED_ENOUGH_PX || top(&unplated) >= top(&all)) {
            return best_of(&unplated);
        }
        let plated: Vec<usize> = all.into_iter().filter(|&i| !v[i].unplated).collect();
        best_of(&plated)
    }

    pub fn newest_package(full_names: &[String]) -> Option<usize> {
        let version = |n: &str| -> Option<[u32; 4]> {
            let v = n.split('_').nth(1)?;
            let mut parts = v.split('.').map(|p| p.parse::<u32>().ok());
            Some([parts.next()??, parts.next()??, parts.next()??, parts.next()??])
        };
        (0..full_names.len()).max_by_key(|&i| version(&full_names[i]))
    }

    #[derive(Clone, Debug, PartialEq, Eq)]
    pub struct ManifestLogo {
        pub relative: String,
        pub base_px: u32,
    }

    pub fn manifest_logo(_xml: &str, _app_id: &str) -> Option<ManifestLogo> {
        None
    }

    pub fn split_logo_path(relative: &str) -> Option<(String, String, String)> {
        let (dir, file) = relative.rsplit_once(['\\', '/']).unwrap_or(("", relative));
        let (stem, ext) = file.rsplit_once('.')?;
        (!stem.is_empty() && !ext.is_empty()).then(|| (dir.to_string(), stem.to_string(), ext.to_string()))
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub struct FrameInfo {
        pub width: u32,
        pub height: u32,
        pub bpp: u16,
    }

    impl FrameInfo {
        pub fn side(self) -> u32 {
            let s = self.width.max(self.height);
            if s == 0 { 256 } else { s }
        }
    }

    pub fn choose_frame(frames: &[FrameInfo], need: u32) -> Option<usize> {
        let key = |i: usize| (frames[i].side(), frames[i].bpp);
        let enough = (0..frames.len()).filter(|&i| frames[i].side() >= need).min_by_key(|&i| (frames[i].side(), std::cmp::Reverse(frames[i].bpp)));
        enough.or_else(|| (0..frames.len()).max_by_key(|&i| key(i)))
    }
}

pub mod iconload {
    use std::path::{Path, PathBuf};
    use super::iconpick::{AssetVariant, FrameInfo};
    use super::model::IconSource;
    use crate::thumbs::Bgra;

    #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
    pub enum Used {
        PackageAsset,
        ProgramFrame,
        IconFile,
        Shell,
        ResourceApi,
        WindowIcon,
    }

    pub struct Loaded {
        pub levels: Vec<Bgra>,
        pub used: Used,
        pub native_px: u32,
        pub source: usize,
    }

    pub fn rank(srcs: &[IconSource]) -> Vec<usize> {
        let class = |s: &IconSource| match s {
            IconSource::Packaged(_) => 0,
            IconSource::Window(_) => 2,
            _ => 1,
        };
        let mut order: Vec<usize> = (0..srcs.len()).collect();
        order.sort_by_key(|&i| class(&srcs[i]));
        order
    }

    pub fn order(srcs: &[IconSource]) -> Vec<usize> {
        rank(srcs)
    }

    pub fn load_levels(_srcs: &[IconSource], sizes: &[u32]) -> anyhow::Result<Loaded> {
        let levels = sizes.iter().map(|&px| Bgra { width: px, height: px, data: vec![0; (px * px * 4) as usize] }).collect();
        Ok(Loaded { levels, used: Used::Shell, native_px: sizes.iter().copied().max().unwrap_or(0), source: 0 })
    }

    pub fn load_one(_srcs: &[IconSource], px: u32) -> anyhow::Result<Bgra> {
        Ok(Bgra { width: px, height: px, data: vec![0; (px * px * 4) as usize] })
    }

    pub fn fetch(src: &IconSource, need: u32) -> anyhow::Result<(Bgra, Used)> {
        Ok((load_one(std::slice::from_ref(src), need)?, Used::Shell))
    }

    pub fn fetch_without_shell(_src: &IconSource, _need: u32) -> Option<(Used, u32)> {
        None
    }

    pub fn program_frames(_p: &Path, _index: i32) -> Option<Vec<FrameInfo>> {
        None
    }

    pub fn has_own_icon(_p: &Path) -> bool {
        false
    }

    pub fn is_picture_file(p: &Path) -> bool {
        matches!(p.extension().and_then(|e| e.to_str()).map(|e| e.to_ascii_lowercase()).as_deref(), Some("png" | "jpg" | "jpeg" | "bmp" | "gif" | "webp" | "ico"))
    }

    pub fn has_own_icon_cached(_p: &Path) -> bool {
        false
    }

    pub fn package_dir(_family: &str) -> Option<PathBuf> {
        None
    }

    pub fn package_full_names(_family: &str) -> Vec<String> {
        Vec::new()
    }

    pub fn package_path(_full: &str) -> Option<PathBuf> {
        None
    }

    pub struct PackageAssets {
        pub dir: PathBuf,
        pub assets: PathBuf,
        pub files: Vec<(PathBuf, AssetVariant)>,
    }

    pub fn package_assets(_aumid: &str) -> Option<PackageAssets> {
        None
    }

    pub struct PackageLogo {
        pub bgra: Bgra,
        pub variant: AssetVariant,
    }

    pub fn package_logo(_aumid: &str, _need: u32) -> Option<PackageLogo> {
        None
    }

    pub fn package_unplated_file(_family: &str, _relative: &str, _px: u32) -> Option<Bgra> {
        None
    }
}

pub mod icons {
    use std::path::Path;
    use super::model::IconSource;
    use crate::thumbs::Bgra;

    pub fn request_size(px: u32) -> u32 {
        [32u32, 48, 64, 96, 128, 256].into_iter().find(|&s| s >= px).unwrap_or(256)
    }

    pub fn icon_bgra(_src: &IconSource, px: u32) -> anyhow::Result<Bgra> {
        Ok(Bgra { width: px, height: px, data: vec![0; (px * px * 4) as usize] })
    }

    pub fn icon_bgra_chain(srcs: &[IconSource], px: u32) -> anyhow::Result<Bgra> {
        let src = srcs.first().ok_or_else(|| anyhow::anyhow!("no icon source"))?;
        icon_bgra(src, px)
    }

    pub fn to_rgba(b: &Bgra) -> Vec<u8> {
        let mut v = b.data.clone();
        for p in v.as_chunks_mut::<4>().0.iter_mut() {
            p.swap(0, 2);
        }
        v
    }

    pub fn fit_square(img: &Bgra, px: u32) -> Bgra {
        let out = Bgra { width: px, height: px, data: vec![0; (px * px * 4) as usize] };
        if img.width == px && img.height == px && img.data.len() == out.data.len() {
            return img.clone();
        }
        out
    }

    pub fn window_icon(_window: isize, _px: u32) -> Option<Bgra> {
        None
    }

    pub fn raw_icon(src: &IconSource, px: u32) -> anyhow::Result<Bgra> {
        icon_bgra(src, px)
    }

    #[allow(dead_code)]
    fn _keep(_: &Path) {}
}

pub mod identity {
    use std::path::PathBuf;
    use crate::tasklist::{self, Task};

    pub fn process_aumid(_pid: u32) -> Option<String> {
        None
    }

    pub fn with_implicit_ids(tasks: Vec<Task>, _shortcut_ids_of: impl Fn(&std::path::Path) -> Vec<String>, _id_in_use: impl Fn(&str) -> bool) -> Vec<Task> {
        tasks
    }

    pub fn with_process_ids(tasks: Vec<Task>, mut lookup: impl FnMut(u32) -> Option<String>) -> Vec<Task> {
        let mut seen: std::collections::HashMap<u32, Option<String>> = std::collections::HashMap::new();
        tasks
            .into_iter()
            .map(|mut t| {
                if t.app_id.is_none() {
                    t.app_id = seen.entry(t.pid).or_insert_with(|| lookup(t.pid)).clone();
                }
                t
            })
            .collect()
    }

    pub fn running_groups() -> Vec<(String, Vec<Task>)> {
        let tasks = with_process_ids(tasklist::tasks(), process_aumid);
        tasklist::grouped(tasks)
    }

    #[allow(dead_code)]
    fn _keep(_: PathBuf) {}
}

pub mod pins {
    use std::path::{Path, PathBuf};
    use super::model::{IconSource, Launch, PinnedApp, looks_packaged};

    #[derive(Clone, Debug, PartialEq, Eq)]
    pub struct Record {
        pub texts: Vec<String>,
    }

    fn utf16_runs(bytes: &[u8], min: usize) -> Vec<String> {
        let mut runs = Vec::new();
        for align in 0..2 {
            let mut cur: Vec<u16> = Vec::new();
            let mut flush = |cur: &mut Vec<u16>| {
                if cur.len() >= min {
                    runs.push(String::from_utf16_lossy(cur));
                }
                cur.clear();
            };
            let mut i = align;
            while i + 1 < bytes.len() {
                let u = u16::from_le_bytes([bytes[i], bytes[i + 1]]);
                if u >= 0x20 && !(0xD800..0xE000).contains(&u) && u < 0xFFFE {
                    cur.push(u);
                } else {
                    flush(&mut cur);
                }
                i += 2;
            }
            flush(&mut cur);
        }
        runs
    }

    pub fn parse_taskband(blob: &[u8]) -> Vec<Record> {
        let mut out = Vec::new();
        let mut pos = 0usize;
        while pos < blob.len() {
            match blob[pos] {
                0x00 => {
                    let Some(len) = blob.get(pos + 1..pos + 5).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]) as usize) else { break };
                    let Some(rec) = blob.get(pos + 5..pos + 5 + len) else { break };
                    out.push(Record { texts: utf16_runs(rec, 4) });
                    pos += 5 + len;
                }
                _ => break,
            }
        }
        out
    }

    pub fn find_aumid(text: &str) -> Option<String> {
        let bang = text.find('!')?;
        let (head, tail) = (&text[..bang], &text[bang + 1..]);
        let app: String = tail.chars().take_while(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-')).collect();
        if app.is_empty() {
            return None;
        }
        let head_chars: Vec<char> = head.chars().collect();
        if head_chars.len() < 15 {
            return None;
        }
        let publisher: String = head_chars[head_chars.len() - 13..].iter().collect();
        if !publisher.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit()) || head_chars[head_chars.len() - 14] != '_' {
            return None;
        }
        let mut start = head_chars.len() - 14;
        while start > 0 && (head_chars[start - 1].is_ascii_alphanumeric() || matches!(head_chars[start - 1], '.' | '-')) {
            start -= 1;
        }
        if start == head_chars.len() - 14 {
            return None;
        }
        let id: String = head_chars[start..].iter().collect::<String>() + "!" + &app;
        looks_packaged(&id).then_some(id)
    }

    #[derive(Clone, Debug, PartialEq, Eq)]
    pub enum Slot {
        Link(usize),
        Packaged(String),
    }

    pub fn order_pins(link_names: &[String], records: &[Record]) -> Vec<Slot> {
        let lower: Vec<String> = link_names.iter().map(|n| n.to_lowercase()).collect();
        let mut used = vec![false; link_names.len()];
        let mut out = Vec::new();
        for rec in records {
            let texts: Vec<String> = rec.texts.iter().map(|t| t.to_lowercase()).collect();
            let best = (0..lower.len()).filter(|&i| !used[i] && texts.iter().any(|t| t.ends_with(&lower[i]))).max_by_key(|&i| lower[i].len());
            if let Some(i) = best {
                used[i] = true;
                out.push(Slot::Link(i));
            } else if let Some(id) = rec.texts.iter().find_map(|t| find_aumid(t)) {
                let again = out.iter().any(|s| matches!(s, Slot::Packaged(p) if p.eq_ignore_ascii_case(&id)));
                if !again {
                    out.push(Slot::Packaged(id));
                }
            }
        }
        let mut rest: Vec<usize> = (0..lower.len()).filter(|&i| !used[i]).collect();
        rest.sort_by(|&a, &b| lower[a].cmp(&lower[b]));
        out.extend(rest.into_iter().map(Slot::Link));
        out
    }

    pub fn pin_folder() -> Option<PathBuf> {
        std::env::var_os("APPDATA").map(|a| PathBuf::from(a).join(r"Microsoft\Internet Explorer\Quick Launch\User Pinned\TaskBar"))
    }

    pub fn expand_vars(s: &str, lookup: impl Fn(&str) -> Option<String>) -> String {
        let mut out = String::with_capacity(s.len());
        let mut rest = s;
        while let Some(i) = rest.find('%') {
            out.push_str(&rest[..i]);
            let after = &rest[i + 1..];
            match after.find('%') {
                Some(j) if j > 0 && !after[..j].contains(char::is_whitespace) => match lookup(&after[..j]) {
                    Some(v) => {
                        out.push_str(&v);
                        rest = &after[j + 1..];
                    }
                    None => {
                        out.push('%');
                        rest = after;
                    }
                },
                _ => {
                    out.push('%');
                    rest = after;
                }
            }
        }
        out.push_str(rest);
        out
    }

    #[derive(Clone, Debug, PartialEq, Eq, Default)]
    pub struct LinkFacts {
        pub target: PathBuf,
        pub aumid: Option<String>,
        pub args: String,
        pub icon_file: String,
        pub icon_index: i32,
    }

    pub fn read_link(_path: &Path) -> Option<LinkFacts> {
        None
    }

    pub fn packaged_name(_aumid: &str) -> Option<String> {
        None
    }

    pub trait Disk {
        fn exists(&self, p: &Path) -> bool;
        fn folders(&self, dir: &Path) -> Vec<String>;
        fn registered(&self, exe_name: &str) -> Option<PathBuf>;
        fn start_menu(&self, exe_name: &str) -> Vec<PathBuf>;
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum Dead {
        NoTarget,
        TargetGone,
    }

    #[derive(Clone, Debug, PartialEq, Eq)]
    pub enum Fate {
        Alive,
        Moved(PathBuf),
        Dead(Dead),
    }

    pub fn newer_install(_target: &Path, _disk: &dyn Disk) -> Option<PathBuf> {
        None
    }

    pub fn find_replacement(_target: &Path, _disk: &dyn Disk) -> Option<PathBuf> {
        None
    }

    pub fn fate_of_target(f: &LinkFacts, disk: &dyn Disk) -> Fate {
        if disk.exists(&f.target) {
            return Fate::Alive;
        }
        match find_replacement(&f.target, disk) {
            Some(p) => Fate::Moved(p),
            None => Fate::Dead(Dead::TargetGone),
        }
    }

    pub fn fate_of(f: &LinkFacts, disk: &dyn Disk) -> Fate {
        if f.target.as_os_str().is_empty() {
            return if f.aumid.is_some() { Fate::Alive } else { Fate::Dead(Dead::NoTarget) };
        }
        fate_of_target(f, disk)
    }

    pub struct RealDisk;

    impl Disk for RealDisk {
        fn exists(&self, p: &Path) -> bool {
            p.exists()
        }

        fn folders(&self, dir: &Path) -> Vec<String> {
            let Ok(rd) = std::fs::read_dir(dir) else { return Vec::new() };
            rd.flatten().filter(|e| e.file_type().is_ok_and(|t| t.is_dir())).map(|e| e.file_name().to_string_lossy().into_owned()).collect()
        }

        fn registered(&self, _exe_name: &str) -> Option<PathBuf> {
            None
        }

        fn start_menu(&self, _exe_name: &str) -> Vec<PathBuf> {
            Vec::new()
        }
    }

    #[derive(Clone, Debug)]
    pub struct PinReport {
        pub file: String,
        pub facts: Option<LinkFacts>,
        pub fate: Fate,
        pub app: Option<PinnedApp>,
    }

    pub fn pinned_from_shortcut(_path: &Path, _name: &str) -> Option<PinnedApp> {
        None
    }

    pub fn inspect_pins(_disk: &dyn Disk) -> Vec<PinReport> {
        Vec::new()
    }

    pub fn read_pins() -> Vec<PinnedApp> {
        Vec::new()
    }

    pub fn read_pins_checked() -> Option<Vec<PinnedApp>> {
        Some(Vec::new())
    }

    #[allow(dead_code)]
    fn _keep(_: IconSource, _: Launch) {}
}

pub mod ownpins {
    use std::path::{Path, PathBuf};
    use serde::{Deserialize, Serialize};
    use super::model::{DockApp, IconSource, Launch, PinnedApp, looks_packaged};

    pub const FILE: &str = "dock-pins.json";
    pub const SEED_MAX: usize = 32;

    #[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
    #[serde(tag = "kind", rename_all = "lowercase")]
    pub enum LaunchRec {
        Link { path: PathBuf },
        Exe { path: PathBuf, #[serde(default)] args: String },
        Packaged { id: String },
    }

    #[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
    #[serde(tag = "kind", rename_all = "lowercase")]
    pub enum IconRec {
        File { path: PathBuf },
        Resource { file: PathBuf, index: i32 },
        Packaged { id: String },
        Shell { name: String },
    }

    #[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
    pub struct OwnPin {
        pub name: String,
        #[serde(default)]
        pub aumid: Option<String>,
        #[serde(default)]
        pub exe: Option<String>,
        pub launch: LaunchRec,
        pub icon: IconRec,
    }

    impl OwnPin {
        pub fn from_pinned(p: &PinnedApp) -> OwnPin {
            OwnPin {
                name: p.name.clone(),
                aumid: p.aumid.clone(),
                exe: p.exe.clone(),
                launch: match &p.launch {
                    Launch::Link(path) => LaunchRec::Link { path: path.clone() },
                    Launch::Exe { path, args } => LaunchRec::Exe { path: path.clone(), args: args.clone() },
                    Launch::Packaged(id) => LaunchRec::Packaged { id: id.clone() },
                },
                icon: match &p.icon {
                    IconSource::File(path) => IconRec::File { path: path.clone() },
                    IconSource::Resource { file, index } => IconRec::Resource { file: file.clone(), index: *index },
                    IconSource::Packaged(id) => IconRec::Packaged { id: id.clone() },
                    IconSource::Shell(name) => IconRec::Shell { name: name.clone() },
                    IconSource::Window(_) => IconRec::Shell { name: String::new() },
                },
            }
        }

        pub fn to_pinned(&self) -> PinnedApp {
            PinnedApp {
                name: self.name.clone(),
                aumid: self.aumid.clone(),
                exe: self.exe.clone(),
                launch: match &self.launch {
                    LaunchRec::Link { path } => Launch::Link(path.clone()),
                    LaunchRec::Exe { path, args } => Launch::Exe { path: path.clone(), args: args.clone() },
                    LaunchRec::Packaged { id } => Launch::Packaged(id.clone()),
                },
                icon: match &self.icon {
                    IconRec::File { path } => IconSource::File(path.clone()),
                    IconRec::Resource { file, index } => IconSource::Resource { file: file.clone(), index: *index },
                    IconRec::Packaged { id } => IconSource::Packaged(id.clone()),
                    IconRec::Shell { name } => IconSource::Shell(name.clone()),
                },
            }
        }

        fn program(&self) -> Option<String> {
            self.exe.clone().or_else(|| match &self.launch {
                LaunchRec::Exe { path, .. } | LaunchRec::Link { path } => Some(path.to_string_lossy().to_lowercase()),
                LaunchRec::Packaged { .. } => None,
            })
        }
    }

    pub fn pin_from_app(app: &DockApp) -> Option<OwnPin> {
        let launch = app.launch.as_ref()?;
        let (launch_rec, exe, aumid) = match launch {
            Launch::Link(path) => (LaunchRec::Link { path: path.clone() }, None, None),
            Launch::Exe { path, args } => (LaunchRec::Exe { path: path.clone(), args: args.clone() }, Some(path.to_string_lossy().to_lowercase()), looks_packaged(&app.key).then(|| app.key.to_lowercase())),
            Launch::Packaged(id) => (LaunchRec::Packaged { id: id.clone() }, None, Some(id.to_lowercase())),
        };
        let icon = match &app.icon {
            IconSource::File(path) => IconRec::File { path: path.clone() },
            IconSource::Resource { file, index } => IconRec::Resource { file: file.clone(), index: *index },
            IconSource::Packaged(id) => IconRec::Packaged { id: id.clone() },
            IconSource::Shell(name) => IconRec::Shell { name: name.clone() },
            IconSource::Window(_) => match launch {
                Launch::Exe { path, .. } | Launch::Link(path) => IconRec::File { path: path.clone() },
                Launch::Packaged(id) => IconRec::Packaged { id: id.clone() },
            },
        };
        Some(OwnPin { name: app.name.clone(), aumid, exe, launch: launch_rec, icon })
    }

    #[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
    pub struct PinFile {
        pub version: u32,
        pub seeded: bool,
        pub pins: Vec<OwnPin>,
    }

    impl Default for PinFile {
        fn default() -> Self {
            PinFile { version: 1, seeded: false, pins: Vec::new() }
        }
    }

    impl PinFile {
        pub fn to_json(&self) -> String {
            serde_json::to_string_pretty(self).unwrap_or_default()
        }

        pub fn parse(text: &str) -> Option<PinFile> {
            let v: serde_json::Value = serde_json::from_str(text).ok()?;
            let obj = v.as_object()?;
            let pins = obj
                .get("pins")
                .and_then(|p| p.as_array())
                .map(|a| a.iter().filter_map(|e| serde_json::from_value::<OwnPin>(e.clone()).ok()).filter(|p| !p.name.trim().is_empty()).collect())
                .unwrap_or_default();
            Some(PinFile {
                version: obj.get("version").and_then(|x| x.as_u64()).unwrap_or(1) as u32,
                seeded: obj.get("seeded").and_then(|x| x.as_bool()).unwrap_or(false),
                pins,
            })
        }

        pub fn seed(&mut self, taskbar: &[PinnedApp]) {
            if self.seeded {
                return;
            }
            if self.pins.is_empty() {
                self.pins = taskbar.iter().take(SEED_MAX).map(OwnPin::from_pinned).collect();
            }
            self.seeded = true;
        }

        pub fn find(&self, app: &DockApp) -> Option<usize> {
            let key = app.key.to_lowercase();
            let same = |f: &dyn Fn(&OwnPin) -> bool| self.pins.iter().position(f);
            same(&|p| p.aumid.as_deref() == Some(key.as_str()))
                .or_else(|| same(&|p| p.exe.as_deref() == Some(key.as_str())))
                .or_else(|| {
                    let theirs = match &app.launch {
                        Some(Launch::Exe { path, .. }) | Some(Launch::Link(path)) => Some(path.to_string_lossy().to_lowercase()),
                        _ => None,
                    }?;
                    same(&|p| p.program().as_deref() == Some(theirs.as_str()))
                })
                .or_else(|| {
                    let name = app.name.trim().to_lowercase();
                    (app.pinned && !name.is_empty()).then(|| same(&|p| p.name.trim().to_lowercase() == name)).flatten()
                })
        }

        pub fn is_pinned(&self, app: &DockApp) -> bool {
            self.find(app).is_some()
        }

        pub fn pin(&mut self, app: &DockApp) -> bool {
            self.pin_with(app, |_| true)
        }

        pub fn pin_with(&mut self, app: &DockApp, exists: impl Fn(&Path) -> bool) -> bool {
            if let Some(i) = self.find(app) {
                let alive = match &self.pins[i].launch {
                    LaunchRec::Link { path } | LaunchRec::Exe { path, .. } => exists(path),
                    LaunchRec::Packaged { .. } => true,
                };
                if alive {
                    return false;
                }
                return match pin_from_app(app) {
                    Some(p) => {
                        self.pins[i] = p;
                        true
                    }
                    None => false,
                };
            }
            match pin_from_app(app) {
                Some(p) => {
                    self.pins.push(p);
                    true
                }
                None => false,
            }
        }

        pub fn pin_custom(&mut self, pin: OwnPin) -> bool {
            let same = self.pins.iter().any(|p| {
                (pin.aumid.is_some() && p.aumid == pin.aumid)
                    || (pin.exe.is_some() && p.exe == pin.exe)
                    || match (&p.launch, &pin.launch) {
                        (LaunchRec::Link { path: a }, LaunchRec::Link { path: b }) => a.to_string_lossy().eq_ignore_ascii_case(&b.to_string_lossy()),
                        (LaunchRec::Exe { path: pa, args: aa }, LaunchRec::Exe { path: pb, args: ab }) => {
                            pa.to_string_lossy().eq_ignore_ascii_case(&pb.to_string_lossy()) && aa == ab
                        }
                        (LaunchRec::Packaged { id: a }, LaunchRec::Packaged { id: b }) => a.eq_ignore_ascii_case(b),
                        _ => false,
                    }
            });
            if same {
                return false;
            }
            self.pins.push(pin);
            true
        }

        pub fn unpin(&mut self, app: &DockApp) -> bool {
            match self.find(app) {
                Some(i) => {
                    self.pins.remove(i);
                    true
                }
                None => false,
            }
        }

        pub fn alive(&self, exists: impl Fn(&Path) -> bool) -> Vec<PinnedApp> {
            self.alive_indices(exists).into_iter().map(|i| self.pins[i].to_pinned()).collect()
        }

        pub fn alive_indices(&self, exists: impl Fn(&Path) -> bool) -> Vec<usize> {
            self.pins
                .iter()
                .enumerate()
                .filter(|(_, p)| match &p.launch {
                    LaunchRec::Link { path } | LaunchRec::Exe { path, .. } => exists(path),
                    LaunchRec::Packaged { .. } => true,
                })
                .map(|(i, _)| i)
                .collect()
        }
    }

    pub fn localize_links(pins: Vec<PinnedApp>, mut copy: impl FnMut(&Path) -> Option<PathBuf>) -> Vec<PinnedApp> {
        pins.into_iter()
            .map(|mut p| {
                if let Launch::Link(original) = &p.launch
                    && let Some(own) = copy(original)
                {
                    p.launch = Launch::Link(own);
                }
                p
            })
            .collect()
    }

    #[derive(Clone, Debug, PartialEq, Eq)]
    pub enum Loaded {
        Absent,
        Unreadable,
        Found(PinFile),
    }

    pub fn load_checked(path: &Path) -> Loaded {
        match std::fs::read_to_string(path) {
            Ok(text) => PinFile::parse(&text).map_or(Loaded::Unreadable, Loaded::Found),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Loaded::Absent,
            Err(_) => Loaded::Unreadable,
        }
    }

    #[derive(Debug, PartialEq, Eq)]
    pub enum Effective {
        Own(Vec<PinnedApp>),
        Taskbar,
        Unreadable,
    }

    pub fn effective(path: &Path, exists: impl Fn(&Path) -> bool) -> Effective {
        match load_checked(path) {
            Loaded::Found(f) if f.seeded => Effective::Own(f.alive(exists)),
            Loaded::Unreadable => Effective::Unreadable,
            _ => Effective::Taskbar,
        }
    }

    pub fn set_aside(path: &Path) -> std::io::Result<PathBuf> {
        for n in 1..100 {
            let name = if n == 1 { "broken".to_string() } else { format!("broken{n}") };
            let to = path.with_extension(format!("json.{name}"));
            if !to.exists() {
                std::fs::rename(path, &to)?;
                return Ok(to);
            }
        }
        Err(std::io::Error::other("too many set-aside dock pin files"))
    }

    pub fn save(path: &Path, file: &PinFile) -> std::io::Result<()> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let tmp = path.with_extension(format!("json.{}.tmp", std::process::id()));
        {
            use std::io::Write;
            let mut f = std::fs::File::create(&tmp)?;
            f.write_all(file.to_json().as_bytes())?;
            f.sync_all()?;
        }
        std::fs::rename(&tmp, path).inspect_err(|_| {
            let _ = std::fs::remove_file(&tmp);
        })
    }

    pub fn relocated(_path: &Path, _list_dirs: impl Fn(&Path) -> Vec<PathBuf>, _exists: impl Fn(&Path) -> bool) -> Option<PathBuf> {
        None
    }

    pub fn heal(_path: &Path) -> usize {
        0
    }

    #[derive(Debug, PartialEq, Eq)]
    pub enum ChangeError {
        TaskbarUnavailable,
        Disk(String),
    }

    #[derive(Debug, PartialEq, Eq)]
    pub enum Changed {
        Written,
        Same,
    }

    pub fn empty_read_is_believable(folder_listed: bool, unreadable_links: usize) -> bool {
        folder_listed && unreadable_links == 0
    }

    pub fn change(
        path: &Path,
        taskbar: impl FnOnce() -> Option<Vec<PinnedApp>>,
        copy_links: impl FnOnce(Vec<PinnedApp>) -> Vec<PinnedApp>,
        edit: impl FnOnce(&mut PinFile) -> bool,
    ) -> Result<Changed, ChangeError> {
        let loaded = load_checked(path);
        let mut seeded_now: Vec<OwnPin> = Vec::new();
        let mut file = match &loaded {
            Loaded::Found(f) if f.seeded => f.clone(),
            other => {
                let taskbar = taskbar().ok_or(ChangeError::TaskbarUnavailable)?;
                let mut f = match other {
                    Loaded::Found(f) => f.clone(),
                    _ => PinFile::default(),
                };
                let was_empty = f.pins.is_empty();
                f.seed(&taskbar);
                if was_empty {
                    seeded_now = f.pins.clone();
                }
                f
            }
        };
        if !edit(&mut file) {
            return Ok(Changed::Same);
        }
        let at: Vec<usize> = file.pins.iter().enumerate().filter(|(_, p)| seeded_now.contains(p)).map(|(i, _)| i).collect();
        if !at.is_empty() {
            let local = copy_links(at.iter().map(|&i| file.pins[i].to_pinned()).collect());
            for (&i, l) in at.iter().zip(local) {
                file.pins[i] = OwnPin::from_pinned(&l);
            }
        }
        if loaded == Loaded::Unreadable {
            set_aside(path).map_err(|e| ChangeError::Disk(e.to_string()))?;
        }
        save(path, &file).map_err(|e| ChangeError::Disk(e.to_string()))?;
        Ok(Changed::Written)
    }
}

pub mod pinorder {
    use std::path::Path;
    use super::model::DockApp;
    use super::ownpins::{OwnPin, PinFile, pin_from_app};

    #[derive(Clone, Debug)]
    pub enum Placed {
        Existing(usize),
        New(Box<DockApp>),
    }

    fn same_name(a: &str, b: &str) -> bool {
        a.trim().to_lowercase() == b.trim().to_lowercase()
    }

    impl PinFile {
        pub fn apply_order(&mut self, placed: &[Placed], before: &[String], exists: impl Fn(&Path) -> bool) -> bool {
            let alive = self.alive_indices(exists);
            if alive.len() != before.len() || alive.iter().zip(before).any(|(&i, name)| !same_name(&self.pins[i].name, name)) {
                return false;
            }
            let mut work = self.clone();
            let mut at: Vec<usize> = Vec::with_capacity(placed.len());
            for p in placed {
                let i = match p {
                    Placed::Existing(n) => match alive.get(*n) {
                        Some(&i) => i,
                        None => return false,
                    },
                    Placed::New(app) => match pin_from_app(app) {
                        Some(pin) => {
                            work.pins.push(pin);
                            work.pins.len() - 1
                        }
                        None => return false,
                    },
                };
                if at.contains(&i) {
                    return false;
                }
                at.push(i);
            }
            let mut slots = at.clone();
            slots.sort_unstable();
            let mut pins: Vec<OwnPin> = work.pins.clone();
            for (slot, &from) in slots.iter().zip(&at) {
                pins[*slot] = work.pins[from].clone();
            }
            if pins == self.pins {
                return false;
            }
            self.pins = pins;
            true
        }
    }
}

pub mod startapps {
    use std::path::PathBuf;
    use crate::apps::App;

    pub fn launch(_app: &App) -> anyhow::Result<()> {
        Ok(())
    }

    pub fn location(_app: &App) -> Option<PathBuf> {
        None
    }

    pub fn launch_as_admin(_app: &App) -> anyhow::Result<()> {
        Ok(())
    }

    pub fn launch_file_as_admin(_path: &std::path::Path) -> anyhow::Result<()> {
        Ok(())
    }

    pub fn is_cancelled(_e: &anyhow::Error) -> bool {
        false
    }
}

pub mod tray_tip {
    use super::layout::{Rect, px};

    pub const DWELL_MS: u64 = 400;

    #[derive(Clone, Debug, PartialEq, Eq)]
    pub enum TipInput<K> {
        Icon(Option<K>),
        Press,
        Block(bool),
    }

    #[derive(Clone, Debug, PartialEq, Eq)]
    pub enum TipOutput<K> {
        Nothing,
        Show(K),
        Swap(K),
        Hide,
    }

    #[derive(Clone, Debug)]
    pub struct TipMachine<K> {
        shown: Option<K>,
        dwell: Option<(K, u64)>,
        on_icon: Option<K>,
        blocked: bool,
        suppressed: Option<K>,
    }

    impl<K> Default for TipMachine<K> {
        fn default() -> Self {
            TipMachine { shown: None, dwell: None, on_icon: None, blocked: false, suppressed: None }
        }
    }

    impl<K: Clone + PartialEq> TipMachine<K> {
        pub fn new() -> Self {
            Self::default()
        }

        pub fn shown(&self) -> Option<&K> {
            self.shown.as_ref()
        }

        fn hide(&mut self) -> TipOutput<K> {
            self.dwell = None;
            if self.shown.take().is_some() { TipOutput::Hide } else { TipOutput::Nothing }
        }

        pub fn dismiss(&mut self) -> TipOutput<K> {
            self.on_icon = None;
            self.hide()
        }

        pub fn input(&mut self, now_ms: u64, input: TipInput<K>) -> TipOutput<K> {
            match input {
                TipInput::Block(on) => {
                    self.blocked = on;
                    if on { self.hide() } else { TipOutput::Nothing }
                }
                TipInput::Press => {
                    self.suppressed = self.on_icon.clone();
                    self.hide()
                }
                TipInput::Icon(k) => {
                    self.on_icon = k.clone();
                    if self.suppressed.is_some() && self.suppressed != k {
                        self.suppressed = None;
                    }
                    if self.blocked {
                        return TipOutput::Nothing;
                    }
                    match (self.shown.clone(), k) {
                        (Some(shown), Some(k)) => {
                            if k == shown {
                                TipOutput::Nothing
                            } else if self.suppressed.as_ref() == Some(&k) {
                                self.hide()
                            } else {
                                self.shown = Some(k.clone());
                                TipOutput::Swap(k)
                            }
                        }
                        (Some(_), None) => self.hide(),
                        (None, Some(k)) => {
                            if self.suppressed.as_ref() == Some(&k) {
                                self.dwell = None;
                            } else if self.dwell.as_ref().map(|(d, _)| d) != Some(&k) {
                                self.dwell = Some((k, now_ms));
                            }
                            TipOutput::Nothing
                        }
                        (None, None) => {
                            self.dwell = None;
                            TipOutput::Nothing
                        }
                    }
                }
            }
        }

        pub fn tick(&mut self, now_ms: u64) -> TipOutput<K> {
            if let Some((k, since)) = self.dwell.clone()
                && !self.blocked
                && now_ms.saturating_sub(since) >= DWELL_MS
            {
                self.dwell = None;
                self.shown = Some(k.clone());
                return TipOutput::Show(k);
            }
            TipOutput::Nothing
        }

        pub fn deadline(&self) -> Option<u64> {
            self.dwell.as_ref().filter(|_| !self.blocked).map(|(_, since)| since + DWELL_MS)
        }
    }

    pub const MAX_CHARS: usize = 200;
    pub const MAX_W: f32 = 320.0;
    pub const MIN_W: f32 = 48.0;
    pub const PAD_X: f32 = 10.0;
    pub const PAD_Y: f32 = 6.0;
    pub const LINE_H: f32 = 16.0;
    pub const GAP: f32 = 8.0;

    pub fn clean(raw: &str) -> String {
        let mut out = String::with_capacity(raw.len().min(MAX_CHARS * 2));
        let mut last_blank = true;
        for c in raw.replace("\r\n", "\n").replace('\r', "\n").chars() {
            let c = if c == '\n' { c } else if c.is_control() || c.is_whitespace() { ' ' } else { c };
            if c == ' ' {
                if !last_blank {
                    out.push(' ');
                }
                last_blank = true;
            } else {
                if c == '\n' && out.ends_with(' ') {
                    out.pop();
                }
                out.push(c);
                last_blank = c == '\n';
            }
        }
        let t: String = out.trim().chars().take(MAX_CHARS).collect();
        t.trim_end().to_string()
    }

    pub const MAX_TEXT_W: f32 = MAX_W - 2.0 * PAD_X;

    pub fn size(text_w: f32, lines: usize) -> (f32, f32) {
        let w = (text_w.ceil() + 1.0 + 2.0 * PAD_X).clamp(MIN_W, MAX_W);
        (w, 2.0 * PAD_Y + lines.max(1) as f32 * LINE_H)
    }

    pub fn lines_in_height(height: f32) -> usize {
        ((height + 0.5 - 2.0 * PAD_Y) / LINE_H).floor().max(1.0) as usize
    }

    pub fn rect(anchor_center_x: i32, anchor_top: i32, anchor_bottom: i32, size: (f32, f32), scale: f32, work: Rect) -> Rect {
        let w = px(size.0, scale).clamp(1, work.width().max(1));
        let h = px(size.1, scale).clamp(1, work.height().max(1));
        let gap = px(GAP, scale);
        let above = anchor_top - gap - h;
        let top = if above >= work.top { above } else { (anchor_bottom + gap).min((work.bottom - h).max(work.top)) };
        let left = (anchor_center_x - w / 2).clamp(work.left, (work.right - w).max(work.left));
        Rect::from_xywh(left, top, w, h)
    }

    pub fn pointer_off(cursor: (i32, i32), icon: Rect) -> bool {
        !icon.contains(cursor.0, cursor.1)
    }
}

pub mod tray_order {
    use std::collections::{HashMap, HashSet};
    use std::path::{Path, PathBuf};
    use serde::{Deserialize, Serialize};

    pub const FILE: &str = "tray-order.json";
    pub const VERSION: u32 = 1;
    pub const MAX_REMEMBERED: usize = 256;

    #[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
    pub struct StableId(String);

    fn is_guid_body(s: &str) -> bool {
        let b = s.as_bytes();
        b.len() == 36 && b.iter().enumerate().all(|(i, c)| if matches!(i, 8 | 13 | 18 | 23) { *c == b'-' } else { c.is_ascii_hexdigit() })
    }

    impl StableId {
        pub fn from_guid(guid: &str) -> Option<StableId> {
            let t = guid.trim();
            let body = t.strip_prefix('{').and_then(|r| r.strip_suffix('}')).unwrap_or(t);
            if !is_guid_body(body) || body.bytes().all(|c| c == b'0' || c == b'-') {
                return None;
            }
            Some(StableId(format!("guid:{{{}}}", body.to_lowercase())))
        }

        pub fn from_program(exe: &str, id: u32) -> StableId {
            StableId(format!("exe:{}|{id}", exe.trim().replace('/', "\\").to_lowercase()))
        }

        pub fn of(guid: Option<&str>, exe: &str, id: u32) -> StableId {
            guid.and_then(StableId::from_guid).unwrap_or_else(|| StableId::from_program(exe, id))
        }

        pub fn from_stored(s: &str) -> Option<StableId> {
            if let Some(rest) = s.strip_prefix("guid:") {
                let id = StableId::from_guid(rest)?;
                return (id.0 == s).then_some(id);
            }
            let rest = s.strip_prefix("exe:")?;
            let (path, id) = rest.rsplit_once('|')?;
            let id_ok = !id.is_empty() && id.bytes().all(|c| c.is_ascii_digit()) && id.parse::<u32>().is_ok();
            (id_ok && path == path.to_lowercase() && !path.contains('/') && path.trim() == path).then(|| StableId(s.to_string()))
        }

        pub fn as_str(&self) -> &str {
            &self.0
        }
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum Dest {
        Strip,
        Hidden,
    }

    #[derive(Clone, Debug, Default, PartialEq, Eq)]
    pub struct Arrangement {
        pub all: Vec<usize>,
        pub hidden: Vec<bool>,
    }

    impl Arrangement {
        pub fn strip(&self) -> Vec<usize> {
            self.all.iter().copied().filter(|&i| !self.hidden[i]).collect()
        }

        pub fn hidden_list(&self) -> Vec<usize> {
            self.all.iter().copied().filter(|&i| self.hidden[i]).collect()
        }
    }

    #[derive(Clone, Debug, Default, PartialEq, Eq)]
    pub struct TrayOrder {
        order: Vec<StableId>,
        hidden: Vec<StableId>,
        shown: Vec<StableId>,
    }

    impl TrayOrder {
        pub fn new() -> TrayOrder {
            TrayOrder::default()
        }

        pub fn is_empty(&self) -> bool {
            self.order.is_empty() && self.hidden.is_empty() && self.shown.is_empty()
        }

        pub fn place_of(&self, id: &StableId) -> Dest {
            if self.shown.contains(id) && !self.hidden.contains(id) { Dest::Strip } else { Dest::Hidden }
        }

        fn is_hidden(&self, id: &StableId) -> bool {
            self.place_of(id) == Dest::Hidden
        }

        pub fn arrange(&self, present: &[StableId]) -> Arrangement {
            let mut rank: HashMap<&StableId, usize> = HashMap::with_capacity(self.order.len());
            for (i, id) in self.order.iter().enumerate() {
                rank.entry(id).or_insert(i);
            }
            let mut all: Vec<usize> = (0..present.len()).collect();
            let placed = |i: usize| rank.get(&present[i]).copied();
            all.sort_by(|&a, &b| match (placed(a), placed(b)) {
                (Some(x), Some(y)) => x.cmp(&y).then(a.cmp(&b)),
                (Some(_), None) => std::cmp::Ordering::Less,
                (None, Some(_)) => std::cmp::Ordering::Greater,
                (None, None) => present[a].cmp(&present[b]).then(a.cmp(&b)),
            });
            let hidden = present.iter().map(|id| self.is_hidden(id)).collect();
            Arrangement { all, hidden }
        }

        pub fn reorder(&mut self, present: &[StableId], who: usize, dest: Dest, at: usize) -> bool {
            if who >= present.len() {
                return false;
            }
            let arr = self.arrange(present);
            let before = arr.clone();
            let mut strip: Vec<usize> = arr.strip();
            let mut hid: Vec<usize> = arr.hidden_list();
            strip.retain(|&i| i != who);
            hid.retain(|&i| i != who);
            let list = if dest == Dest::Strip { &mut strip } else { &mut hid };
            list.insert(at.min(list.len()), who);
            let fresh: Vec<StableId> = strip.iter().chain(hid.iter()).map(|&i| present[i].clone()).collect();
            let present_set: HashSet<&StableId> = present.iter().collect();
            let mut next = fresh.iter();
            let mut order: Vec<StableId> = Vec::with_capacity(self.order.len().max(fresh.len()));
            let mut seen: HashSet<StableId> = HashSet::new();
            for id in &self.order {
                if present_set.contains(id) {
                    for n in next.by_ref() {
                        if seen.insert(n.clone()) {
                            order.push(n.clone());
                            break;
                        }
                    }
                } else if seen.insert(id.clone()) {
                    order.push(id.clone());
                }
            }
            for n in next {
                if seen.insert(n.clone()) {
                    order.push(n.clone());
                }
            }
            self.order = order;
            let id = &present[who];
            self.hidden.retain(|h| h != id);
            self.shown.retain(|s| s != id);
            match dest {
                Dest::Hidden => self.hidden.push(id.clone()),
                Dest::Strip => self.shown.push(id.clone()),
            }
            self.trim(&present_set);
            self.arrange(present) != before
        }

        fn trim(&mut self, present: &HashSet<&StableId>) {
            let mut over = self.order.len().saturating_sub(MAX_REMEMBERED);
            if over > 0 {
                self.order.retain(|id| {
                    if over > 0 && !present.contains(id) {
                        over -= 1;
                        false
                    } else {
                        true
                    }
                });
            }
            let kept: HashSet<&StableId> = self.order.iter().collect();
            self.hidden.retain(|h| kept.contains(h) || present.contains(h));
            self.hidden.truncate(MAX_REMEMBERED);
            self.shown.retain(|s| kept.contains(s) || present.contains(s));
            self.shown.truncate(MAX_REMEMBERED);
        }

        pub fn to_json(&self) -> String {
            let ids = |l: &[StableId]| l.iter().map(|i| i.0.clone()).collect::<Vec<_>>();
            let file = FileForm { version: VERSION, order: ids(&self.order), hidden: ids(&self.hidden), shown: Some(ids(&self.shown)) };
            serde_json::to_string_pretty(&file).unwrap_or_else(|_| "{}".into()) + "\n"
        }

        pub fn parse(text: &str) -> Option<TrayOrder> {
            let file: FileForm = serde_json::from_str(text).ok()?;
            if file.version > VERSION {
                return None;
            }
            let mut seen = HashSet::new();
            let mut order: Vec<StableId> = file.order.iter().filter_map(|s| StableId::from_stored(s)).filter(|i| seen.insert(i.clone())).collect();
            let mut seen_h = HashSet::new();
            let hidden: Vec<StableId> = file.hidden.iter().filter_map(|s| StableId::from_stored(s)).filter(|i| seen_h.insert(i.clone())).collect();
            for h in &hidden {
                if seen.insert(h.clone()) {
                    order.push(h.clone());
                }
            }
            order.truncate(MAX_REMEMBERED);
            let mut seen_s = HashSet::new();
            let shown: Vec<StableId> = match &file.shown {
                Some(list) => list.iter().filter_map(|s| StableId::from_stored(s)).filter(|i| seen_s.insert(i.clone())).collect(),
                None => order.iter().filter(|i| !hidden.contains(i)).cloned().collect(),
            };
            for s in &shown {
                if seen.insert(s.clone()) {
                    order.push(s.clone());
                }
            }
            order.truncate(MAX_REMEMBERED);
            Some(TrayOrder { order, hidden, shown })
        }
    }

    #[derive(Serialize, Deserialize)]
    struct FileForm {
        #[serde(default)]
        version: u32,
        #[serde(default)]
        order: Vec<String>,
        #[serde(default)]
        hidden: Vec<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        shown: Option<Vec<String>>,
    }

    #[derive(Clone, Debug, PartialEq, Eq)]
    pub enum Loaded {
        Absent,
        Unreadable,
        Found(TrayOrder),
    }

    pub fn load_checked(path: &Path) -> Loaded {
        match std::fs::read_to_string(path) {
            Ok(text) => TrayOrder::parse(&text).map_or(Loaded::Unreadable, Loaded::Found),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Loaded::Absent,
            Err(_) => Loaded::Unreadable,
        }
    }

    pub fn set_aside(path: &Path) -> std::io::Result<PathBuf> {
        for n in 1..100 {
            let name = if n == 1 { "broken".to_string() } else { format!("broken{n}") };
            let to = path.with_extension(format!("json.{name}"));
            if !to.exists() {
                std::fs::rename(path, &to)?;
                return Ok(to);
            }
        }
        Err(std::io::Error::other("too many set-aside tray order files"))
    }

    pub fn save(path: &Path, order: &TrayOrder) -> std::io::Result<()> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let tmp = path.with_extension(format!("json.{}.tmp", std::process::id()));
        {
            use std::io::Write;
            let mut f = std::fs::File::create(&tmp)?;
            f.write_all(order.to_json().as_bytes())?;
            f.sync_all()?;
        }
        std::fs::rename(&tmp, path).inspect_err(|_| {
            let _ = std::fs::remove_file(&tmp);
        })
    }
}

pub mod startpins {
    use std::io::Write;
    use std::path::Path;
    use serde::{Deserialize, Serialize};
    use super::model::{DockApp, Launch, PinnedApp};
    use crate::apps::App;

    pub const FILE: &str = "start-pins.json";
    pub const SEED_MAX: usize = 24;

    #[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
    pub struct Pin {
        pub id: String,
        pub name: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub folder: Option<String>,
    }

    #[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
    pub struct PinFile {
        pub version: u32,
        pub seeded: bool,
        pub pins: Vec<Pin>,
    }

    impl Default for PinFile {
        fn default() -> Self {
            PinFile { version: 1, seeded: false, pins: Vec::new() }
        }
    }

    pub fn same_id(a: &str, b: &str) -> bool {
        a.eq_ignore_ascii_case(b)
    }

    impl PinFile {
        pub fn to_json(&self) -> String {
            serde_json::to_string_pretty(self).unwrap_or_default()
        }

        pub fn parse(text: &str) -> Option<PinFile> {
            let v: serde_json::Value = serde_json::from_str(text).ok()?;
            let obj = v.as_object()?;
            let pins = obj
                .get("pins")
                .and_then(|p| p.as_array())
                .map(|a| a.iter().filter_map(|e| serde_json::from_value::<Pin>(e.clone()).ok()).filter(|p| !p.id.trim().is_empty()).collect())
                .unwrap_or_default();
            Some(PinFile {
                version: obj.get("version").and_then(|x| x.as_u64()).unwrap_or(1) as u32,
                seeded: obj.get("seeded").and_then(|x| x.as_bool()).unwrap_or(false),
                pins: dedupe(pins),
            })
        }

        pub fn is_pinned(&self, id: &str) -> bool {
            self.pins.iter().any(|p| same_id(&p.id, id))
        }

        pub fn pin(&mut self, app: &App) -> bool {
            if self.is_pinned(&app.id) {
                return false;
            }
            self.pins.push(Pin { id: app.id.clone(), name: app.name.clone(), folder: None });
            true
        }

        pub fn unpin(&mut self, id: &str) -> bool {
            let before = self.pins.len();
            self.pins.retain(|p| !same_id(&p.id, id));
            self.pins.len() != before
        }

        pub fn resolve<'a>(&'a self, apps: &[App]) -> Vec<(usize, &'a Pin)> {
            self.pins.iter().filter_map(|p| apps.iter().position(|a| same_id(&a.id, &p.id)).map(|i| (i, p))).collect()
        }
    }

    fn dedupe(pins: Vec<Pin>) -> Vec<Pin> {
        let mut out: Vec<Pin> = Vec::with_capacity(pins.len());
        for p in pins {
            if !out.iter().any(|o| same_id(&o.id, &p.id)) {
                out.push(p);
            }
        }
        out
    }

    pub fn seed(taskbar: &[PinnedApp], apps: &[App]) -> Vec<Pin> {
        let mut out: Vec<Pin> = Vec::new();
        for t in taskbar {
            let found = find_app(t, apps);
            if let Some(a) = found
                && !out.iter().any(|o| same_id(&o.id, &a.id))
            {
                out.push(Pin { id: a.id.clone(), name: a.name.clone(), folder: None });
            }
            if out.len() >= SEED_MAX {
                break;
            }
        }
        out
    }

    fn find_app<'a>(t: &PinnedApp, apps: &'a [App]) -> Option<&'a App> {
        if let Some(aumid) = t.aumid.as_deref().filter(|a| !a.is_empty())
            && let Some(a) = apps.iter().find(|a| same_id(&a.id, aumid))
        {
            return Some(a);
        }
        if let Some(exe) = t.exe.as_deref() {
            let tail = last_two_parts(exe);
            if !tail.is_empty()
                && let Some(a) = apps.iter().find(|a| a.id.to_lowercase().replace('/', "\\").ends_with(&tail))
            {
                return Some(a);
            }
        }
        let name = fold(&t.name);
        if name.is_empty() {
            return None;
        }
        apps.iter().find(|a| fold(&a.name) == name)
    }

    fn last_two_parts(path: &str) -> String {
        let p = path.to_lowercase().replace('/', "\\");
        let parts: Vec<&str> = p.split('\\').filter(|s| !s.is_empty()).collect();
        if parts.len() < 2 {
            return String::new();
        }
        format!("\\{}\\{}", parts[parts.len() - 2], parts[parts.len() - 1])
    }

    fn fold(s: &str) -> String {
        s.trim().chars().flat_map(char::to_lowercase).filter(|c| *c != '\u{307}').collect()
    }

    pub fn load(path: &Path) -> Option<PinFile> {
        match load_checked(path) {
            Loaded::Found(f) => Some(f),
            _ => None,
        }
    }

    #[derive(Clone, Debug, PartialEq, Eq)]
    pub enum Loaded {
        Absent,
        Unreadable,
        Found(PinFile),
    }

    pub fn load_checked(path: &Path) -> Loaded {
        match std::fs::read_to_string(path) {
            Ok(text) => PinFile::parse(&text).map_or(Loaded::Unreadable, Loaded::Found),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Loaded::Absent,
            Err(_) => Loaded::Unreadable,
        }
    }

    #[derive(Clone, Debug, PartialEq, Eq)]
    pub enum Plan {
        Use(PinFile),
        Seed { base: PinFile, set_aside: bool },
        Wait,
    }

    pub fn plan(loaded: Loaded, apps_known: bool) -> Plan {
        match loaded {
            Loaded::Found(f) if f.seeded => Plan::Use(f),
            _ if !apps_known => Plan::Wait,
            Loaded::Found(base) => Plan::Seed { base, set_aside: false },
            Loaded::Absent => Plan::Seed { base: PinFile::default(), set_aside: false },
            Loaded::Unreadable => Plan::Seed { base: PinFile::default(), set_aside: true },
        }
    }

    pub fn seeded_file(mut base: PinFile, taskbar: Option<&[PinnedApp]>, apps: &[App]) -> Option<PinFile> {
        let taskbar = taskbar?;
        if base.pins.is_empty() {
            base.pins = seed(taskbar, apps);
        }
        base.seeded = true;
        Some(base)
    }

    pub fn set_aside(path: &Path) -> std::io::Result<std::path::PathBuf> {
        for n in 1..100 {
            let name = if n == 1 { "broken".to_string() } else { format!("broken{n}") };
            let to = path.with_extension(format!("json.{name}"));
            if !to.exists() {
                std::fs::rename(path, &to)?;
                return Ok(to);
            }
        }
        Err(std::io::Error::other("too many set-aside pin files"))
    }

    pub struct OrderedWriter {
        next: std::sync::atomic::AtomicU64,
        done: std::sync::Mutex<u64>,
    }

    impl OrderedWriter {
        pub const fn new() -> Self {
            OrderedWriter { next: std::sync::atomic::AtomicU64::new(0), done: std::sync::Mutex::new(0) }
        }

        pub fn ticket(&self) -> u64 {
            self.next.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1
        }

        pub fn write(&self, ticket: u64, path: &Path, file: &PinFile) -> std::io::Result<bool> {
            let mut done = self.done.lock().unwrap_or_else(|p| p.into_inner());
            if ticket < *done {
                return Ok(false);
            }
            save(path, file)?;
            *done = ticket;
            Ok(true)
        }
    }

    impl Default for OrderedWriter {
        fn default() -> Self {
            Self::new()
        }
    }

    pub fn save(path: &Path, file: &PinFile) -> std::io::Result<()> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let tmp = path.with_extension(format!("json.{}.tmp", std::process::id()));
        {
            let mut f = std::fs::File::create(&tmp)?;
            f.write_all(file.to_json().as_bytes())?;
            f.sync_all()?;
        }
        std::fs::rename(&tmp, path).inspect_err(|_| {
            let _ = std::fs::remove_file(&tmp);
        })
    }

    pub fn app_for_dock(dock: &DockApp, apps: &[App]) -> Option<usize> {
        dock_app_in(&dock.key, dock.launch.as_ref(), apps).or_else(|| {
            let (_, exe) = super::model::jump_identity(dock);
            dock_app_in(&exe?.to_string_lossy(), None, apps)
        })
    }

    fn dock_app_in(key: &str, launch: Option<&Launch>, apps: &[App]) -> Option<usize> {
        let mut names: Vec<String> = vec![key.to_string()];
        match launch {
            Some(Launch::Packaged(aumid)) => names.push(aumid.clone()),
            Some(Launch::Exe { path, .. }) => names.push(path.to_string_lossy().into_owned()),
            Some(Launch::Link(_)) | None => {}
        }
        names.retain(|n| !n.is_empty());
        apps.iter().position(|a| names.iter().any(|n| same_id(&a.id, n)))
    }
}

pub mod startpage {
    use super::startlist::Move;

    pub const PANEL_W: f32 = 642.0;
    pub const PANEL_MAX_H: f32 = 720.0;
    pub const SIDE_PAD: f32 = 28.0;
    pub const TOP_PAD: f32 = 24.0;
    pub const SEARCH_H: f32 = 36.0;
    pub const SEARCH_RADIUS: f32 = 18.0;
    pub const SECTION_GAP: f32 = 24.0;
    pub const HEAD_H: f32 = 28.0;
    pub const TILE_H: f32 = 94.0;
    pub const TILE_ICON: f32 = 36.0;
    pub const REC_ROW_H: f32 = 52.0;
    pub const FOOTER_H: f32 = 64.0;
    pub const NOTICE_H: f32 = 28.0;
    pub const DIVIDER_H: f32 = 1.0;
    pub const COLS: usize = 6;
    pub const REC_COLS: usize = 2;
    pub const REC_MAX: usize = 6;
    pub const ROWS: usize = 3;
    pub const ROWS_ROOMY: usize = 5;
    const CHROME_H: f32 = TOP_PAD + SEARCH_H + SECTION_GAP + DIVIDER_H + FOOTER_H;

    pub fn room_above(glass_top: i32, work_top: i32, scale: f32, gap: f32) -> f32 {
        let scale = if scale > 0.0 { scale } else { 1.0 };
        ((glass_top - work_top) as f32 / scale - gap).max(0.0)
    }

    pub fn panel_height(room: f32) -> f32 {
        if room.is_nan() { PANEL_MAX_H } else { room.clamp(1.0, PANEL_MAX_H) }
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
    pub enum Page {
        #[default]
        Home,
        All,
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum Escape {
        ClearQuery,
        Back,
        Close,
    }

    pub fn escape(page: Page, query_empty: bool) -> Escape {
        match (query_empty, page) {
            (false, _) => Escape::ClearQuery,
            (true, Page::All) => Escape::Back,
            (true, Page::Home) => Escape::Close,
        }
    }

    pub fn backspace_goes_back(page: Page, query_empty: bool) -> bool {
        page == Page::All && query_empty
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum TabStop {
        Field,
        PageButton,
        Gear,
        Power,
    }

    pub fn next_tab_stop(at: TabStop, back: bool, page_button_shown: bool) -> TabStop {
        let stops: &[TabStop] = if page_button_shown { &[TabStop::Field, TabStop::PageButton, TabStop::Gear, TabStop::Power] } else { &[TabStop::Field, TabStop::Gear, TabStop::Power] };
        let i = stops.iter().position(|s| *s == at).unwrap_or(0);
        stops[if back { (i + stops.len() - 1) % stops.len() } else { (i + 1) % stops.len() }]
    }

    pub fn page_button_shown(searching: bool, apps_ready: bool) -> bool {
        !searching && apps_ready
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub struct HomeLayout {
        pub rows: usize,
        pub per_page: usize,
        pub pages: usize,
        pub rec_rows: usize,
    }

    impl HomeLayout {
        pub fn height(self) -> f32 {
            CHROME_H + pinned_cost(self.rows) + rec_cost(self.rec_rows)
        }
    }

    fn pinned_cost(rows: usize) -> f32 {
        HEAD_H + rows as f32 * TILE_H
    }

    fn rec_cost(rows: usize) -> f32 {
        if rows == 0 { 0.0 } else { SECTION_GAP + HEAD_H + rows as f32 * REC_ROW_H }
    }

    pub fn page_room(h: f32, notice: bool) -> f32 {
        if notice { (h - NOTICE_H).max(0.0) } else { h }
    }

    pub fn home_layout(h: f32, pins: usize, recs: usize) -> HomeLayout {
        let body = (h - CHROME_H).max(0.0);
        let mut rec_rows = recs.min(REC_MAX).div_ceil(REC_COLS);
        let mut rows = if rec_rows == 0 { pins.div_ceil(COLS).clamp(ROWS, ROWS_ROOMY) } else { ROWS };
        while pinned_cost(rows) + rec_cost(rec_rows) > body {
            if rows > 2 {
                rows -= 1;
            } else if rec_rows > 1 {
                rec_rows -= 1;
            } else if rows > 1 {
                rows -= 1;
            } else if rec_rows > 0 {
                rec_rows = 0;
            } else {
                break;
            }
        }
        let per_page = rows * COLS;
        HomeLayout { rows, per_page, pages: pins.div_ceil(per_page).max(1), rec_rows }
    }

    /// Page the pins rather than squeezing the alphabetical list out of the overview.
    pub fn overview_layout(h: f32, pins: usize) -> HomeLayout {
        let max_rows = ((h - CHROME_H - HEAD_H * 2.0 - SECTION_GAP - 126.0) / TILE_H).floor().clamp(0.0, 2.0) as usize;
        let rows = pins.div_ceil(COLS).min(max_rows.max(1));
        let per_page = rows.max(1) * COLS;
        HomeLayout { rows, per_page, pages: pins.div_ceil(per_page).max(1), rec_rows: 0 }
    }

    pub fn page_of(pin: usize, per_page: usize) -> usize {
        pin / per_page.max(1)
    }

    pub fn page_range(page: usize, per_page: usize, pins: usize) -> std::ops::Range<usize> {
        let from = (page * per_page).min(pins);
        from..(from + per_page).min(pins)
    }

    pub fn clamp_page(page: usize, pages: usize) -> usize {
        page.min(pages.max(1) - 1)
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum Spot {
        Pin(usize),
        Rec(usize),
    }

    pub fn step_home(cur: Option<Spot>, mv: Move, page: usize, per_page: usize, pins: usize, recs: usize) -> Option<Spot> {
        let per_page = per_page.max(COLS);
        let first = || if pins > 0 { Some(Spot::Pin(page_range(page, per_page, pins).start)) } else if recs > 0 { Some(Spot::Rec(0)) } else { None };
        let Some(cur) = cur else {
            return match mv {
                Move::Down | Move::Right | Move::PageDown => first(),
                _ => None,
            };
        };
        match cur {
            Spot::Pin(i) => {
                if pins == 0 {
                    return if recs > 0 { Some(Spot::Rec(0)) } else { None };
                }
                let i = i.min(pins - 1);
                let at = page_of(i, per_page);
                let page_end = ((at + 1) * per_page).min(pins);
                Some(match mv {
                    Move::Left => Spot::Pin(i.saturating_sub(1)),
                    Move::Right => Spot::Pin((i + 1).min(pins - 1)),
                    Move::Up => Spot::Pin(if i % per_page >= COLS { i - COLS } else { i }),
                    Move::Down => {
                        if (i / COLS + 1) * COLS < page_end {
                            Spot::Pin((i + COLS).min(page_end - 1))
                        } else if recs > 0 {
                            Spot::Rec(if recs > 1 && (i % COLS) >= COLS / 2 { 1 } else { 0 })
                        } else {
                            Spot::Pin(i)
                        }
                    }
                    Move::PageDown => {
                        if page_end < pins { Spot::Pin((i + per_page).min(pins - 1)) } else { Spot::Pin(i) }
                    }
                    Move::PageUp => {
                        if at > 0 { Spot::Pin(i - per_page) } else { Spot::Pin(i) }
                    }
                })
            }
            Spot::Rec(j) => {
                if recs == 0 {
                    return None;
                }
                let j = j.min(recs - 1);
                Some(match mv {
                    Move::Left => Spot::Rec(if j % REC_COLS == 1 { j - 1 } else { j }),
                    Move::Right => Spot::Rec(if j % REC_COLS == 0 && j + 1 < recs { j + 1 } else { j }),
                    Move::Down | Move::PageDown => {
                        if (j / REC_COLS + 1) * REC_COLS < recs {
                            Spot::Rec((j + REC_COLS).min(recs - 1))
                        } else {
                            Spot::Rec(j)
                        }
                    }
                    Move::Up | Move::PageUp => {
                        if j >= REC_COLS {
                            Spot::Rec(j - REC_COLS)
                        } else if pins > 0 {
                            let start = page_range(page, per_page, pins).start;
                            let end = (start + per_page).min(pins);
                            let bottom = start + (per_page / COLS - 1) * COLS;
                            Spot::Pin((bottom + (j % REC_COLS) * (COLS / 2) + COLS / 4).min(end - 1))
                        } else {
                            Spot::Rec(j)
                        }
                    }
                })
            }
        }
    }

    #[derive(Clone, Copy, Debug, Default)]
    pub struct WheelPager {
        rolled: f32,
        quiet_until_ms: u64,
    }

    pub const WHEEL_TURN: f32 = 36.0;
    pub const WHEEL_QUIET_MS: u64 = 320;

    impl WheelPager {
        pub fn feed(&mut self, dy: f32, now_ms: u64) -> i32 {
            if now_ms < self.quiet_until_ms {
                self.rolled = 0.0;
                return 0;
            }
            if self.rolled * dy < 0.0 {
                self.rolled = 0.0;
            }
            self.rolled += dy;
            if self.rolled.abs() < WHEEL_TURN {
                return 0;
            }
            let turn = if self.rolled < 0.0 { 1 } else { -1 };
            self.rolled = 0.0;
            self.quiet_until_ms = now_ms + WHEEL_QUIET_MS;
            turn
        }
    }

    pub fn spot_after_turn(spot: Option<Spot>) -> Option<Spot> {
        match spot {
            Some(Spot::Pin(_)) => None,
            other => other,
        }
    }

    pub fn turned(page: usize, pages: usize, turn: i32) -> usize {
        let p = if turn < 0 { page.saturating_sub(1) } else if turn > 0 { page + 1 } else { page };
        clamp_page(p, pages)
    }
}

pub mod startpane {
    pub const LIST_W: f32 = 296.0;
    pub const ICON: f32 = 56.0;
    pub const ROW_H: f32 = 34.0;
    pub const JUMP_MAX: usize = 7;

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum Kind {
        App,
        Program,
        File,
        Folder,
        Link,
        Web,
        Setting,
        StartMain,
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
    pub enum Act {
        Open,
        Admin,
        Location,
        PinStart,
        UnpinStart,
        PinDock,
        Uninstall,
        OpenWith,
        CopyPath,
        CopyLink,
    }

    #[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
    pub struct Facts {
        pub has_program: bool,
        pub pinned_start: bool,
    }

    pub fn actions(kind: Kind, f: Facts) -> Vec<Act> {
        match kind {
            Kind::App => {
                let mut v = vec![Act::Open, Act::Admin];
                if f.has_program {
                    v.push(Act::Location);
                }
                v.push(if f.pinned_start { Act::UnpinStart } else { Act::PinStart });
                v.push(Act::PinDock);
                v.push(Act::Uninstall);
                v
            }
            Kind::Program => vec![Act::Open, Act::Admin, Act::Location, Act::CopyPath],
            Kind::File => vec![Act::Open, Act::OpenWith, Act::Location, Act::CopyPath],
            Kind::Folder => vec![Act::Open, Act::Location, Act::CopyPath],
            Kind::Link => vec![Act::Open, Act::CopyLink],
            Kind::Web | Kind::Setting | Kind::StartMain => vec![Act::Open],
        }
    }

    pub fn shortcut(act: Act) -> Option<&'static str> {
        match act {
            Act::Open => Some("Enter"),
            Act::Admin => Some("Ctrl+Shift+Enter"),
            Act::Location => Some("Ctrl+Enter"),
            _ => None,
        }
    }

    pub fn enter_act(ctrl: bool, shift: bool) -> Act {
        match (ctrl, shift) {
            (true, true) => Act::Admin,
            (true, false) => Act::Location,
            _ => Act::Open,
        }
    }

    pub fn starts_group(actions: &[Act], ix: usize) -> bool {
        let lasting = |a: Act| matches!(a, Act::PinStart | Act::UnpinStart | Act::PinDock);
        match actions.get(ix) {
            Some(Act::Uninstall) => true,
            Some(a) if lasting(*a) => ix > 0 && !lasting(actions[ix - 1]),
            _ => false,
        }
    }

    pub fn is_program_ext(ext: &str) -> bool {
        matches!(ext, "exe" | "com" | "bat" | "cmd")
    }

    pub fn jump_order(sections: usize, tasks_from: Option<usize>) -> Vec<usize> {
        let mut out = Vec::with_capacity(sections);
        if let Some(t) = tasks_from {
            out.extend(t..sections);
            out.extend(0..t);
        } else {
            out.extend(0..sections);
        }
        out
    }

    pub fn jump_shown(lens: &[usize], max: usize) -> Vec<usize> {
        let mut left = max;
        lens.iter()
            .map(|&n| {
                let k = n.min(left);
                left -= k;
                k
            })
            .collect()
    }

    pub fn step(cursor: usize, up: bool, rows: usize) -> usize {
        if rows == 0 {
            0
        } else if up {
            (cursor + rows - 1) % rows
        } else {
            (cursor + 1) % rows
        }
    }
}

pub mod startkeys {
    use super::startlist::{self, Cursor, Move};
    use super::startpage::{self, COLS, REC_COLS, Spot, TabStop};

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum FieldAt {
        Top,
        Bottom,
    }

    pub fn field_at(in_row: bool) -> FieldAt {
        if in_row { FieldAt::Bottom } else { FieldAt::Top }
    }

    fn nearest_to_a_field_below(page: usize, per_page: usize, pins: usize, recs: usize) -> Option<Spot> {
        if recs > 0 {
            return Some(Spot::Rec((recs - 1) / REC_COLS * REC_COLS));
        }
        if pins == 0 {
            return None;
        }
        let per_page = per_page.max(COLS);
        let range = startpage::page_range(page, per_page, pins);
        (!range.is_empty()).then(|| Spot::Pin(range.start + (range.len() - 1) / COLS * COLS))
    }

    pub fn home_step(field: FieldAt, cur: Option<Spot>, mv: Move, page: usize, per_page: usize, pins: usize, recs: usize) -> Option<Spot> {
        let next = startpage::step_home(cur, mv, page, per_page, pins, recs);
        if field == FieldAt::Top {
            return next;
        }
        match (cur, mv) {
            (None, Move::Up | Move::PageUp) => nearest_to_a_field_below(page, per_page, pins, recs),
            (Some(c), Move::Down) if next == Some(c) => None,
            _ => next,
        }
    }

    pub fn list_step(field: FieldAt, cur: Option<Cursor>, mv: Move, apps: usize, nearest: Option<usize>) -> Option<Cursor> {
        let next = startlist::step(cur, mv, 0, apps);
        match (field, cur, mv) {
            (FieldAt::Bottom, Some(c), Move::Down) if next == Some(c) => None,
            (FieldAt::Bottom, None, Move::Up | Move::PageUp) => nearest.filter(|&j| j < apps).map(Cursor::App),
            _ => next,
        }
    }

    pub fn results_step(selected: usize, up: bool, n: usize) -> usize {
        startlist::step_results(selected, up, n)
    }

    pub fn tab_stop(field: FieldAt, at: TabStop, back: bool, page_button_shown: bool) -> TabStop {
        if field == FieldAt::Top {
            return startpage::next_tab_stop(at, back, page_button_shown);
        }
        let stops: &[TabStop] = if page_button_shown { &[TabStop::Gear, TabStop::Power, TabStop::PageButton, TabStop::Field] } else { &[TabStop::Gear, TabStop::Power, TabStop::Field] };
        let i = stops.iter().position(|s| *s == at).unwrap_or(stops.len() - 1);
        stops[if back { (i + stops.len() - 1) % stops.len() } else { (i + 1) % stops.len() }]
    }
}

pub mod hyperisland {
    use super::layout::Rect;

    #[derive(Debug, Clone, PartialEq)]
    pub enum Activity {
        Volume { level: f32, muted: bool },
        Brightness { level: f32 },
        Headset { name: String, battery: Option<u8> },
        Power { plugged: bool, percent: Option<u8>, low: bool },
        Language { code: String },
        SafeToRemove { letter: char, label: String },
        Music { title: String, artist: String, app: String, playing: bool },
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
    pub enum Kind {
        Volume,
        Brightness,
        Headset,
        Power,
        Language,
        SafeToRemove,
        Music,
    }

    impl Activity {
        pub fn kind(&self) -> Kind {
            match self {
                Activity::Volume { .. } => Kind::Volume,
                Activity::Brightness { .. } => Kind::Brightness,
                Activity::Headset { .. } => Kind::Headset,
                Activity::Power { .. } => Kind::Power,
                Activity::Language { .. } => Kind::Language,
                Activity::SafeToRemove { .. } => Kind::SafeToRemove,
                Activity::Music { .. } => Kind::Music,
            }
        }
    }

    pub fn duration_ms(kind: Kind) -> u64 {
        match kind {
            Kind::Volume | Kind::Brightness => 1500,
            Kind::Headset | Kind::Power | Kind::Language | Kind::SafeToRemove | Kind::Music => 3000,
        }
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum Form {
        Hidden,
        Compact,
        CompactAndMinimal,
        Expanded,
    }

    #[derive(Debug, Clone, Default)]
    pub struct Island {
        live: Vec<(Activity, u64)>,
        expanded: bool,
        closed: bool,
        turns: usize,
    }

    impl Island {
        pub fn new() -> Island {
            Island::default()
        }

        pub fn push(&mut self, a: Activity, now_ms: u64) {
            let kind = a.kind();
            self.live.retain(|(x, _)| x.kind() != kind);
            self.live.insert(0, (a, now_ms + duration_ms(kind)));
            self.closed = false;
            self.turns = 0;
        }

        pub fn tick(&mut self, now_ms: u64) -> bool {
            if self.expanded {
                return false;
            }
            let before = self.live.len();
            self.live.retain(|(_, until)| *until > now_ms);
            if self.live.is_empty() {
                self.closed = false;
                self.turns = 0;
            }
            self.live.len() != before
        }

        pub fn has_live(&self) -> bool {
            !self.live.is_empty()
        }

        pub fn form(&self) -> Form {
            match (self.live.len(), self.expanded) {
                (0, _) => Form::Hidden,
                _ if self.closed => Form::Hidden,
                (_, true) => Form::Expanded,
                (1, false) => Form::Compact,
                _ => Form::CompactAndMinimal,
            }
        }

        pub fn compact(&self) -> Option<&Activity> {
            self.live.first().map(|(a, _)| a)
        }

        pub fn minimal(&self) -> Option<&Activity> {
            if self.expanded { None } else { self.live.get(1).map(|(a, _)| a) }
        }

        pub fn cycle(&mut self, now_ms: u64) {
            if self.live.is_empty() {
                return;
            }
            self.expanded = false;
            if self.closed {
                self.closed = false;
                self.turns = 0;
            } else if self.turns + 1 >= self.live.len() {
                let back = self.turns % self.live.len();
                self.live.rotate_right(back);
                self.closed = true;
                self.turns = 0;
                return;
            } else {
                self.live.rotate_left(1);
                self.turns += 1;
            }
            let kind = self.live[0].0.kind();
            self.live[0].1 = self.live[0].1.max(now_ms + duration_ms(kind));
        }

        pub fn expand(&mut self) {
            if !self.live.is_empty() {
                self.expanded = true;
            }
        }

        pub fn collapse(&mut self, now_ms: u64) {
            if !self.expanded {
                return;
            }
            self.expanded = false;
            for (a, until) in &mut self.live {
                *until = now_ms + duration_ms(a.kind());
            }
        }

        pub fn next_deadline(&self) -> Option<u64> {
            if self.expanded { None } else { self.live.iter().map(|(_, until)| *until).min() }
        }

        pub fn clear(&mut self) {
            self.live.clear();
            self.expanded = false;
            self.closed = false;
            self.turns = 0;
        }
    }

    pub const COMPACT_H: f32 = 36.0;
    pub const MINIMAL_D: f32 = 36.0;
    pub const GAP: f32 = 8.0;
    pub const EXPANDED_W: f32 = 360.0;
    pub const FULL_SCREEN_LIFT: f32 = 24.0;

    pub fn compact_width(kind: Kind) -> f32 {
        match kind {
            Kind::Volume | Kind::Brightness => 220.0,
            Kind::Language => 96.0,
            Kind::Headset | Kind::Power | Kind::SafeToRemove => 240.0,
            Kind::Music => 320.0,
        }
    }

    pub const MIN_W: f32 = 96.0;
    pub const MAX_W: f32 = 380.0;

    pub fn content_width(a: &Activity) -> f32 {
        let letters = |s: &str| s.chars().count() as f32;
        let chrome = 58.0;
        let w = match a {
            Activity::Volume { .. } | Activity::Brightness { .. } => compact_width(a.kind()),
            Activity::Language { code } => chrome + letters(code) * 9.0,
            Activity::Headset { name, battery } => chrome + letters(name) * 7.5 + battery.map_or(0.0, |_| 44.0),
            Activity::Power { percent, low, plugged } => chrome + if *plugged || *low { 92.0 } else { 46.0 } + percent.map_or(0.0, |_| 40.0),
            Activity::SafeToRemove { label, .. } => chrome + 90.0 + letters(label) * 6.5,
            Activity::Music { title, artist, .. } => chrome + letters(title) * 7.5 + letters(artist) * 6.5 + 24.0,
        };
        w.clamp(MIN_W, MAX_W)
    }

    pub fn expanded_height(kind: Kind) -> f32 {
        match kind {
            Kind::Volume | Kind::Brightness => 96.0,
            Kind::Headset | Kind::Power | Kind::Language | Kind::SafeToRemove => 120.0,
            Kind::Music => 128.0,
        }
    }

    pub fn rect_for(form: Form, kind: Option<Kind>, anchor: Rect, unit: f32, full_screen: bool) -> Rect {
        let kind = kind.unwrap_or(Kind::Volume);
        rect_sized(form, kind, compact_width(kind), anchor, unit, full_screen)
    }

    pub fn rect_sized(form: Form, kind: Kind, compact_w: f32, anchor: Rect, unit: f32, full_screen: bool) -> Rect {
        let px = |v: f32| (v * unit).round() as i32;
        let bottom = if full_screen { anchor.bottom - px(FULL_SCREEN_LIFT) } else { anchor.top - px(GAP) };
        let (w, h) = match form {
            Form::Hidden => (px(compact_w), 0),
            Form::Compact => (px(compact_w), px(COMPACT_H)),
            Form::CompactAndMinimal => (px(compact_w) + px(GAP) + px(MINIMAL_D), px(COMPACT_H)),
            Form::Expanded => (px(EXPANDED_W), px(expanded_height(kind))),
        };
        let centre = (anchor.left + anchor.right) / 2;
        let left = centre - w / 2;
        Rect::new(left, bottom - h, left + w, bottom)
    }

    pub fn target_monitor(front: Option<Rect>, monitors: &[Rect], primary: Rect) -> Rect {
        let Some(f) = front else { return primary };
        let (x, y) = ((f.left + f.right) / 2, (f.top + f.bottom) / 2);
        monitors.iter().copied().find(|m| x >= m.left && x < m.right && y >= m.top && y < m.bottom).unwrap_or(primary)
    }
}

pub mod grow {
    use super::layout::Rect;
    use super::panel::Side;
    use super::startpage;

    pub const OPEN_MS: u32 = 220;
    pub const CLOSE_MS: u32 = 160;
    pub const CONTENT_FADE_START: f32 = 0.5;
    pub const ARM_ENGINE_MAX_MS: u64 = 1000;
    pub const OWN_ROW_H: f32 = startpage::DIVIDER_H + startpage::FOOTER_H;

    pub fn height_without_own_row(h: f32) -> f32 {
        (h - OWN_ROW_H).max(1.0)
    }

    pub fn height_with_own_row(content_h: f32) -> f32 {
        content_h + OWN_ROW_H
    }

    pub type FRect = [f32; 4];

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum Corner {
        BottomLeft,
        BottomRight,
    }

    impl From<Side> for Corner {
        fn from(side: Side) -> Corner {
            match side {
                Side::Left => Corner::BottomLeft,
                Side::Right => Corner::BottomRight,
            }
        }
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum Stays {
        Row,
        RowAndField,
    }

    impl Stays {
        pub fn field_is_the_panels(self) -> bool {
            self == Stays::RowAndField
        }
    }

    fn lerp(a: f32, b: f32, t: f32) -> f32 {
        a + (b - a) * t
    }

    fn smoothstep(a: f32, b: f32, x: f32) -> f32 {
        let t = ((x - a) / (b - a)).clamp(0.0, 1.0);
        t * t * (3.0 - 2.0 * t)
    }

    pub fn ease_out(x: f32) -> f32 {
        super::spring::curve(x)
    }

    #[derive(Clone, Copy, Debug, PartialEq)]
    pub struct Spec {
        pub island: Rect,
        pub grown: Rect,
        pub corner: Corner,
        pub radius_from: f32,
        pub radius_to: f32,
    }

    pub fn grown_rect(island: Rect, panel: Rect) -> Rect {
        Rect::new(island.left.min(panel.left), island.top.min(panel.top), island.right.max(panel.right), island.bottom.max(panel.bottom))
    }

    fn frect(r: Rect) -> FRect {
        [r.left as f32, r.top as f32, r.width() as f32, r.height() as f32]
    }

    impl Spec {
        pub fn new(island: Rect, panel: Rect, corner: Corner, radius_from: f32, radius_to: f32) -> Spec {
            Spec { island, grown: grown_rect(island, panel), corner, radius_from: radius_from.max(0.0), radius_to: radius_to.max(0.0) }
        }

        pub fn corner_is_fixed(&self) -> bool {
            match self.corner {
                Corner::BottomLeft => self.grown.left == self.island.left && self.grown.bottom == self.island.bottom,
                Corner::BottomRight => self.grown.right == self.island.right && self.grown.bottom == self.island.bottom,
            }
        }

        pub fn at(&self, s: f32) -> Frame {
            let s = if s.is_finite() { s.clamp(0.0, 1.0) } else { 0.0 };
            let u = ease_out(s);
            let (a, b) = (frect(self.island), frect(self.grown));
            let left = lerp(a[0], b[0], u);
            let top = lerp(a[1], b[1], u);
            let right = lerp(a[0] + a[2], b[0] + b[2], u);
            let bottom = lerp(a[1] + a[3], b[1] + b[3], u);
            let rect = [left, top, right - left, bottom - top];
            let radius = lerp(self.radius_from, self.radius_to, u).min(rect[2].min(rect[3]) / 2.0).max(0.0);
            Frame { s, u, rect, radius, content: smoothstep(CONTENT_FADE_START, 1.0, s) }
        }

        pub fn in_window(&self, frame: &Frame) -> FRect {
            [frame.rect[0] - self.grown.left as f32, frame.rect[1] - self.grown.top as f32, frame.rect[2], frame.rect[3]]
        }
    }

    #[derive(Clone, Copy, Debug, PartialEq)]
    pub struct Frame {
        pub s: f32,
        pub u: f32,
        pub rect: FRect,
        pub radius: f32,
        pub content: f32,
    }

    #[derive(Clone, Copy, Debug, PartialEq)]
    pub struct Wash {
        pub alpha: f32,
        pub plain: bool,
    }

    #[derive(Clone, Copy, Debug, PartialEq)]
    pub struct Motion {
        s0: f32,
        t0: u64,
        open: bool,
    }

    impl Motion {
        pub const fn closed() -> Motion {
            Motion { s0: 0.0, t0: 0, open: false }
        }

        pub fn s_at(&self, now: u64) -> f32 {
            let dt = now.saturating_sub(self.t0) as f32;
            if self.open { (self.s0 + dt / OPEN_MS as f32).min(1.0) } else { (self.s0 - dt / CLOSE_MS as f32).max(0.0) }
        }

        pub fn open(&mut self, now: u64, animate: bool) {
            self.s0 = if animate { self.s_at(now) } else { 1.0 };
            self.t0 = now;
            self.open = true;
        }

        pub fn close(&mut self, now: u64, animate: bool) {
            self.s0 = if animate { self.s_at(now) } else { 0.0 };
            self.t0 = now;
            self.open = false;
        }

        pub fn is_opening(&self) -> bool {
            self.open
        }

        pub fn settled(&self, now: u64) -> bool {
            self.s_at(now) == if self.open { 1.0 } else { 0.0 }
        }

        pub fn remaining_ms(&self, now: u64) -> u32 {
            let s = self.s_at(now);
            if self.open { ((1.0 - s) * OPEN_MS as f32).ceil() as u32 } else { (s * CLOSE_MS as f32).ceil() as u32 }
        }
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum Engine {
        Running,
        Starting,
        Gone,
    }

    pub fn arm_done(engine: Engine, waited_ms: u64) -> bool {
        match engine {
            Engine::Running | Engine::Gone => true,
            Engine::Starting => waited_ms >= ARM_ENGINE_MAX_MS,
        }
    }

    pub fn set_frameless(_hwnd: isize, _on: bool) {}
    pub fn clear_region(_hwnd: isize) {}

    pub fn reaches_other_island(grown: Rect, other: Rect, margin: i32) -> bool {
        other.width() > 0
            && other.height() > 0
            && other.left < grown.right + margin
            && other.right > grown.left - margin
            && other.top < grown.bottom + margin
            && other.bottom > grown.top - margin
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum Phase {
        Arming,
        Running,
        Closed,
    }

    #[derive(Clone, Copy, Debug, PartialEq)]
    pub enum Again {
        Same,
        TurnedBack { from: f32, remaining_ms: u32 },
        Restarted,
    }

    #[derive(Clone, Copy, Debug, PartialEq)]
    pub enum Shrink {
        Nothing,
        Shrinking { from: f32, remaining_ms: u32 },
    }

    #[derive(Clone, Copy, Debug, PartialEq)]
    pub enum Arrival {
        Idle,
        Late { remaining_ms: u32 },
        Opened,
        Home,
    }

    pub const RESIZE_MS: f32 = 380.0;
    pub const RESIZE_BOUNCE: f32 = 0.25;
    const RESIZE_SWING: f32 = 0.04;

    #[derive(Clone, Copy, Debug, PartialEq)]
    pub struct Resize {
        off: [f32; 4],
        vel: [f32; 4],
        started_ms: u64,
        settle_ms: u32,
    }

    fn edges(r: FRect) -> [f32; 4] {
        [r[0], r[1], r[0] + r[2], r[1] + r[3]]
    }

    fn edges_of(r: Rect) -> [f32; 4] {
        [r.left as f32, r.top as f32, r.right as f32, r.bottom as f32]
    }

    impl Resize {
        fn spring() -> super::spring::Spring {
            super::spring::Spring::new(RESIZE_MS, RESIZE_BOUNCE)
        }

        pub fn start(glass: FRect, vel: [f32; 4], to: Rect, now_ms: u64) -> Resize {
            let (from, to) = (edges(glass), edges_of(to));
            let off = [from[0] - to[0], from[1] - to[1], from[2] - to[2], from[3] - to[3]];
            let vel = vel.map(|v| if v.is_finite() { v } else { 0.0 });
            let settle = (0..4).map(|i| Self::spring().settle_ms(off[i], vel[i], 0.4)).fold(0.0f32, f32::max).ceil().min(3_000.0) as u32;
            Resize { off, vel, started_ms: now_ms, settle_ms: settle }
        }

        pub fn glass(&self, to: Rect, now_ms: u64) -> (FRect, [f32; 4]) {
            let to = edges_of(to);
            if self.done(now_ms) {
                return ([to[0], to[1], to[2] - to[0], to[3] - to[1]], [0.0; 4]);
            }
            let t = now_ms.saturating_sub(self.started_ms) as f32;
            let (mut e, mut v) = ([0.0f32; 4], [0.0f32; 4]);
            for i in 0..4 {
                if self.off[i] != 0.0 || self.vel[i] != 0.0 {
                    let (ei, vi) = Self::spring().at(self.off[i], self.vel[i], t);
                    (e[i], v[i]) = (to[i] + ei, vi);
                } else {
                    e[i] = to[i];
                }
            }
            ([e[0], e[1], (e[2] - e[0]).max(0.0), (e[3] - e[1]).max(0.0)], v)
        }

        pub fn done(&self, now_ms: u64) -> bool {
            now_ms.saturating_sub(self.started_ms) >= u64::from(self.settle_ms)
        }

        pub fn remaining_ms(&self, now_ms: u64) -> u32 {
            u64::from(self.settle_ms).saturating_sub(now_ms.saturating_sub(self.started_ms)) as u32
        }

        pub fn window(glass: FRect, to: Rect) -> Rect {
            let (from, to_e) = (edges(glass), edges_of(to));
            let mut lo = [0.0f32; 4];
            let mut hi = [0.0f32; 4];
            for i in 0..4 {
                let past = to_e[i] - (from[i] - to_e[i]) * RESIZE_SWING;
                lo[i] = from[i].min(to_e[i]).min(past);
                hi[i] = from[i].max(to_e[i]).max(past);
            }
            Rect::new(lo[0].floor() as i32, lo[1].floor() as i32, hi[2].ceil() as i32, hi[3].ceil() as i32)
        }
    }

    pub fn glass_in(glass: FRect, window: Rect) -> FRect {
        let (g, w) = (edges(glass), edges_of(window));
        let (l, t) = (g[0].clamp(w[0], w[2]), g[1].clamp(w[1], w[3]));
        let (r, b) = (g[2].clamp(l, w[2]), g[3].clamp(t, w[3]));
        [l, t, r - l, b - t]
    }

    #[derive(Clone, Copy, Debug, PartialEq)]
    pub struct Run {
        pub phase: Phase,
        motion: Motion,
        pub animate: bool,
    }

    impl Run {
        pub const fn new(animate: bool) -> Run {
            Run { phase: Phase::Arming, motion: Motion::closed(), animate }
        }

        pub fn s_at(&self, now: u64) -> f32 {
            match self.phase {
                Phase::Arming | Phase::Closed => 0.0,
                Phase::Running => self.motion.s_at(now),
            }
        }

        pub fn is_opening(&self) -> bool {
            self.motion.is_opening()
        }

        pub fn is_closing(&self) -> bool {
            self.phase == Phase::Running && !self.motion.is_opening()
        }

        pub fn moving(&self, now: u64) -> bool {
            self.phase == Phase::Running && !self.motion.settled(now)
        }

        pub fn remaining_ms(&self, now: u64) -> u32 {
            self.motion.remaining_ms(now)
        }

        pub fn reopen(&mut self, now: u64, animate: bool) -> Again {
            self.animate = animate;
            match self.phase {
                Phase::Closed => {
                    self.phase = Phase::Arming;
                    self.motion = Motion::closed();
                    Again::Restarted
                }
                Phase::Running if !self.motion.is_opening() => {
                    let from = self.motion.s_at(now);
                    self.motion.open(now, animate);
                    Again::TurnedBack { from, remaining_ms: self.motion.remaining_ms(now) }
                }
                _ => Again::Same,
            }
        }

        pub fn start(&mut self, now: u64) -> u32 {
            self.motion.open(now, self.animate);
            self.phase = Phase::Running;
            self.motion.remaining_ms(now)
        }

        pub fn begin_close(&mut self, now: u64) -> Shrink {
            if self.phase != Phase::Running {
                return Shrink::Nothing;
            }
            let from = self.motion.s_at(now);
            self.motion.close(now, self.animate);
            Shrink::Shrinking { from, remaining_ms: self.motion.remaining_ms(now) }
        }

        pub fn wash_alpha(&self, u: f32, glass_fallback: bool) -> f32 {
            match self.phase {
                Phase::Running if glass_fallback => 1.0,
                Phase::Running => u.clamp(0.0, 1.0),
                Phase::Arming | Phase::Closed => 0.0,
            }
        }

        pub fn wash(&self, u: f32, engine_running: bool) -> Wash {
            Wash { alpha: self.wash_alpha(u, !engine_running), plain: !engine_running }
        }

        pub fn settle(&mut self, now: u64) -> Arrival {
            if self.phase != Phase::Running {
                return Arrival::Idle;
            }
            if !self.motion.settled(now) {
                return Arrival::Late { remaining_ms: self.motion.remaining_ms(now) };
            }
            if self.motion.is_opening() {
                Arrival::Opened
            } else {
                self.phase = Phase::Closed;
                Arrival::Home
            }
        }
    }
}

pub mod grow_panels {
    use super::grow::{Corner, grown_rect, reaches_other_island};
    use super::layout::Rect;
    use super::panel::PanelId;

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub struct PressState {
        pub open: Option<PanelId>,
        pub open_grown: bool,
        pub leaving: Option<PanelId>,
        pub waiting: Option<PanelId>,
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum Press {
        OpenNow,
        Close,
        SwitchNow,
        CloseThenOpen,
        OpenWhenHome,
        Withdraw,
    }

    pub fn press(s: &PressState, asked: PanelId) -> Press {
        if s.waiting == Some(asked) {
            return Press::Withdraw;
        }
        match s.open {
            Some(o) if o == asked => Press::Close,
            Some(_) if s.open_grown => Press::CloseThenOpen,
            Some(_) => Press::SwitchNow,
            None => match s.leaving {
                Some(l) if l != asked => Press::OpenWhenHome,
                _ => Press::OpenNow,
            },
        }
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum Blocked {
        CornerMoves,
        ReachesIsland(usize),
    }

    pub fn grown_if_clear(island: Rect, panel: Rect, corner: Corner, others: &[Rect], margin: i32) -> Result<Rect, Blocked> {
        let grown = grown_rect(island, panel);
        let fixed = match corner {
            Corner::BottomLeft => grown.left == island.left,
            Corner::BottomRight => grown.right == island.right,
        } && grown.bottom == island.bottom;
        if !fixed {
            return Err(Blocked::CornerMoves);
        }
        match others.iter().position(|o| reaches_other_island(grown, *o, margin)) {
            Some(i) => Err(Blocked::ReachesIsland(i)),
            None => Ok(grown),
        }
    }

    pub fn content_rect(grown: Rect, panel: Rect, corner: Corner) -> Rect {
        let left = match corner {
            Corner::BottomLeft => grown.left,
            Corner::BottomRight => (grown.right - panel.width()).max(grown.left),
        };
        Rect::from_xywh(left, panel.top, panel.width(), panel.height())
    }

    pub fn content_rect_in(grown: Rect, panel: Rect, corner: Corner, fills: bool) -> Rect {
        let spare = grown.width() - panel.width();
        if fills && spare > 0 && spare * 4 <= panel.width() {
            return Rect::from_xywh(grown.left, panel.top, grown.width(), panel.height());
        }
        content_rect(grown, panel, corner)
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub struct Seen {
        pub open: Option<PanelId>,
        pub waiting: Option<PanelId>,
    }

    pub fn took_effect(before: Seen, after: Seen, asked: PanelId) -> bool {
        before.open == Some(asked) || before.waiting == Some(asked) || after.open == Some(asked) || after.waiting == Some(asked)
    }

    pub fn hands_keyboard_on(waiting: bool, opened: bool) -> bool {
        waiting && opened
    }

    #[derive(Clone, Debug, Default)]
    pub struct CloseSeqs(Vec<(PanelId, u64)>);

    impl CloseSeqs {
        pub fn bump(&mut self, id: PanelId) -> u64 {
            match self.0.iter_mut().find(|e| e.0 == id) {
                Some(e) => {
                    e.1 += 1;
                    e.1
                }
                None => {
                    self.0.push((id, 1));
                    1
                }
            }
        }

        pub fn is_latest(&self, id: PanelId, mine: u64) -> bool {
            self.0.iter().find(|e| e.0 == id).is_some_and(|e| e.1 == mine)
        }
    }
}

pub mod thin {
    use super::hover::Slot;
    use super::magnify::Frame;
    use super::layout::{ICON_REST, MARGIN_BOTTOM, MIDDLE_HEIGHT, MIDDLE_RESERVE, Rect, SIDE_HEIGHT, px};

    pub const THIN_HEIGHT: f32 = SIDE_HEIGHT;
    pub const THIN_ICON: f32 = 26.0;
    pub const THIN_RESERVED_HEIGHT: f32 = THIN_HEIGHT + 2.0 * MARGIN_BOTTOM;
    pub const NEAR_ABOVE: f32 = MIDDLE_HEIGHT - THIN_HEIGHT + super::layout::HEADROOM;
    pub const NEAR_SIDE: f32 = MIDDLE_RESERVE;
    pub const LEAVE_MS: u64 = 0;
    pub const SEEN_MS: u64 = 0;
    pub const DOCK_BELOW: f32 = 12.0;
    pub const DOCK_ABOVE: i32 = 2;

    pub fn reserved_thickness(unit: f32, thin: bool) -> i32 {
        if thin { px(THIN_RESERVED_HEIGHT, unit) } else { super::layout::reserved_thickness(unit) }
    }

    #[derive(Clone, Copy, Debug, PartialEq)]
    pub struct Squeeze {
        pub grow: f32,
        pub glass_h: f32,
        pub icon: f32,
    }

    fn lerp(a: f32, b: f32, t: f32) -> f32 {
        a + (b - a) * t
    }

    impl Squeeze {
        pub const FULL: Squeeze = Squeeze { grow: 1.0, glass_h: MIDDLE_HEIGHT, icon: 1.0 };

        pub fn at(grow: f32) -> Squeeze {
            let g = grow.clamp(0.0, 1.0);
            if g >= 1.0 {
                return Squeeze::FULL;
            }
            Squeeze { grow: g, glass_h: lerp(THIN_HEIGHT, MIDDLE_HEIGHT, g), icon: lerp(THIN_ICON / ICON_REST, 1.0, g) }
        }

        pub fn removed_width(&self, slots: &[Slot], spans: &[(f32, f32)]) -> f32 {
            slots.iter().zip(spans).filter(|(slot, _)| **slot == Slot::Icon).map(|(_, &(_, w))| w * (1.0 - self.icon)).sum()
        }

        pub fn compact_frame(&self, frame: &Frame, slots: &[Slot]) -> Frame {
            if self.is_full() {
                return frame.clone();
            }
            let removed = self.removed_width(slots, &frame.spans);
            let mut shift = removed / 2.0;
            let spans = frame.spans.iter().zip(slots).map(|(&(x, w), slot)| {
                let next_w = if *slot == Slot::Icon { w * self.icon } else { w };
                let next_x = x + shift;
                shift -= w - next_w;
                (next_x, next_w)
            }).collect();
            Frame { spans, left: frame.left + removed / 2.0, width: frame.width - removed }
        }

        pub fn rest_pointer_x(&self, x: f32, width: f32, slots: &[Slot], rest: &[(f32, f32)]) -> f32 {
            if self.is_full() {
                return x;
            }
            let compact = width - self.removed_width(slots, rest);
            if compact > 0.0 { width / 2.0 + (x - width / 2.0) * width / compact } else { x }
        }

        pub fn is_full(&self) -> bool {
            self.grow >= 1.0
        }

        pub fn bell(&self, presence: f32) -> f32 {
            presence * self.grow
        }
    }

    pub fn glass_height_px(sq: &Squeeze, unit: f32, full_px: f32) -> f32 {
        if sq.is_full() {
            return full_px;
        }
        lerp(px(THIN_HEIGHT, unit) as f32, full_px, sq.grow)
    }

    pub fn thin_glass(full: Rect, unit: f32) -> Rect {
        Rect { top: full.bottom - px(THIN_HEIGHT, unit), ..full }
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub struct Zone {
        pub near: Rect,
        pub enter: Rect,
        pub left: Rect,
        pub right: Rect,
        pub slack: i32,
    }

    impl Zone {
        pub fn set_entry_width(&mut self, full: Rect, width: i32) {
            let width = width.clamp(0, full.width().max(0));
            let left = full.left + (full.width() - width) / 2;
            self.enter.left = left;
            self.enter.right = left + width;
        }

        pub fn contains(&self, x: i32, y: i32) -> bool {
            self.near.contains(x, y) && !self.left.contains(x, y) && !self.right.contains(x, y)
        }

        pub fn enters(&self, x: i32, y: i32) -> bool {
            self.enter.contains(x, y) && !self.left.contains(x, y) && !self.right.contains(x, y)
        }

        pub fn holds(&self, x: i32, y: i32, near: bool) -> bool {
            if near { self.contains(x, y) } else { self.enters(x, y) }
        }
    }

    pub fn zone(full: Rect, left: Rect, right: Rect, monitor: Rect, unit: f32) -> Zone {
        let thin = thin_glass(full, unit);
        let side = px(NEAR_SIDE, unit);
        let near = Rect {
            left: (thin.left - side).max(monitor.left),
            right: (thin.right + side).min(monitor.right),
            top: (thin.top - px(NEAR_ABOVE, unit)).max(monitor.top),
            bottom: monitor.bottom,
        };
        let enter = Rect { bottom: monitor.bottom, ..thin };
        Zone { near, enter, left, right, slack: px(INTENT_SLACK, unit) }
    }

    pub const INTENT_SLACK: f32 = 5.0;
    pub const INTENT_MS: u64 = 50;

    #[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
    pub struct Intent {
        rest: Option<(i32, i32, u64)>,
    }

    impl Intent {
        pub fn inside(&mut self, now: u64, x: i32, y: i32, slack: i32) -> bool {
            match self.rest {
                Some((rx, ry, since)) if (x - rx).abs() <= slack && (y - ry).abs() <= slack => now.saturating_sub(since) >= INTENT_MS,
                _ => {
                    self.rest = Some((x, y, now));
                    false
                }
            }
        }

        pub fn outside(&mut self) {
            self.rest = None;
        }
    }

    #[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
    pub struct Inputs {
        pub enabled: bool,
        pub keep_thin_on_hover: bool,
        pub maximized: bool,
        pub zoomed: bool,
        pub near: bool,
        pub open: bool,
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub struct Verdict {
        pub thin: bool,
        pub wake_at: Option<u64>,
    }

    #[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
    pub struct Follower {
        thin: bool,
        away_since: Option<u64>,
        seen_since: Option<u64>,
    }

    impl Follower {
        pub fn new() -> Follower {
            Follower::default()
        }

        pub fn thin(&self) -> bool {
            self.thin
        }

        pub fn step(&mut self, now: u64, i: Inputs) -> Verdict {
            if !i.enabled || !i.maximized {
                self.thin = false;
                self.away_since = None;
                self.seen_since = None;
                return Verdict { thin: false, wake_at: None };
            }
            let seen = *self.seen_since.get_or_insert(now);
            if (i.near && !i.keep_thin_on_hover) || i.open {
                self.thin = false;
                self.away_since = None;
                return Verdict { thin: false, wake_at: None };
            }
            if self.thin {
                return Verdict { thin: true, wake_at: None };
            }
            let since = *self.away_since.get_or_insert(now);
            let due = (since + LEAVE_MS).max(seen + SEEN_MS);
            if now >= due {
                self.thin = true;
                self.away_since = None;
                Verdict { thin: true, wake_at: None }
            } else {
                Verdict { thin: false, wake_at: Some(due) }
            }
        }
    }

    #[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
    pub struct BandRule {
        applied: bool,
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub struct Band {
        pub thin: bool,
        pub changed: bool,
    }

    impl BandRule {
        pub fn new() -> BandRule {
            BandRule::default()
        }

        pub fn thin(&self) -> bool {
            self.applied
        }

        pub fn step(&mut self, enabled: bool) -> Band {
            let changed = enabled != self.applied;
            self.applied = enabled;
            Band { thin: enabled, changed }
        }

        pub fn reset(&mut self) -> bool {
            std::mem::take(&mut self.applied)
        }
    }

    #[derive(Clone, Copy, Debug, Default)]
    pub struct Model {
        pub inputs: Inputs,
        follower: Follower,
        band: BandRule,
        intent: Intent,
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub struct Look {
        pub thin: bool,
        pub band: Band,
        pub wake_at: Option<u64>,
    }

    impl Model {
        pub fn new() -> Model {
            Model::default()
        }

        pub fn look(&mut self, now: u64) -> Look {
            let i = self.inputs;
            let verdict = self.follower.step(now, i);
            let band = self.band.step(i.enabled);
            Look { thin: verdict.thin, band, wake_at: verdict.wake_at }
        }

        pub fn band_thin(&self) -> bool {
            self.band.thin()
        }

        pub fn needs_polling(&self) -> bool {
            self.inputs.enabled && self.inputs.maximized
        }

        pub fn observe(&mut self, inside: Option<bool>, button: bool, open: bool) -> bool {
            let near = match inside {
                _ if self.inputs.keep_thin_on_hover => false,
                _ if !self.inputs.maximized => false,
                Some(inside) => inside || (button && self.inputs.near),
                None => self.inputs.near,
            };
            let changed = near != self.inputs.near || open != self.inputs.open;
            self.inputs.near = near;
            self.inputs.open = open;
            changed
        }

        pub fn observe_pointer(&mut self, now: u64, at: Option<(i32, i32)>, inside: Option<bool>, button: bool, open: bool, slack: i32) -> (bool, bool) {
            if self.inputs.keep_thin_on_hover {
                self.intent.outside();
                return (self.observe(Some(false), button, open), false);
            }
            let mut waiting = false;
            let inside = match (inside, at) {
                (Some(true), Some((x, y))) if self.inputs.maximized && !self.inputs.near => {
                    if button || self.intent.inside(now, x, y, slack) {
                        Some(true)
                    } else {
                        waiting = true;
                        Some(false)
                    }
                }
                (other, _) => {
                    self.intent.outside();
                    other
                }
            };
            (self.observe(inside, button, open), waiting)
        }

        pub fn switch_off(&mut self) -> bool {
            self.inputs = Inputs { enabled: false, ..Inputs::default() };
            self.follower = Follower::new();
            self.band.reset()
        }
    }

    #[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
    pub struct WinFacts {
        pub visible: bool,
        pub minimized: bool,
        pub cloaked: bool,
        pub zoomed: bool,
        pub docked: bool,
        pub has_owner: bool,
        pub ex_style: u32,
        pub own: bool,
        pub shell: bool,
        pub on_dock_monitor: bool,
    }

    pub fn counts_as_maximized(f: &WinFacts) -> bool {
        (f.zoomed || f.docked) && f.visible && !f.minimized && !f.cloaked && !f.own && !f.shell && f.on_dock_monitor && crate::tasklist::style_is_task(f.has_owner, f.ex_style)
    }

    pub fn docked_under(window: Rect, work_bottom: i32, glass: Rect, below: i32) -> bool {
        window.bottom >= work_bottom - DOCK_ABOVE && window.bottom <= work_bottom + below.max(0) && window.top < work_bottom && window.left < glass.right && window.right > glass.left
    }

    pub fn dock_below_px(scale: f32) -> i32 {
        px(DOCK_BELOW, scale)
    }

    pub fn any_maximized(windows: impl IntoIterator<Item = WinFacts>) -> bool {
        windows.into_iter().any(|f| counts_as_maximized(&f))
    }
}

pub mod band_backdrop {
    use super::layout::{DockEdge, Rect};

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum Style {
        MergeBar,
        Blur,
        Solid,
    }

    #[derive(Clone, Copy, Debug, PartialEq)]
    pub struct Spec {
        pub mon: u32,
        pub rect: Rect,
        pub edge: DockEdge,
        pub style: Style,
        pub dark: bool,
        pub use_glass: bool,
        pub shape: [f32; 4],
        pub radius_px: f32,
        pub rim_edges: [f32; 4],
        pub alpha: f32,
        pub solid_theme: Option<(u32, u32)>,
        pub behind_hwnd: isize,
    }

    pub fn wanted(reserve: bool, fullscreen: bool, tucked: bool, maximized: bool, always: bool, hide_maximized: bool) -> bool {
        reserve && !fullscreen && !tucked && if hide_maximized { maximized } else { always || maximized }
    }

    pub fn ease_in_out_cubic(t: f32) -> f32 {
        let t = t.clamp(0.0, 1.0);
        if t < 0.5 {
            4.0 * t * t * t
        } else {
            1.0 - (-2.0 * t + 2.0).powi(3) / 2.0
        }
    }

    pub fn wait_vsync() {}

    pub fn band_rect(monitor: Rect, work: Rect, edge: DockEdge, fallback_thickness: i32) -> Rect {
        match edge {
            DockEdge::Bottom => {
                if work.bottom < monitor.bottom && work.bottom > monitor.top {
                    Rect::new(monitor.left, work.bottom, monitor.right, monitor.bottom)
                } else {
                    let t = fallback_thickness.clamp(1, monitor.height().max(1));
                    Rect::new(monitor.left, monitor.bottom - t, monitor.right, monitor.bottom)
                }
            }
            DockEdge::Right => {
                if work.right < monitor.right && work.right > monitor.left {
                    Rect::new(work.right, monitor.top, monitor.right, monitor.bottom)
                } else {
                    let t = fallback_thickness.clamp(1, monitor.width().max(1));
                    Rect::new(monitor.right - t, monitor.top, monitor.right, monitor.bottom)
                }
            }
        }
    }

    pub fn union_rects(rects: &[Rect]) -> Option<Rect> {
        let mut iter = rects.iter().copied().filter(|r| r.width() > 0 && r.height() > 0);
        let first = iter.next()?;
        Some(iter.fold(first, |acc, r| Rect::new(acc.left.min(r.left), acc.top.min(r.top), acc.right.max(r.right), acc.bottom.max(r.bottom))))
    }

    pub fn progressive_wipe_clips(
        active: bool,
        bar_ltrb: [f32; 4],
        left_win: Option<Rect>,
        middle_win: Option<Rect>,
        right_win: Option<Rect>,
        edge: DockEdge,
    ) -> (Option<[f32; 4]>, Option<[f32; 4]>, Option<[f32; 4]>) {
        if !active {
            return (None, None, None);
        }
        let mid_clip = middle_win.map(|_| [0.0; 4]);
        let left_clip = left_win.and_then(|w| match edge {
            DockEdge::Bottom => {
                let bar_l = bar_ltrb[0];
                if bar_l >= w.right as f32 {
                    None
                } else if bar_l <= w.left as f32 {
                    Some([0.0; 4])
                } else {
                    Some([0.0, 0.0, (bar_l - w.left as f32).max(0.0), w.height().max(0) as f32])
                }
            }
            DockEdge::Right => {
                let bar_t = bar_ltrb[1];
                if bar_t >= w.bottom as f32 {
                    None
                } else if bar_t <= w.top as f32 {
                    Some([0.0; 4])
                } else {
                    Some([0.0, 0.0, w.width().max(0) as f32, (bar_t - w.top as f32).max(0.0)])
                }
            }
        });
        let right_clip = right_win.and_then(|w| match edge {
            DockEdge::Bottom => {
                let bar_r = bar_ltrb[2];
                if bar_r <= w.left as f32 {
                    None
                } else if bar_r >= w.right as f32 {
                    Some([0.0; 4])
                } else {
                    Some([(bar_r - w.left as f32).max(0.0), 0.0, w.width().max(0) as f32, w.height().max(0) as f32])
                }
            }
            DockEdge::Right => {
                let bar_b = bar_ltrb[3];
                if bar_b <= w.top as f32 {
                    None
                } else if bar_b >= w.bottom as f32 {
                    Some([0.0; 4])
                } else {
                    Some([0.0, (bar_b - w.top as f32).max(0.0), w.width().max(0) as f32, w.height().max(0) as f32])
                }
            }
        });
        (left_clip, mid_clip, right_clip)
    }

    pub fn pill_wipe_effects(
        active: bool,
        bar_ltrb: [f32; 4],
        radius_px: f32,
        left: Option<(Rect, Rect)>,
        middle_win: Option<Rect>,
        right: Option<(Rect, Rect)>,
        edge: DockEdge,
    ) -> (crate::glass::GlassEffects, crate::glass::GlassEffects, crate::glass::GlassEffects) {
        if !active {
            return (Default::default(), Default::default(), Default::default());
        }
        let mut mid_fx = crate::glass::GlassEffects::default();
        mid_fx.clip_rect = middle_win.map(|_| [0.0; 4]);
        let fade_dist = (radius_px * 2.0).max(32.0);
        let mut left_fx = crate::glass::GlassEffects::default();
        if let Some((g, w)) = left {
            let (bar_edge, g_outer, g_inner, w_origin, inner_rim_idx) = match edge {
                DockEdge::Bottom => (bar_ltrb[0], g.left as f32, g.right as f32, w.left as f32, 2usize),
                DockEdge::Right => (bar_ltrb[1], g.top as f32, g.bottom as f32, w.top as f32, 3usize),
            };
            left_fx.rim_edges[inner_rim_idx] = ((bar_edge - g_inner) / fade_dist).clamp(0.0, 1.0);
            let span = (g_inner - g_outer).max(1.0);
            let u = ((bar_edge - g_outer) / span).clamp(0.0, 1.0);
            let cut = bar_edge + radius_px.max(0.0).min(span * 0.5) * u;
            left_fx.clip_rect = if bar_edge <= g_outer + 0.5 || cut <= g_outer {
                Some([0.0; 4])
            } else if cut >= g_inner {
                None
            } else {
                let extent = (cut - w_origin).max(0.0);
                Some(match edge {
                    DockEdge::Bottom => [0.0, 0.0, extent, w.height().max(0) as f32],
                    DockEdge::Right => [0.0, 0.0, w.width().max(0) as f32, extent],
                })
            };
        }
        let mut right_fx = crate::glass::GlassEffects::default();
        if let Some((g, w)) = right {
            let (bar_edge, g_inner, g_outer, w_origin, inner_rim_idx) = match edge {
                DockEdge::Bottom => (bar_ltrb[2], g.left as f32, g.right as f32, w.left as f32, 0usize),
                DockEdge::Right => (bar_ltrb[3], g.top as f32, g.bottom as f32, w.top as f32, 1usize),
            };
            right_fx.rim_edges[inner_rim_idx] = ((g_inner - bar_edge) / fade_dist).clamp(0.0, 1.0);
            let span = (g_outer - g_inner).max(1.0);
            let u = ((g_outer - bar_edge) / span).clamp(0.0, 1.0);
            let cut = bar_edge - radius_px.max(0.0).min(span * 0.5) * u;
            right_fx.clip_rect = if bar_edge >= g_outer - 0.5 || cut >= g_outer {
                Some([0.0; 4])
            } else if cut <= g_inner {
                None
            } else {
                let start = (cut - w_origin).max(0.0);
                Some(match edge {
                    DockEdge::Bottom => [start, 0.0, w.width().max(0) as f32, w.height().max(0) as f32],
                    DockEdge::Right => [0.0, start, w.width().max(0) as f32, w.height().max(0) as f32],
                })
            };
        }
        (left_fx, mid_fx, right_fx)
    }

    pub fn blur_under_weights(bar_ltrb: [f32; 4], alpha: f32, left: Option<Rect>, right: Option<Rect>, edge: DockEdge) -> (f32, f32, f32) {
        let a = if alpha.is_finite() { alpha.clamp(0.0, 1.0) } else { 0.0 };
        if a <= 0.0 {
            return (0.0, 0.0, 0.0);
        }
        let overlap_frac = |rect: Rect| -> f32 {
            let (bar_min, bar_max, isl_min, isl_max) = match edge {
                DockEdge::Bottom => (bar_ltrb[0], bar_ltrb[2], rect.left as f32, rect.right as f32),
                DockEdge::Right => (bar_ltrb[1], bar_ltrb[3], rect.top as f32, rect.bottom as f32),
            };
            let span = isl_max - isl_min;
            if !bar_min.is_finite() || !bar_max.is_finite() || span <= 0.0 {
                return 0.0;
            }
            let overlap = (bar_max.min(isl_max) - bar_min.max(isl_min)).max(0.0);
            (overlap / span).clamp(0.0, 1.0)
        };
        let lw = left.map_or(0.0, |r| overlap_frac(r) * a);
        let rw = right.map_or(0.0, |r| overlap_frac(r) * a);
        (lw, a, rw)
    }

    pub fn morph_rect(start: Rect, end: Rect, start_radius: f32, end_radius: f32, t: f32) -> ([f32; 4], f32) {
        let e = ease_in_out_cubic(t);
        let lerp = |a: f32, b: f32| a + (b - a) * e;
        let l = lerp(start.left as f32, end.left as f32);
        let top = lerp(start.top as f32, end.top as f32);
        let r = lerp(start.right as f32, end.right as f32);
        let b = lerp(start.bottom as f32, end.bottom as f32);
        let rad = lerp(start_radius, end_radius).max(0.0);
        ([l, top, r, b], rad)
    }

    #[inline]
    fn smoothstep(a: f32, b: f32, x: f32) -> f32 {
        let u = ((x - a) / (b - a)).clamp(0.0, 1.0);
        u * u * (3.0 - 2.0 * u)
    }

    pub fn merge_bar_frame(start: Rect, band: Rect, start_radius: f32, edge: DockEdge, t: f32) -> ([f32; 4], f32, [f32; 4]) {
        let t = t.clamp(0.0, 1.0);
        let r0 = start_radius.max(0.0);
        if t <= 0.0 {
            return ([start.left as f32, start.top as f32, start.right as f32, start.bottom as f32], r0, [1.0; 4]);
        }
        if t >= 1.0 {
            return ([band.left as f32, band.top as f32, band.right as f32, band.bottom as f32], 0.0, [0.0; 4]);
        }
        let e = ease_in_out_cubic(t);
        let v_e = ease_in_out_cubic(((t - 0.12) / 0.80).clamp(0.0, 1.0));
        let lerp = |a: f32, b: f32, u: f32| a + (b - a) * u;
        let overshoot = r0.max(24.0) * 1.4;
        let exit_span = (overshoot + r0.max(1.0)).max(1.0);
        let cross_rim = 1.0 - smoothstep(0.25, 0.92, t);
        match edge {
            DockEdge::Bottom => {
                let raw_l = lerp(start.left as f32, band.left as f32 - overshoot, e);
                let raw_r = lerp(start.right as f32, band.right as f32 + overshoot, e);
                let l = raw_l.clamp(band.left as f32, band.right as f32);
                let r = raw_r.clamp(band.left as f32, band.right as f32);
                let top = lerp(start.top as f32, band.top as f32, v_e).clamp(band.top as f32, band.bottom as f32);
                let bottom = lerp(start.bottom as f32, band.bottom as f32, v_e).clamp(band.top as f32, band.bottom as f32);
                let l_rem = ((raw_l - (band.left as f32 - overshoot)) / exit_span).clamp(0.0, 1.0);
                let r_rem = (((band.right as f32 + overshoot) - raw_r) / exit_span).clamp(0.0, 1.0);
                let radius = r0 * l_rem.max(r_rem);
                let rim = [smoothstep(0.0, 1.0, l_rem), cross_rim, smoothstep(0.0, 1.0, r_rem), cross_rim];
                ([l, top, r, bottom], radius, rim)
            }
            DockEdge::Right => {
                let raw_t = lerp(start.top as f32, band.top as f32 - overshoot, e);
                let raw_b = lerp(start.bottom as f32, band.bottom as f32 + overshoot, e);
                let top = raw_t.clamp(band.top as f32, band.bottom as f32);
                let bottom = raw_b.clamp(band.top as f32, band.bottom as f32);
                let l = lerp(start.left as f32, band.left as f32, v_e).clamp(band.left as f32, band.right as f32);
                let r = lerp(start.right as f32, band.right as f32, v_e).clamp(band.left as f32, band.right as f32);
                let t_rem = ((raw_t - (band.top as f32 - overshoot)) / exit_span).clamp(0.0, 1.0);
                let b_rem = (((band.bottom as f32 + overshoot) - raw_b) / exit_span).clamp(0.0, 1.0);
                let radius = r0 * t_rem.max(b_rem);
                let rim = [cross_rim, smoothstep(0.0, 1.0, t_rem), cross_rim, smoothstep(0.0, 1.0, b_rem)];
                ([l, top, r, bottom], radius, rim)
            }
        }
    }

    pub fn to_local_shape(screen_ltrb: [f32; 4], win: Rect) -> [f32; 4] {
        let x = (screen_ltrb[0] - win.left as f32).max(0.0);
        let y = (screen_ltrb[1] - win.top as f32).max(0.0);
        let w = (screen_ltrb[2] - screen_ltrb[0]).max(0.0);
        let h = (screen_ltrb[3] - screen_ltrb[1]).max(0.0);
        [x, y, w, h]
    }

    pub fn lowest_island(hwnds: &[isize]) -> isize {
        let mut lowest = 0isize;
        for &h in hwnds {
            if h == 0 {
                continue;
            }
            if lowest == 0 || super::island::is_above(lowest, h) {
                lowest = h;
            }
        }
        lowest
    }

    pub fn glass_ready(_mon: u32) -> bool {
        true
    }

    pub fn render_solid_pixels(width: usize, height: usize, edge: DockEdge, dark: bool) -> Vec<u32> {
        render_solid_pixels_themed(width, height, edge, dark, None)
    }

    pub fn render_solid_pixels_themed(width: usize, height: usize, _edge: DockEdge, dark: bool, solid_theme: Option<(u32, u32)>) -> Vec<u32> {
        if width == 0 || height == 0 {
            return Vec::new();
        }
        let color = solid_theme.map(|(f, _)| f).unwrap_or(if dark { 0x121318 } else { 0xF3F4F7 });
        vec![color; width * height]
    }

    pub fn on_right_click(_handler: impl Fn(u32, i32, i32) + Send + 'static) {}
    pub fn clear_right_click() {}
    pub fn sync(_want: &[Spec]) {}
    pub fn clear() {}
}

pub mod startdrag {
    use std::path::{Path, PathBuf};
    use std::sync::Mutex;
    use std::time::{Duration, Instant, SystemTime};
    use super::layout::Rect;
    use super::model::{DockApp, IconSource, Launch, PinnedApp, looks_packaged};
    use super::ownpins::{OwnPin, PinFile};
    use super::startpins::Pin;
    use crate::apps::App;

    pub fn drag_distance() -> (i32, i32) {
        (4, 4)
    }

    pub fn moved_enough(dx: f32, dy: f32, limit: (f32, f32)) -> bool {
        dx.abs() > limit.0 || dy.abs() > limit.1
    }

    #[derive(Clone, Copy, Debug, Default)]
    pub struct LostPointer {
        looks: u8,
    }

    impl LostPointer {
        pub const LOOKS: u8 = 3;
        pub const QUIET_MS: u64 = 400;

        pub fn look(&mut self, down: bool, quiet_ms: u64) -> bool {
            if down || quiet_ms < Self::QUIET_MS {
                self.looks = 0;
                return false;
            }
            self.looks = self.looks.saturating_add(1);
            self.looks >= Self::LOOKS
        }
    }

    #[derive(Clone, Copy, Debug, Default)]
    pub struct ClickGate {
        silenced: bool,
    }

    impl ClickGate {
        pub fn drag_ended(&mut self) {
            self.silenced = true;
        }

        pub fn pressed(&mut self) {
            self.silenced = false;
        }

        pub fn allow(&mut self) -> bool {
            !std::mem::take(&mut self.silenced)
        }
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum Item {
        Pinned,
        Listed,
        Recommended,
        Folder,
    }

    #[derive(Clone, Copy, Debug, PartialEq)]
    pub struct Grid {
        pub origin: (f32, f32),
        pub cell: (f32, f32),
        pub cols: usize,
        pub rows: usize,
        pub first: usize,
        pub count: usize,
    }

    impl Grid {
        pub fn slot_at(&self, p: (f32, f32)) -> Option<usize> {
            if self.count == 0 || self.cols == 0 || self.cell.0 <= 0.0 || self.cell.1 <= 0.0 {
                return None;
            }
            let (x, y) = (p.0 - self.origin.0, p.1 - self.origin.1);
            if x < 0.0 || y < 0.0 || x >= self.cell.0 * self.cols as f32 || y >= self.cell.1 * self.rows as f32 {
                return None;
            }
            let (col, row) = ((x / self.cell.0) as usize, (y / self.cell.1) as usize);
            Some(self.first + (row * self.cols + col).min(self.count - 1))
        }

        pub fn middle_at(&self, p: (f32, f32)) -> Option<usize> {
            if self.count == 0 || self.cols == 0 || self.cell.0 <= 0.0 || self.cell.1 <= 0.0 {
                return None;
            }
            let (x, y) = (p.0 - self.origin.0, p.1 - self.origin.1);
            if x < 0.0 || y < 0.0 {
                return None;
            }
            let (col, row) = ((x / self.cell.0) as usize, (y / self.cell.1) as usize);
            let (fx, fy) = (x / self.cell.0 - col as f32, y / self.cell.1 - row as f32);
            let cell = row * self.cols + col;
            (col < self.cols && row < self.rows && cell < self.count && (0.22..=0.78).contains(&fx) && (0.06..=0.66).contains(&fy)).then_some(self.first + cell)
        }

        pub fn cell_of(&self, local: usize) -> (f32, f32) {
            let cols = self.cols.max(1);
            ((local % cols) as f32, (local / cols) as f32)
        }
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum Where {
        Grid(usize),
        Panel,
        Island,
        Outside,
    }

    #[derive(Clone, Copy, Debug, PartialEq)]
    pub struct Scene {
        pub viewport: (f32, f32),
        pub grid: Option<Grid>,
        pub island: Option<Rect>,
    }

    pub fn where_is(panel: (f32, f32), screen: (i32, i32), scene: &Scene) -> Where {
        let inside = panel.0 >= 0.0 && panel.1 >= 0.0 && panel.0 < scene.viewport.0 && panel.1 < scene.viewport.1;
        if inside {
            return scene.grid.and_then(|g| g.slot_at(panel)).map_or(Where::Panel, Where::Grid);
        }
        if scene.island.is_some_and(|r| r.contains(screen.0, screen.1)) {
            return Where::Island;
        }
        Where::Outside
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum Drop {
        Reorder { to: usize },
        PinToDock,
        HandToSystem,
        Nothing,
        NotAllowed,
    }

    pub fn drop_for(item: Item, at: Where, from: Option<usize>, system_ok: bool) -> Drop {
        match (item, at) {
            (Item::Recommended, _) => Drop::HandToSystem,
            (Item::Pinned | Item::Folder, Where::Grid(slot)) => if from == Some(slot) { Drop::Nothing } else { Drop::Reorder { to: slot } },
            (Item::Folder, Where::Island | Where::Outside) => Drop::NotAllowed,
            (Item::Listed, Where::Grid(_)) | (_, Where::Panel) => Drop::Nothing,
            (_, Where::Island) => Drop::PinToDock,
            (_, Where::Outside) => if system_ok { Drop::HandToSystem } else { Drop::NotAllowed },
        }
    }

    pub fn dropped_on_island(at: Option<(i32, i32)>, island: Option<Rect>) -> bool {
        at.zip(island).is_some_and(|((x, y), r)| r.contains(x, y))
    }

    pub fn is_island_window(window_at: Option<isize>, island: Option<isize>) -> bool {
        matches!((window_at, island), (Some(w), Some(i)) if w == i)
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum Feedback {
        Plain,
        DockTakes,
        NotAllowed,
    }

    pub fn feedback(item: Item, at: Where, from: Option<usize>, system_ok: bool) -> Feedback {
        match drop_for(item, at, from, system_ok) {
            Drop::PinToDock => Feedback::DockTakes,
            Drop::NotAllowed => Feedback::NotAllowed,
            _ => Feedback::Plain,
        }
    }

    pub fn move_to(len: usize, from: usize, to: usize) -> Vec<usize> {
        let mut order: Vec<usize> = (0..len).collect();
        if len == 0 || from >= len {
            return order;
        }
        let to = to.min(len - 1);
        let tile = order.remove(from);
        order.insert(to, tile);
        order
    }

    pub fn cells_while_held(len: usize, from: usize, over: Option<usize>) -> Vec<usize> {
        let order = match over {
            Some(to) => move_to(len, from, to),
            None => (0..len).collect(),
        };
        let mut cells = vec![0; len];
        for (cell, &tile) in order.iter().enumerate() {
            cells[tile] = cell;
        }
        cells
    }

    pub fn tile_in_cell(len: usize, from: usize, over: Option<usize>, cell: usize) -> Option<usize> {
        cells_while_held(len, from, over).iter().position(|&c| c == cell).filter(|&t| t != from)
    }

    pub fn local_slot(slot: usize, first: usize, count: usize) -> Option<usize> {
        slot.checked_sub(first).filter(|l| *l < count)
    }

    pub fn clamped_local_slot(slot: usize, first: usize, count: usize) -> usize {
        slot.saturating_sub(first).min(count.saturating_sub(1))
    }

    pub fn shown_in(file: &super::startpins::PinFile, apps: &[App]) -> Vec<usize> {
        shown_positions(&file.pins, |p| apps.iter().any(|a| super::startpins::same_id(&a.id, &p.id)))
    }

    pub fn shown_positions(pins: &[Pin], installed: impl Fn(&Pin) -> bool) -> Vec<usize> {
        pins.iter().enumerate().filter(|(_, p)| installed(p)).map(|(i, _)| i).collect()
    }

    pub fn apply_move(file_len: usize, shown: &[usize], from: usize, to: usize) -> Vec<usize> {
        let mut out: Vec<usize> = (0..file_len).collect();
        if from >= shown.len() {
            return out;
        }
        let order = move_to(shown.len(), from, to);
        for (cell, &tile) in order.iter().enumerate() {
            if let (Some(&place), Some(&old)) = (shown.get(cell), shown.get(tile))
                && place < file_len
                && old < file_len
            {
                out[place] = old;
            }
        }
        out
    }

    pub fn tiles(pins: &[Pin], shown: &[usize]) -> Vec<Vec<usize>> {
        let mut out: Vec<Vec<usize>> = Vec::new();
        let mut folder_tile: Vec<(String, usize)> = Vec::new();
        for &p in shown {
            match pins.get(p).and_then(|pin| pin.folder.clone()) {
                Some(name) => match folder_tile.iter().find(|(n, _)| *n == name) {
                    Some(&(_, t)) => out[t].push(p),
                    None => {
                        folder_tile.push((name, out.len()));
                        out.push(vec![p]);
                    }
                },
                None => out.push(vec![p]),
            }
        }
        out
    }

    pub fn apply_tile_move(file_len: usize, tiles: &[Vec<usize>], from: usize, to: usize) -> Vec<usize> {
        let mut out: Vec<usize> = (0..file_len).collect();
        if from >= tiles.len() {
            return out;
        }
        let order = move_to(tiles.len(), from, to);
        let mut places: Vec<usize> = tiles.iter().flatten().copied().collect();
        places.sort_unstable();
        let members: Vec<usize> = order.iter().flat_map(|&t| tiles[t].iter().copied()).collect();
        for (&place, &old) in places.iter().zip(&members) {
            if place < file_len && old < file_len {
                out[place] = old;
            }
        }
        out
    }

    pub fn fresh_folder_name(pins: &[Pin], base: &str) -> String {
        let taken = |n: &str| pins.iter().any(|p| p.folder.as_deref() == Some(n));
        if !taken(base) {
            return base.to_string();
        }
        (2..).map(|i| format!("{base} {i}")).find(|n| !taken(n)).unwrap_or_else(|| base.to_string())
    }

    pub fn group_onto(pins: &mut Vec<Pin>, tiles: &[Vec<usize>], from: usize, onto: usize, new_name: &str) -> bool {
        if from == onto || from >= tiles.len() || onto >= tiles.len() || tiles[from].len() != 1 {
            return false;
        }
        let target = tiles[onto][0];
        let name = match pins.get(target).and_then(|p| p.folder.clone()) {
            Some(n) => n,
            None => {
                if let Some(p) = pins.get_mut(target) {
                    p.folder = Some(new_name.to_string());
                }
                new_name.to_string()
            }
        };
        let moved = tiles[from][0];
        if let Some(p) = pins.get_mut(moved) {
            p.folder = Some(name);
        }
        let last = tiles[onto].iter().copied().max().unwrap_or(target);
        move_pin_after(pins, moved, last);
        true
    }

    fn move_pin_after(pins: &mut Vec<Pin>, pos: usize, after: usize) {
        if pos >= pins.len() || after >= pins.len() || pos == after {
            return;
        }
        let pin = pins.remove(pos);
        let at = if pos < after { after } else { after + 1 };
        pins.insert(at.min(pins.len()), pin);
    }

    pub fn tidy_folders(pins: &mut [Pin]) {
        let names: Vec<Option<String>> = pins.iter().map(|p| p.folder.clone()).collect();
        for p in pins.iter_mut() {
            if let Some(n) = &p.folder
                && names.iter().filter(|m| m.as_deref() == Some(n.as_str())).count() < 2
            {
                p.folder = None;
            }
        }
    }

    pub fn take_out_of_folder(pins: &mut Vec<Pin>, pos: usize) {
        let Some(name) = pins.get_mut(pos).and_then(|p| p.folder.take()) else { return };
        let left: Vec<usize> = pins.iter().enumerate().filter(|(_, p)| p.folder.as_deref() == Some(name.as_str())).map(|(i, _)| i).collect();
        if let Some(&last) = left.last() {
            move_pin_after(pins, pos, last);
        }
        tidy_folders(pins);
    }

    pub fn rename_folder(pins: &mut [Pin], old: &str, new: &str) -> bool {
        let new = new.trim();
        if new.is_empty() || new == old || pins.iter().any(|p| p.folder.as_deref() == Some(new)) {
            return false;
        }
        let mut any = false;
        for p in pins.iter_mut().filter(|p| p.folder.as_deref() == Some(old)) {
            p.folder = Some(new.to_string());
            any = true;
        }
        any
    }

    pub fn permuted(pins: &[Pin], perm: &[usize]) -> Vec<Pin> {
        let mut seen = vec![false; pins.len()];
        let ok = perm.len() == pins.len()
            && perm.iter().all(|&i| {
                let fresh = i < seen.len() && !seen[i];
                if fresh {
                    seen[i] = true;
                }
                fresh
            });
        if !ok {
            return pins.to_vec();
        }
        perm.iter().map(|&i| pins[i].clone()).collect()
    }

    pub const SLIDE_MS: u32 = 120;

    #[derive(Clone, Copy, Debug, PartialEq)]
    struct Slide {
        from: (f32, f32),
        to: (f32, f32),
        started_ms: u64,
    }

    #[derive(Clone, Debug, PartialEq)]
    pub struct Slides {
        tiles: Vec<Slide>,
        duration_ms: u32,
    }

    impl Slides {
        pub fn at_rest(cells: &[(f32, f32)], duration_ms: u32) -> Slides {
            Slides { tiles: cells.iter().map(|&c| Slide { from: c, to: c, started_ms: 0 }).collect(), duration_ms }
        }

        fn pos_of(&self, s: &Slide, now_ms: u64) -> (f32, f32) {
            let elapsed = now_ms.saturating_sub(s.started_ms) as f32;
            if self.duration_ms == 0 || elapsed >= self.duration_ms as f32 {
                return s.to;
            }
            let t = super::spring::curve(elapsed / self.duration_ms as f32);
            (s.from.0 + (s.to.0 - s.from.0) * t, s.from.1 + (s.to.1 - s.from.1) * t)
        }

        pub fn pos(&self, i: usize, now_ms: u64) -> (f32, f32) {
            self.tiles.get(i).map_or((0.0, 0.0), |s| self.pos_of(s, now_ms))
        }

        pub fn retarget(&mut self, cells: &[(f32, f32)], now_ms: u64) {
            if cells.len() != self.tiles.len() {
                *self = Slides::at_rest(cells, self.duration_ms);
                return;
            }
            for (i, &cell) in cells.iter().enumerate() {
                let s = self.tiles[i];
                if s.to != cell {
                    let here = self.pos_of(&s, now_ms);
                    self.tiles[i] = Slide { from: here, to: cell, started_ms: now_ms };
                }
            }
        }

        pub fn settled(&self, now_ms: u64) -> bool {
            self.duration_ms == 0 || self.tiles.iter().all(|s| s.from == s.to || now_ms.saturating_sub(s.started_ms) >= self.duration_ms as u64)
        }
    }

    pub fn start_menu_dirs() -> Vec<PathBuf> {
        ["ProgramData", "APPDATA"].iter().filter_map(std::env::var_os).map(|d| PathBuf::from(d).join(r"Microsoft\Windows\Start Menu\Programs")).collect()
    }

    #[derive(Clone, Debug, PartialEq, Eq)]
    pub struct Listed {
        pub path: PathBuf,
        pub shown: Option<String>,
    }

    fn fold(s: &str) -> String {
        s.trim().to_lowercase()
    }

    pub fn pick_shortcut(files: &[Listed], name: &str) -> Option<PathBuf> {
        let want = fold(name);
        if want.is_empty() {
            return None;
        }
        files
            .iter()
            .rev()
            .find(|f| f.path.file_stem().is_some_and(|s| fold(&s.to_string_lossy()) == want) || f.shown.as_deref().is_some_and(|n| fold(n) == want))
            .map(|f| f.path.clone())
    }

    pub fn localized_names(ini: &str, resolve: impl Fn(&str) -> Option<String>) -> Vec<(String, String)> {
        let mut in_section = false;
        let mut out = Vec::new();
        for line in ini.lines().map(str::trim) {
            if line.starts_with('[') {
                in_section = line.eq_ignore_ascii_case("[LocalizedFileNames]");
                continue;
            }
            if !in_section {
                continue;
            }
            let Some((file, value)) = line.split_once('=') else { continue };
            let (file, value) = (file.trim(), value.trim());
            if file.is_empty() || value.is_empty() {
                continue;
            }
            let shown = if value.starts_with('@') { resolve(value) } else { Some(value.to_string()) };
            if let Some(shown) = shown.filter(|s| !s.trim().is_empty()) {
                out.push((file.to_string(), shown));
            }
        }
        out
    }

    const SHORTCUTS_KEPT: Duration = Duration::from_secs(60);
    static SHORTCUT_CACHE: Mutex<Option<(Instant, Vec<Listed>)>> = Mutex::new(None);

    fn shortcut_files() -> Vec<Listed> {
        let mut c = SHORTCUT_CACHE.lock().unwrap_or_else(|p| p.into_inner());
        if let Some((at, v)) = c.as_ref()
            && at.elapsed() < SHORTCUTS_KEPT
        {
            return v.clone();
        }
        let mut out = Vec::new();
        for d in start_menu_dirs() {
            collect_shortcuts(&d, 4, &mut out);
        }
        *c = Some((Instant::now(), out.clone()));
        out
    }

    fn collect_shortcuts(dir: &Path, depth: u32, out: &mut Vec<Listed>) {
        let Ok(rd) = std::fs::read_dir(dir) else { return };
        for e in rd.flatten() {
            let p = e.path();
            match e.file_type() {
                Ok(t) if t.is_dir() && depth > 0 => collect_shortcuts(&p, depth - 1, out),
                Ok(t) if t.is_file() && p.extension().is_some_and(|x| x.eq_ignore_ascii_case("lnk")) => out.push(Listed { path: p, shown: None }),
                _ => {}
            }
        }
    }

    pub fn shortcut_of(app: &App) -> Option<PathBuf> {
        if looks_packaged(&app.id) {
            return None;
        }
        pick_shortcut(&shortcut_files(), &app.name)
    }

    pub fn link_for(app: &App, cache: &Path) -> Option<PathBuf> {
        if !looks_packaged(&app.id) {
            return shortcut_of(app);
        }
        let link = cache.join(format!("{}.lnk", link_file_name(&app.name, &app.id)));
        if link.is_file() {
            return Some(link);
        }
        std::fs::create_dir_all(cache).ok()?;
        std::fs::write(&link, b"").ok()?;
        Some(link)
    }

    pub fn link_file_name(name: &str, id: &str) -> String {
        let clean = |s: &str| s.chars().filter(|c| !matches!(c, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*') && !c.is_control()).collect::<String>().trim().trim_end_matches('.').to_string();
        let n = clean(name);
        if n.is_empty() { clean(id) } else { n }
    }

    pub fn drag_copy(link: &Path, root: &Path) -> std::io::Result<PathBuf> {
        let name = link.file_name().ok_or_else(|| std::io::Error::other("a shortcut with no name"))?;
        static COUNT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let stamp = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map_or(0, |d| d.as_nanos());
        let n = COUNT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let dir = root.join(format!("{stamp:x}-{}-{n}", std::process::id()));
        std::fs::create_dir_all(&dir)?;
        let to = dir.join(name);
        if let Err(e) = std::fs::copy(link, &to) {
            let _ = std::fs::remove_dir(&dir);
            return Err(e);
        }
        Ok(to)
    }

    pub fn sweep(root: &Path, older_than: Duration) -> usize {
        let Ok(rd) = std::fs::read_dir(root) else { return 0 };
        let mut gone = 0;
        for e in rd.flatten() {
            let old = e.metadata().and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok()).is_some_and(|age| age >= older_than);
            if old && e.file_type().is_ok_and(|t| t.is_dir()) && std::fs::remove_dir_all(e.path()).is_ok() {
                gone += 1;
            }
        }
        gone
    }

    pub fn dock_pin_of(app: &App, shortcut: Option<&Path>) -> Option<PinnedApp> {
        if looks_packaged(&app.id) {
            return Some(PinnedApp {
                name: app.name.clone(),
                aumid: Some(app.id.to_lowercase()),
                exe: None,
                launch: Launch::Packaged(app.id.clone()),
                icon: IconSource::Packaged(app.id.clone()),
            });
        }
        if let Some(link) = shortcut {
            if let Some(p) = super::pins::pinned_from_shortcut(link, &app.name) {
                return Some(p);
            }
        }
        let target = super::startapps::location(app).filter(|t| t.extension().is_some_and(|e| e.eq_ignore_ascii_case("exe")) && t.is_file())?;
        Some(PinnedApp {
            name: app.name.clone(),
            aumid: None,
            exe: Some(target.to_string_lossy().to_lowercase()),
            launch: Launch::Exe { path: target.clone(), args: String::new() },
            icon: IconSource::File(target),
        })
    }

    fn as_dock_app(p: &PinnedApp) -> DockApp {
        DockApp {
            key: p.aumid.clone().or_else(|| p.exe.clone()).unwrap_or_default(),
            name: p.name.clone(),
            pinned: false,
            launch: Some(p.launch.clone()),
            icon: p.icon.clone(),
            windows: Vec::new(),
            active: false,
        }
    }

    pub fn already_on_dock(file: &PinFile, p: &PinnedApp) -> bool {
        let app = as_dock_app(p);
        app.key.is_empty() || file.is_pinned(&app)
    }

    pub fn add_to_dock(file: &mut PinFile, p: &PinnedApp, keep: impl FnOnce(PinnedApp) -> PinnedApp) -> bool {
        if already_on_dock(file, p) {
            return false;
        }
        file.pins.push(OwnPin::from_pinned(&keep(p.clone())));
        true
    }

    pub fn copy_link_unique(from: &Path, dir: &Path) -> Option<PathBuf> {
        let stem = from.file_stem()?.to_string_lossy().into_owned();
        let ext = from.extension().map(|e| e.to_string_lossy().into_owned()).unwrap_or_else(|| "lnk".into());
        std::fs::create_dir_all(dir).ok()?;
        for n in 1..100 {
            let name = if n == 1 { format!("{stem}.{ext}") } else { format!("{stem} ({n}).{ext}") };
            let to = dir.join(name);
            if to.exists() {
                continue;
            }
            return std::fs::copy(from, &to).ok().map(|_| to);
        }
        None
    }

    pub fn localized(p: PinnedApp, dir: &Path) -> PinnedApp {
        match &p.launch {
            Launch::Link(original) => match copy_link_unique(original, dir) {
                Some(own) => PinnedApp { launch: Launch::Link(own), ..p },
                None => p,
            },
            _ => p,
        }
    }
}

pub mod tray_strip {
    use super::layout::{Rect, px};
    use super::tray_order::Dest;

    pub const ICON: f32 = 16.0;
    pub const CELL: f32 = 24.0;
    pub const CELL_COMPACT: f32 = 18.0;

    static COMPACT: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

    pub const fn cell_width_for(compact: bool) -> f32 {
        if compact { CELL_COMPACT } else { CELL }
    }

    pub fn set_compact(on: bool) -> bool {
        COMPACT.swap(on, std::sync::atomic::Ordering::Relaxed) != on
    }

    pub fn cell_w() -> f32 {
        cell_width_for(COMPACT.load(std::sync::atomic::Ordering::Relaxed))
    }

    pub const CELL_H2: f32 = 20.0;
    static TWO_ROWS: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

    pub fn set_two_rows(on: bool) -> bool {
        TWO_ROWS.swap(on, std::sync::atomic::Ordering::Relaxed) != on
    }

    pub fn rows() -> usize {
        if TWO_ROWS.load(std::sync::atomic::Ordering::Relaxed) { 2 } else { 1 }
    }

    pub const fn cell_height_for(rows: usize) -> f32 {
        if rows >= 2 { CELL_H2 } else { CELL }
    }

    pub const fn strip_height_for(rows: usize) -> f32 {
        if rows >= 2 { 2.0 * CELL_H2 } else { CELL }
    }

    pub fn strip_h() -> f32 {
        strip_height_for(rows())
    }

    pub const fn cols_for(n: usize, rows: usize) -> usize {
        let r = if rows == 0 { 1 } else { rows };
        n.div_ceil(r)
    }

    pub fn cell_box_for(j: usize, rows: usize, cell_w: f32) -> [f32; 4] {
        let r = rows.max(1);
        let h = cell_height_for(r);
        [(j / r) as f32 * cell_w, (j % r) as f32 * h, cell_w, h]
    }

    pub fn cell_box(j: usize) -> [f32; 4] {
        cell_box_for(j, rows(), cell_w())
    }

    pub fn chevron_x(visible: usize) -> f32 {
        cols_for(visible, rows()) as f32 * cell_w()
    }

    pub const CHEVRON_W: f32 = 24.0;
    pub const MAX_STRIP_W: f32 = 240.0;
    pub const SIDE_PAD: f32 = 8.0;
    pub const SEP_GAP: f32 = 8.0;
    pub const SEP_W: f32 = 1.0;

    pub fn strip_limit(work_width: f32) -> f32 {
        MAX_STRIP_W.min(work_width * 0.25).max(CHEVRON_W)
    }

    pub const UNCAPPED: f32 = f32::INFINITY;

    pub fn capacity(limit: f32) -> usize {
        if limit.is_infinite() {
            return usize::MAX;
        }
        ((limit - CHEVRON_W) / cell_w()).floor().max(0.0) as usize * rows()
    }

    #[derive(Clone, Debug, Default, PartialEq, Eq)]
    pub struct Layout {
        pub visible: Vec<usize>,
        pub overflow: Vec<usize>,
        pub chevron: bool,
    }

    impl Layout {
        pub fn block_width(&self) -> f32 {
            cols_for(self.visible.len(), rows()) as f32 * cell_w() + if self.chevron { CHEVRON_W } else { 0.0 }
        }

        pub fn extra_width(&self) -> f32 {
            if self.chevron || !self.visible.is_empty() { self.block_width() + 2.0 * SEP_GAP + SEP_W } else { 0.0 }
        }
    }

    pub fn layout(all: &[usize], hidden: &[bool], limit: f32) -> Layout {
        if all.is_empty() {
            return Layout::default();
        }
        let is_hidden = |i: usize| hidden.get(i).copied().unwrap_or(false);
        let cap = capacity(limit);
        let visible: Vec<usize> = all.iter().copied().filter(|&i| !is_hidden(i)).take(cap).collect();
        let overflow: Vec<usize> = all.iter().copied().filter(|&i| is_hidden(i) || !visible.contains(&i)).collect();
        let chevron = !overflow.is_empty();
        Layout { visible, overflow, chevron }
    }

    pub fn cell_rect(glass: Rect, scale: f32, j: usize) -> Rect {
        let r = rows();
        let (w, h) = (px(cell_w(), scale), px(cell_height_for(r), scale));
        let block_top = glass.top + (glass.height() - r as i32 * h) / 2;
        Rect::from_xywh(glass.left + px(SIDE_PAD, scale) + (j / r) as i32 * w, block_top + (j % r) as i32 * h, w, h)
    }

    pub fn chevron_rect(glass: Rect, scale: f32, visible: usize) -> Rect {
        let h = px(CELL, scale);
        let left = glass.left + px(SIDE_PAD, scale) + cols_for(visible, rows()) as i32 * px(cell_w(), scale);
        Rect::from_xywh(left, glass.top + (glass.height() - h) / 2, px(CHEVRON_W, scale), h)
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum DropTarget {
        Strip(usize),
        Chevron,
        Island,
        Overflow,
        Nowhere,
    }

    #[derive(Clone, Copy, Debug, PartialEq)]
    pub struct Geometry {
        pub glass: Rect,
        pub scale: f32,
        pub visible: usize,
        pub chevron: bool,
        pub overflow: Option<Rect>,
    }

    pub fn drop_target(g: &Geometry, cursor: (i32, i32)) -> DropTarget {
        let (x, y) = cursor;
        if g.overflow.is_some_and(|r| r.contains(x, y)) {
            return DropTarget::Overflow;
        }
        if y < g.glass.top || y >= g.glass.bottom {
            return DropTarget::Nowhere;
        }
        let cell = px(cell_w(), g.scale).max(1);
        let origin = g.glass.left + px(SIDE_PAD, g.scale);
        let rows = rows();
        let end = origin + cols_for(g.visible, rows) as i32 * cell;
        if x >= g.glass.left && x < end {
            let raw = if rows == 1 {
                ((x - origin) as f32 / cell as f32 + 0.5).floor().max(0.0) as usize
            } else {
                let block_top = g.glass.top + (g.glass.height() - px(strip_h(), g.scale)) / 2;
                let col = ((x - origin).max(0) / cell) as usize;
                let row = usize::from(y >= block_top + px(CELL_H2, g.scale));
                let after = (x - origin).max(0) % cell > cell / 2;
                col * rows + row + usize::from(after)
            };
            return DropTarget::Strip(raw.min(g.visible));
        }
        if g.chevron && x >= end && x < end + px(CHEVRON_W, g.scale) {
            return DropTarget::Chevron;
        }
        if x >= g.glass.left && x < g.glass.right {
            return DropTarget::Island;
        }
        DropTarget::Nowhere
    }

    pub fn reorder_index(src: Option<usize>, raw: usize) -> usize {
        match src {
            Some(s) if s < raw => raw - 1,
            _ => raw,
        }
    }

    pub fn drop_move(visible: &[usize], icon: usize, in_overflow: bool, target: DropTarget, cap: usize) -> Option<(Dest, usize)> {
        match target {
            DropTarget::Strip(raw) => {
                let src = visible.iter().position(|&v| v == icon);
                let at = reorder_index(src, raw);
                let at = if src.is_none() && cap > 0 { at.min(cap - 1) } else { at };
                Some((Dest::Strip, at))
            }
            DropTarget::Overflow if in_overflow => None,
            DropTarget::Chevron | DropTarget::Island if in_overflow => {
                let at = visible.len();
                Some((Dest::Strip, if cap > 0 { at.min(cap - 1) } else { at }))
            }
            DropTarget::Chevron | DropTarget::Overflow => Some((Dest::Hidden, usize::MAX)),
            DropTarget::Island | DropTarget::Nowhere => None,
        }
    }

    pub const OVF_CELL: f32 = 32.0;
    pub const OVF_ICON: f32 = 20.0;
    pub const OVF_PAD: f32 = 8.0;
    pub const OVF_COLS: usize = 6;
    pub const OVF_EMPTY_W: f32 = 232.0;
    pub const OVF_EMPTY_H: f32 = 48.0;

    pub fn picture_size(wanted: f32, own_px: u32, scale: f32) -> f32 {
        let own = own_px as f32 / if scale > 0.0 { scale } else { 1.0 };
        if own_px > 0 && own >= wanted * 0.8 && own <= wanted * 1.25 { own } else { wanted }
    }

    #[derive(Clone, Copy, Debug, PartialEq)]
    pub struct OvfLimits {
        pub max_w: f32,
        pub max_h: f32,
        pub min_w: f32,
    }

    impl OvfLimits {
        pub const UNBOUNDED: OvfLimits = OvfLimits { max_w: f32::MAX, max_h: f32::MAX, min_w: 0.0 };

        pub fn at_least(self, w: f32) -> OvfLimits {
            OvfLimits { min_w: if w.is_finite() { w.clamp(0.0, self.max_w) } else { 0.0 }, ..self }
        }

        fn slot(self, cols: usize) -> f32 {
            OVF_CELL.max((self.min_w - 2.0 * OVF_PAD) / cols.max(1) as f32)
        }

        pub fn for_work(work_w: f32, work_h: f32) -> OvfLimits {
            OvfLimits { max_w: (work_w * 0.9).max(OVF_CELL + 2.0 * OVF_PAD), max_h: (work_h * 0.75).max(OVF_CELL + 2.0 * OVF_PAD), min_w: 0.0 }
        }

        fn max_cols(self) -> usize {
            (((self.max_w - 2.0 * OVF_PAD) / OVF_CELL).floor().max(1.0)) as usize
        }

        fn fixed_cols(self) -> usize {
            if self.min_w <= 0.0 { 0 } else { ((((self.min_w - 2.0 * OVF_PAD) / OVF_CELL).floor().max(1.0)) as usize).min(self.max_cols()) }
        }

        fn max_rows(self) -> usize {
            (((self.max_h - 2.0 * OVF_PAD) / OVF_CELL).floor().max(1.0)) as usize
        }
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub struct OvfGrid {
        pub cols: usize,
        pub rows: usize,
        pub shown: usize,
    }

    pub fn ovf_grid(count: usize, limits: OvfLimits) -> OvfGrid {
        if count == 0 {
            return OvfGrid { cols: 0, rows: 0, shown: 0 };
        }
        let (max_cols, max_rows) = (limits.max_cols(), limits.max_rows());
        let fixed = limits.fixed_cols();
        let (base_rows, base_cols) = if fixed > 0 {
            (count.div_ceil(fixed), fixed)
        } else {
            let rows = count.div_ceil(OVF_COLS);
            (rows, count.div_ceil(rows))
        };
        if base_rows <= max_rows && base_cols <= max_cols {
            return OvfGrid { cols: base_cols, rows: base_rows, shown: count };
        }
        let mut cols = base_cols.min(max_cols);
        while count.div_ceil(cols) > max_rows && cols < max_cols {
            cols += 1;
        }
        let rows = count.div_ceil(cols).min(max_rows);
        OvfGrid { cols, rows, shown: (cols * rows).min(count) }
    }

    pub fn ovf_dims(count: usize) -> (usize, usize) {
        let g = ovf_grid(count, OvfLimits::UNBOUNDED);
        (g.cols, g.rows)
    }

    pub fn ovf_size(count: usize) -> (f32, f32) {
        ovf_size_in(count, OvfLimits::UNBOUNDED)
    }

    pub fn ovf_size_in(count: usize, limits: OvfLimits) -> (f32, f32) {
        if count == 0 {
            return (OVF_EMPTY_W.max(limits.min_w), OVF_EMPTY_H + 2.0 * OVF_PAD);
        }
        let g = ovf_grid(count, limits);
        (2.0 * OVF_PAD + g.cols as f32 * limits.slot(g.cols), 2.0 * OVF_PAD + g.rows as f32 * OVF_CELL)
    }

    pub fn ovf_cell(count: usize, i: usize) -> [f32; 4] {
        ovf_cell_in(count, i, OvfLimits::UNBOUNDED)
    }

    pub fn ovf_cell_in(count: usize, i: usize, limits: OvfLimits) -> [f32; 4] {
        let cols = ovf_grid(count, limits).cols.max(1);
        let slot = limits.slot(cols);
        [OVF_PAD + (i % cols) as f32 * slot + (slot - OVF_CELL) / 2.0, OVF_PAD + (i / cols) as f32 * OVF_CELL, OVF_CELL, OVF_CELL]
    }

    pub fn ovf_hit(count: usize, x: f32, y: f32) -> Option<usize> {
        (0..count).find(|&i| {
            let [cx, cy, w, h] = ovf_cell(count, i);
            x >= cx && x < cx + w && y >= cy && y < cy + h
        })
    }

    pub const OVF_TITLE_PX: f32 = 13.0;
    pub const OVF_HINT_PX: f32 = 12.0;
    pub const OVF_TITLE_LINE: f32 = 18.0;
    pub const OVF_HINT_LINE: f32 = 16.0;
    pub const OVF_EMPTY_VPAD: f32 = 12.0;
    pub const OVF_EMPTY_GAP: f32 = 2.0;

    pub fn text_width(text: &str, px: f32) -> f32 {
        text.chars()
            .map(|c| {
                let em = match c {
                    ' ' => 0.30,
                    'i' | 'ı' | 'l' | 'j' | 'I' | '\'' | '.' | ',' | ';' | ':' | '!' | '|' | '(' | ')' | '[' | ']' | 't' | 'f' | 'r' | '1' => 0.40,
                    'm' | 'w' | 'M' | 'W' | '@' | '%' => 0.95,
                    '0'..='9' => 0.58,
                    c if c.is_uppercase() => 0.70,
                    c if (c as u32) >= 0x2E80 => 1.05,
                    _ => 0.58,
                };
                em * px
            })
            .sum()
    }

    pub fn wrap_text(text: &str, px: f32, max_w: f32) -> Vec<String> {
        let mut lines: Vec<String> = Vec::new();
        let mut line = String::new();
        for word in text.split_whitespace() {
            let candidate = if line.is_empty() { word.to_string() } else { format!("{line} {word}") };
            if text_width(&candidate, px) <= max_w {
                line = candidate;
                continue;
            }
            if !line.is_empty() {
                lines.push(std::mem::take(&mut line));
            }
            let mut piece = String::new();
            for ch in word.chars() {
                let mut next = piece.clone();
                next.push(ch);
                if !piece.is_empty() && text_width(&next, px) > max_w {
                    lines.push(std::mem::take(&mut piece));
                }
                piece.push(ch);
            }
            line = piece;
        }
        if !line.is_empty() || lines.is_empty() {
            lines.push(line);
        }
        lines
    }

    #[derive(Clone, Debug, PartialEq)]
    pub struct EmptyPanel {
        pub title: Vec<String>,
        pub hint: Vec<String>,
        pub size: (f32, f32),
    }

    pub fn ovf_empty(title: &str, hint: &str) -> EmptyPanel {
        let inner = OVF_EMPTY_W - 2.0 * OVF_PAD;
        let title = wrap_text(title, OVF_TITLE_PX, inner);
        let hint = wrap_text(hint, OVF_HINT_PX, inner);
        let h = 2.0 * OVF_EMPTY_VPAD + title.len() as f32 * OVF_TITLE_LINE + OVF_EMPTY_GAP + hint.len() as f32 * OVF_HINT_LINE;
        EmptyPanel { title, hint, size: (OVF_EMPTY_W, h) }
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum PointerButton {
        Left,
        Right,
        Middle,
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum ClickKind {
        Left,
        LeftDouble,
        Right,
        Middle,
        KeySelect,
        KeyContext,
        /// The pointer entered the icon.
        HoverIn,
        /// The pointer moved inside the icon.
        HoverMove,
        /// The pointer left the icon.
        HoverOut,
    }

    pub fn pointer_click(button: PointerButton, click_count: usize) -> ClickKind {
        match button {
            PointerButton::Left if click_count >= 2 && click_count.is_multiple_of(2) => ClickKind::LeftDouble,
            PointerButton::Left => ClickKind::Left,
            PointerButton::Right => ClickKind::Right,
            PointerButton::Middle => ClickKind::Middle,
        }
    }

    pub fn asks_for_menu(kind: ClickKind) -> bool {
        kind == ClickKind::Right
    }

    pub fn keeps_panel_open(kind: ClickKind) -> bool {
        kind == ClickKind::Left
    }

    pub const DRAG_START: f32 = 4.0;

    pub fn moved_enough(from: (i32, i32), to: (i32, i32), scale: f32) -> bool {
        let limit = px(DRAG_START, scale).max(1);
        (to.0 - from.0).abs() >= limit || (to.1 - from.1).abs() >= limit
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub struct Press {
        pub button: PointerButton,
        pub count: usize,
        pub at: (i32, i32),
        pub dragging: bool,
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum Step {
        Idle,
        DragBegan,
        DragMove,
        Released { dragged: bool },
    }

    pub fn step(p: &mut Press, cursor: (i32, i32), down: bool, scale: f32) -> Step {
        if !down {
            return Step::Released { dragged: p.dragging };
        }
        if p.dragging {
            return Step::DragMove;
        }
        if p.button == PointerButton::Left && moved_enough(p.at, cursor, scale) {
            p.dragging = true;
            return Step::DragBegan;
        }
        Step::Idle
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum NavKey {
        Left,
        Right,
        Up,
        Down,
        Home,
        End,
        Tab,
        ShiftTab,
        Activate,
        Menu,
        Escape,
    }

    pub fn nav_key(key: &str, shift: bool, ctrl: bool, alt: bool) -> Option<NavKey> {
        if ctrl || alt {
            return None;
        }
        Some(match key {
            "left" => NavKey::Left,
            "right" => NavKey::Right,
            "up" => NavKey::Up,
            "down" => NavKey::Down,
            "home" => NavKey::Home,
            "end" => NavKey::End,
            "tab" if shift => NavKey::ShiftTab,
            "tab" => NavKey::Tab,
            "enter" | "space" => NavKey::Activate,
            "menu" => NavKey::Menu,
            "f10" if shift => NavKey::Menu,
            "escape" => NavKey::Escape,
            _ => return None,
        })
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum StripOutcome {
        Stay,
        Moved(usize),
        Click(ClickKind, usize),
        ToggleOverflow,
        Leave,
    }

    pub fn stops(visible: usize, chevron: bool) -> usize {
        visible + usize::from(chevron)
    }

    pub fn strip_nav(key: NavKey, cursor: usize, visible: usize, chevron: bool) -> StripOutcome {
        let n = stops(visible, chevron);
        if n == 0 {
            return if key == NavKey::Escape || key == NavKey::Tab || key == NavKey::ShiftTab { StripOutcome::Leave } else { StripOutcome::Stay };
        }
        let cursor = cursor.min(n - 1);
        let on_icon = cursor < visible;
        match key {
            NavKey::Left if cursor > 0 => StripOutcome::Moved(cursor - 1),
            NavKey::Right if cursor + 1 < n => StripOutcome::Moved(cursor + 1),
            NavKey::Home if cursor > 0 => StripOutcome::Moved(0),
            NavKey::End if cursor + 1 < n => StripOutcome::Moved(n - 1),
            NavKey::Tab if cursor + 1 < n => StripOutcome::Moved(cursor + 1),
            NavKey::ShiftTab if cursor > 0 => StripOutcome::Moved(cursor - 1),
            NavKey::Tab | NavKey::ShiftTab | NavKey::Escape => StripOutcome::Leave,
            NavKey::Activate if on_icon => StripOutcome::Click(ClickKind::KeySelect, cursor),
            NavKey::Menu if on_icon => StripOutcome::Click(ClickKind::KeyContext, cursor),
            NavKey::Activate | NavKey::Menu => StripOutcome::ToggleOverflow,
            _ => StripOutcome::Stay,
        }
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum GridOutcome {
        Stay,
        Moved(usize),
        Click(ClickKind, usize),
        Close,
    }

    pub fn grid_nav(key: NavKey, cursor: Option<usize>, count: usize, cols: usize) -> GridOutcome {
        if key == NavKey::Escape {
            return GridOutcome::Close;
        }
        if count == 0 {
            return GridOutcome::Stay;
        }
        let cols = cols.max(1);
        let Some(c) = cursor.map(|c| c.min(count - 1)) else {
            return match key {
                NavKey::End | NavKey::ShiftTab => GridOutcome::Moved(count - 1),
                NavKey::Left | NavKey::Right | NavKey::Up | NavKey::Down | NavKey::Home | NavKey::Tab => GridOutcome::Moved(0),
                _ => GridOutcome::Stay,
            };
        };
        match key {
            NavKey::Left if c > 0 => GridOutcome::Moved(c - 1),
            NavKey::Right if c + 1 < count => GridOutcome::Moved(c + 1),
            NavKey::Up if c >= cols => GridOutcome::Moved(c - cols),
            NavKey::Down if c + cols < count => GridOutcome::Moved(c + cols),
            NavKey::Down if c / cols + 1 < count.div_ceil(cols) => GridOutcome::Moved(count - 1),
            NavKey::Home => GridOutcome::Moved(0),
            NavKey::End => GridOutcome::Moved(count - 1),
            NavKey::Tab => GridOutcome::Moved((c + 1) % count),
            NavKey::ShiftTab => GridOutcome::Moved((c + count - 1) % count),
            NavKey::Activate => GridOutcome::Click(ClickKind::KeySelect, c),
            NavKey::Menu => GridOutcome::Click(ClickKind::KeyContext, c),
            _ => GridOutcome::Stay,
        }
    }

    pub fn rgba_to_bgra(rgba: &[u8]) -> Vec<u8> {
        let mut out = Vec::with_capacity(rgba.len() - rgba.len() % 4);
        for p in rgba.as_chunks::<4>().0 {
            out.extend_from_slice(&[p[2], p[1], p[0], p[3]]);
        }
        out
    }

    pub fn take_keyboard(_hwnd: isize) -> bool {
        false
    }
}

