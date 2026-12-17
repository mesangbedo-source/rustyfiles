//! Preview / details pane: large thumbnail, text/code preview and file properties for the
//! focused item. Content is read on background threads; nothing here blocks the UI.

use crate::t;
use std::path::{Path, PathBuf};

use gpui_kit::assets::IconName as L;
use gpui_kit::component::{Icon, h_flex, v_flex};
use gpui_kit::*;
use gpui_kit::prelude::FluentBuilder as _;
use rf_core::{Entry, format};

use crate::icons::{self, Category};
use crate::image_cache::ImageCache;
use crate::theme::{self, Palette};

// the same pane laid out for a wide and low box (setting preview_position = bottom)
#[path = "preview_wide.rs"]
mod wide;

const TEXT_LIMIT: usize = 48 * 1024;
const PREVIEW_PX: u32 = 384;

/// The picture size the pane asks for, for a pane `device_px` wide: the next of a few steps up (so a resize by a few pixels asks for
/// no new picture), never under [`PREVIEW_PX`] and never over 2048.
fn pane_picture_px(device_px: f32) -> u32 {
    const STEPS: [u32; 5] = [PREVIEW_PX, 640, 960, 1440, 2048];
    STEPS.into_iter().find(|&s| s as f32 >= device_px).unwrap_or(2048)
}

#[cfg(test)]
mod pane_picture_tests {
    use super::{PREVIEW_PX, pane_picture_px};

    #[test]
    fn the_picture_is_as_wide_as_the_pane_in_steps() {
        assert_eq!(pane_picture_px(300.), PREVIEW_PX);
        assert_eq!(pane_picture_px(384.), PREVIEW_PX);
        assert_eq!(pane_picture_px(400. * 1.5), 640, "a 400 px pane at 150 %");
        assert_eq!(pane_picture_px(700.), 960);
        assert_eq!(pane_picture_px(5000.), 2048);
    }
}

/// Shared folder-size cache (Size column, preview pane, Properties window).
pub fn size_cache() -> &'static rf_win::foldersize::FolderSizeCache {
    rf_win::foldersize::shared_cache()
}

