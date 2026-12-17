    use std::path::{Path, PathBuf};
    use crate::fileops::Transfer;

    const DRAG_LIMIT: std::time::Duration = std::time::Duration::from_secs(120);
    const AFTER_DRAG: std::time::Duration = std::time::Duration::from_millis(1500);

    static COPY_ONLY: std::sync::Mutex<Vec<(PathBuf, std::time::Instant)>> = std::sync::Mutex::new(Vec::new());

    /// Marks `items` as the subject of a copy-only drag for `for_how_long` (replacing an earlier mark of the same path).
    pub fn mark_copy_only(items: &[PathBuf], for_how_long: std::time::Duration) {
        let now = std::time::Instant::now();
        let Ok(mut marks) = COPY_ONLY.lock() else { return };
        marks.retain(|(_, until)| *until > now);
        for p in items {
            marks.retain(|(m, _)| m != p);
            marks.push((p.clone(), now + for_how_long));
        }
    }

    /// Whether every one of `sources` belongs to a copy-only drag that is going on or has just ended at `now`.
    fn copy_only_at(sources: &[PathBuf], now: std::time::Instant) -> bool {
        let Ok(marks) = COPY_ONLY.lock() else { return false };
        !sources.is_empty() && sources.iter().all(|s| marks.iter().any(|(m, until)| *until > now && m == s))
    }

    /// What a drag without Ctrl or Shift does (Settings › Files and folders; issue 466: "Choose if a mouse file drag does a move or a copy").
    /// 0: default (a move on the same drive, else a copy), 1: always a move, 2: always a copy. Ctrl and Shift still decide.
    static PLAIN_DRAG: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);

    /// Sets [`PLAIN_DRAG`] (from the settings).
    pub fn set_plain_drag(kind: u8) {
        PLAIN_DRAG.store(kind.min(2), std::sync::atomic::Ordering::Relaxed);
    }

    pub fn default_transfer(sources: &[PathBuf], dest_dir: &Path, ctrl: bool, shift: bool) -> Transfer {
        transfer_with(sources, dest_dir, ctrl, shift, PLAIN_DRAG.load(std::sync::atomic::Ordering::Relaxed))
    }

    /// [`default_transfer`] with the plain-drag setting given (`plain`, see [`PLAIN_DRAG`]).
    fn transfer_with(sources: &[PathBuf], dest_dir: &Path, ctrl: bool, shift: bool, plain: u8) -> Transfer {
        if copy_only_at(sources, std::time::Instant::now()) {
            return Transfer::Copy;
        }
        if ctrl && !shift {
            return Transfer::Copy;
        }
        if shift && !ctrl {
            return Transfer::Move;
        }
        match plain {
            1 => return Transfer::Move,
            2 => return Transfer::Copy,
            _ => {}
        }
        use std::os::unix::fs::MetadataExt;
        let same_dev = sources.first().and_then(|s| std::fs::metadata(s).ok()).zip(std::fs::metadata(dest_dir).ok())
            .is_some_and(|(a, b)| a.dev() == b.dev());
        if same_dev { Transfer::Move } else { Transfer::Copy }
    }

    #[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
    pub struct DropEffect(pub u32);
    pub fn drag_asked() {
        *ASKED.lock().unwrap_or_else(|p| p.into_inner()) = Some(std::time::Instant::now());
    }
    /// A drag of ours is running now (a drop on our own window then comes from us), as on Windows (`rf_win::dnd`).
    pub fn our_drag_running() -> bool {
        DRAGGING.load(std::sync::atomic::Ordering::SeqCst)
    }
    pub fn drag_out(_owner: isize, _ui_thread: u32, paths: &[PathBuf]) -> anyhow::Result<DropEffect> {
        xdnd::drag(paths, xdnd::Offer::CopyMove)
    }
    pub fn drag_out_copy_only(_owner: isize, _ui_thread: u32, paths: &[PathBuf]) -> anyhow::Result<DropEffect> {
        mark_copy_only(paths, DRAG_LIMIT);
        let r = xdnd::drag(paths, xdnd::Offer::CopyOnly);
        mark_copy_only(paths, AFTER_DRAG);
        r
    }
    pub fn drag_out_deferred(
        _owner: isize,
        _ui_thread: u32,
        ready: std::thread::JoinHandle<anyhow::Result<Vec<PathBuf>>>,
    ) -> anyhow::Result<DropEffect> {
        // The files are extracted on their own thread while the button is held. Joining here can cost the drag when the
        // extraction outlives the hold (the button-up check in `xdnd::drag` then ends it before it starts, and the log
        // says so): the plain-Windows OLE loop defers the read instead. A deferred XDND source is future work; archives
        // small enough for this path usually extract in a blink.
        let paths = ready.join().map_err(|_| anyhow::anyhow!("drag: the extraction thread panicked"))??;
        mark_copy_only(&paths, DRAG_LIMIT);
        let r = xdnd::drag(&paths, xdnd::Offer::CopyOnly);
        mark_copy_only(&paths, AFTER_DRAG);
        r
    }
    pub fn hide_drag_images() -> usize { 0 }
    pub fn is_invalid_drop(sources: &[PathBuf], dest: &Path) -> bool {
        is_invalid_drop_as(sources, dest, Transfer::Move)
    }
    pub fn is_invalid_drop_as(sources: &[PathBuf], dest: &Path, kind: Transfer) -> bool {
        if sources.is_empty() {
            return true;
        }
        sources.iter().any(|s| dest == s || dest.starts_with(s))
            || (kind == Transfer::Move && sources.iter().all(|s| s.parent() == Some(dest)))
    }
    pub fn sweep_drag_images() {}

    static ASKED: std::sync::Mutex<Option<std::time::Instant>> = std::sync::Mutex::new(None);
    static DRAGGING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

    /// Dragging files out of the window to other programs over XDND, the X11 share-the-selection
    /// protocol every toolkit on the desktop speaks.
    ///
    /// WHY this shape. Windows runs the drop on a modal OLE loop on a thread of its own
    /// (`sta::run_drag`), and the same fits X11: the drag's thread opens its own connection to
    /// the server, so the interface's event loop is never blocked, and the grab + the message
    /// traffic of the drag are entirely private to this thread. The drag itself:
    ///
    /// 1. a tiny never-mapped window of ours takes the XdndSelection ownership and grabs the pointer
    /// 2. pointer motion finds the window under the cursor (down the tree from the root child the
    ///    pointer query names, then up again to the nearest ancestor that is XdndAware, with the
    ///    XdndProxy indirection honoured) and talks Enter/Position/Leave to it as it changes
    /// 3. the target answers Status (accept + action); modifiers pick the action we propose:
    ///    Shift = move, otherwise copy (never destructive without a key held)
    /// 4. ButtonRelease over an accepting target sends Drop; the target then reads the selection,
    ///    which we serve as text/uri-list, and answers Finished — the drag is over
    mod xdnd {
        use std::path::PathBuf;
        use std::time::{Duration, Instant};
        use x11rb::connection::Connection;
        use x11rb::protocol::xproto::*;
        use x11rb::protocol::Event;
        use x11rb::rust_connection::RustConnection;
        use x11rb::wrapper::ConnectionExt as _;
        use x11rb::COPY_DEPTH_FROM_PARENT;

        /// What the drag offers the targets to pick from.
        #[derive(Clone, Copy, PartialEq, Eq)]
        pub enum Offer {
            CopyMove,
            CopyOnly,
        }

        pub struct Atoms {
            pub xdnd_selection: Atom,
            pub xdnd_aware: Atom,
            pub xdnd_enter: Atom,
            pub xdnd_position: Atom,
            pub xdnd_status: Atom,
            pub xdnd_leave: Atom,
            pub xdnd_drop: Atom,
            pub xdnd_finished: Atom,
            pub xdnd_action_copy: Atom,
            pub xdnd_action_move: Atom,
            pub xdnd_proxy: Atom,
            pub xdnd_type_list: Atom,
            pub uri_list: Atom,
            pub targets: Atom,
        }

        pub fn intern(conn: &impl Connection) -> anyhow::Result<Atoms> {
            let getter = |name: &str| conn.intern_atom(false, name.as_bytes()).map_err(anyhow::Error::from).and_then(|c| c.reply().map_err(anyhow::Error::from)).map(|r| r.atom);
            Ok(Atoms {
                xdnd_selection: getter("XdndSelection")?,
                xdnd_aware: getter("XdndAware")?,
                xdnd_enter: getter("XdndEnter")?,
                xdnd_position: getter("XdndPosition")?,
                xdnd_status: getter("XdndStatus")?,
                xdnd_leave: getter("XdndLeave")?,
                xdnd_drop: getter("XdndDrop")?,
                xdnd_finished: getter("XdndFinished")?,
                xdnd_action_copy: getter("XdndActionCopy")?,
                xdnd_action_move: getter("XdndActionMove")?,
                xdnd_proxy: getter("XdndProxy")?,
                xdnd_type_list: getter("XdndTypeList")?,
                uri_list: getter("text/uri-list")?,
                targets: getter("TARGETS")?,
            })
        }

        /// The XDND version we speak (the highest in the spec today); a target answering an older
        /// one is talked to in it.
        const XDND_VERSION: u32 = 5;

        /// `text/uri-list` lines: one absolute `file://` URI per path, CRLF-ended, per RFC 2483 as
        /// the spec asks. Non-ASCII bytes are percent-encoded.
        fn uri_list(paths: &[PathBuf]) -> Vec<u8> {
            let mut out = Vec::new();
            for p in paths {
                out.extend_from_slice(b"file://");
                for &b in p.as_os_str().as_encoded_bytes() {
                    match b {
                        b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'/' | b'-' | b'_' | b'.' | b'~' => out.push(b),
                        _ => out.extend_from_slice(format!("%{b:02X}").as_bytes()),
                    }
                }
                out.extend_from_slice(b"\r\n");
            }
            out
        }

        fn send_message(conn: &impl Connection, target: Window, type_: Atom, data: [u32; 5]) {
            let message = ClientMessageEvent {
                response_type: CLIENT_MESSAGE_EVENT,
                format: 32,
                sequence: 0,
                window: target,
                type_,
                data: ClientMessageData::from(data),
            };
            let _ = conn.send_event(false, target, EventMask::NO_EVENT, message);
        }

        /// The XdndAware version of `win`, if it is a drop target at all. The property type is
        /// read as ANY, not ATOM: gpui-pre-linux stores it under the interned name "XA_ATOM"
        /// (atom 973 on this session) instead of the protocol's XA_ATOM, so a strict type
        /// filter would see our own windows — and any app doing the same — as unaware.
        fn aware_version(conn: &impl Connection, win: Window, atoms: &Atoms) -> Option<u32> {
            let reply = conn.get_property(false, win, atoms.xdnd_aware, AtomEnum::ANY, 0, 1).ok()?.reply().ok()?;
            let v = reply.value32()?.next()?;
            Some(v.min(XDND_VERSION))
        }

        /// Walks from `win` up its ancestry, then follows XdndProxy once, to the window the XDND
        /// conversation belongs with; `aware` is the version of the first XdndAware window found.
        fn proxy_for(conn: &impl Connection, win: Window, atoms: &Atoms) -> Window {
            if let Ok(Ok(reply)) = conn.get_property(false, win, atoms.xdnd_proxy, AtomEnum::ANY, 0, 1).map(|c| c.reply()) {
                if let Some(proxy) = reply.value32().and_then(|mut v| v.next()) {
                    if proxy != x11rb::NONE as u32 && proxy != win {
                        return proxy;
                    }
                }
            }
            win
        }

        /// The drop target at root position `(x, y)`: down the window tree under the point, then up
        /// again to the nearest XdndAware ancestor (the spec's "the window under the cursor or the
        /// nearest ancestor that is aware"), skipping our own floating drag window.
        pub(super) fn target_at(conn: &impl Connection, root: Window, x: i16, y: i16, atoms: &Atoms, ours: Window) -> Option<(Window, u32)> {
            log::debug!("target_at start at ({}, {}) ours=0x{:x}", x, y, ours);
            let mut chain = vec![root];
            let mut cur = root;
            loop {
                let tr = match conn.translate_coordinates(root, cur, x, y) {
                    Ok(cookie) => match cookie.reply() {
                        Ok(r) => r,
                        Err(e) => {
                            log::debug!("target_at: translate_coordinates reply error: {:?}", e);
                            return None;
                        }
                    },
                    Err(e) => {
                        log::debug!("target_at: translate_coordinates request error: {:?}", e);
                        return None;
                    }
                };
                let child = tr.child;
                log::debug!("  cur=0x{:x} child=0x{:x}", cur, child);
                if child == x11rb::NONE || child == ours {
                    let tree = match conn.query_tree(cur).ok().and_then(|r| r.reply().ok()) {
                        Some(t) => t,
                        None => break,
                    };
                    let mut found = None;
                    for &c in tree.children.iter().rev() {
                        if c == ours {
                            continue;
                        }
                        if let Ok(Ok(attrs)) = conn.get_window_attributes(c).map(|r| r.reply()) {
                            if attrs.map_state != MapState::VIEWABLE {
                                continue;
                            }
                        }
                        let ctr = match conn.translate_coordinates(root, c, x, y).ok().and_then(|r| r.reply().ok()) {
                            Some(t) => t,
                            None => continue,
                        };
                        let g = match conn.get_geometry(c).ok().and_then(|r| r.reply().ok()) {
                            Some(g) => g,
                            None => continue,
                        };
                        if ctr.dst_x >= 0 && ctr.dst_y >= 0 && ctr.dst_x < g.width as i16 && ctr.dst_y < g.height as i16 {
                            found = Some(c);
                            break;
                        }
                    }
                    match found {
                        Some(c) => {
                            chain.push(c);
                            cur = c;
                        }
                        None => break,
                    }
                } else {
                    chain.push(child);
                    cur = child;
                }
                if chain.len() > 40 {
                    break;
                }
            }
            log::debug!("  chain complete: {:?}", chain);
            for &win in chain.iter().skip(1).rev() {
                if win == ours {
                    continue;
                }
                if let Some(version) = aware_version(conn, win, atoms) {
                    return Some((proxy_for(conn, win, atoms), version));
                }
            }
            log::debug!("  chain has no aware windows");
            None
        }

        /// The modifier keys as the core protocol reports them in button/motion event state bits.
        fn modifiers(state: KeyButMask) -> (bool, bool) {
            (state.contains(KeyButMask::SHIFT), state.contains(KeyButMask::CONTROL))
        }

        fn draw_badge(conn: &RustConnection, win: Window, gc: Gcontext, label: &str, is_dir: bool, has_font: bool) {
            if is_dir {
                let _ = conn.poly_rectangle(win, gc, &[
                    Rectangle { x: 8, y: 8, width: 14, height: 12 },
                    Rectangle { x: 8, y: 6, width: 6, height: 3 },
                ]);
            } else {
                let _ = conn.poly_rectangle(win, gc, &[
                    Rectangle { x: 9, y: 5, width: 12, height: 16 },
                ]);
                let _ = conn.poly_line(CoordMode::ORIGIN, win, gc, &[
                    Point { x: 16, y: 5 },
                    Point { x: 16, y: 10 },
                    Point { x: 21, y: 10 },
                ]);
            }
            if has_font {
                let bytes = label.as_bytes();
                let slice = if bytes.len() > 28 { &bytes[..28] } else { bytes };
                let _ = conn.image_text8(win, gc, 26, 18, slice);
            }
        }

        /// Runs one modal drag of `paths` on the calling thread, which must have nothing to do with
        /// the interface's connection. Returns the effect the last accepting target chose.
        pub fn drag(paths: &[PathBuf], offer: Offer) -> anyhow::Result<super::DropEffect> {
            if paths.is_empty() {
                return Ok(super::DropEffect(0));
            }
            let (conn, screen_num) = RustConnection::connect(None)?;
            let screen = &conn.setup().roots[screen_num];
            let root = screen.root;
            let atoms = intern(&conn)?;
            let uris = uri_list(paths);

            let is_dir = paths.first().is_some_and(|p| p.is_dir());
            let label = if paths.len() == 1 {
                paths[0].file_name().and_then(|n| n.to_str()).unwrap_or("file").to_string()
            } else {
                format!("{} items", paths.len())
            };

            let width = ((label.len() * 8 + 38) as u16).clamp(120, 280);
            let height = 28u16;

            let qp = conn.query_pointer(root)?.reply()?;
            let screen_w = screen.width_in_pixels;
            let screen_h = screen.height_in_pixels;
            let init_x = (qp.root_x as i32 + 16).clamp(0, (screen_w as i32) - (width as i32));
            let init_y = (qp.root_y as i32 + 16).clamp(0, (screen_h as i32) - (height as i32));

            // Floating drag feedback badge that follows the pointer during the drag.
            let win = conn.generate_id()?;
            conn.create_window(
                COPY_DEPTH_FROM_PARENT,
                win,
                root,
                init_x as i16,
                init_y as i16,
                width,
                height,
                1,
                WindowClass::INPUT_OUTPUT,
                screen.root_visual,
                &CreateWindowAux::new()
                    .background_pixel(0x0024283b)
                    .border_pixel(0x00414868)
                    .event_mask(EventMask::PROPERTY_CHANGE | EventMask::EXPOSURE)
                    .override_redirect(1),
            )?;
            conn.change_property32(PropMode::REPLACE, win, atoms.xdnd_aware, AtomEnum::ATOM, &[XDND_VERSION])?;
            conn.change_property32(PropMode::REPLACE, win, atoms.xdnd_type_list, AtomEnum::ATOM, &[atoms.uri_list])?;
            conn.map_window(win)?;

            let font = conn.generate_id()?;
            let has_font = conn.open_font(font, b"fixed").is_ok();
            let gc = conn.generate_id()?;
            let mut gc_aux = CreateGCAux::new()
                .foreground(0x00c0caf5)
                .background(0x0024283b);
            if has_font {
                gc_aux = gc_aux.font(font);
            }
            let _ = conn.create_gc(gc, win, &gc_aux);

            draw_badge(&conn, win, gc, &label, is_dir, has_font);
            conn.flush()?;

            let effect = drag_loop(&conn, root, win, &atoms, uris, offer, paths.len(), gc, &label, is_dir, has_font, screen_w, screen_h, width, height);
            if has_font {
                let _ = conn.close_font(font);
            }
            let _ = conn.free_gc(gc);
            let _ = conn.destroy_window(win);
            let _ = conn.flush();
            effect
        }

        #[allow(clippy::too_many_lines)]
        fn drag_loop(
            conn: &RustConnection,
            root: Window,
            win: Window,
            atoms: &Atoms,
            uris: Vec<u8>,
            offer: Offer,
            npaths: usize,
            gc: Gcontext,
            label: &str,
            is_dir: bool,
            has_font: bool,
            screen_w: u16,
            screen_h: u16,
            width: u16,
            height: u16,
        ) -> anyhow::Result<super::DropEffect> {
            // a drag nobody holds is no drag: the button can be up again before we even start
            // (very short drags; the same check Windows does in `drag_data`)
            let qp = conn.query_pointer(root)?.reply()?;
            if !qp.mask.contains(KeyButMask::BUTTON1) && !qp.mask.contains(KeyButMask::BUTTON3) {
                log::warn!("drag: not begun, the button was up again before it started ({npaths} paths)");
                return Ok(super::DropEffect(0));
            }

            // Get the current server timestamp via PropertyNotify on our own window (ICCCM recommended)
            let mut server_time = 0u32;
            let _ = conn.change_property32(PropMode::APPEND, win, atoms.xdnd_selection, AtomEnum::ATOM, &[]);
            let _ = conn.flush();
            while let Ok(Some(ev)) = conn.poll_for_event() {
                if let Event::PropertyNotify(pn) = ev {
                    server_time = pn.time;
                    break;
                }
            }

            conn.set_selection_owner(win, atoms.xdnd_selection, server_time)?;
            let owner = conn.get_selection_owner(atoms.xdnd_selection)?.reply()?.owner;
            if owner != win {
                conn.flush()?;
                anyhow::bail!("drag: could not take the XdndSelection ownership");
            }
            // WHY no pointer grab: the button press that started this drag was delivered to the interface's
            // own connection, and the server gives that client an implicit active grab for as long as the
            // button is held — a second client grabbing then is ALWAYS_GRABBED (this was tried first and
            // the grab never came). The drag does not need it: the pointer's place and buttons are polled
            // with XQueryPointer, which a grab does not hinder, and the drop's messages go client to client.
            super::DRAGGING.store(true, std::sync::atomic::Ordering::SeqCst);
            conn.flush()?;

            let r = loop_events(conn, root, win, atoms, uris, offer, server_time, gc, label, is_dir, has_font, screen_w, screen_h, width, height);

            super::DRAGGING.store(false, std::sync::atomic::Ordering::SeqCst);
            conn.set_selection_owner(x11rb::NONE, atoms.xdnd_selection, Time::CURRENT_TIME)?;
            conn.flush()?;
            r
        }

        /// The heart of the drag: poll the pointer, talk XDND to whatever is under it, serve the
        /// URI list when the drop's target asks for the selection. Ends when the drop is finished,
        /// the drag is cancelled, or patience runs out.
        #[allow(clippy::too_many_lines)]
        fn loop_events(
            conn: &RustConnection,
            root: Window,
            win: Window,
            atoms: &Atoms,
            uris: Vec<u8>,
            offer: Offer,
            server_time: u32,
            gc: Gcontext,
            label: &str,
            is_dir: bool,
            has_font: bool,
            screen_w: u16,
            screen_h: u16,
            width: u16,
            height: u16,
        ) -> anyhow::Result<super::DropEffect> {
            let mut target: Option<(Window, u32)> = None;   // the window we sent Enter to
            let mut accepted = false;                        // its last Status
            let mut effect = super::DropEffect(0);
            let mut dropped: Option<Instant> = None;         // when Drop was sent
            let began = Instant::now();

            loop {
                // patience: a drop's Finished should come in seconds; a drag abandoned mid-air
                // (target crashed) must not hold the selection forever
                let over = match dropped {
                    Some(t) => t.elapsed() > Duration::from_secs(8),
                    None => began.elapsed() > Duration::from_secs(120),
                };
                if over {
                    log::warn!("drag: timed out {}", if dropped.is_some() { "waiting for the target's Finished" } else { "in the air" });
                    break;
                }

                // incoming messages first: status answers, the finished, the data requests
                let mut served = false;
                while let Some(ev) = conn.poll_for_event()? {
                    served = true;
                    match ev {
                        Event::Expose(_) => {
                            draw_badge(conn, win, gc, label, is_dir, has_font);
                        }
                        Event::ClientMessage(c) => {
                            log::debug!("drag: ClientMessage type_={} from window=0x{:x}", c.type_, c.window);
                            if c.type_ == atoms.xdnd_status {
                                let d = c.data.as_data32();
                                log::debug!("drag: received XdndStatus from 0x{:x}: flags={:x}, action={:x}", c.window, d[1], d[4]);
                                let now_accepted = d[1] & 1 != 0;
                                if now_accepted != accepted {
                                    accepted = now_accepted;
                                    let border_color = if accepted { 0x0038bdf8 } else { 0x00414868 };
                                    let _ = conn.change_window_attributes(win, &ChangeWindowAttributesAux::new().border_pixel(border_color));
                                }
                                effect = match d[4] {
                                    a if a == atoms.xdnd_action_move => super::DropEffect(2),
                                    a if a == atoms.xdnd_action_copy => super::DropEffect(1),
                                    _ => super::DropEffect(0),
                                };
                            } else if c.type_ == atoms.xdnd_finished {
                                log::debug!("drag: received XdndFinished from 0x{:x}", c.window);
                                return Ok(effect);
                            }
                        }
                        Event::SelectionRequest(req) => {
                            log::debug!("drag: received SelectionRequest: selection={} target={} property={}", req.selection, req.target, req.property);
                            serve_selection(conn, atoms, &uris, req);
                        }
                        _ => {}
                    }
                }
                if served {
                    conn.flush()?;
                }
                if dropped.is_some() {
                    // the drop is away: all that is left is the data requests and the finished
                    std::thread::sleep(Duration::from_millis(8));
                    continue;
                }

                // where is the pointer, and is the button still held?
                let qp = conn.query_pointer(root)?.reply()?;
                let down = qp.mask.contains(KeyButMask::BUTTON1) || qp.mask.contains(KeyButMask::BUTTON3);
                let (x, y) = (qp.root_x, qp.root_y);

                let win_x = (x as i32 + 16).clamp(0, (screen_w as i32) - (width as i32));
                let win_y = (y as i32 + 16).clamp(0, (screen_h as i32) - (height as i32));
                let _ = conn.configure_window(win, &ConfigureWindowAux::new().x(win_x).y(win_y));

                if key_down(conn, 0xff1b) {
                    let _ = conn.unmap_window(win);
                    let _ = conn.flush();
                    // Escape: leave whatever we entered and end it
                    if let Some((t, _)) = target.take() {
                        send_message(conn, t, atoms.xdnd_leave, [win, 0, 0, 0, 0]);
                        conn.flush()?;
                    }
                    break;
                }

                // keep the target under the pointer current
                let now = target_at(conn, root, x, y, atoms, win);
                if now != target {
                    log::debug!("drag: target changed from {:?} to {:?}", target, now);
                    if let Some((old, _)) = target {
                        send_message(conn, old, atoms.xdnd_leave, [win, 0, 0, 0, 0]);
                    }
                    accepted = false;
                    if let Some((new, version)) = now {
                        // (the enter's three slots are the DATA TYPES on offer, not actions — the action
                        // is proposed in each position message instead, per the XDND spec; the version
                        // is packed in the top byte of data[1], not the low one, so GTK and Qt see it)
                        let ver = if version <= 5 { version } else { 5 };
                        send_message(conn, new, atoms.xdnd_enter, [win, (ver << 24), atoms.uri_list, 0, 0]);
                    }
                    target = now;
                }
                if let Some((t, version)) = target {
                    let state = qp.mask;
                    let shift = state.contains(KeyButMask::SHIFT);
                    let ctrl = state.contains(KeyButMask::CONTROL);
                    let want = if version >= 2 {
                        if offer == Offer::CopyOnly || (ctrl && !shift) {
                            atoms.xdnd_action_copy
                        } else if shift && !ctrl && offer == Offer::CopyMove {
                            atoms.xdnd_action_move
                        } else {
                            atoms.xdnd_action_copy
                        }
                    } else {
                        0
                    };
                    let pos = (((x as i32) & 0xffff) as u32) << 16 | ((y as i32) & 0xffff) as u32;
                    send_message(conn, t, atoms.xdnd_position, [win, 0, pos, server_time, want]);
                    let _ = conn.flush();
                }

                if !down {
                    let _ = conn.unmap_window(win);
                    let _ = conn.flush();
                    // If we are over a target that hasn't answered the last position yet, wait briefly for its status
                    if let Some((t, _)) = target {
                        if !accepted {
                            let deadline = Instant::now() + Duration::from_millis(200);
                            while Instant::now() < deadline && !accepted {
                                while let Ok(Some(ev)) = conn.poll_for_event() {
                                    match ev {
                                        Event::ClientMessage(c) if c.type_ == atoms.xdnd_status => {
                                            let d = c.data.as_data32();
                                            accepted = d[1] & 1 != 0;
                                            effect = match d[4] {
                                                a if a == atoms.xdnd_action_move => super::DropEffect(2),
                                                a if a == atoms.xdnd_action_copy => super::DropEffect(1),
                                                _ => super::DropEffect(0),
                                            };
                                        }
                                        Event::SelectionRequest(req) => {
                                            serve_selection(conn, atoms, &uris, req);
                                            let _ = conn.flush();
                                        }
                                        _ => {}
                                    }
                                }
                                if accepted {
                                    break;
                                }
                                std::thread::sleep(Duration::from_millis(5));
                            }
                        }
                    }
                    // the button is up: a drop over an accepting target, a cancel everywhere else
                    match (target, accepted) {
                        (Some((t, _)), true) => {
                            log::info!("drag: sending xdnd_drop to target {t:#x}");
                            send_message(conn, t, atoms.xdnd_drop, [win, 0, server_time, 0, 0]);
                            conn.flush()?;
                            dropped = Some(Instant::now());
                        }
                        (Some((t, _)), false) => {
                            log::warn!("drag: target {t:#x} did not accept, cancelling");
                            send_message(conn, t, atoms.xdnd_leave, [win, 0, 0, 0, 0]);
                            conn.flush()?;
                            break;
                        }
                        (None, _) => {
                            log::warn!("drag: dropped with no target under pointer");
                            break;
                        }
                    }
                    continue;
                }
                conn.flush()?;
                std::thread::sleep(Duration::from_millis(16));
            }
            Ok(effect)
        }

        /// Whether `keysym` is held right now, read straight out of the server's key bitmap (a grab
        /// would have been needed to HEAR the key, but reading the map needs none).
        fn key_down(conn: &RustConnection, keysym: u32) -> bool {
            use x11rb::protocol::xproto::ConnectionExt as _;
            let Ok(Ok(ks)) = conn.get_keyboard_mapping(conn.setup().min_keycode, conn.setup().max_keycode - conn.setup().min_keycode + 1).map(|c| c.reply()) else {
                return false;
            };
            let per = ks.keysyms_per_keycode as usize;
            let mut code = None;
            for (i, chunk) in ks.keysyms.chunks(per).enumerate() {
                if chunk.iter().any(|&k| k == keysym) {
                    code = Some(conn.setup().min_keycode + i as u8);
                    break;
                }
            }
            let Some(code) = code else { return false };
            let Ok(Ok(map)) = conn.query_keymap().map(|c| c.reply()) else { return false };
            let byte = (code / 8) as usize;
            map.keys.get(byte).is_some_and(|b| b & (1 << (code % 8)) != 0)
        }

        /// Answers a target's request for the selection's bytes. The lists a file manager drags are
        /// small — a URI per path — so no INCR slicing is needed; oversized or odd requests get a
        /// refusal, as the spec allows.
        fn serve_selection(conn: &RustConnection, atoms: &Atoms, uris: &[u8], req: SelectionRequestEvent) {
            let mut property = x11rb::NONE as u32;
            if req.selection == atoms.xdnd_selection {
                let prop = if req.property == x11rb::NONE as u32 { req.target } else { req.property };
                if req.target == atoms.targets {
                    let _ = conn.change_property32(PropMode::REPLACE, req.requestor, prop, AtomEnum::ATOM, &[atoms.uri_list, atoms.targets]);
                    property = prop;
                } else if req.target == atoms.uri_list {
                    let _ = conn.change_property8(PropMode::REPLACE, req.requestor, prop, atoms.uri_list, uris);
                    property = prop;
                }
            }
            let ev = x11rb::protocol::xproto::SelectionNotifyEvent {
                response_type: x11rb::protocol::xproto::SELECTION_NOTIFY_EVENT,
                sequence: 0,
                time: req.time,
                requestor: req.requestor,
                selection: req.selection,
                target: req.target,
                property,
            };
            let _ = conn.send_event(false, req.requestor, EventMask::NO_EVENT, ev);
        }

    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn transfer_rules() {
            let src = vec![PathBuf::from("/tmp/rf_test_a/x.txt")];
            assert_eq!(transfer_with(&src, Path::new("/tmp/rf_test_b"), true, false, 0), Transfer::Copy);
            assert_eq!(transfer_with(&src, Path::new("/tmp/rf_test_b"), false, true, 0), Transfer::Move);
            assert_eq!(transfer_with(&src, Path::new("/tmp/rf_test_b"), false, false, 1), Transfer::Move);
            assert_eq!(transfer_with(&src, Path::new("/tmp/rf_test_b"), false, false, 2), Transfer::Copy);
            assert_eq!(transfer_with(&src, Path::new("/tmp/rf_test_b"), true, false, 1), Transfer::Copy);
            assert_eq!(transfer_with(&src, Path::new("/tmp/rf_test_b"), false, true, 2), Transfer::Move);

            assert!(is_invalid_drop(&src, Path::new("/tmp/rf_test_a")));
            assert!(is_invalid_drop(&[PathBuf::from("/tmp/rf_test_a")], Path::new("/tmp/rf_test_a/sub")));
            assert!(!is_invalid_drop(&src, Path::new("/tmp/rf_test_b")));
            assert!(!is_invalid_drop_as(&src, Path::new("/tmp/rf_test_a"), Transfer::Copy));
            assert!(is_invalid_drop_as(&[PathBuf::from("/tmp/rf_test_a")], Path::new("/tmp/rf_test_a"), Transfer::Copy));
            assert!(is_invalid_drop_as(&[PathBuf::from("/tmp/rf_test_a")], Path::new("/tmp/rf_test_a/sub"), Transfer::Copy));
        }

        #[test]
        fn a_file_dragged_copy_only_is_copied_by_our_own_windows() {
            let mine = PathBuf::from("/tmp/rf-copy-only-test/mine.txt");
            let one = |p: &PathBuf, shift: bool| transfer_with(std::slice::from_ref(p), Path::new("/tmp/rf-copy-only-dest"), false, shift, 1);
            assert_eq!(one(&mine, false), Transfer::Move);
            mark_copy_only(std::slice::from_ref(&mine), std::time::Duration::from_secs(60));
            assert_eq!(one(&mine, false), Transfer::Copy);
            assert_eq!(one(&mine, true), Transfer::Copy, "Shift does not move it");
        }
    }
