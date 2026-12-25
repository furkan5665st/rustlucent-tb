#[cfg(windows)]
mod win {
    use std::ptr::{null, null_mut};
    use std::sync::Mutex;
    use std::time::Instant;
    use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM};
    use windows_sys::Win32::Graphics::Dwm::{
        DWMWA_BORDER_COLOR, DWMWA_USE_IMMERSIVE_DARK_MODE, DWMWA_WINDOW_CORNER_PREFERENCE,
        DwmSetWindowAttribute,
    };
    use windows_sys::Win32::Graphics::Gdi::{
        BeginPaint, BitBlt, CLEARTYPE_QUALITY, CLIP_DEFAULT_PRECIS, CreateCompatibleBitmap,
        CreateCompatibleDC, CreateFontW, CreatePen, CreateSolidBrush, DEFAULT_CHARSET,
        DEFAULT_PITCH, DeleteDC, DeleteObject, DrawTextW, Ellipse, EndPaint, FF_DONTCARE,
        FW_NORMAL, FillRect, GetTextExtentPoint32W, HFONT, InvalidateRect, OUT_DEFAULT_PRECIS,
        PAINTSTRUCT, PS_SOLID, RoundRect, SRCCOPY, SelectObject, SetBkMode, SetTextColor,
        TRANSPARENT,
    };
    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
        TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent, VK_ESCAPE,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        CS_HREDRAW, CS_VREDRAW, CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW,
        GetCursorPos, GetMessageW, GetSystemMetrics, GetWindowRect, KillTimer, LoadCursorW, MSG,
        PostMessageW, RegisterClassW, SM_CXSCREEN, SM_CYSCREEN, SW_SHOWNA, SWP_NOACTIVATE,
        SWP_NOSIZE, SWP_NOZORDER, SetForegroundWindow, SetLayeredWindowAttributes, SetTimer,
        SetWindowPos, ShowWindow, TranslateMessage, WM_ACTIVATE, WM_ERASEBKGND, WM_KEYDOWN,
        WM_LBUTTONUP, WM_MOUSEMOVE, WM_NULL, WM_PAINT, WM_TIMER, WNDCLASSW, WS_EX_LAYERED,
        WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
    };

    const WM_MOUSELEAVE: u32 = 0x02A3;
    const ANIM_TIMER_ID: usize = 10;
    const ANIM_DURATION_MS: f32 = 135.0;
    const SLIDE_PX: i32 = 10;

    const ITEM_H: i32 = 36;
    const SEP_H: i32 = 9;
    const PAD_Y: i32 = 5;
    const PAD_X: i32 = 5;
    const ICON_COL_W: i32 = 34;
    const RIGHT_PAD: i32 = 28;
    const MIN_W: i32 = 216;

    // Dark Fluent Menu colors (COLORREF = 0x00BBGGRR)
    const COL_BG: u32 = 0x002C_2C2C;
    const COL_HOVER: u32 = 0x0038_3838;
    const COL_SEP: u32 = 0x003D_3D3D;
    const COL_TEXT: u32 = 0x00FF_FFFF;
    const COL_TEXT_DISABLED: u32 = 0x0078_7878;
    const COL_CHEVRON: u32 = 0x00B8_B8B8;
    const COL_BORDER: u32 = 0x0040_4040;

    #[derive(Clone)]
    pub enum MenuItem {
        Separator,
        Action {
            id: usize,
            label: &'static str,
            icon: Option<char>,
            checked: bool,
            radio: bool,
            enabled: bool,
        },
        Submenu {
            label: &'static str,
            icon: Option<char>,
            enabled: bool,
            items: Vec<MenuItem>,
        },
    }

    #[derive(Clone)]
    struct PanelSnapshot {
        items: Vec<MenuItem>,
        width: i32,
        height: i32,
        hovered: Option<usize>,
        open_child_idx: Option<usize>,
        text_font: HFONT,
        icon_font: HFONT,
        chevron_font: HFONT,
    }

    struct Panel {
        hwnd: HWND,
        items: Vec<MenuItem>,
        width: i32,
        height: i32,
        target_x: i32,
        target_y: i32,
        slide_dx: i32,
        slide_dy: i32,
        hovered: Option<usize>,
        open_child_idx: Option<usize>,
        anim_start: Instant,
        anim_done: bool,
    }

    struct MenuSession {
        owner: HWND,
        panels: Vec<Panel>,
        selected_id: Option<usize>,
        closed: bool,
        text_font: HFONT,
        icon_font: HFONT,
        chevron_font: HFONT,
    }

    // SAFETY: Accessed strictly on the Win32 UI thread; lock is NEVER held across Win32 calls
    // that dispatch window messages (CreateWindowExW, DestroyWindow, SetWindowPos, etc.).
    unsafe impl Send for MenuSession {}

    static SESSION: Mutex<Option<MenuSession>> = Mutex::new(None);
    static CLASS_REGISTERED: std::sync::atomic::AtomicBool =
        std::sync::atomic::AtomicBool::new(false);

    fn wide_null(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    fn make_font(name: &str, height: i32) -> HFONT {
        let face = wide_null(name);
        // SAFETY: Creates a GDI logical font; caller destroys with `DeleteObject`.
        unsafe {
            CreateFontW(
                height,
                0,
                0,
                0,
                FW_NORMAL as i32,
                0,
                0,
                0,
                DEFAULT_CHARSET as u32,
                OUT_DEFAULT_PRECIS as u32,
                CLIP_DEFAULT_PRECIS as u32,
                CLEARTYPE_QUALITY as u32,
                (DEFAULT_PITCH | FF_DONTCARE) as u32,
                face.as_ptr(),
            )
        }
    }

    fn measure_panel(items: &[MenuItem], text_font: HFONT) -> (i32, i32) {
        let mut max_text_w = 0i32;
        let mut total_h = PAD_Y * 2;
        // SAFETY: Temporary memory DC with `text_font` to measure UTF-16 labels.
        unsafe {
            let dc = CreateCompatibleDC(null_mut());
            let old = SelectObject(dc, text_font);
            for item in items {
                match item {
                    MenuItem::Separator => total_h += SEP_H,
                    MenuItem::Action { label, .. } | MenuItem::Submenu { label, .. } => {
                        total_h += ITEM_H;
                        let w: Vec<u16> = label.encode_utf16().collect();
                        let mut sz = SIZE { cx: 0, cy: 0 };
                        GetTextExtentPoint32W(dc, w.as_ptr(), w.len() as i32, &mut sz);
                        max_text_w = max_text_w.max(sz.cx);
                    }
                }
            }
            SelectObject(dc, old);
            DeleteDC(dc);
        }
        let width = (PAD_X * 2 + ICON_COL_W + max_text_w + RIGHT_PAD + 14).max(MIN_W);
        (width, total_h)
    }

    fn hit_test(items: &[MenuItem], y: i32) -> Option<usize> {
        let mut cy = PAD_Y;
        for (i, item) in items.iter().enumerate() {
            let h = match item {
                MenuItem::Separator => SEP_H,
                _ => ITEM_H,
            };
            if y >= cy && y < cy + h {
                return match item {
                    MenuItem::Separator => None,
                    _ => Some(i),
                };
            }
            cy += h;
        }
        None
    }

    fn item_top_y(items: &[MenuItem], index: usize) -> i32 {
        let mut cy = PAD_Y;
        for item in items.iter().take(index) {
            cy += match item {
                MenuItem::Separator => SEP_H,
                _ => ITEM_H,
            };
        }
        cy
    }

    fn ease_out_cubic(t: f32) -> f32 {
        let inv = 1.0 - t.clamp(0.0, 1.0);
        1.0 - inv * inv * inv
    }

    fn panel_index_by_hwnd(panels: &[Panel], hwnd: HWND) -> Option<usize> {
        panels.iter().position(|p| p.hwnd == hwnd)
    }

    /// Removes panels `[start_idx..]` from `sess` and returns their HWNDs to be destroyed
    /// AFTER the caller drops `SESSION.lock()`.
    fn detach_panels_from(sess: &mut MenuSession, start_idx: usize) -> Vec<HWND> {
        let mut hwnds = Vec::new();
        while sess.panels.len() > start_idx {
            if let Some(p) = sess.panels.pop() {
                hwnds.push(p.hwnd);
            }
        }
        hwnds
    }

    fn destroy_hwnds_unlocked(hwnds: &[HWND]) {
        // SAFETY: Called ONLY when `SESSION` mutex is NOT held, avoiding WM_ACTIVATE re-entrancy deadlocks.
        unsafe {
            for &h in hwnds {
                KillTimer(h, ANIM_TIMER_ID);
                DestroyWindow(h);
            }
        }
    }

    fn spawn_panel_unlocked(
        owner: HWND,
        items: Vec<MenuItem>,
        x: i32,
        y: i32,
        slide_dx: i32,
        slide_dy: i32,
        text_font: HFONT,
    ) -> Option<Panel> {
        let (width, height) = measure_panel(&items, text_font);
        // SAFETY: Called when `SESSION` mutex is NOT held; creates layered rounded Win11 popup.
        let (tx, ty, hwnd) = unsafe {
            let sw = GetSystemMetrics(SM_CXSCREEN);
            let sh = GetSystemMetrics(SM_CYSCREEN);
            let tx = x.clamp(8, (sw - width - 8).max(8));
            let ty = y.clamp(8, (sh - height - 54).max(8));

            let class_w = wide_null("RustlucentTB_FluentMenu");
            let hinst = GetModuleHandleW(null());
            let hwnd = CreateWindowExW(
                WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_LAYERED,
                class_w.as_ptr(),
                null(),
                WS_POPUP,
                tx + slide_dx,
                ty + slide_dy,
                width,
                height,
                owner,
                null_mut(),
                hinst,
                null(),
            );
            if hwnd.is_null() {
                return None;
            }
            let dark: i32 = 1;
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_USE_IMMERSIVE_DARK_MODE as u32,
                (&dark as *const i32).cast(),
                std::mem::size_of::<i32>() as u32,
            );
            let round: i32 = 2;
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_WINDOW_CORNER_PREFERENCE as u32,
                (&round as *const i32).cast(),
                std::mem::size_of::<i32>() as u32,
            );
            let border = COL_BORDER;
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_BORDER_COLOR as u32,
                (&border as *const u32).cast(),
                std::mem::size_of::<u32>() as u32,
            );

            SetLayeredWindowAttributes(hwnd, 0, 1, 2);
            ShowWindow(hwnd, SW_SHOWNA);
            SetTimer(hwnd, ANIM_TIMER_ID, 15, None);
            (tx, ty, hwnd)
        };

        Some(Panel {
            hwnd,
            items,
            width,
            height,
            target_x: tx,
            target_y: ty,
            slide_dx,
            slide_dy,
            hovered: None,
            open_child_idx: None,
            anim_start: Instant::now(),
            anim_done: false,
        })
    }

    fn paint_panel(hwnd: HWND) {
        let snap = {
            let Ok(guard) = SESSION.lock() else {
                return;
            };
            let Some(sess) = guard.as_ref() else {
                return;
            };
            let Some(idx) = panel_index_by_hwnd(&sess.panels, hwnd) else {
                return;
            };
            let panel = &sess.panels[idx];
            PanelSnapshot {
                items: panel.items.clone(),
                width: panel.width,
                height: panel.height,
                hovered: panel.hovered,
                open_child_idx: panel.open_child_idx,
                text_font: sess.text_font,
                icon_font: sess.icon_font,
                chevron_font: sess.chevron_font,
            }
        };

        // SAFETY: Double-buffered GDI paint outside any mutex lock.
        unsafe {
            let mut ps: PAINTSTRUCT = std::mem::zeroed();
            let hdc = BeginPaint(hwnd, &mut ps);
            let mem = CreateCompatibleDC(hdc);
            let bm = CreateCompatibleBitmap(hdc, snap.width, snap.height);
            let old_bm = SelectObject(mem, bm);

            let bg_brush = CreateSolidBrush(COL_BG);
            let full_rc = RECT {
                left: 0,
                top: 0,
                right: snap.width,
                bottom: snap.height,
            };
            FillRect(mem, &full_rc, bg_brush);
            DeleteObject(bg_brush);

            let hover_brush = CreateSolidBrush(COL_HOVER);
            let hover_pen = CreatePen(PS_SOLID, 1, COL_HOVER);
            let sep_brush = CreateSolidBrush(COL_SEP);
            let dot_brush = CreateSolidBrush(COL_TEXT);
            let dot_disabled_brush = CreateSolidBrush(COL_TEXT_DISABLED);
            let dot_pen = CreatePen(PS_SOLID, 1, COL_TEXT);
            let dot_disabled_pen = CreatePen(PS_SOLID, 1, COL_TEXT_DISABLED);

            SetBkMode(mem, TRANSPARENT as i32);

            let mut cy = PAD_Y;
            for (i, item) in snap.items.iter().enumerate() {
                match item {
                    MenuItem::Separator => {
                        let sep_rc = RECT {
                            left: 0,
                            top: cy + SEP_H / 2,
                            right: snap.width,
                            bottom: cy + SEP_H / 2 + 1,
                        };
                        FillRect(mem, &sep_rc, sep_brush);
                        cy += SEP_H;
                    }
                    MenuItem::Action {
                        label,
                        icon,
                        checked,
                        radio,
                        enabled,
                        ..
                    } => {
                        let is_hot = *enabled && snap.hovered == Some(i);
                        if is_hot {
                            let op = SelectObject(mem, hover_pen);
                            let ob = SelectObject(mem, hover_brush);
                            RoundRect(
                                mem,
                                PAD_X,
                                cy + 2,
                                snap.width - PAD_X,
                                cy + ITEM_H - 2,
                                8,
                                8,
                            );
                            SelectObject(mem, ob);
                            SelectObject(mem, op);
                        }

                        let fg = if *enabled {
                            COL_TEXT
                        } else {
                            COL_TEXT_DISABLED
                        };
                        SetTextColor(mem, fg);

                        if *radio && *checked {
                            let cx = PAD_X + ICON_COL_W / 2;
                            let my = cy + ITEM_H / 2;
                            let op = SelectObject(
                                mem,
                                if *enabled { dot_pen } else { dot_disabled_pen },
                            );
                            let ob = SelectObject(
                                mem,
                                if *enabled {
                                    dot_brush
                                } else {
                                    dot_disabled_brush
                                },
                            );
                            Ellipse(mem, cx - 2, my - 2, cx + 3, my + 3);
                            SelectObject(mem, ob);
                            SelectObject(mem, op);
                        } else if let Some(glyph) =
                            icon.or(if *checked { Some('\u{E73E}') } else { None })
                        {
                            let of = SelectObject(mem, snap.icon_font);
                            let mut buf = [0u16; 2];
                            let s = glyph.encode_utf16(&mut buf);
                            let mut irc = RECT {
                                left: PAD_X,
                                top: cy,
                                right: PAD_X + ICON_COL_W,
                                bottom: cy + ITEM_H,
                            };
                            DrawTextW(mem, s.as_ptr(), s.len() as i32, &mut irc, 0x25);
                            SelectObject(mem, of);
                        }

                        let of = SelectObject(mem, snap.text_font);
                        let lbl = wide_null(label);
                        let mut trc = RECT {
                            left: PAD_X + ICON_COL_W + 4,
                            top: cy,
                            right: snap.width - PAD_X - 8,
                            bottom: cy + ITEM_H,
                        };
                        DrawTextW(mem, lbl.as_ptr(), -1, &mut trc, 0x24);
                        SelectObject(mem, of);

                        cy += ITEM_H;
                    }
                    MenuItem::Submenu {
                        label,
                        icon,
                        enabled,
                        ..
                    } => {
                        let is_hot =
                            *enabled && (snap.hovered == Some(i) || snap.open_child_idx == Some(i));
                        if is_hot {
                            let op = SelectObject(mem, hover_pen);
                            let ob = SelectObject(mem, hover_brush);
                            RoundRect(
                                mem,
                                PAD_X,
                                cy + 2,
                                snap.width - PAD_X,
                                cy + ITEM_H - 2,
                                8,
                                8,
                            );
                            SelectObject(mem, ob);
                            SelectObject(mem, op);
                        }

                        let fg = if *enabled {
                            COL_TEXT
                        } else {
                            COL_TEXT_DISABLED
                        };
                        SetTextColor(mem, fg);

                        if let Some(glyph) = icon {
                            let of = SelectObject(mem, snap.icon_font);
                            let mut buf = [0u16; 2];
                            let s = glyph.encode_utf16(&mut buf);
                            let mut irc = RECT {
                                left: PAD_X,
                                top: cy,
                                right: PAD_X + ICON_COL_W,
                                bottom: cy + ITEM_H,
                            };
                            DrawTextW(mem, s.as_ptr(), s.len() as i32, &mut irc, 0x25);
                            SelectObject(mem, of);
                        }

                        let of = SelectObject(mem, snap.text_font);
                        let lbl = wide_null(label);
                        let mut trc = RECT {
                            left: PAD_X + ICON_COL_W + 4,
                            top: cy,
                            right: snap.width - RIGHT_PAD,
                            bottom: cy + ITEM_H,
                        };
                        DrawTextW(mem, lbl.as_ptr(), -1, &mut trc, 0x24);
                        SelectObject(mem, of);

                        SetTextColor(
                            mem,
                            if *enabled {
                                COL_CHEVRON
                            } else {
                                COL_TEXT_DISABLED
                            },
                        );
                        let of = SelectObject(mem, snap.chevron_font);
                        let mut buf = [0u16; 2];
                        let ch = '\u{E76C}'.encode_utf16(&mut buf);
                        let mut crc = RECT {
                            left: snap.width - RIGHT_PAD,
                            top: cy,
                            right: snap.width - PAD_X - 4,
                            bottom: cy + ITEM_H,
                        };
                        DrawTextW(mem, ch.as_ptr(), ch.len() as i32, &mut crc, 0x25);
                        SelectObject(mem, of);

                        cy += ITEM_H;
                    }
                }
            }

            BitBlt(hdc, 0, 0, snap.width, snap.height, mem, 0, 0, SRCCOPY);

            DeleteObject(hover_brush);
            DeleteObject(hover_pen);
            DeleteObject(sep_brush);
            DeleteObject(dot_brush);
            DeleteObject(dot_disabled_brush);
            DeleteObject(dot_pen);
            DeleteObject(dot_disabled_pen);
            SelectObject(mem, old_bm);
            DeleteObject(bm);
            DeleteDC(mem);
            EndPaint(hwnd, &ps);
        }
    }

    fn tick_animation(hwnd: HWND) {
        let step = {
            let Ok(mut guard) = SESSION.lock() else {
                return;
            };
            let Some(sess) = guard.as_mut() else {
                return;
            };
            let Some(idx) = panel_index_by_hwnd(&sess.panels, hwnd) else {
                return;
            };
            let p = &mut sess.panels[idx];
            if p.anim_done {
                return;
            }
            let elapsed = p.anim_start.elapsed().as_secs_f32() * 1000.0;
            let t = (elapsed / ANIM_DURATION_MS).clamp(0.0, 1.0);
            let eased = ease_out_cubic(t);
            let alpha = (eased * 255.0).round().clamp(1.0, 255.0) as u8;
            let cur_x = p.target_x + ((1.0 - eased) * p.slide_dx as f32).round() as i32;
            let cur_y = p.target_y + ((1.0 - eased) * p.slide_dy as f32).round() as i32;
            let finished = t >= 1.0;
            if finished {
                p.anim_done = true;
            }
            (alpha, cur_x, cur_y, finished)
        };

        // SAFETY: Called outside `SESSION` mutex lock.
        unsafe {
            SetLayeredWindowAttributes(hwnd, 0, step.0, 2);
            SetWindowPos(
                hwnd,
                null_mut(),
                step.1,
                step.2,
                0,
                0,
                SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
            );
            if step.3 {
                KillTimer(hwnd, ANIM_TIMER_ID);
            }
        }
    }

    fn handle_hover(hwnd: HWND, y: i32) {
        let mut to_repaint: Vec<HWND> = Vec::new();
        let mut to_destroy: Vec<HWND> = Vec::new();
        let mut to_spawn: Option<(usize, usize, Vec<MenuItem>, i32, HFONT)> = None;

        {
            let Ok(mut guard) = SESSION.lock() else {
                return;
            };
            let Some(sess) = guard.as_mut() else {
                return;
            };
            let Some(idx) = panel_index_by_hwnd(&sess.panels, hwnd) else {
                return;
            };
            let hit = hit_test(&sess.panels[idx].items, y);
            if sess.panels[idx].hovered != hit {
                sess.panels[idx].hovered = hit;
                to_repaint.push(hwnd);
            }

            let want_sub = hit.and_then(|i| match &sess.panels[idx].items[i] {
                MenuItem::Submenu {
                    enabled: true,
                    items,
                    ..
                } => Some((i, items.clone())),
                _ => None,
            });

            if let Some((item_idx, sub_items)) = want_sub {
                if sess.panels[idx].open_child_idx != Some(item_idx) {
                    to_destroy = detach_panels_from(sess, idx + 1);
                    sess.panels[idx].open_child_idx = Some(item_idx);
                    to_repaint.push(hwnd);
                    let rel_y = item_top_y(&sess.panels[idx].items, item_idx) - PAD_Y;
                    to_spawn = Some((idx, item_idx, sub_items, rel_y, sess.text_font));
                }
            } else if hit.is_some() && sess.panels[idx].open_child_idx.is_some() {
                to_destroy = detach_panels_from(sess, idx + 1);
                sess.panels[idx].open_child_idx = None;
                to_repaint.push(hwnd);
            }
        }

        // Destroy stale child panels OUTSIDE lock!
        destroy_hwnds_unlocked(&to_destroy);

        // Spawn new submenu OUTSIDE lock, then register it in `SESSION`!
        if let Some((parent_idx, item_idx, sub_items, rel_y, text_font)) = to_spawn {
            let (sub_w, _) = measure_panel(&sub_items, text_font);
            let mut prc = RECT {
                left: 0,
                top: 0,
                right: 0,
                bottom: 0,
            };
            // SAFETY: Reads parent panel screen rect outside lock.
            unsafe {
                GetWindowRect(hwnd, &mut prc);
            }
            let item_y = prc.top + rel_y;
            let (sub_x, slide_dx) = if prc.left - sub_w - 2 >= 8 {
                (prc.left - sub_w - 2, SLIDE_PX)
            } else {
                (prc.right + 2, -SLIDE_PX)
            };

            if let Some(child) =
                spawn_panel_unlocked(hwnd, sub_items, sub_x, item_y, slide_dx, 0, text_font)
            {
                let mut orphan = None;
                if let Ok(mut guard) = SESSION.lock()
                    && let Some(sess) = guard.as_mut()
                {
                    if !sess.closed
                        && sess.panels.len() == parent_idx + 1
                        && sess.panels[parent_idx].open_child_idx == Some(item_idx)
                    {
                        sess.panels.push(child);
                    } else {
                        orphan = Some(child.hwnd);
                    }
                } else {
                    orphan = Some(child.hwnd);
                }
                if let Some(h) = orphan {
                    destroy_hwnds_unlocked(&[h]);
                }
            }
        }

        // SAFETY: Repaints changed panels outside lock.
        unsafe {
            for h in to_repaint {
                InvalidateRect(h, null(), 0);
            }
        }
    }

    fn close_all(selected: Option<usize>) {
        let (hwnds, owner) = {
            let Ok(mut guard) = SESSION.lock() else {
                return;
            };
            let Some(sess) = guard.as_mut() else {
                return;
            };
            if selected.is_some() {
                sess.selected_id = selected;
            }
            sess.closed = true;
            (detach_panels_from(sess, 0), sess.owner)
        };
        destroy_hwnds_unlocked(&hwnds);
        // Wake modal `GetMessageW` loop immediately even if no further events are queued.
        // SAFETY: Posts benign WM_NULL wake message to owner window.
        unsafe {
            PostMessageW(owner, WM_NULL, 0, 0);
        }
    }

    // SAFETY: Standard Win32 window procedure for Fluent menu panels.
    unsafe extern "system" fn menu_wnd_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        match msg {
            WM_ERASEBKGND => 1,
            WM_PAINT => {
                paint_panel(hwnd);
                0
            }
            WM_TIMER => {
                if wparam == ANIM_TIMER_ID {
                    tick_animation(hwnd);
                }
                0
            }
            WM_MOUSEMOVE => {
                // SAFETY: Registers WM_MOUSELEAVE so hover clears when pointer exits panel.
                unsafe {
                    let mut tme = TRACKMOUSEEVENT {
                        cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                        dwFlags: TME_LEAVE,
                        hwndTrack: hwnd,
                        dwHoverTime: 0,
                    };
                    TrackMouseEvent(&mut tme);
                }
                let ly = ((lparam >> 16) & 0xFFFF) as i16 as i32;
                handle_hover(hwnd, ly);
                0
            }
            WM_MOUSELEAVE => {
                let mut repaint = false;
                if let Ok(mut guard) = SESSION.lock()
                    && let Some(sess) = guard.as_mut()
                    && let Some(idx) = panel_index_by_hwnd(&sess.panels, hwnd)
                    && sess.panels[idx].hovered.is_some()
                {
                    sess.panels[idx].hovered = None;
                    repaint = true;
                }
                if repaint {
                    // SAFETY: Clears hover highlight outside lock.
                    unsafe {
                        InvalidateRect(hwnd, null(), 0);
                    }
                }
                0
            }
            WM_LBUTTONUP => {
                let ly = ((lparam >> 16) & 0xFFFF) as i16 as i32;
                let clicked_id = {
                    let Ok(guard) = SESSION.lock() else {
                        return 0;
                    };
                    guard.as_ref().and_then(|sess| {
                        let idx = panel_index_by_hwnd(&sess.panels, hwnd)?;
                        let hit = hit_test(&sess.panels[idx].items, ly)?;
                        match sess.panels[idx].items[hit] {
                            MenuItem::Action {
                                id, enabled: true, ..
                            } => Some(id),
                            _ => None,
                        }
                    })
                };
                if let Some(id) = clicked_id {
                    close_all(Some(id));
                }
                0
            }
            WM_KEYDOWN => {
                if wparam as u16 == VK_ESCAPE {
                    close_all(None);
                }
                0
            }
            WM_ACTIVATE => {
                let active_state = (wparam & 0xFFFF) as u32;
                let other = lparam as HWND;
                if active_state == 0 {
                    let should_close = {
                        let Ok(guard) = SESSION.lock() else {
                            return 0;
                        };
                        guard.as_ref().is_some_and(|sess| {
                            !sess.closed
                                && (other.is_null() || !sess.panels.iter().any(|p| p.hwnd == other))
                        })
                    };
                    if should_close {
                        close_all(None);
                    }
                }
                0
            }
            // SAFETY: Default window procedure.
            _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
        }
    }

    pub fn show_fluent_menu(owner: HWND, items: Vec<MenuItem>) -> Option<usize> {
        // Guard against nested re-entry if tray icon is double-clicked.
        if SESSION.lock().ok().is_some_and(|g| g.is_some()) {
            return None;
        }

        if !CLASS_REGISTERED.swap(true, std::sync::atomic::Ordering::SeqCst) {
            let class_w = wide_null("RustlucentTB_FluentMenu");
            // SAFETY: Registers popup menu window class once.
            unsafe {
                let hinst = GetModuleHandleW(null());
                let wc = WNDCLASSW {
                    style: CS_HREDRAW | CS_VREDRAW,
                    lpfnWndProc: Some(menu_wnd_proc),
                    cbClsExtra: 0,
                    cbWndExtra: 0,
                    hInstance: hinst,
                    hIcon: null_mut(),
                    hCursor: LoadCursorW(null_mut(), std::ptr::without_provenance(32512)),
                    hbrBackground: null_mut(),
                    lpszMenuName: null(),
                    lpszClassName: class_w.as_ptr(),
                };
                RegisterClassW(&wc);
            }
        }

        let text_font = make_font("Segoe UI Variable Text", -14);
        let icon_font = make_font("Segoe Fluent Icons", -16);
        let chevron_font = make_font("Segoe Fluent Icons", -11);

        let (root_w, root_h) = measure_panel(&items, text_font);
        let mut pt = POINT { x: 0, y: 0 };
        // SAFETY: Reads cursor coordinates to anchor menu above the tray icon.
        unsafe {
            GetCursorPos(&mut pt);
        }
        let x = pt.x - root_w / 2;
        let y = pt.y - root_h - 8;

        let Some(root) = spawn_panel_unlocked(owner, items, x, y, 0, SLIDE_PX, text_font) else {
            // SAFETY: Cleans up GDI fonts on spawn failure.
            unsafe {
                DeleteObject(text_font);
                DeleteObject(icon_font);
                DeleteObject(chevron_font);
            }
            return None;
        };
        let root_hwnd = root.hwnd;

        {
            let Ok(mut guard) = SESSION.lock() else {
                destroy_hwnds_unlocked(&[root_hwnd]);
                return None;
            };
            *guard = Some(MenuSession {
                owner,
                panels: vec![root],
                selected_id: None,
                closed: false,
                text_font,
                icon_font,
                chevron_font,
            });
        }

        // SAFETY: Activates root menu and pumps messages until closed.
        unsafe {
            SetForegroundWindow(root_hwnd);
            let mut msg: MSG = std::mem::zeroed();
            while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
                let done = SESSION
                    .lock()
                    .ok()
                    .and_then(|g| g.as_ref().map(|s| s.closed))
                    .unwrap_or(true);
                if done {
                    break;
                }
            }
        }

        let (remaining, fonts, selected) = match SESSION.lock() {
            Ok(mut g) => match g.take() {
                Some(mut sess) => (
                    detach_panels_from(&mut sess, 0),
                    Some((sess.text_font, sess.icon_font, sess.chevron_font)),
                    sess.selected_id,
                ),
                None => (Vec::new(), None, None),
            },
            Err(_) => (Vec::new(), None, None),
        };
        destroy_hwnds_unlocked(&remaining);
        if let Some((f1, f2, f3)) = fonts {
            // SAFETY: Releases all 3 temporary menu fonts immediately so idle RAM stays <1 MB.
            unsafe {
                DeleteObject(f1);
                DeleteObject(f2);
                DeleteObject(f3);
            }
        }
        selected
    }
}

#[cfg(windows)]
pub use win::{MenuItem, show_fluent_menu};