pub struct Preview {
    target: Option<(PathBuf, Entry)>,
    text: Option<(PathBuf, SharedString)>,
    folder_size: Option<(PathBuf, Option<rf_win::foldersize::FolderSize>)>,
    /// Media/document properties (duration, resolution, …) for the current target.
    media: Option<(PathBuf, Vec<(&'static str, String)>)>,
    _media_task: Option<Task<()>>,
    size_cancel: std::sync::Arc<std::sync::atomic::AtomicBool>,
    images: Entity<ImageCache>,
    _task: Option<Task<()>>,
    /// Extension → Windows preview-handler lookup result (`None` while looked up off the UI thread).
    handlers: std::collections::HashMap<String, Option<rf_win::preview_host::HandlerLookup>>,
    /// The pane's scrolling, for its scrollbar (issue 401: a long list of details went under the pane's edge with nothing to show
    /// that there was more).
    scroll: ScrollHandle,
    /// What the hosted preview handler currently shows: (file, screen rect).
    host: Option<(PathBuf, [i32; 4])>,
    /// Pane hidden or covered by a dialog/flyout: the host window must not show.
    occluded: bool,
    /// Quick Look (Space): one big visual and a one-line summary instead of the pane layout.
    large: bool,
    /// Quick Look: size of the visual box (measured while painting).
    ql_box: std::cell::Cell<(f32, f32)>,
    /// Archive top level / shortcut target for the current target.
    extra: Option<(PathBuf, Extra)>,
    _extra_task: Option<Task<()>>,
    /// Our own audio / video player for the current target (Media Foundation, in the host
    /// window): created on the first Play, never by just selecting a file.
    player: Option<PlayerUi>,
    /// The file whose playback was last stopped part way, where (seconds) and its length: Play on it goes on from there (`left_at`).
    resume: Option<(PathBuf, f64, f64)>,
    /// The last thumbnail shown, and when the target last changed: while the next file's
    /// thumbnail loads, the previous one stays up briefly instead of flashing the type icon.
    last_thumb: Option<std::sync::Arc<RenderImage>>,
    /// An item inside an archive and its extracted copy (thumbnails come from the copy).
    archive_copy: Option<(PathBuf, PathBuf)>,
    _archive_task: Option<Task<()>>,
    /// The target is an item inside an archive: there is no file on disk for it until `archive_copy` has one.
    in_archive: bool,
    /// Set when the target changes: an extraction still running for the previous one stops there.
    archive_cancel: std::sync::Arc<std::sync::atomic::AtomicBool>,
    /// An extraction for the target is on its way (or resting before it starts).
    fetching: bool,
    /// Play was pressed on a member that is not extracted yet: (video, owner window). It starts once the copy is there.
    play_wait: Option<(bool, isize)>,
    changed_at: std::time::Instant,
    _hold_task: Option<Task<()>>,
    _autoplay_task: Option<Task<()>>,
    /// The pane sits at the bottom of the window: the size of its box (width, height), set by the window every frame.
    /// None = at the right (the tall and narrow layout, which is all that was there before).
    wide: Option<(f32, f32)>,
    /// Time marks (a test copy with RUSTYFILES_PREVIEW_TRACE only).
    trace: crate::preview_trace::PaneTrace,
    /// Sniffed `.ts` classification for the current target (`true` = MPEG transport stream, `false` = text/TypeScript).
    ts_video: Option<(PathBuf, bool)>,
    /// Two files selected in the list, or one in each pane of a split tab (issue 1915): the upper (or left pane's) one first.
    pair: Option<(PathBuf, PathBuf)>,
    /// Their diff, shown in place of one file's preview once "Karşılaştır" is pressed. It is never made unasked: two files that
    /// have nothing to do with each other would fill the pane with red and green. It goes when the selection changes.
    diff: Option<((PathBuf, PathBuf), Entity<crate::look::viewers::compare::CompareView>)>,
    /// A PDF target as a scrolling, zoomable sheet of all its pages (PanePdf), opened off the UI thread.
    pdf: Option<(PathBuf, Entity<PanePdf>)>,
    _pdf_task: Option<Task<()>>,
    /// The file details behind the "(?)" button of the pane's title row: hidden until asked for,
    /// so the whole pane is the document (the user's ask: the pane is for inspecting, not for facts).
    show_info: bool,
}

/// How long the previous thumbnail may stand in for one that is still loading.
const HOLD: std::time::Duration = std::time::Duration::from_millis(300);

struct PlayerUi {
    path: PathBuf,
    /// Play was pressed at least once: a video now shows in the host window.
    started: bool,
    /// The video's screen rect last sent to the host.
    rect: Option<[i32; 4]>,
    state: Option<rf_win::preview_host::MediaState>,
    /// The seek bar's bounds (window coordinates), for click-to-seek.
    bar: std::rc::Rc<std::cell::Cell<Option<Bounds<Pixels>>>>,
    /// Where the first play starts (the place this file was left at), until it has been used.
    resume_at: Option<f64>,
    _poll: Option<Task<()>>,
}

/// The place a file that stopped at `position` of `duration` seconds is taken up again, `None` when it starts over: one that had
/// hardly begun, and one that was at its end.
///
/// WHY (issue 326): the pane has one player, and it stops whenever the pane shows something else. Switching to another tab, or
/// clicking another file, threw the place in a long recording away: back on the file, Play began at 0:00.
fn left_at(position: f64, duration: f64) -> Option<f64> {
    const EDGE: f64 = 2.0;
    (duration > 0.0 && position >= EDGE && position < duration - EDGE).then_some(position)
}

/// A closing window (or tab) must not leave audio playing: the app can stay in the tray.
impl Drop for Preview {
    fn drop(&mut self) {
        if self.host.take().is_some() || self.player.as_ref().is_some_and(|p| p.started) {
            rf_win::preview_host::detach_for_hide();
            rf_win::sta::run_preview(|_| rf_win::preview_host::hide());
        }
    }
}

enum Extra {
    /// (name, is folder, size) of the top-level entries, and how many there are in total.
    Archive(Vec<(String, bool, u64)>, usize),
    Shortcut { target: String, args: String, dir: String },
}

fn is_markdown(e: &Entry) -> bool {
    matches!(&*e.ext, "md" | "markdown" | "mdx")
}

/// Types whose properties hold more than the file system knows (a length, a resolution, an author).
fn is_rich(e: &Entry) -> bool {
    matches!(icons::category(e), Category::Image | Category::Video | Category::Audio | Category::Pdf | Category::Document | Category::Spreadsheet)
}

fn category_for_ts(path: &Path, e: &Entry, ts_video: Option<&(PathBuf, bool)>) -> Category {
    if !e.is_dir() && !e.is_cloud_placeholder() && e.ext.eq_ignore_ascii_case("ts") {
        if ts_video.is_some_and(|(tp, is_vid)| tp == path && *is_vid) {
            return Category::Video;
        }
        return Category::Code;
    }
    icons::category(e)
}

fn is_playable_entry(path: &Path, e: &Entry, ts_video: Option<&(PathBuf, bool)>) -> bool {
    !e.is_dir()
        && !e.is_cloud_placeholder()
        && matches!(category_for_ts(path, e, ts_video), Category::Video | Category::Audio)
        && rf_win::preview_host::is_playable(path)
}


// ---------------------------------------------------------------------------
// A PDF in the pane: the whole document as one long scrolling sheet, as a document viewer shows
// it. The wheel scrolls, Ctrl+wheel zooms (re-rendering the pages at the new width), a double
// click resets the zoom. Pages render on the same PDFium worker DirectLook uses
// (`look::viewers::pdf`), only the ones near the view, at the pane's width times the zoom.
// ---------------------------------------------------------------------------

/// Zoom steps of the pane's PDF sheet: a notch is 10 % (a smooth wheel's fractions add up to it).
mod pane_zoom {
    pub const MIN: f32 = 0.4;
    pub const MAX: f32 = 4.0;
    const FACTOR: f32 = 1.1;

    pub fn step(zoom: f32, notches: f32) -> f32 {
        let next = zoom * FACTOR.powf(notches);
        // snapping to the page's own width on the way past it, as the image viewer does
        let (lo, hi) = if notches > 0.0 { (zoom, next) } else { (next, zoom) };
        if 1.0 > lo + 1e-6 && 1.0 < hi - 1e-6 {
            return 1.0;
        }
        next.clamp(MIN, MAX)
    }
}

pub struct PanePdf {
    /// Page sizes in DIPs (the first page's size assumed until the worker reports the real ones).
    sizes: Vec<(f32, f32)>,
    error: Option<String>,
    /// 1.0 = the page as wide as the pane; the wheel with Ctrl grows and shrinks it.
    zoom: f32,
    /// Scroll offset of the sheet (negative: moved up and left), as the image viewer pans.
    offset: (f32, f32),
    drag: Option<((f32, f32), (f32, f32))>,
    /// The box the sheet shows in, measured while painting.
    bounds: std::rc::Rc<std::cell::Cell<(f32, f32)>>,
    images: std::collections::HashMap<u32, (u32, std::sync::Arc<RenderImage>)>,
    pending: std::collections::HashSet<(u32, u32)>,
    req: std::sync::mpsc::Sender<(u32, u32)>,
    _task: Option<Task<()>>,
}

/// The pane's sheet metrics: padding around the pages and the gap between them.
const SHEET_PAD: f32 = 10.0;
const SHEET_GAP: f32 = 8.0;

impl PanePdf {
    pub fn new(opened: crate::look::viewers::pdf::Opened, cx: &mut Context<Self>) -> Self {
        use crate::look::viewers::pdf::Out;
        let crate::look::viewers::pdf::Opened { result, req, mut out } = opened;
        let (sizes, error) = match result {
            Ok(s) if !s.is_empty() => (s, None),
            Ok(_) => (Vec::new(), Some(t!("Bu PDF'te sayfa yok.").to_string())),
            Err(e) => (Vec::new(), Some(e)),
        };
        let task = cx.spawn(async move |this, cx| {
            use futures::StreamExt;
            while let Some(o) = out.next().await {
                let (page, width, img) = match o {
                    Out::Page { page, width, img } => (page, width, img),
                    Out::Sizes { from, sizes } => {
                        if this
                            .update(cx, |v: &mut PanePdf, cx| {
                                let mut changed = false;
                                for (k, s) in sizes.iter().enumerate() {
                                    if let Some(old) = v.sizes.get_mut(from + k) {
                                        if *old != *s {
                                            *old = *s;
                                            changed = true;
                                        }
                                    }
                                }
                                if changed {
                                    cx.notify();
                                }
                            })
                            .is_err()
                        {
                            break;
                        }
                        continue;
                    }
                };
                let Some(ri) = crate::look::viewers::pdf::render_image(img) else { continue };
                let ok = this.update(cx, |v: &mut PanePdf, cx| {
                    v.pending.remove(&(page, width));
                    if let Some((_, old)) = v.images.insert(page, (width, ri)) {
                        cx.drop_image(old, None);
                    }
                    cx.notify();
                });
                if ok.is_err() {
                    break;
                }
            }
        });
        Self {
            sizes,
            error,
            zoom: 1.0,
            offset: (0.0, 0.0),
            drag: None,
            bounds: Default::default(),
            images: Default::default(),
            pending: Default::default(),
            req,
            _task: Some(task),
        }
    }

    /// The width a page shows at, for the measured viewport width `vw` and the zoom: the sheet's
    /// width minus its padding, times the zoom.
    fn page_width(&self, vw: f32) -> f32 {
        ((vw - 2.0 * SHEET_PAD).max(60.0)) * self.zoom
    }

    /// Every page's display box (width, height) at the width `w`.
    fn layout(&self, w: f32) -> Vec<(f32, f32)> {
        self.sizes.iter().map(|&(pw, ph)| (w, w * ph / pw.max(1.0))).collect()
    }

    /// The sheet's full height at width `w` (pages, gaps and padding).
    fn content_height(&self, w: f32) -> f32 {
        let boxes = self.layout(w);
        let pages: f32 = boxes.iter().map(|&(_, h)| h).sum();
        pages + SHEET_GAP * boxes.len().saturating_sub(1) as f32 + 2.0 * SHEET_PAD
    }

    /// Offsets kept sane: a sheet narrower or shorter than the view centers, a bigger one never
    /// shows past its edges.
    fn clamped(&self, offset: (f32, f32), vw: f32, vh: f32) -> (f32, f32) {
        let w = self.page_width(vw);
        let h = self.content_height(w);
        let axis = |o: f32, s: f32, a: f32| if s <= a { (a - s) / 2.0 } else { o.clamp(a - s, 0.0) };
        (axis(offset.0, w, vw), axis(offset.1, h, vh))
    }

    /// Asks the worker for the pages in view (and just around it) at the current width step.
    fn request_visible(&mut self, vw: f32, vh: f32) {
        use crate::look::viewers::pdf::WIDTH_STEP;
        let w = self.page_width(vw);
        let rw = ((w / WIDTH_STEP).ceil() * WIDTH_STEP).max(WIDTH_STEP) as u32;
        let boxes = self.layout(w);
        let mut top = self.offset.1 + SHEET_PAD;
        for (i, &(_, h)) in boxes.iter().enumerate() {
            let bottom = top + h;
            let near = bottom > -vh && top < 2.0 * vh; // the view plus one screen up and down
            if near && !self.images.get(&(i as u32)).is_some_and(|(iw, _)| *iw == rw) && !self.pending.contains(&(i as u32, rw)) {
                self.pending.insert((i as u32, rw));
                let _ = self.req.send((i as u32, rw));
            }
            top = bottom + SHEET_GAP;
        }
        // pages far out of view or rendered at another zoom leave memory
        let keep: std::collections::HashSet<u32> = {
            let mut top = self.offset.1 + SHEET_PAD;
            let mut v = std::collections::HashSet::new();
            for (i, &(_, h)) in boxes.iter().enumerate() {
                let bottom = top + h;
                if bottom > -2.0 * vh && top < 3.0 * vh {
                    v.insert(i as u32);
                }
                top = bottom + SHEET_GAP;
            }
            v
        };
        let far: Vec<u32> = self.images.keys().copied().filter(|p| !keep.contains(p) || self.images.get(p).is_some_and(|(iw, _)| *iw != rw)).collect();
        self.images.retain(|p, _| !far.contains(p));
    }
}

impl Render for PanePdf {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = crate::theme::Palette::for_window(window);
        if let Some(e) = &self.error {
            return div()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .p_4()
                .text_sm()
                .text_color(p.text_secondary)
                .child(crate::i18n::td(e))
                .into_any_element();
        }
        let (vw, vh) = self.bounds.get();
        if vw > 4.0 && vh > 4.0 {
            self.offset = self.clamped(self.offset, vw, vh);
            self.request_visible(vw, vh);
        }
        let w = self.page_width(vw.max(1.0));
        let rw = ((w / crate::look::viewers::pdf::WIDTH_STEP).ceil() * crate::look::viewers::pdf::WIDTH_STEP).max(crate::look::viewers::pdf::WIDTH_STEP) as u32;
        let boxes = self.layout(w);
        let (ox, oy) = self.offset;
        let zoom_now = self.zoom;

        // the sheet: a column of white pages, moved by hand (wheel / drag)
        let mut sheet = v_flex().w(px(w)).gap(px(SHEET_GAP));
        for (i, &(bw, bh)) in boxes.iter().enumerate() {
            let img_el = match self.images.get(&(i as u32)).filter(|(iw, _)| *iw == rw) {
                Some((_, ri)) => gpui_kit::img(ri.clone()).size_full().into_any_element(),
                // an unrendered page is its white sheet already: it appears filled when the worker answers
                None => div().size_full().into_any_element(),
            };
            sheet = sheet.child(div().w(px(bw)).h(px(bh)).flex_shrink_0().bg(gpui_kit::white()).rounded(px(2.)).overflow_hidden().child(img_el));
        }

        let me = cx.entity().downgrade();
        let mut root = div()
            .id("pane-pdf")
            .relative()
            .size_full()
            .overflow_hidden()
            .bg(p.content_bg)
            .child(
                canvas(
                    move |b, _, cx| {
                        let size = (f32::from(b.size.width), f32::from(b.size.height));
                        let _ = me.update(cx, |v: &mut PanePdf, cx| {
                            if v.bounds.get() != size {
                                v.bounds.set(size);
                                cx.notify();
                            }
                        });
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .size_full(),
            )
            .child(div().absolute().left(px(ox)).top(px(oy + SHEET_PAD)).child(sheet))
            .on_scroll(cx.listener(|v, ev: &ScrollEvent, _, cx| {
                let dy = match ev.delta {
                    ScrollDelta::Pixels(p) => f32::from(p.y),
                    ScrollDelta::Lines(l) => l.y * 28.0,
                };
                if dy == 0.0 {
                    return;
                }
                cx.stop_propagation();
                let (vw, vh) = v.bounds.get();
                if vw <= 0.0 {
                    return;
                }
                if ev.modifiers.control {
                    // Ctrl+wheel: zoom, the point under the cursor staying where it is (a notch is
                    // 10 %, a smooth wheel's fractions adding up to it, as the image viewer zooms)
                    let notches = match ev.delta {
                        ScrollDelta::Pixels(p) => f32::from(p.y) / 100.0,
                        ScrollDelta::Lines(l) => l.y / 3.0,
                    };
                    let nz = pane_zoom::step(v.zoom, notches);
                    if (nz - v.zoom).abs() < 1e-6 {
                        return;
                    }
                    // anchored at the view's centre (the event's position is the window's, not the
                    // sheet's box; the centre is what a document viewer zooms around anyway)
                    let center = (vw / 2.0, vh / 2.0);
                    v.offset = crate::look::viewers::zoom::zoom_offset(v.offset, center, v.zoom, nz);
                    v.zoom = nz;
                } else {
                    // the wheel scrolls the sheet (wheel up, a positive delta, back towards the
                    // first page), fast enough to feel like a document
                    v.offset.1 += dy * 1.5;
                }
                v.offset = v.clamped(v.offset, vw, vh);
                cx.notify();
            }))
            .on_mouse_down(MouseButton::Left, cx.listener(|v, ev: &MouseDownEvent, _, cx| {
                if ev.click_count == 2 {
                    v.zoom = 1.0;
                    cx.notify();
                    return;
                }
                v.drag = Some(((f32::from(ev.position.x), f32::from(ev.position.y)), v.offset));
            }))
            .on_mouse_up(MouseButton::Left, cx.listener(|v, _: &MouseUpEvent, _, _| v.drag = None))
            .on_mouse_move(cx.listener(|v, ev: &MouseMoveEvent, _, cx| {
                let Some((start, from)) = v.drag else { return };
                if ev.pressed_button != Some(MouseButton::Left) {
                    v.drag = None;
                    return;
                }
                v.offset = (from.0 + f32::from(ev.position.x) - start.0, from.1 + f32::from(ev.position.y) - start.1);
                let (vw, vh) = v.bounds.get();
                v.offset = v.clamped(v.offset, vw, vh);
                cx.notify();
            }));

        // the zoom as a small fading label, as the image viewer shows it
        if (zoom_now - 1.0).abs() > 0.01 {
            root = root.child(
                div()
                    .absolute()
                    .top_2()
                    .right_2()
                    .px_2()
                    .py_0p5()
                    .rounded(theme::RADIUS_SM)
                    .bg(p.tile_bg)
                    .text_xs()
                    .text_color(p.text_secondary)
                    .child(format!("{:.0}%", zoom_now * 100.0)),
            );
        }
        root.into_any_element()
    }
}

fn is_text_like(e: &Entry) -> bool {
    matches!(icons::category(e), Category::Code | Category::Text)
        || is_table(e)
        || matches!(&*e.ext, "gitignore" | "env" | "editorconfig" | "gitattributes" | "srt")
}

/// Separated values, shown as a table (the user, 2026-12-10: "our preview pane doesn't support CSV": it showed the raw lines).
fn is_table(e: &Entry) -> bool {
    matches!(&*e.ext, "csv" | "tsv" | "tab" | "psv")
}

/// The head of a CSV / TSV as a small table: the first row as the header, long cells cut, the columns as wide as their text (to a
/// limit), the whole sideways-scrollable. DirectLook's own parser and separator guess (comma, semicolon, tab, bar).
fn table_preview(id: &'static str, text: &str, ext: &str, p: &Palette, window: &mut Window) -> AnyElement {
    use crate::look::viewers::csv::{detect, parse};
    const ROWS: usize = 60;
    const COLS: usize = 12;
    const CELL_CHARS: usize = 24;
    let text = text.trim_start_matches('\u{feff}');
    let sep = if ext == "tsv" || ext == "tab" { '\t' } else { detect(text) };
    let (rows, _) = parse(text, sep, ROWS);
    let cut = |s: &str| -> String {
        let s = s.trim();
        if s.chars().count() > CELL_CHARS { format!("{}…", s.chars().take(CELL_CHARS - 1).collect::<String>()) } else { s.to_string() }
    };
    let cols = rows.iter().map(Vec::len).max().unwrap_or(0).min(COLS);
    let widths: Vec<f32> = (0..cols)
        .map(|c| {
            let chars = rows.iter().filter_map(|r| r.get(c)).map(|f| cut(f).chars().count()).max().unwrap_or(1).max(2);
            chars as f32 * 7.0 + 16.0
        })
        .collect();
    let total: f32 = widths.iter().sum::<f32>() + 2.;
    let mut table = v_flex().w(px(total)).min_w_full().flex_shrink_0();
    for (ri, row) in rows.iter().enumerate() {
        let head = ri == 0;
        let mut line = h_flex().w_full()
            .when(head, |d| d.border_b_1().border_color(p.border).font_weight(FontWeight::SEMIBOLD).text_color(p.text))
            .when(!head, |d| d.text_color(p.text_secondary))
            .when(!head && ri % 2 == 0, |d| d.bg(p.hover));
        for (c, w) in widths.iter().enumerate() {
            let cell = row.get(c).map(|f| cut(f)).unwrap_or_default();
            line = line.child(div().w(px(*w)).flex_shrink_0().px(px(8.)).py(px(3.)).whitespace_nowrap().overflow_hidden().child(cell));
        }
        table = table.child(line);
    }
    // the same sideways-drag strip as the Markdown tables: the handle is kept per table in the element state,
    // so the strip under the sheet knows where the sheet stands and can drag it
    let table_id = ElementId::NamedInteger(id.into(), text.as_ptr() as usize as u64);
    let handle = window.with_global_id(table_id.clone(), |global_id, window| {
        window.with_element_state(global_id, |state: Option<ScrollHandle>, _window| {
            let handle = state.unwrap_or_default();
            (handle.clone(), handle)
        })
    });
    div()
        .flex()
        .flex_col()
        .w_full()
        .child(
            div()
                .id(table_id)
                .w_full()
                .track_scroll(&handle)
                .overflow_x_scroll()
                // the wheel stays on its own axis: a plain wheel keeps scrolling the pane past the
                // table, Shift+wheel scrolls the sheet sideways (the toolkit's cross-axis remap
                // would hijack a vertical wheel into sideways motion and the sheet would slide diagonally)
                .map(|mut d| {
                    d.style().restrict_scroll_to_axis = Some(true);
                    d
                })
                // this platform's wheel never swaps the axis for shift, so the sheet does it itself
                .on_scroll(crate::look::viewers::rtl_markdown::shift_wheel_sideways(handle.clone()))
                .child(table),
        )
        .child(
            div()
                .id(ElementId::NamedInteger(id.into(), text.as_ptr() as usize as u64 + 1))
                .w_full()
                .h(base::Scrollbar::width())
                .child(base::Scrollbar::horizontal(&handle).mode(base::ScrollbarMode::Always)),
        )
        .into_any_element()
}

impl Preview {
    pub fn new(images: Entity<ImageCache>, cx: &mut Context<Self>) -> Self {
        cx.observe(&images, |_, _, cx| cx.notify()).detach();
        Self {
            target: None,
            text: None,
            folder_size: None,
            media: None,
            _media_task: None,
            size_cancel: Default::default(),
            images,
            _task: None,
            handlers: Default::default(),
            scroll: ScrollHandle::new(),
            host: None,
            occluded: false,
            large: false,
            ql_box: Default::default(),
            extra: None,
            _extra_task: None,
            player: None,
            resume: None,
            last_thumb: None,
            archive_copy: None,
            _archive_task: None,
            in_archive: false,
            archive_cancel: Default::default(),
            fetching: false,
            play_wait: None,
            changed_at: std::time::Instant::now(),
            _hold_task: None,
            _autoplay_task: None,
            wide: None,
            trace: Default::default(),
            ts_video: None,
            pair: None,
            diff: None,
            pdf: None,
            _pdf_task: None,
            show_info: false,
        }
    }

    /// The two files selected in the list, or none (issue 1915). A diff that was asked for stays only while the same two are.
    pub fn set_pair(&mut self, pair: Option<(PathBuf, PathBuf)>, cx: &mut Context<Self>) {
        // only with the setting on (off by default): the bar would come up for any two files
        let pair = pair.filter(|_| cx.global::<crate::settings::Settings>().preview_compare);
        if self.pair == pair {
            return;
        }
        if self.diff.as_ref().is_some_and(|(shown, _)| Some(shown) != pair.as_ref()) {
            self.diff = None;
        }
        self.pair = pair;
        cx.notify();
    }

    /// The thumbnail to draw for `e`: its own once loaded; meanwhile, for a short while, the
    /// previous one (arrow-keying through photos shouldn't flash an icon between them).
    fn thumb_or_hold(&mut self, dir: &Path, e: &Entry, size: u32, cx: &mut Context<Self>) -> Option<std::sync::Arc<RenderImage>> {
        // an item inside an archive: its extracted copy, once there
        let copy_dir = self
            .archive_copy
            .as_ref()
            .filter(|(p, _)| p.parent() == Some(dir) && p.file_name().is_some_and(|n| n.to_string_lossy() == *e.name))
            .and_then(|(_, real)| real.parent().map(Path::to_path_buf));
        let dir = copy_dir.as_deref().unwrap_or(dir);
        let wants = icons::has_thumbnail(e);
        if wants {
            self.trace.asked(size, true, self.last_thumb.is_some());
        }
        // (the pane's picture is what the user waits for: it is not made behind the list's own tiles)
        let thumb = if wants { self.images.update(cx, |c, cx| c.pane_picture(dir, e, size, cx)) } else { None };
        match thumb {
            Some(im) => {
                self.trace.shown();
                self.last_thumb = Some(im.clone());
                Some(im)
            }
            None if wants && self.changed_at.elapsed() < HOLD => self.last_thumb.clone(),
            None => None,
        }
    }

    fn render_large(&mut self, path: PathBuf, e: Entry, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let p = Palette::for_window(window);
        let cat = self.effective_category(&path, &e);
        let dir = path.parent().map(Path::to_path_buf).unwrap_or_default();
        let real = self.real_of(&path);
        let handler = !self.occluded && real.is_some() && self.wants_handler(&path, &e, cx);
        let text = self.text.as_ref().filter(|(tp, _)| *tp == path).map(|(_, t)| t.clone());
        // audio / video: our player, as in the pane
        let playable = !handler && self.playable(&path, &e);
        let video = matches!(cat, Category::Video);
        self.maybe_autoplay(&path, cat, playable, real.as_ref(), window, cx);
        let video_on = playable && video && !self.occluded && self.player.as_ref().is_some_and(|pl| pl.path == path && pl.started);
        let visual: AnyElement = if video_on {
            let me = cx.entity().downgrade();
            let hp = path.clone();
            div()
                .size_full()
                .bg(gpui_kit::black())
                .child(
                    canvas(
                        move |bounds, window, cx| {
                            let _ = me.update(cx, |pv, _| pv.place_video(hp.clone(), bounds, window));
                        },
                        |_, _, _, _| {},
                    )
                    .size_full(),
                )
                .into_any_element()
        } else if handler {
            let me = cx.entity().downgrade();
            let hp = real.unwrap_or_else(|| path.clone());
            div()
                .size_full()
                .child(
                    canvas(
                        move |bounds, window, cx| {
                            let _ = me.update(cx, |pv, _| pv.place_host(hp.clone(), bounds, window));
                        },
                        |_, _, _, _| {},
                    )
                    .size_full(),
                )
                .into_any_element()
        } else if let Some(text) = text {
            self.hide_host();
            div()
                .id("ql-text")
                .size_full()
                .overflow_y_scroll()
                // the wheel stays on its own axis (see the table strips): a table inside must not
                // hijack the vertical wheel, and Shift+wheel sideways input must not slide this pane
                .map(|mut d| {
                    d.style().restrict_scroll_to_axis = Some(true);
                    d
                })
                .p_4()
                .rounded(theme::RADIUS_SM)
                .bg(p.content_bg)
                .text_sm()
                // (right-to-left lines and Markdown blocks are drawn by `rtl_markdown`: the toolkit lays them out left to right)
                .when(is_table(&e), |d| d.child(table_preview("ql-table", &text, &e.ext, &p, window)))
                .when(!is_markdown(&e) && !is_table(&e) && !is_document_like(&e), |d| d.font_family("Cascadia Mono").child(crate::look::viewers::rtl_markdown::plain_text(&text, window, cx)))
                .when(is_markdown(&e) || is_document_like(&e), |d| d.child(gpui_kit::component::text::TextView::markdown("ql-md", text.clone()).markdown_extensions(crate::look::viewers::rtl_markdown::extensions())))
                .into_any_element()
        } else {
            self.hide_host();
            let thumb = self.thumb_or_hold(&dir, &e, 1280, cx);
            match thumb {
                Some(im) => {
                    // fit by hand: GPUI sizes images by their aspect ratio from the width, which
                    // overflows a wide box with a tall image
                    let s = im.size(0);
                    let (iw, ih) = ((s.width.0 as f32).max(1.), (s.height.0 as f32).max(1.));
                    let (bw, bh) = self.ql_box.get();
                    let k = (bw / iw).min(bh / ih);
                    let me = cx.entity().downgrade();
                    div()
                        .size_full()
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(
                            canvas(
                                move |bounds, _, cx| {
                                    let b = (f32::from(bounds.size.width), f32::from(bounds.size.height));
                                    let _ = me.update(cx, |pv, cx| {
                                        if pv.ql_box.get() != b {
                                            pv.ql_box.set(b);
                                            cx.notify();
                                        }
                                    });
                                },
                                |_, _, _, _| {},
                            )
                            .absolute()
                            .size_full(),
                        )
                        .children((bw > 0.).then(|| img(im).w(px(iw * k)).h(px(ih * k))))
                        .into_any_element()
                }
                None => div()
                    .size_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(Icon::new(icons::icon_for(cat)).size(px(160.)).text_color(theme::kind_color(cat, p.dark)))
                    .into_any_element(),
            }
        };
        // one line: type · size · the first media facts (resolution, duration…)
        let mut facts = vec![icons::type_label(&e).to_string()];
        if !e.is_dir() {
            facts.push(format::size(e.size));
        }
        if let Some((mp, list)) = &self.media {
            if *mp == path {
                facts.extend(list.iter().take(2).map(|(_, v)| v.clone()));
            }
        }
        facts.push(format::datetime(e.modified_ms));
        v_flex()
            .size_full()
            .gap_3()
            // absolute child = a definite box, so `contain` fits instead of overflowing
            .child(div().flex_1().min_h_0().w_full().relative().overflow_hidden().child(div().absolute().inset_0().child(visual)))
            .when(playable, |c| c.child(self.render_player_bar(&p, video, cx)))
            .child(
                h_flex()
                    .w_full()
                    .gap_3()
                    .items_baseline()
                    .child(div().text_base().font_weight(FontWeight::SEMIBOLD).child(crate::rtl::display_text(&e.name)))
                    .child(div().text_sm().text_color(p.text_secondary).child(facts.join(" · "))),
            )
            .into_any_element()
    }

    /// The workspace reports each frame whether the pane is shown and uncovered.
    pub fn set_occluded(&mut self, occluded: bool) {
        if occluded && !self.occluded {
            self.hide_host();
            self._autoplay_task = None;
            // a video window would float over the menu / dialog: stop (audio may keep playing)
            if self.player.as_ref().is_some_and(|pl| pl.rect.is_some()) {
                self.stop_player();
            }
        }
        self.occluded = occluded;
    }

    fn maybe_autoplay(&mut self, path: &Path, cat: Category, playable: bool, real: Option<&PathBuf>, window: &Window, cx: &mut Context<Self>) {
        if !playable
            || !matches!(cat, Category::Video)
            || self.occluded
            || self.player.is_some()
            || self._autoplay_task.is_some()
            || real.is_none()
            || !cx.global::<crate::settings::Settings>().preview_autoplay_video
        {
            return;
        }
        let Some(owner) = Self::owner(window) else { return };
        let target_path = path.to_path_buf();
        self._autoplay_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(std::time::Duration::from_millis(80)).await;
            let _ = this.update(cx, |pv, cx| {
                pv._autoplay_task = None;
                if pv.occluded || pv.player.is_some() {
                    return;
                }
                if pv.target.as_ref().is_some_and(|(p, _)| *p == target_path) && pv.real_of(&target_path).is_some() {
                    pv.player_start(true, owner, cx);
                }
            });
        }));
    }

    /// The window moved: re-send the host position on the next frame.
    pub fn invalidate_host(&mut self) {
        if let Some((_, r)) = &mut self.host {
            *r = [i32::MIN; 4];
        }
    }

    /// The drive is about to be ejected: drop a target on it (a hosted preview handler keeps
    /// the file open, which would block the removal).
    pub fn release_drive(&mut self, letter: char, cx: &mut Context<Self>) {
        if self.target.as_ref().is_some_and(|(p, _)| crate::workspace::on_drive(p, letter)) {
            self.hide_host();
            self.set_target(None, cx);
            cx.notify();
        }
    }

    fn hide_host(&mut self) {
        if self.host.take().is_some() {
            rf_win::preview_host::detach_for_hide();
            rf_win::sta::run_preview(|_| rf_win::preview_host::hide());
        }
    }

    /// Stops our player (and hides its video).
    fn stop_player(&mut self) {
        let Some(pl) = self.player.take() else { return };
        if !pl.started {
            return;
        }
        // (remembered for the one file that played last; a file played to its end starts over)
        if let Some(st) = pl.state {
            match left_at(st.position, st.duration) {
                Some(at) => self.resume = Some((pl.path, at, st.duration)),
                None if self.resume.as_ref().is_some_and(|r| r.0 == pl.path) => self.resume = None,
                None => {}
            }
        }
        rf_win::preview_host::detach_for_hide();
        rf_win::sta::run_preview(|_| rf_win::preview_host::hide());
    }

    /// The file on disk for the target `path`: itself, or for an item inside an archive its extracted copy (None until it is there).
    ///
    /// WHY (rustyfiles Discord, 2026-11-24: "MP3 & MP4 files inside archives" showed in DirectLook and not in the pane): a Windows
    /// preview handler and our player were both handed the path inside the archive, which no program can open.
    fn real_of(&self, path: &Path) -> Option<PathBuf> {
        if !self.in_archive {
            return Some(path.to_path_buf());
        }
        self.archive_copy.as_ref().filter(|(v, _)| v == path).map(|(_, real)| real.clone())
    }

    /// Extracts the target (an item inside an archive) in the background, after `rest` when given; `copy_arrived` takes the result.
    fn fetch_copy(&mut self, path: PathBuf, rest: Option<std::time::Duration>, cx: &mut Context<Self>) {
        let cancel = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        self.archive_cancel = cancel.clone();
        self.fetching = true;
        self._archive_task = Some(cx.spawn(async move |this, cx| {
            if let Some(rest) = rest {
                cx.background_executor().timer(rest).await;
            }
            let p2 = path.clone();
            let work = cx.background_spawn(async move { crate::archive_view::real_copy_with(&p2, &|| cancel.load(std::sync::atomic::Ordering::Relaxed)) });
            let real = work.await;
            let _ = this.update(cx, |v, cx| v.copy_arrived(path, real, cx));
        }));
    }

    /// The extraction of `path` ended (None: it failed).
    fn copy_arrived(&mut self, path: PathBuf, real: Option<PathBuf>, cx: &mut Context<Self>) {
        let Some(e) = self.target.as_ref().filter(|(t, _)| *t == path).map(|(_, e)| e.clone()) else { return };
        self.fetching = false;
        let play = self.play_wait.take();
        cx.notify();
        let Some(real) = real else { return };
        self.archive_copy = Some((path.clone(), real.clone()));
        // the length, the resolution and the like are read from the copy
        if is_rich(&e) {
            let work = cx.background_spawn(async move { rf_win::props::media_props(&real) });
            let p = path.clone();
            self._media_task = Some(cx.spawn(async move |this, cx| {
                let props = work.await;
                let _ = this.update(cx, |v, cx| {
                    if v.target.as_ref().is_some_and(|(tp, _)| *tp == p) {
                        v.media = Some((p, props));
                        cx.notify();
                    }
                });
            }));
        }
        // (where Windows has a preview handler for the type, the pane now shows that instead of our player)
        if let Some((video, owner)) = play {
            if self.occluded || !self.wants_handler(&path, &e, cx) {
                self.player_start(video, owner, cx);
            }
        }
    }

    fn effective_category(&self, path: &Path, e: &Entry) -> Category {
        category_for_ts(path, e, self.ts_video.as_ref())
    }

    /// Audio / video with no Windows preview handler: our own player.
    fn playable(&self, path: &Path, e: &Entry) -> bool {
        is_playable_entry(path, e, self.ts_video.as_ref())
    }

    fn owner(window: &Window) -> Option<isize> {
        use raw_window_handle::{HasWindowHandle, RawWindowHandle};
        match HasWindowHandle::window_handle(window).map(|h| h.as_raw()) {
            Ok(RawWindowHandle::Win32(h)) => Some(h.hwnd.get()),
            _ => None,
        }
    }

    fn screen_rect(bounds: Bounds<Pixels>, window: &Window) -> [i32; 4] {
        let scale = window.scale_factor();
        let origin = window.bounds().origin;
        [
            ((f32::from(origin.x) + f32::from(bounds.origin.x)) * scale).round() as i32,
            ((f32::from(origin.y) + f32::from(bounds.origin.y)) * scale).round() as i32,
            ((f32::from(origin.x) + f32::from(bounds.origin.x + bounds.size.width)) * scale).round() as i32,
            ((f32::from(origin.y) + f32::from(bounds.origin.y + bounds.size.height)) * scale).round() as i32,
        ]
    }

    /// Play / pause pressed.
    fn player_toggle(&mut self, video: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some((path, _)) = self.target.clone() else { return };
        let Some(owner) = Self::owner(window) else { return };
        if self.real_of(&path).is_none() {
            // inside an archive and not extracted yet: Play fetches it first, whatever its size (as DirectLook does)
            self.play_wait = Some((video, owner));
            if !self.fetching {
                self.fetch_copy(path, None, cx);
            }
            cx.notify();
            return;
        }
        self.player_start(video, owner, cx);
    }

    /// Starts, pauses or goes on with the target, whose file is on disk (`real_of`).
    fn player_start(&mut self, video: bool, owner: isize, cx: &mut Context<Self>) {
        let Some((path, _)) = self.target.clone() else { return };
        let Some(media) = self.real_of(&path) else { return };
        let resume_at = self.resume.as_ref().filter(|r| r.0 == path).map(|r| r.1);
        let pl = self.player.get_or_insert_with(|| PlayerUi { path: path.clone(), started: false, rect: None, state: None, bar: Default::default(), resume_at, _poll: None });
        let playing = pl.state.is_some_and(|s| s.playing);
        if playing {
            rf_win::sta::run_preview(|_| rf_win::preview_host::media_pause());
        } else if !video {
            // audio: no window to show
            pl.started = true;
            let from = pl.resume_at.take();
            rf_win::preview_host::begin_show(owner);
            rf_win::sta::run_preview(move |_| rf_win::preview_host::media_play_from(owner, &media, None, from));
        } else if pl.started {
            let rect = pl.rect.map(|r| windows::Win32::Foundation::RECT { left: r[0], top: r[1], right: r[2], bottom: r[3] });
            rf_win::preview_host::begin_show(owner);
            rf_win::sta::run_preview(move |_| rf_win::preview_host::media_play(owner, &media, rect));
        } else {
            // the video box takes its place on the next frame and starts playback there
            pl.started = true;
        }
        if pl._poll.is_none() {
            pl._poll = Some(cx.spawn(async move |this, cx| {
                // stops after ~2 s without playback (idle: no wake-ups); Play starts it again
                let mut idle = 0u32;
                loop {
                    cx.background_executor().timer(std::time::Duration::from_millis(250)).await;
                    let (tx, rx) = futures::channel::oneshot::channel();
                    rf_win::sta::run_preview(move |_| {
                        let _ = tx.send(rf_win::preview_host::media_state());
                    });
                    let st = rx.await.ok().flatten();
                    idle = if st.is_some_and(|s| s.playing) { 0 } else { idle + 1 };
                    let alive = this.update(cx, |pv, cx| {
                        let Some(pl) = pv.player.as_mut() else { return false };
                        if pl.state != st {
                            pl.state = st;
                            cx.notify();
                        }
                        if idle >= 8 {
                            pl._poll = None; // drops this task after the update
                            return false;
                        }
                        true
                    });
                    if !matches!(alive, Ok(true)) {
                        break;
                    }
                }
            }));
        }
        cx.notify();
    }

    /// Keeps the video window over `bounds`; the first call starts playback.
    fn place_video(&mut self, path: PathBuf, bounds: Bounds<Pixels>, window: &Window) {
        if self.occluded {
            return;
        }
        let r = Self::screen_rect(bounds, window);
        let Some(owner) = Self::owner(window) else { return };
        let Some(media) = self.real_of(&path) else { return };
        let Some(pl) = self.player.as_mut().filter(|p| p.path == path && p.started) else { return };
        if pl.rect == Some(r) {
            return;
        }
        let first = pl.rect.is_none();
        pl.rect = Some(r);
        let from = pl.resume_at.take().filter(|_| first);
        let rect = windows::Win32::Foundation::RECT { left: r[0], top: r[1], right: r[2], bottom: r[3] };
        if first {
            rf_win::preview_host::begin_show(owner);
        }
        rf_win::sta::run_preview(move |_| {
            if first {
                rf_win::preview_host::media_play_from(owner, &media, Some(rect), from);
            } else {
                rf_win::preview_host::media_reposition(rect);
            }
        });
    }

    /// Play / pause, a seek bar and the time, under the visual.
    fn render_player_bar(&self, p: &Palette, video: bool, cx: &mut Context<Self>) -> AnyElement {
        // (before Play is pressed on a file that was left part way: the bar and the time stand where it will go on)
        let left = || {
            let (path, at, len) = self.resume.as_ref()?;
            self.target.as_ref().is_some_and(|(t, _)| t == path).then_some(rf_win::preview_host::MediaState { playing: false, position: *at, duration: *len })
        };
        let st = self.player.as_ref().and_then(|pl| pl.state).or_else(left);
        let playing = st.is_some_and(|s| s.playing);
        let (pos, dur) = st.map_or((0.0, 0.0), |s| (s.position, s.duration));
        let frac = if dur > 0.0 { (pos / dur).clamp(0.0, 1.0) as f32 } else { 0.0 };
        let clock = |t: f64| {
            let t = t.max(0.0) as u64;
            if t >= 3600 { format!("{}:{:02}:{:02}", t / 3600, t / 60 % 60, t % 60) } else { format!("{}:{:02}", t / 60, t % 60) }
        };
        // before the first Play: the length from the file's properties ("Süre", 00:01:23)
        let known_len = self
            .media
            .as_ref()
            .filter(|(mp, _)| self.target.as_ref().is_some_and(|(t, _)| t == mp))
            .and_then(|(_, list)| list.iter().find(|(k, _)| *k == "Süre"))
            .and_then(|(_, v)| v.split(':').try_fold(0u64, |acc, part| part.trim().parse::<u64>().ok().map(|n| acc * 60 + n)))
            .map(|secs| secs as f64);
        let bar_cell = self.player.as_ref().map(|pl| pl.bar.clone()).unwrap_or_default();
        let bar_for_click = bar_cell.clone();
        h_flex()
            .w_full()
            .h(px(36.))
            .gap_2()
            .items_center()
            .child(
                div()
                    .id("pl-toggle")
                    .size(px(32.))
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded_full()
                    .bg(p.accent)
                    .cursor_pointer()
                    .hover(|s| s.opacity(0.85))
                    // (a member of an archive is being extracted for Play: the button waits)
                    .child(Icon::new(if self.play_wait.is_some() { L::LoaderCircle } else if playing { L::Pause } else { L::Play }).size(px(16.)).text_color(gpui_kit::white()))
                    .on_click(cx.listener(move |this, _, window, cx| this.player_toggle(video, window, cx))),
            )
            .child(
                div()
                    .id("pl-seek")
                    .flex_1()
                    .h(px(16.))
                    .flex()
                    .items_center()
                    .cursor_pointer()
                    .child(
                        div()
                            .w_full()
                            .h(px(4.))
                            .rounded_full()
                            .bg(p.pressed)
                            .child(div().h_full().rounded_full().bg(p.accent).w(relative(frac))),
                    )
                    .child(
                        canvas(
                            move |bounds, _, _| bar_cell.set(Some(bounds)),
                            |_, _, _, _| {},
                        )
                        .absolute()
                        .size_full(),
                    )
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, e: &MouseDownEvent, _, cx| {
                            let Some(b) = bar_for_click.get() else { return };
                            let w = f32::from(b.size.width).max(1.0);
                            let f = ((f32::from(e.position.x) - f32::from(b.origin.x)) / w).clamp(0.0, 1.0) as f64;
                            if this.player.as_ref().is_some_and(|pl| pl.started) {
                                rf_win::sta::run_preview(move |_| rf_win::preview_host::media_seek(f));
                                if let Some(st) = this.player.as_mut().and_then(|pl| pl.state.as_mut()) {
                                    st.position = st.duration * f;
                                }
                                cx.notify();
                            }
                        }),
                    ),
            )
            .child(
                div()
                    .flex_shrink_0()
                    .text_xs()
                    .text_color(p.text_secondary)
                    .child(format!("{} / {}", clock(pos), if dur > 0.0 { clock(dur) } else { known_len.map_or_else(|| "–".to_string(), clock) })),
            )
            .into_any_element()
    }

    /// Whether `path` should go to a Windows preview handler (Office, PDF, video, fonts…):
    /// everything we don't preview ourselves, when a handler is registered.
    fn wants_handler(&mut self, path: &Path, e: &Entry, cx: &mut Context<Self>) -> bool {
        if e.is_dir() || e.is_cloud_placeholder() || matches!(icons::category(e), Category::Image) || is_text_like(e) {
            return false;
        }
        let ext = e.ext.to_string();
        if ext.is_empty() {
            return false;
        }
        // Design files show the picture saved inside them (their thumbnail): CorelDRAW's preview
        // handler draws only the page, an empty sheet when the design sits beside it. Adobe's
        // handler for Illustrator / EPS draws the artwork itself, so it stays when installed.
        if rf_win::design::is_design_ext(&ext) && !matches!(ext.as_str(), "ai" | "eps" | "epsf") {
            return false;
        }
        let playable = self.playable(path, e);
        match self.handlers.get(&ext) {
            Some(Some(rf_win::preview_host::HandlerLookup::Found(_))) => true,
            Some(_) => false,
            None => {
                self.handlers.insert(ext.clone(), None);
                let p = path.to_path_buf();
                let task = cx.background_spawn(async move { rf_win::preview_host::lookup_handler(&p) });
                cx.spawn(async move |this, cx| {
                    let lookup = task.await;
                    let _ = this.update(cx, |pv, cx| {
                        let ok = matches!(lookup, rf_win::preview_host::HandlerLookup::Found(_));
                        // Report clearly broken preview-handler registrations once per extension
                        // per session in the Status Center, while keeping the icon fallback (issue 2280).
                        // Skip types our built-in media player handles so we don't claim preview is unavailable.
                        let notice = (!playable)
                            .then(|| REPORTED_BROKEN_HANDLERS.with(|r| broken_handler_notice(&lookup, &mut r.borrow_mut())))
                            .flatten();
                        pv.handlers.insert(ext, Some(lookup));
                        if let Some((title, body)) = notice {
                            crate::status_center::start(cx, title, move |_| Err(anyhow::anyhow!(body)));
                        }
                        if ok {
                            cx.notify();
                        }
                    });
                })
                .detach();
                false
            }
        }
    }

    /// Shows / moves the hosted preview over `bounds` (window coordinates).
    fn place_host(&mut self, path: PathBuf, bounds: Bounds<Pixels>, window: &Window) {
        if self.occluded {
            return;
        }
        let scale = window.scale_factor();
        let origin = window.bounds().origin;
        let r = [
            ((f32::from(origin.x) + f32::from(bounds.origin.x)) * scale).round() as i32,
            ((f32::from(origin.y) + f32::from(bounds.origin.y)) * scale).round() as i32,
            ((f32::from(origin.x) + f32::from(bounds.origin.x + bounds.size.width)) * scale).round() as i32,
            ((f32::from(origin.y) + f32::from(bounds.origin.y + bounds.size.height)) * scale).round() as i32,
        ];
        if self.host.as_ref().is_some_and(|(p, rr)| *p == path && *rr == r) {
            return;
        }
        let same_file = self.host.as_ref().is_some_and(|(p, _)| *p == path);
        self.host = Some((path.clone(), r));
        let owner = {
            use raw_window_handle::{HasWindowHandle, RawWindowHandle};
            match HasWindowHandle::window_handle(window).map(|h| h.as_raw()) {
                Ok(RawWindowHandle::Win32(h)) => h.hwnd.get(),
                _ => return,
            }
        };
        let dark = Palette::for_window(window).dark;
        let rect = windows::Win32::Foundation::RECT { left: r[0], top: r[1], right: r[2], bottom: r[3] };
        if same_file {
            rf_win::sta::run_preview(move |_| rf_win::preview_host::reposition(rect));
        } else {
            let epoch = rf_win::preview_host::begin_show(owner);
            rf_win::sta::run_preview(move |_| {
                let colors = if dark {
                    rf_win::preview_host::Colors { background: 0x2B2B2B, text: 0xF0F0F0 }
                } else {
                    rf_win::preview_host::Colors { background: 0xF9F9F9, text: 0x1B1B1B }
                };
                rf_win::preview_host::show_gen(epoch, owner, &path, rect, &colors);
            });
        }
    }

    /// The lines of the property block, in order (label, value): the same for the pane at the right and at the bottom.
    fn property_rows(&self, path: &Path, e: &Entry, cx: &App) -> Vec<(&'static str, String)> {
        // (on request and not asked for yet: no size line, the button below asks for it)
        let waits = cx.global::<crate::settings::Settings>().preview_folder_size_on_request && self.folder_size.as_ref().is_none_or(|(fp, _)| fp != path);
        let folder_size = if e.is_dir() && !crate::archive_view::is_browsable_path(path) && !waits {
            let on_disk = cx.global::<crate::settings::Settings>().folder_size_on_disk;
            Some(match &self.folder_size {
                Some((fp, Some(fs))) if fp == path => {
                    let shown = if on_disk { fs.allocated.unwrap_or(fs.bytes) } else { fs.bytes };
                    format!("{} · {} {}, {} {}", format::size(shown), group(fs.files), t!("dosya"), group(fs.dirs), t!("klasör"))
                }
                _ => t!("Hesaplanıyor…").to_string(),
            })
        } else {
            None
        };
        let media = self.media.as_ref().filter(|(mp, _)| mp == path).map_or(&[][..], |(_, list)| list.as_slice());
        item_property_rows(path, e, folder_size, media)
    }

    /// The workspace tells the pane every frame where it sits: Some((w, h)) = at the bottom with that box, None = at the right.
    pub fn set_wide(&mut self, wide: Option<(f32, f32)>, cx: &mut Context<Self>) {
        if self.wide != wide {
            self.wide = wide;
            cx.notify();
        }
    }

    /// Called by the workspace whenever the focused item may have changed.
    pub fn set_target(&mut self, target: Option<(PathBuf, Entry)>, cx: &mut Context<Self>) {
        let same = match (&self.target, &target) {
            (Some((a, ea)), Some((b, eb))) => a == b && ea.modified_ms == eb.modified_ms && ea.size == eb.size,
            (None, None) => true,
            _ => false,
        };
        if same {
            return;
        }
        self.target = target;
        self.changed_at = std::time::Instant::now();
        if let Some((_, e)) = &self.target {
            self.trace.selected(&e.ext, e.size);
        }
        // redraw once the hold is over: the icon then shows if the thumbnail still isn't there
        self._hold_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(HOLD).await;
            let _ = this.update(cx, |_, cx| cx.notify());
        }));
        self.stop_player();
        self._autoplay_task = None;
        self._task = None;
        // (dropping the view closes its request channel: the PDF worker ends)
        self.pdf = None;
        self._pdf_task = None;
        self.ts_video = None;
        self.media = None;
        self._media_task = None;
        self.extra = None;
        self._extra_task = None;
        // (an extraction still running for the previous target stops)
        self.archive_cancel.store(true, std::sync::atomic::Ordering::Relaxed);
        self._archive_task = None;
        self.fetching = false;
        self.play_wait = None;
        // by the path alone (no disk access on the UI thread): a parent named like an archive
        let in_archive = self.target.as_ref().is_some_and(|(path, _)| path.ancestors().skip(1).any(|a| a.as_os_str().len() > 3 && crate::archive_view::is_browsable(a)));
        self.in_archive = in_archive;
        if let Some((path, e)) = &self.target {
            let p = path.clone();
            let work: Option<Task<Option<Extra>>> = if e.is_dir() || e.is_cloud_placeholder() {
                None
            } else if crate::archive_view::is_browsable(path) {
                Some(cx.background_spawn(async move {
                    let all = crate::archive_view::list_inside(&p, Path::new("")).ok()?;
                    let total = all.len();
                    let mut v: Vec<(String, bool, u64)> = all.into_iter().map(|e| (e.name.to_string(), e.is_dir(), e.size)).collect();
                    v.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.to_lowercase().cmp(&b.0.to_lowercase())));
                    v.truncate(200);
                    Some(Extra::Archive(v, total))
                }))
            } else if &*e.ext == "lnk" {
                Some(cx.background_spawn(async move {
                    let s = rf_win::shortcut::resolve(&p).ok()?;
                    Some(Extra::Shortcut {
                        target: s.target.to_string_lossy().into_owned(),
                        args: s.args,
                        dir: s.working_dir.to_string_lossy().into_owned(),
                    })
                }))
            } else {
                None
            };
            if let Some(work) = work {
                let p = path.clone();
                self._extra_task = Some(cx.spawn(async move |this, cx| {
                    let r = work.await;
                    let _ = this.update(cx, |v, cx| {
                        if let Some(x) = r {
                            v.extra = Some((p, x));
                            cx.notify();
                        }
                    });
                }));
            }
        }
        if let Some((path, e)) = &self.target {
            // (an item inside an archive: from its copy, in `copy_arrived`)
            if is_rich(e) && !e.is_dir() && !e.is_cloud_placeholder() && !in_archive {
                let p = path.clone();
                let p2 = path.clone();
                let work = cx.background_spawn(async move { rf_win::props::media_props(&p2) });
                self._media_task = Some(cx.spawn(async move |this, cx| {
                    let props = work.await;
                    let _ = this.update(cx, |v, cx| {
                        if v.target.as_ref().is_some_and(|(tp, _)| *tp == p) {
                            v.media = Some((p, props));
                            cx.notify();
                        }
                    });
                }));
            }
        }
        self.size_cancel.store(true, std::sync::atomic::Ordering::Relaxed);
        self.folder_size = None;
        if let Some((path, e)) = &self.target {
            // a folder inside an archive has no size on disk to walk; with "on request" set, it waits for the pane's button
            // (discussion 1127: a big folder or a share was walked just by being selected)
            let on_request = cx.global::<crate::settings::Settings>().preview_folder_size_on_request;
            if e.is_dir() && !crate::archive_view::is_browsable_path(path) && !on_request {
                self.start_folder_size(path.clone(), cx);
            }
        }
        if let Some((path, e)) = self.target.clone() {
            // pictures, sound, video and the other pictured files inside an archive: extracted, then the thumbnail, a Windows preview
            // handler and our player all work on the copy
            let shown = icons::has_thumbnail(&e) || matches!(icons::category(&e), Category::Video | Category::Audio);
            if in_archive && !e.is_dir() && shown {
                use crate::archive_view::PaneCopy;
                match crate::archive_view::pane_copy(e.size) {
                    PaneCopy::AtOnce => self.fetch_copy(path.clone(), None, cx),
                    PaneCopy::Rested => self.fetch_copy(path.clone(), Some(crate::archive_view::PREVIEW_REST), cx),
                    PaneCopy::Asked => {}
                }
            }
        }
        if let Some((path, e)) = &self.target {
            if !e.is_dir() && e.ext.eq_ignore_ascii_case("ts") && e.size > 0 && !e.is_cloud_placeholder() && (!in_archive || e.size <= crate::archive_view::PREVIEW_EXTRACT_MAX) {
                let path = path.clone();
                let p2 = path.clone();
                let read = cx.background_spawn(async move {
                    let real = if p2.exists() { Some(p2) } else { crate::archive_view::real_copy(&p2) };
                    match real {
                        Some(r) if crate::video_thumb::is_video_file(&r) => (true, None),
                        Some(r) => (false, read_text_head(&r)),
                        None => (false, None),
                    }
                });
                self._task = Some(cx.spawn(async move |this, cx| {
                    let (is_video, text) = read.await;
                    let _ = this.update(cx, |v, cx| {
                        v.ts_video = Some((path.clone(), is_video));
                        v.text = text.map(|t| (path, t.into()));
                        cx.notify();
                    });
                }));
            } else if !e.is_dir() && is_text_like(e) && e.size > 0 && !e.is_cloud_placeholder() && (!in_archive || e.size <= crate::archive_view::PREVIEW_EXTRACT_MAX) {
                let path = path.clone();
                let p2 = path.clone();
                let md = is_markdown(e);
                let read = cx.background_spawn(async move {
                    // inside an archive: the extracted copy (small members only)
                    let real = if p2.exists() { Some(p2) } else { crate::archive_view::real_copy(&p2) };
                    // (Markdown without HTML blocks: they close the app, see `html_blocks_as_text`; GitHub's alerts as titled quotes,
                    // as DirectLook shows them, Discord 2026-12-09)
                    real.and_then(|r| read_text_head(&r)).map(|t| {
                        use crate::look::viewers::markdown::{github_alerts, html_blocks_as_text};
                        if md { html_blocks_as_text(&github_alerts(&t)) } else { t }
                    })
                });
                self._task = Some(cx.spawn(async move |this, cx| {
                    let text = read.await;
                    let _ = this.update(cx, |v, cx| {
                        v.text = text.map(|t| (path, t.into()));
                        cx.notify();
                    });
                }));
            } else if !e.is_dir() && e.size > 0 && !e.is_cloud_placeholder() && !in_archive && is_document_like(e) {
                // an Office / OpenDocument file, RTF: the document reader turns it into Markdown,
                // shown in the text box (scrollable, as a document) instead of a bare icon
                let path = path.clone();
                let p2 = path.clone();
                let read = cx.background_spawn(async move {
                    let mut head = [0u8; 16];
                    let n = std::fs::File::open(&p2).ok().and_then(|mut f| use_read(&mut f, &mut head).ok()).unwrap_or(0);
                    let kind = rf_win::docs::kind_of(&p2.extension().map(|x| x.to_string_lossy().to_lowercase()).unwrap_or_default(), &head[..n.max(4).min(16)])?;
                    let doc = rf_win::docs::read(&p2, kind, &|s| crate::i18n::t(s).to_string()).ok()?;
                    match doc {
                        rf_win::docs::Doc::Markdown(md) => Some(md),
                        rf_win::docs::Doc::Html(html) => Some(crate::look::viewers::markdown::html_page_as_text(&html)),
                    }
                });
                self._task = Some(cx.spawn(async move |this, cx| {
                    let text = read.await;
                    let _ = this.update(cx, |v, cx| {
                        v.text = text.map(|t| (path, t.into()));
                        cx.notify();
                    });
                }));
            }
        }
        // a PDF target: the scrolling sheet of pages, its file opened off the UI thread (a slow
        // share would otherwise hold the pane)
        if let Some((path, e)) = &self.target {
            if !e.is_dir() && e.ext.eq_ignore_ascii_case("pdf") && !in_archive {
                let path = path.clone();
                let p2 = path.clone();
                self._pdf_task = Some(cx.spawn(async move |this, cx| {
                    let opened = cx.background_spawn(async move { crate::look::viewers::pdf::open_pdf(p2, std::time::Duration::from_secs(30)) }).await;
                    let _ = this.update(cx, |v, cx| {
                        if v.target.as_ref().is_some_and(|(tp, _)| *tp == path) {
                            v.pdf = Some((path.clone(), cx.new(|cx| PanePdf::new(opened, cx))));
                            cx.notify();
                        }
                    });
                }));
            }
        }
        cx.notify();
    }
}

fn use_read(f: &mut std::fs::File, buf: &mut [u8]) -> std::io::Result<usize> {
    use std::io::Read;
    f.read(buf)
}

/// Office / OpenDocument documents and RTF, the kinds the document reader (`rf_win::docs`) turns
/// into formatted text: worth reading for the pane. (HTML stays a text file here.)
fn is_document_like(e: &Entry) -> bool {
    matches!(
        &*e.ext,
        "docx" | "docm" | "dotx" | "xlsx" | "xlsm" | "xltx" | "pptx" | "pptm" | "ppsx" | "potx" | "odt" | "ods" | "odp" | "ott" | "rtf"
    )
}

impl Preview {
    /// Walks `path` for the pane's folder size, on a background thread (the shared size cache); a newer target stops it.
    fn start_folder_size(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        let cancel = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        self.size_cancel = cancel.clone();
        self.folder_size = Some((path.clone(), None));
        let p = path.clone();
        let work = cx.background_spawn(async move {
            let cache = size_cache();
            cache.get_or_compute(&p, &|| cancel.load(std::sync::atomic::Ordering::Relaxed), &mut |_| {}).ok()
        });
        cx.spawn(async move |this, cx| {
            let r = work.await;
            let _ = this.update(cx, |v, cx| {
                if let (Some((cur, slot)), Some(r)) = (v.folder_size.as_mut(), r) {
                    if *cur == path {
                        *slot = Some(r);
                        cx.notify();
                    }
                }
            });
        })
        .detach();
        cx.notify();
    }
}

/// ComfyUI stores its whole graph in picture metadata and Windows hands it back as Title or
/// Comment. That graph belongs in Properties and not in the preview pane. Issue 2715.
fn media_value_is_machine_graph(value: &str) -> bool {
    let value = value.trim_start();
    if value.starts_with("Workflow:") || value.starts_with("Prompt:") {
        return true;
    }
    value.chars().count() > 200
        && serde_json::from_str::<serde_json::Map<String, serde_json::Value>>(value).is_ok()
}

pub(crate) fn item_property_rows(
    path: &Path,
    e: &Entry,
    folder_size: Option<String>,
    media: &[(&'static str, String)],
) -> Vec<(&'static str, String)> {
    let dir = path.parent().map(Path::to_path_buf).unwrap_or_default();
    let mut rows: Vec<(&'static str, String)> = vec![(t!("Tür"), icons::type_label(e).to_string())];
    if e.is_dir() && !crate::archive_view::is_browsable_path(path) {
        if let Some(size) = folder_size {
            rows.push((t!("Boyut"), size));
        }
    } else if !e.is_dir() {
        rows.push((t!("Boyut"), size_and_bytes(e.size)));
    }
    for (label, value) in media {
        if !media_value_is_machine_graph(value) {
            rows.push((crate::i18n::t(label), value.clone()));
        }
    }
    rows.push((t!("Değiştirilme"), format::datetime(e.modified_ms)));
    rows.push((t!("Oluşturulma"), format::datetime(e.created_ms)));
    // zero-width space after each separator: long paths wrap at folder boundaries
    rows.push((t!("Konum"), dir.to_string_lossy().replace('\\', "\\\u{200B}")));
    let mut flags = Vec::new();
    if e.is_hidden() {
        flags.push(t!("Gizli"));
    }
    if e.is_system() {
        flags.push(t!("Sistem"));
    }
    if e.attrs & rf_core::attrs::READONLY != 0 {
        flags.push(t!("Salt okunur"));
    }
    if e.is_cloud_placeholder() {
        flags.push(t!("Yalnızca çevrimiçi"));
    }
    if e.is_symlink() {
        flags.push(t!("Bağlantı"));
    }
    if !flags.is_empty() {
        rows.push((t!("Öznitelikler"), flags.join(", ")));
    }
    rows
}

fn read_text_head(path: &Path) -> Option<String> {
    use std::io::Read;
    let mut f = std::fs::File::open(path).ok()?;
    let mut buf = vec![0u8; TEXT_LIMIT];
    let n = f.read(&mut buf).ok()?;
    buf.truncate(n);
    if buf.iter().take(4096).filter(|&&b| b == 0).count() > 2 {
        return None; // binary
    }
    // UTF-16 LE BOM
    if buf.starts_with(&[0xFF, 0xFE]) {
        let u: Vec<u16> = buf[2..].chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
        return Some(String::from_utf16_lossy(&u));
    }
    // UTF-8 (with or without BOM), else the locale's legacy ANSI page (Turkish: Windows-1254)
    let s = rf_win::encoding::decode_text(buf.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(&buf));
    // keep it light: at most 400 lines
    Some(s.lines().take(400).collect::<Vec<_>>().join("\n"))
}

/// Archive contents / shortcut target block of the pane.
fn render_extra(p: &Palette, x: &Extra) -> AnyElement {
    render_extra_sized(p, x, false)
}

/// `tall`: the block fills the height of its box (the pane at the bottom) instead of stopping at 300 px.
fn render_extra_sized(p: &Palette, x: &Extra, tall: bool) -> AnyElement {
    match x {
        Extra::Archive(list, total) => {
            let rows = list.iter().map(|(name, dir, size)| {
                h_flex()
                    .gap_2()
                    .items_center()
                    .text_xs()
                    .child(Icon::new(if *dir { L::Folder } else { L::File }).size(px(12.)).text_color(p.text_secondary))
                    .child(div().flex_1().min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis().child(crate::rtl::display_text(&name)))
                    .children((!*dir).then(|| div().text_color(p.text_tertiary).child(format::size(*size))))
            });
            v_flex()
                .id("pv-archive")
                .w_full()
                .when(!tall, |d| d.max_h(px(300.)))
                .when(tall, |d| d.h_full())
                .overflow_y_scroll()
                .p_2()
                .gap_1()
                .rounded(theme::RADIUS_SM)
                .bg(p.tile_bg)
                .border_1()
                .border_color(p.border)
                .child(div().text_xs().text_color(p.text_secondary).child(format!("{} — {}", t!("Arşiv içeriği"), crate::i18n::items(*total))))
                .children(rows)
                .into_any_element()
        }
        Extra::Shortcut { target, args, dir } => v_flex()
            .w_full()
            .gap_1p5()
            .child(prop_row(p, t!("Hedef"), target.replace('\\', "\\\u{200B}")))
            .when(!args.is_empty(), |d| d.child(prop_row(p, t!("Bağımsız değişkenler"), args.clone())))
            .when(!dir.is_empty(), |d| d.child(prop_row(p, t!("Başlangıç yeri"), dir.replace('\\', "\\\u{200B}"))))
            .into_any_element(),
    }
}

fn prop_row(p: &Palette, k: &'static str, v: String) -> impl IntoElement {
    h_flex()
        .w_full()
        .gap_2()
        .items_start()
        .text_xs()
        .child(div().w(px(92.)).flex_shrink_0().text_color(p.text_secondary).child(k))
        .child(div().flex_1().min_w_0().overflow_hidden().child(v))
}

/// The height of the bar over the pane while two files are selected (issue 1915).
const PAIR_BAR_H: f32 = 36.;

impl Render for Preview {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        tips_frame(window, cx);
        // two files selected: a bar over the pane offers their diff (issue 1915); Quick Look's pane is never given a pair
        let Some(pair) = self.pair.clone() else { return self.render_pane(window, cx) };
        let p = Palette::for_window(window);
        let diff = self.diff.as_ref().map(|(_, v)| v.clone());
        let body = match &diff {
            Some(v) => {
                // a Windows preview handler's own window would stay over the diff
                self.hide_host();
                v.clone().into_any_element()
            }
            None => {
                // the bottom pane lays its parts out from its height (`render_wide`): the bar takes its share of it
                let wide = self.wide;
                self.wide = wide.map(|(w, h)| (w, (h - PAIR_BAR_H).max(0.)));
                let body = self.render_pane(window, cx);
                self.wide = wide;
                body
            }
        };
        v_flex()
            .size_full()
            .child(self.pair_bar(pair, diff.is_some(), &p, cx))
            .child(div().flex_1().min_h_0().child(body))
            .into_any_element()
    }
}

impl Preview {
    /// "2 files selected · Compare", or the two names and "Back to the preview" while their diff is shown.
    fn pair_bar(&self, pair: (PathBuf, PathBuf), shown: bool, p: &Palette, cx: &mut Context<Self>) -> AnyElement {
        let name = |x: &Path| x.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let (label, words) =
            if shown { (format!("{}  ↔  {}", name(&pair.0), name(&pair.1)), t!("Önizlemeye dön")) } else { (t!("2 dosya seçili").to_string(), t!("Karşılaştır")) };
        h_flex()
            .w_full()
            .flex_shrink_0()
            .h(px(PAIR_BAR_H))
            .px_3()
            .gap_2()
            .items_center()
            .border_b_1()
            .border_color(p.divider)
            .child(div().flex_1().min_w_0().overflow_hidden().text_ellipsis().whitespace_nowrap().text_sm().text_color(p.text_secondary).child(label))
            .child(
                div()
                    .id("pair-compare")
                    .flex_shrink_0()
                    .px_3()
                    .py_1()
                    .rounded(theme::RADIUS_SM)
                    .bg(p.hover)
                    .hover(|s| s.bg(p.pressed))
                    .cursor_pointer()
                    .text_sm()
                    .child(words)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if this.diff.take().is_none() {
                            // a song or a video of the file under the cursor stops: the pane no longer shows it
                            this.stop_player();
                            let (left, right) = pair.clone();
                            let view = cx.new(|cx| crate::look::viewers::compare::CompareView::new(left, right, cx));
                            this.diff = Some((pair.clone(), view));
                        }
                        cx.notify();
                    })),
            )
            .into_any_element()
    }

    /// The pane as it is for one item (what `render` shows under the bar of a pair).
    fn render_pane(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let p = Palette::for_window(window);
        let mut col = v_flex().id("preview").size_full().p_3().gap_3().overflow_y_scroll().track_scroll(&self.scroll)
            // the wheel stays on its own axis (see the table strips): Shift+wheel sideways input must not
            // slide the pane down, and a plain wheel must not be remapped into sideways motion by a table inside
            .map(|mut d| {
                d.style().restrict_scroll_to_axis = Some(true);
                d
            });
        let Some((path, e)) = self.target.clone() else {
            self.hide_host();
            return col
                .items_center()
                .justify_center()
                .child(Icon::new(if self.wide.is_some() { L::PanelBottom } else { L::PanelRight }).size(px(32.)).text_color(p.text_tertiary))
                .child(div().text_sm().text_color(p.text_secondary).child(t!("Önizleme için bir öğe seçin")))
                .into_any_element();
        };
        if self.large {
            return self.render_large(path, e, window, cx);
        }
        if let Some(size) = self.wide {
            return self.render_wide(path, e, size, window, cx);
        }
        let cat = self.effective_category(&path, &e);
        let dir = path.parent().map(Path::to_path_buf).unwrap_or_default();
        let real = self.real_of(&path);
        let handler = !self.occluded && real.is_some() && self.wants_handler(&path, &e, cx);
        let playable = !handler && self.playable(&path, &e);
        let video = matches!(cat, Category::Video);
        self.maybe_autoplay(&path, cat, playable, real.as_ref(), window, cx);
        let video_on = playable && video && !self.occluded && self.player.as_ref().is_some_and(|pl| pl.path == path && pl.started);
        // The file details sit behind the title row's "(?)" button: until it is pressed the whole pane is the document
        // (the user's ask: the pane is for inspecting, not for facts). Without them the picture takes the pane's whole
        // height, as Explorer's preview pane does; a text or an archive's list below keeps the fixed sizes.
        let details_on = cx.global::<crate::settings::Settings>().preview_details && self.show_info;
        let fill = !details_on
            && !self.text.as_ref().is_some_and(|(tp, _)| *tp == path)
            && !self.extra.as_ref().is_some_and(|(xp, _)| *xp == path);
        let pdf_view = self.pdf.as_ref().filter(|(pp, _)| **pp == path).map(|(_, v)| v.clone());
        let visual_box: AnyElement = if video_on {
            // our player draws the video here (its own window, kept over this box)
            let me = cx.entity().downgrade();
            let hp = path.clone();
            div()
                .w_full()
                .h(px(232.))
                .flex_shrink_0()
                .rounded(theme::RADIUS)
                .bg(gpui_kit::black())
                .child(
                    canvas(
                        move |bounds, window, cx| {
                            let _ = me.update(cx, |pv, _| pv.place_video(hp.clone(), bounds, window));
                        },
                        |_, _, _, _| {},
                    )
                    .size_full(),
                )
                .into_any_element()
        } else if handler {
            // a Windows preview handler draws here (in its own window, kept over this box)
            let me = cx.entity().downgrade();
            let hp = real.unwrap_or_else(|| path.clone());
            div()
                .w_full()
                .map(|d| if fill { d.flex_1().min_h(px(232.)) } else { d.h(px(420.)) })
                .rounded(theme::RADIUS)
                .bg(p.hover)
                .child(
                    canvas(
                        move |bounds, window, cx| {
                            let _ = me.update(cx, |pv, _| pv.place_host(hp.clone(), bounds, window));
                        },
                        |_, _, _, _| {},
                    )
                    .size_full(),
                )
                .into_any_element()
        } else if let Some(view) = pdf_view {
            self.hide_host();
            // a PDF: the whole document as one scrolling sheet (the wheel scrolls, Ctrl+wheel zooms,
            // a double click resets), never the first page's frozen picture
            div()
                .w_full()
                .map(|d| if fill { d.flex_1().min_h(px(232.)) } else { d.h(px(420.)) })
                .rounded(theme::RADIUS)
                .overflow_hidden()
                .child(view)
                .into_any_element()
        } else {
            self.hide_host();
            // as many pixels as the pane shows (issue 805: a fixed 384 px picture was blown up in a wide pane or on a 150 % screen)
            let want = {
                let st = cx.global::<crate::settings::Settings>();
                let logical = if st.preview_position.is_right() { st.preview_width } else { st.preview_height.max(st.preview_width) };
                pane_picture_px(logical * window.scale_factor())
            };
            let thumb = self.thumb_or_hold(&dir, &e, want, cx);
            // Settings › "Windows' icons while pictures load" › "Preview pane": what has no picture shows Windows' own big icon for its
            // type (a folder's, a program's own), as Explorer's preview pane does, instead of ours
            let preview_win_icons = cx.global::<crate::settings::Settings>().effective_windows_preview_icons().applies(e.is_dir());
            let windows_icon = if thumb.is_none() && preview_win_icons {
                self.images.update(cx, |c, cx| c.windows_icon(&dir, &e, 256, cx))
            } else {
                None
            };
            let visual: AnyElement = match (thumb, windows_icon) {
                (Some(im), _) => img(im).w_full().map(|i| if fill { i.h_full() } else { i.h(px(220.)) }).object_fit(ObjectFit::Contain).into_any_element(),
                (None, Some(icon)) => img(icon).size(px(128.)).object_fit(ObjectFit::Contain).into_any_element(),
                (None, None) if preview_win_icons => div().size(px(96.)).flex_shrink_0().into_any_element(),
                (None, None) => Icon::new(icons::icon_for(cat)).size(px(96.)).flex_shrink_0().text_color(theme::kind_color(cat, p.dark)).into_any_element(),
            };
            div()
                .w_full()
                .map(|d| if fill { d.flex_1().min_h(px(232.)) } else { d.h(px(232.)) })
                .flex()
                .items_center()
                .justify_center()
                .rounded(theme::RADIUS)
                .bg(p.hover)
                .child(visual)
                .into_any_element()
        };
        // a text file whose text is shown: no big type icon above it, the text takes the room (issue 800)
        let text_only = !playable && (!icons::has_thumbnail(&e) || is_document_like(&e)) && self.text.as_ref().is_some_and(|(tp, _)| *tp == path);
        col = col
            .when(!text_only, |c| c.child(visual_box))
            .when(playable, |c| c.child(self.render_player_bar(&p, video, cx)))
            .child(
                h_flex()
                    .w_full()
                    .gap_2()
                    .items_center()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .text_sm()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(crate::rtl::display_text(&e.name)),
                    )
                    .child(
                        div()
                            .id("pv-info")
                            .flex_shrink_0()
                            .p_1()
                            .rounded(theme::RADIUS_SM)
                            .cursor_pointer()
                            .text_color(if self.show_info { p.accent } else { p.text_tertiary })
                            .hover(|s| s.bg(p.hover))
                            .tooltip(|w, cx| gpui_kit::component::tooltip::Tooltip::new(t!("Dosya bilgileri")).build(w, cx))
                            .child(Icon::new(L::Info).size(px(15.)))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.show_info = !this.show_info;
                                cx.notify();
                            })),
                    ),
            );

        if let Some((tp, text)) = &self.text {
            if *tp == path {
                let md = is_markdown(&e);
                col = col.child(
                    div()
                        .id("preview-text")
                        .w_full()
                        .map(|d| if details_on { d.max_h(px(if text_only { 640. } else { 360. })) } else { d.flex_1().min_h(px(200.)) })
                        .overflow_y_scroll()
                        // the wheel stays on its own axis (see the table strips): a table inside must not
                        // hijack the vertical wheel, and Shift+wheel sideways input must not slide this pane
                        .map(|mut d| {
                            d.style().restrict_scroll_to_axis = Some(true);
                            d
                        })
                        .p_2()
                        .rounded(theme::RADIUS_SM)
                        .bg(p.tile_bg)
                        .border_1()
                        .border_color(p.border)
                        .text_xs()
                        // (right-to-left lines and Markdown blocks are drawn by `rtl_markdown`: the toolkit lays them out left to right)
                        .when(is_table(&e), |d| d.p_0().child(table_preview("pv-table", text, &e.ext, &p, window)))
                        .when(!md && !is_table(&e) && !is_document_like(&e), |d| d.font_family("Cascadia Mono").text_color(p.text_secondary).child(crate::look::viewers::rtl_markdown::plain_text(text, window, cx)))
                        .when(md || is_document_like(&e), |d| d.child(gpui_kit::component::text::TextView::markdown("pv-md", text.clone()).markdown_extensions(crate::look::viewers::rtl_markdown::extensions()))),
                );
            }
        }
        if let Some((xp, x)) = &self.extra {
            if *xp == path {
                col = col.child(render_extra(&p, x));
            }
        }

        let mut props = v_flex().w_full().gap_1p5();
        for (k, v) in self.property_rows(&path, &e, cx) {
            props = props.child(prop_row(&p, k, v));
        }
        let hash_section: Option<AnyElement> = if e.is_dir() {
            // a folder's size on request (discussion 1127): the button until it is asked for
            let asked = self.folder_size.as_ref().is_some_and(|(fp, _)| *fp == path);
            (cx.global::<crate::settings::Settings>().preview_folder_size_on_request && !asked && !crate::archive_view::is_browsable_path(&path)).then(|| {
                let path2 = path.clone();
                div()
                    .id("folder-size-btn")
                    .px_3()
                    .py_1p5()
                    .rounded(theme::RADIUS_SM)
                    .bg(p.hover)
                    .hover(|s| s.bg(p.pressed))
                    .cursor_pointer()
                    .text_sm()
                    .child(t!("Boyutu hesapla"))
                    .on_click(cx.listener(move |this, _, _, cx| this.start_folder_size(path2.clone(), cx)))
                    .into_any_element()
            })
        } else if rf_win::sftp::is_sftp(&path) {
            // (no hashes for a file on an SFTP server: hashing reads the file, which is on the server, issue 1379)
            None
        } else {
            let path2 = path.clone();
            Some(
                div()
                    .id("hash-btn")
                    .px_3()
                    .py_1p5()
                    .rounded(theme::RADIUS_SM)
                    .bg(p.hover)
                    .hover(|s| s.bg(p.pressed))
                    .cursor_pointer()
                    .text_sm()
                    .child(t!("Hash hesapla (MD5, SHA…)"))
                    // (the hashes open in Properties, on their own page: in the pane they squeezed the preview)
                    .on_click(cx.listener(move |this, _, _, cx| crate::properties_view::open_hashes(path2.clone(), this.images.clone(), cx)))
                    .into_any_element(),
            )
        };
        // (the details open with the title row's "(?)" button; Settings' "File details in the preview" still turns them off entirely)
        if !details_on {
            return self.with_scrollbar(col.into_any_element());
        }
        self.with_scrollbar(col.child(div().w_full().h(px(1.)).bg(p.divider)).child(props).children(hash_section).into_any_element())
    }
}

impl Preview {
    /// The pane's column with the file list's scrollbar beside it (shown as the list's is: Settings › scrollbars).
    fn with_scrollbar(&self, body: AnyElement) -> AnyElement {
        div()
            .relative()
            .size_full()
            .child(body)
            .child(gpui_kit::component::scroll::Scrollbar::vertical(&self.scroll).id("preview-scrollbar").mode(crate::folder_view::scrollbar_mode()))
            .into_any_element()
    }
}

/// A size as the details say it: "2,4 MB (2.516.582 bayt)", the short form and the exact count of bytes. A size that is
/// below one unit is its count of bytes already, and it is said once: "14 bayt", not "14 bayt (14 bayt)".
pub(crate) fn size_and_bytes(n: u64) -> String {
    let short = format::size(n);
    if short.starts_with(&format!("{n} ")) { short } else { format!("{short} ({} {})", group(n), t!("bayt")) }
}

/// 1234567 → "1.234.567"
pub(crate) fn group(n: u64) -> String {
    let sep = if crate::i18n::is_tr() { '.' } else { ',' };
    let s = n.to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i) % 3 == 0 {
            out.push(sep);
        }
        out.push(c);
    }
    out
}

thread_local! {
    /// Extensions whose broken preview handler has already been reported to the Status Center this session (issue 2280).
    static REPORTED_BROKEN_HANDLERS: std::cell::RefCell<std::collections::HashSet<String>> = std::cell::RefCell::new(std::collections::HashSet::new());
}

/// Builds the Status Center `(title, body)` for a clearly broken preview-handler lookup,
/// recording the extension in `reported` so each broken file type is reported at most once
/// per session (issue 2280). Returns `None` for working/absent handlers or already-reported types.
fn broken_handler_notice(
    lookup: &rf_win::preview_host::HandlerLookup,
    reported: &mut std::collections::HashSet<String>,
) -> Option<(String, String)> {
    use rf_win::preview_host::HandlerLookup;
    let (ext, body_tmpl) = match lookup {
        HandlerLookup::EmptyKey { ext } => (
            ext,
            t!("Windows'ta {ext} dosyaları için bir önizleme işleyicisi kaydı var ama içi boş. Bu dosyaları önizleyen programı onarmak veya yeniden yüklemek genellikle sorunu çözer."),
        ),
        HandlerLookup::Unregistered { ext, .. } => (
            ext,
            t!("Windows'ta {ext} dosyaları için bir önizleme işleyicisi kaydı var ama yüklü olmayan bir işleyiciyi gösteriyor. Bu dosyaları önizleyen programı onarmak veya yeniden yüklemek genellikle sorunu çözer."),
        ),
        HandlerLookup::Found(_) | HandlerLookup::None => return None,
    };
    let lower = ext.trim_start_matches('.').to_ascii_lowercase();
    if lower.is_empty() || !reported.insert(lower.clone()) {
        return None;
    }
    let upper = lower.to_ascii_uppercase();
    let dotted = format!(".{lower}");
    let title = t!("{ext} önizlemesi kullanılamıyor").replace("{ext}", &upper);
    let body = body_tmpl.replace("{ext}", &dotted);
    Some((title, body))
}

// ------------------------------------------------------------------ tooltips over the hosted preview

static NEXT_TIP: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

thread_local! {
    /// The tooltips on the screen that keep clear of the hosted preview (UI thread).
    static CLEAR_TIPS: std::cell::RefCell<ClearTips> = std::cell::RefCell::new(ClearTips::default());
}

/// `tip` (a built tooltip) shown over the hosted preview too: while it is on the screen, the preview handler's window has a hole
/// where its box is (`rf_win::preview_host::set_holes`).
///
/// WHY: a tooltip is drawn inside our window, and a PDF, an Office document or a video is drawn by Windows' preview handler in a
/// window of its own that lies above ours: the toolbar's "Preview pane (Alt+P)" tooltip, which opens just above the pane, was half
/// covered by the PDF in it (issue 1164; issue 293 is the same for the file list's hover card).
pub fn clear_of_preview(tip: AnyView, cx: &mut App) -> AnyView {
    let id = NEXT_TIP.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    cx.new(|_| ClearTip { tip, id }).into()
}

struct ClearTip {
    tip: AnyView,
    id: u64,
}

impl Render for ClearTip {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let id = self.id;
        div().relative().child(self.tip.clone()).child(
            // over the tooltip's box only: gpui_kit's Tooltip leaves a margin of 0.75 rem (`m_3`) around it, where the preview stays
            canvas(|_, _, _| (), move |bounds, _, window, _| {
                let (win, at) = (window.window_handle().window_id().as_u64(), screen_rect(bounds, window));
                with_tips(|t| t.painted(id, win, at));
            })
            .absolute()
            .top(rems(0.75))
            .left(rems(0.75))
            .right(rems(0.75))
            .bottom(rems(0.75)),
        )
    }
}

impl Drop for ClearTip {
    fn drop(&mut self) {
        let id = self.id;
        with_tips(|t| t.gone(id));
    }
}

/// A frame of `window` begins (the preview pane is drawn in every frame of its window, before the tooltips): once the frame is
/// drawn, the holes of its tooltips that were not drawn in it close.
///
/// WHY: gpui keeps the view of the last tooltip after hiding it (until the next one is built), so the view's going away comes too
/// late to close the hole: a strip of the pane's own background stayed over the PDF where the tooltip had been (issue 1164).
fn tips_frame(window: &Window, cx: &mut App) {
    let win = window.window_handle().window_id().as_u64();
    let Some(frame) = CLEAR_TIPS.with(|t| t.borrow_mut().frame(win)) else { return };
    cx.defer(move |_| with_tips(|t| t.sweep(win, frame)));
}

/// `bounds` (window coordinates) in screen pixels, the way [`Preview::place_host`] places the host.
fn screen_rect(bounds: Bounds<Pixels>, window: &Window) -> windows::Win32::Foundation::RECT {
    let scale = window.scale_factor();
    let origin = window.bounds().origin;
    let x = |v: Pixels| ((f32::from(origin.x) + f32::from(v)) * scale).round() as i32;
    let y = |v: Pixels| ((f32::from(origin.y) + f32::from(v)) * scale).round() as i32;
    windows::Win32::Foundation::RECT { left: x(bounds.origin.x), top: y(bounds.origin.y), right: x(bounds.right()), bottom: y(bounds.bottom()) }
}

/// Changes the tooltips with `f`; the preview thread gets the holes when they changed.
fn with_tips(f: impl FnOnce(&mut ClearTips)) {
    let Some(holes) = CLEAR_TIPS.with(|t| {
        let mut t = t.borrow_mut();
        f(&mut t);
        t.changed()
    }) else {
        return;
    };
    // (no preview was ever hosted: the preview thread is not started for a tooltip)
    if rf_win::preview_host::host_exists() {
        rf_win::sta::run_preview(move |_| rf_win::preview_host::set_holes(holes));
    }
}

/// The tooltips that keep clear of the hosted preview, and the frames of the windows they are in.
#[derive(Default)]
struct ClearTips {
    /// (tooltip, window, the window's frame it was last drawn in, its box in screen pixels)
    tips: Vec<(u64, u64, u64, windows::Win32::Foundation::RECT)>,
    /// The frame each window with a preview pane is drawing.
    frames: Vec<(u64, u64)>,
    /// The holes the preview thread was given last.
    sent: Vec<windows::Win32::Foundation::RECT>,
}

impl ClearTips {
    fn painted(&mut self, id: u64, win: u64, at: windows::Win32::Foundation::RECT) {
        let frame = self.frames.iter().find(|(w, _)| *w == win).map_or(0, |(_, f)| *f);
        self.tips.retain(|t| t.0 != id);
        self.tips.push((id, win, frame, at));
    }

    fn gone(&mut self, id: u64) {
        self.tips.retain(|t| t.0 != id);
    }

    /// The next frame of `win`; `None` while it has no tooltip to look after (nothing to do after the frame).
    fn frame(&mut self, win: u64) -> Option<u64> {
        let i = match self.frames.iter().position(|(w, _)| *w == win) {
            Some(i) => i,
            None => {
                self.frames.push((win, 0));
                self.frames.len() - 1
            }
        };
        self.frames[i].1 += 1;
        self.tips.iter().any(|t| t.1 == win).then_some(self.frames[i].1)
    }

    /// Frame `frame` of `win` is drawn: its tooltips not drawn in it are gone.
    fn sweep(&mut self, win: u64, frame: u64) {
        self.tips.retain(|t| t.1 != win || t.2 == frame);
    }

    /// The holes, when they are not the ones last given to the preview thread.
    fn changed(&mut self) -> Option<Vec<windows::Win32::Foundation::RECT>> {
        let holes: Vec<_> = self.tips.iter().map(|t| t.3).collect();
        (holes != self.sent).then(|| {
            self.sent = holes.clone();
            holes
        })
    }
}

#[cfg(test)]
mod clear_tip_tests {
    use super::ClearTips;
    use windows::Win32::Foundation::RECT;

    /// A tooltip's hole lasts while the tooltip is drawn in its window's frames, and closes after the first frame without it; a
    /// frame of another window leaves it alone.
    #[test]
    fn a_hole_closes_after_the_first_frame_without_its_tooltip() {
        let r = RECT { left: 10, top: 20, right: 110, bottom: 50 };
        let mut t = ClearTips::default();
        assert_eq!(t.frame(1), None, "no tooltip: nothing to look after");
        t.painted(7, 1, r);
        assert_eq!(t.changed(), Some(vec![r]));
        // a frame that draws it again: it stays, and the preview thread is not asked again
        let f = t.frame(1).unwrap();
        t.painted(7, 1, r);
        t.sweep(1, f);
        assert_eq!(t.changed(), None);
        // another window's frame
        let g = t.frame(2);
        assert_eq!(g, None);
        // a frame of its window without it
        let f = t.frame(1).unwrap();
        t.sweep(1, f);
        assert_eq!(t.changed(), Some(vec![]));
        // a tooltip whose view goes away is gone at once
        t.painted(8, 1, r);
        t.gone(8);
        assert_eq!(t.changed(), None);
    }
}

#[cfg(test)]
mod tests {
    /// A size under one unit is said once (the hover card showed "14 bytes (14 bytes)").
    #[test]
    fn a_small_size_is_not_said_twice() {
        let small = super::size_and_bytes(14);
        assert!(!small.contains('('), "{small}");
        let big = super::size_and_bytes(2_516_582);
        assert!(big.contains('(') && big.contains(&super::group(2_516_582)), "{big}");
    }

    use super::{item_property_rows, left_at};
    use rf_core::{Entry, EntryKind};
    use std::path::Path;

    #[test]
    fn a_file_stopped_part_way_goes_on_from_there_and_one_at_either_end_starts_over() {
        assert_eq!(left_at(95.5, 240.0), Some(95.5));
        assert_eq!(left_at(1.0, 240.0), None, "it had hardly begun");
        assert_eq!(left_at(239.0, 240.0), None, "it was at its end");
        assert_eq!(left_at(240.0, 240.0), None);
        assert_eq!(left_at(30.0, 0.0), None, "a length that is not known yet");
    }

    #[test]
    fn folder_properties_include_size_only_when_already_known() {
        let entry = Entry::new("folder", EntryKind::Dir, 0, 0, 0, 0);
        let path = Path::new(r"C:\parent\folder");
        let rows = item_property_rows(path, &entry, None, &[]);
        assert_eq!(rows.len(), 4);

        let rows = item_property_rows(path, &entry, Some("measured size".into()), &[]);
        assert_eq!(rows.len(), 5);
        assert!(rows.iter().any(|(_, value)| value == "measured size"));
    }

    #[test]
    fn file_properties_include_size_and_media_facts() {
        let entry = Entry::new("photo.jpg", EntryKind::File, 1024, 0, 0, 0);
        let media = [("Dimensions", "1920 x 1080".to_string())];
        let rows = item_property_rows(Path::new(r"C:\parent\photo.jpg"), &entry, None, &media);
        assert_eq!(rows.len(), 6);
        assert!(rows.iter().any(|(_, value)| value == "1920 x 1080"));
    }

    #[test]
    fn machine_graph_metadata_stays_out_of_the_preview_pane() {
        let entry = Entry::new("picture.png", EntryKind::File, 1024, 0, 0, 0);
        let long_graph = format!("{{\"node\":\"{}\"}}", "x".repeat(220));
        let media = [
            ("Title", "Workflow: {\"1\":{}}".to_string()),
            ("Comment", "Prompt: {\"2\":{}}".to_string()),
            ("Title", long_graph),
            ("Title", "A quiet evening".to_string()),
        ];
        let rows = item_property_rows(Path::new(r"C:\parent\picture.png"), &entry, None, &media);
        assert!(rows.iter().any(|(_, value)| value == "A quiet evening"));
        assert!(!rows.iter().any(|(_, value)| value.starts_with("Workflow:")));
        assert!(!rows.iter().any(|(_, value)| value.starts_with("Prompt:")));
        assert!(!rows.iter().any(|(_, value)| value.chars().count() > 200));
    }

    #[test]
    fn broken_handler_notice_reports_each_broken_extension_once() {
        use rf_win::preview_host::HandlerLookup;
        use std::collections::HashSet;

        let mut reported = HashSet::new();
        assert_eq!(super::broken_handler_notice(&HandlerLookup::None, &mut reported), None);
        assert!(reported.is_empty());

        let empty_pdf = HandlerLookup::EmptyKey { ext: "pdf".into() };
        let first = super::broken_handler_notice(&empty_pdf, &mut reported);
        assert!(first.is_some());
        let (title, body) = first.unwrap();
        assert!(title.contains("PDF"), "{title}");
        assert!(body.contains(".pdf"), "{body}");

        // Selecting another file of the same extension (even in a different case or reason) posts nothing
        assert_eq!(super::broken_handler_notice(&HandlerLookup::EmptyKey { ext: "PDF".into() }, &mut reported), None);
        assert_eq!(
            super::broken_handler_notice(
                &HandlerLookup::Unregistered { ext: "pdf".into(), clsid: "{00000000-0000-0000-0000-000000000000}".into() },
                &mut reported,
            ),
            None
        );

        // A different broken extension still posts once
        let unreg_docx = HandlerLookup::Unregistered { ext: "docx".into(), clsid: "{00000000-0000-0000-0000-000000000000}".into() };
        let second = super::broken_handler_notice(&unreg_docx, &mut reported);
        assert!(second.is_some());
        let (title, body) = second.unwrap();
        assert!(title.contains("DOCX"), "{title}");
        assert!(body.contains(".docx"), "{body}");
        assert_eq!(super::broken_handler_notice(&unreg_docx, &mut reported), None);
    }

    #[test]
    fn ts_preview_distinguishes_typescript_from_mpeg_stream() {
        let code = Entry::new("app.ts", EntryKind::File, 64, 0, 0, 0);
        let code_path = Path::new(r"C:\src\app.ts");
        assert_eq!(super::category_for_ts(code_path, &code, None), super::Category::Code);
        assert!(!super::is_playable_entry(code_path, &code, None));
        let ts_code = (code_path.to_path_buf(), false);
        assert_eq!(super::category_for_ts(code_path, &code, Some(&ts_code)), super::Category::Code);
        assert!(!super::is_playable_entry(code_path, &code, Some(&ts_code)));

        let stream = Entry::new("clip.ts", EntryKind::File, 188 * 3, 0, 0, 0);
        let stream_path = Path::new(r"C:\video\clip.ts");
        let ts_vid = (stream_path.to_path_buf(), true);
        assert_eq!(super::category_for_ts(stream_path, &stream, Some(&ts_vid)), super::Category::Video);
        assert!(super::is_playable_entry(stream_path, &stream, Some(&ts_vid)));
    }
}
