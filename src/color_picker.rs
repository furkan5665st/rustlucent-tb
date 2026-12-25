#[cfg(windows)]
mod win {
    use crate::config::HexColor;
    use std::ptr::{null, null_mut};
    use std::sync::Mutex;
    use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
    use windows_sys::Win32::Graphics::Dwm::{
        DWMWA_USE_IMMERSIVE_DARK_MODE, DWMWA_WINDOW_CORNER_PREFERENCE, DwmSetWindowAttribute,
    };
    use windows_sys::Win32::Graphics::Gdi::{
        BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BeginPaint, BitBlt, CreateCompatibleDC,
        CreateDIBSection, CreatePen, CreateSolidBrush, DIB_RGB_COLORS, DeleteDC, DeleteObject,
        DrawTextW, Ellipse, EndPaint, FillRect, GetStockObject, InvalidateRect, LineTo, MoveToEx,
        NULL_BRUSH, PAINTSTRUCT, PS_SOLID, RoundRect, SRCCOPY, SelectObject, SetBkMode,
        SetTextColor, TRANSPARENT,
    };
    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
        ReleaseCapture, SetCapture, VK_ESCAPE,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        CS_HREDRAW, CS_VREDRAW, CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW,
        GetCursorPos, GetMessageW, GetSystemMetrics, LoadCursorW, MSG, PostMessageW,
        RegisterClassW, SM_CXSCREEN, SM_CYSCREEN, SW_SHOW, SetWindowPos, ShowWindow,
        TranslateMessage, WM_CLOSE, WM_ERASEBKGND, WM_KEYDOWN, WM_LBUTTONDOWN, WM_LBUTTONUP,
        WM_MOUSEMOVE, WM_NULL, WM_PAINT, WNDCLASSW, WS_CAPTION, WS_EX_TOPMOST, WS_POPUP,
        WS_SYSMENU,
    };

    const WIN_W: i32 = 340;
    const WIN_H: i32 = 376;

    // Color picker layout (Value bar | Hue×Sat square | Alpha bar | Preview | OK/Cancel)
    const VAL_X: i32 = 16;
    const VAL_W: i32 = 22;
    const HS_X: i32 = 48;
    const HS_W: i32 = 244;
    const ALPHA_X: i32 = 302;
    const ALPHA_W: i32 = 22;
    const TOP_Y: i32 = 16;
    const BAR_H: i32 = 236;

    const PREV_Y: i32 = 266;
    const PREV_H: i32 = 36;
    const BTN_Y: i32 = 316;
    const BTN_H: i32 = 34;

    #[derive(Clone, Copy, PartialEq, Eq)]
    enum DragTarget {
        None,
        Value,
        HueSat,
        Alpha,
    }

    struct PickerState {
        owner: HWND,
        h: f32, // 0..360
        s: f32, // 0..1
        v: f32, // 0..1
        a: u8,  // 0..255
        drag: DragTarget,
        accepted: Option<bool>,
        on_preview: Option<Box<dyn Fn(HexColor) + Send>>,
    }

    // SAFETY: Accessed strictly on the Win32 UI thread; lock is never held across DestroyWindow.
    unsafe impl Send for PickerState {}

    static PICKER: Mutex<Option<PickerState>> = Mutex::new(None);
    static CLASS_REGISTERED: std::sync::atomic::AtomicBool =
        std::sync::atomic::AtomicBool::new(false);

    fn close_picker(hwnd: HWND, accept: bool) {
        let owner = {
            let Ok(mut g) = PICKER.lock() else {
                return;
            };
            let Some(st) = g.as_mut() else {
                return;
            };
            st.accepted = Some(accept);
            st.owner
        };
        // SAFETY: Destroys picker outside lock and wakes owner message loop immediately.
        unsafe {
            DestroyWindow(hwnd);
            PostMessageW(owner, WM_NULL, 0, 0);
        }
    }

    fn wide_null(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    fn rgb_to_hsv(r: u8, g: u8, b: u8) -> (f32, f32, f32) {
        let rf = f32::from(r) / 255.0;
        let gf = f32::from(g) / 255.0;
        let bf = f32::from(b) / 255.0;
        let max = rf.max(gf).max(bf);
        let min = rf.min(gf).min(bf);
        let d = max - min;
        let h = if d == 0.0 {
            0.0
        } else if max == rf {
            60.0 * (((gf - bf) / d) % 6.0)
        } else if max == gf {
            60.0 * (((bf - rf) / d) + 2.0)
        } else {
            60.0 * (((rf - gf) / d) + 4.0)
        };
        let h = if h < 0.0 { h + 360.0 } else { h };
        let s = if max == 0.0 { 0.0 } else { d / max };
        (h, s, max)
    }

    fn hsv_to_rgb(h: f32, s: f32, v: f32) -> (u8, u8, u8) {
        let c = v * s;
        let hh = (h.rem_euclid(360.0)) / 60.0;
        let x = c * (1.0 - (hh % 2.0 - 1.0).abs());
        let (r1, g1, b1) = if hh < 1.0 {
            (c, x, 0.0)
        } else if hh < 2.0 {
            (x, c, 0.0)
        } else if hh < 3.0 {
            (0.0, c, x)
        } else if hh < 4.0 {
            (0.0, x, c)
        } else if hh < 5.0 {
            (x, 0.0, c)
        } else {
            (c, 0.0, x)
        };
        let m = v - c;
        (
            ((r1 + m).clamp(0.0, 1.0) * 255.0).round() as u8,
            ((g1 + m).clamp(0.0, 1.0) * 255.0).round() as u8,
            ((b1 + m).clamp(0.0, 1.0) * 255.0).round() as u8,
        )
    }

    fn current_color(st: &PickerState) -> HexColor {
        let (r, g, b) = hsv_to_rgb(st.h, st.s, st.v);
        HexColor::from_rgba(r, g, b, st.a)
    }

    fn blend_checker(r: u8, g: u8, b: u8, a: u8, x: i32, y: i32) -> u32 {
        let cell = ((x / 8) + (y / 8)) & 1;
        let bg = if cell == 0 { 52.0 } else { 34.0 };
        let af = f32::from(a) / 255.0;
        let or = (f32::from(r) * af + bg * (1.0 - af)).round() as u32;
        let og = (f32::from(g) * af + bg * (1.0 - af)).round() as u32;
        let ob = (f32::from(b) * af + bg * (1.0 - af)).round() as u32;
        (or << 16) | (og << 8) | ob
    }

    fn update_from_point(st: &mut PickerState, x: i32, y: i32) -> bool {
        let ny = ((y - TOP_Y) as f32 / (BAR_H - 1) as f32).clamp(0.0, 1.0);
        match st.drag {
            DragTarget::Value => {
                st.v = 1.0 - ny;
                true
            }
            DragTarget::HueSat => {
                let nx = ((x - HS_X) as f32 / (HS_W - 1) as f32).clamp(0.0, 1.0);
                st.h = nx * 360.0;
                st.s = 1.0 - ny;
                true
            }
            DragTarget::Alpha => {
                st.a = ((1.0 - ny) * 255.0).round() as u8;
                true
            }
            DragTarget::None => false,
        }
    }

    fn paint_picker(hwnd: HWND) {
        let (h, s, v, a) = match PICKER.lock() {
            Ok(g) => match g.as_ref() {
                Some(st) => (st.h, st.s, st.v, st.a),
                None => return,
            },
            Err(_) => return,
        };
        let (cr, cg, cb) = hsv_to_rgb(h, s, v);

        // SAFETY: Paints double-buffered DIB section onto the color picker client area.
        unsafe {
            let mut ps: PAINTSTRUCT = std::mem::zeroed();
            let hdc = BeginPaint(hwnd, &mut ps);

            let mut bmi: BITMAPINFO = std::mem::zeroed();
            bmi.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
            bmi.bmiHeader.biWidth = WIN_W;
            bmi.bmiHeader.biHeight = -WIN_H; // top-down
            bmi.bmiHeader.biPlanes = 1;
            bmi.bmiHeader.biBitCount = 32;
            bmi.bmiHeader.biCompression = BI_RGB;

            let mut bits: *mut std::ffi::c_void = null_mut();
            let hbm = CreateDIBSection(hdc, &bmi, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
            if !hbm.is_null() && !bits.is_null() {
                let pixels =
                    std::slice::from_raw_parts_mut(bits as *mut u32, (WIN_W * WIN_H) as usize);
                // Dark Win11 surface #202020
                pixels.fill(0x0020_2020);

                // Value bar (left)
                for dy in 0..BAR_H {
                    let vv = 1.0 - (dy as f32 / (BAR_H - 1) as f32);
                    let (r, g, b) = hsv_to_rgb(h, s.max(0.01), vv);
                    let px = (u32::from(r) << 16) | (u32::from(g) << 8) | u32::from(b);
                    let row = (TOP_Y + dy) * WIN_W;
                    for dx in 0..VAL_W {
                        pixels[(row + VAL_X + dx) as usize] = px;
                    }
                }

                // Hue x Saturation square (center)
                for dy in 0..BAR_H {
                    let ss = 1.0 - (dy as f32 / (BAR_H - 1) as f32);
                    let row = (TOP_Y + dy) * WIN_W;
                    for dx in 0..HS_W {
                        let hh = (dx as f32 / (HS_W - 1) as f32) * 360.0;
                        let (r, g, b) = hsv_to_rgb(hh, ss, v.max(0.15));
                        pixels[(row + HS_X + dx) as usize] =
                            (u32::from(r) << 16) | (u32::from(g) << 8) | u32::from(b);
                    }
                }

                // Alpha bar (right) with checkerboard
                for dy in 0..BAR_H {
                    let aa = ((1.0 - (dy as f32 / (BAR_H - 1) as f32)) * 255.0).round() as u8;
                    let row = (TOP_Y + dy) * WIN_W;
                    for dx in 0..ALPHA_W {
                        pixels[(row + ALPHA_X + dx) as usize] =
                            blend_checker(cr, cg, cb, aa, dx, dy);
                    }
                }

                // Preview strip with checkerboard
                for dy in 0..PREV_H {
                    let row = (PREV_Y + dy) * WIN_W;
                    for dx in VAL_X..(ALPHA_X + ALPHA_W) {
                        pixels[(row + dx) as usize] = blend_checker(cr, cg, cb, a, dx, dy);
                    }
                }

                let mem_dc = CreateCompatibleDC(hdc);
                let old_bm = SelectObject(mem_dc, hbm);

                // Draw cursor rings
                let white_pen = CreatePen(PS_SOLID, 2, 0x00FF_FFFF);
                let old_pen = SelectObject(mem_dc, white_pen);
                let old_brush = SelectObject(mem_dc, GetStockObject(NULL_BRUSH));

                let vy = TOP_Y + ((1.0 - v) * (BAR_H - 1) as f32).round() as i32;
                Ellipse(mem_dc, VAL_X + 3, vy - 7, VAL_X + VAL_W - 3, vy + 7);

                let hx = HS_X + ((h / 360.0) * (HS_W - 1) as f32).round() as i32;
                let sy = TOP_Y + ((1.0 - s) * (BAR_H - 1) as f32).round() as i32;
                Ellipse(mem_dc, hx - 7, sy - 7, hx + 7, sy + 7);

                let ay = TOP_Y + ((1.0 - f32::from(a) / 255.0) * (BAR_H - 1) as f32).round() as i32;
                Ellipse(mem_dc, ALPHA_X + 3, ay - 7, ALPHA_X + ALPHA_W - 3, ay + 7);

                // Draw hex label inside preview
                SetBkMode(mem_dc, TRANSPARENT as i32);
                SetTextColor(mem_dc, 0x00FF_FFFF);
                let hex_lbl = wide_null(&format!("#{cr:02X}{cg:02X}{cb:02X}{a:02X}"));
                let mut prev_rc = RECT {
                    left: VAL_X,
                    top: PREV_Y,
                    right: ALPHA_X + ALPHA_W,
                    bottom: PREV_Y + PREV_H,
                };
                DrawTextW(mem_dc, hex_lbl.as_ptr(), -1, &mut prev_rc, 0x25); // CENTER | VCENTER | SINGLELINE

                // OK (✓) and Cancel (✕) buttons
                let btn_w = (ALPHA_X + ALPHA_W - VAL_X - 12) / 2;
                let btn_brush = CreateSolidBrush(0x002E_2E2E);
                let border_pen = CreatePen(PS_SOLID, 1, 0x0048_4848);
                SelectObject(mem_dc, btn_brush);
                SelectObject(mem_dc, border_pen);
                RoundRect(mem_dc, VAL_X, BTN_Y, VAL_X + btn_w, BTN_Y + BTN_H, 6, 6);
                let cancel_x = VAL_X + btn_w + 12;
                RoundRect(
                    mem_dc,
                    cancel_x,
                    BTN_Y,
                    cancel_x + btn_w,
                    BTN_Y + BTN_H,
                    6,
                    6,
                );

                // Draw ✓ and ✕ cleanly via GDI lines
                SelectObject(mem_dc, white_pen);
                let ok_cx = VAL_X + btn_w / 2;
                let ok_cy = BTN_Y + BTN_H / 2;
                MoveToEx(mem_dc, ok_cx - 6, ok_cy, null_mut());
                LineTo(mem_dc, ok_cx - 1, ok_cy + 5);
                LineTo(mem_dc, ok_cx + 7, ok_cy - 5);

                let cx = cancel_x + btn_w / 2;
                let cy = BTN_Y + BTN_H / 2;
                MoveToEx(mem_dc, cx - 5, cy - 5, null_mut());
                LineTo(mem_dc, cx + 6, cy + 6);
                MoveToEx(mem_dc, cx + 5, cy - 5, null_mut());
                LineTo(mem_dc, cx - 6, cy + 6);

                BitBlt(hdc, 0, 0, WIN_W, WIN_H, mem_dc, 0, 0, SRCCOPY);

                SelectObject(mem_dc, old_brush);
                SelectObject(mem_dc, old_pen);
                SelectObject(mem_dc, old_bm);
                DeleteObject(btn_brush);
                DeleteObject(border_pen);
                DeleteObject(white_pen);
                DeleteDC(mem_dc);
                DeleteObject(hbm);
            } else {
                let bg = CreateSolidBrush(0x0020_2020);
                let rc = RECT {
                    left: 0,
                    top: 0,
                    right: WIN_W,
                    bottom: WIN_H,
                };
                FillRect(hdc, &rc, bg);
                DeleteObject(bg);
            }
            EndPaint(hwnd, &ps);
        }
    }

    // SAFETY: Standard Win32 window procedure for the modal color picker window.
    unsafe extern "system" fn picker_wnd_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        let lx = (lparam & 0xFFFF) as i16 as i32;
        let ly = ((lparam >> 16) & 0xFFFF) as i16 as i32;

        match msg {
            WM_ERASEBKGND => 1,
            WM_PAINT => {
                paint_picker(hwnd);
                0
            }
            WM_LBUTTONDOWN => {
                let btn_w = (ALPHA_X + ALPHA_W - VAL_X - 12) / 2;
                let cancel_x = VAL_X + btn_w + 12;
                if (BTN_Y..=BTN_Y + BTN_H).contains(&ly) {
                    if (VAL_X..=VAL_X + btn_w).contains(&lx) {
                        close_picker(hwnd, true);
                        return 0;
                    }
                    if (cancel_x..=cancel_x + btn_w).contains(&lx) {
                        close_picker(hwnd, false);
                        return 0;
                    }
                }

                let target = if (TOP_Y - 6..=TOP_Y + BAR_H + 6).contains(&ly) {
                    if (VAL_X - 4..=VAL_X + VAL_W + 4).contains(&lx) {
                        DragTarget::Value
                    } else if (HS_X - 4..=HS_X + HS_W + 4).contains(&lx) {
                        DragTarget::HueSat
                    } else if (ALPHA_X - 4..=ALPHA_X + ALPHA_W + 4).contains(&lx) {
                        DragTarget::Alpha
                    } else {
                        DragTarget::None
                    }
                } else {
                    DragTarget::None
                };

                if target != DragTarget::None {
                    let preview = {
                        let Ok(mut g) = PICKER.lock() else {
                            return 0;
                        };
                        let Some(st) = g.as_mut() else {
                            return 0;
                        };
                        st.drag = target;
                        update_from_point(st, lx, ly);
                        let c = current_color(st);
                        if let Some(cb) = st.on_preview.as_ref() {
                            cb(c);
                        }
                        true
                    };
                    if preview {
                        // SAFETY: Captures mouse during drag and repaints picker.
                        unsafe {
                            SetCapture(hwnd);
                            InvalidateRect(hwnd, null(), 0);
                        }
                    }
                }
                0
            }
            WM_MOUSEMOVE => {
                let changed = {
                    let Ok(mut g) = PICKER.lock() else {
                        return 0;
                    };
                    let Some(st) = g.as_mut() else {
                        return 0;
                    };
                    if st.drag != DragTarget::None && update_from_point(st, lx, ly) {
                        let c = current_color(st);
                        if let Some(cb) = st.on_preview.as_ref() {
                            cb(c);
                        }
                        true
                    } else {
                        false
                    }
                };
                if changed {
                    // SAFETY: Repaints picker on live drag.
                    unsafe {
                        InvalidateRect(hwnd, null(), 0);
                    }
                }
                0
            }
            WM_LBUTTONUP => {
                if let Ok(mut g) = PICKER.lock()
                    && let Some(st) = g.as_mut()
                {
                    st.drag = DragTarget::None;
                }
                // SAFETY: Releases mouse capture after drag.
                unsafe {
                    ReleaseCapture();
                }
                0
            }
            WM_KEYDOWN => {
                if wparam as u16 == VK_ESCAPE {
                    close_picker(hwnd, false);
                }
                0
            }
            WM_CLOSE => {
                close_picker(hwnd, false);
                0
            }
            // SAFETY: Default window procedure.
            _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
        }
    }

    pub fn pick_color(
        owner: HWND,
        title: &str,
        initial: &HexColor,
        on_preview: impl Fn(HexColor) + Send + 'static,
    ) -> Option<HexColor> {
        let (r, g, b, a) = initial.rgba();
        let (h, s, v) = rgb_to_hsv(r, g, b);
        {
            let Ok(mut guard) = PICKER.lock() else {
                return None;
            };
            if guard.is_some() {
                return None;
            }
            *guard = Some(PickerState {
                owner,
                h,
                s,
                v: if r == 0 && g == 0 && b == 0 { 0.0 } else { v },
                a,
                drag: DragTarget::None,
                accepted: None,
                on_preview: Some(Box::new(on_preview)),
            });
        }

        let class_w = wide_null("RustlucentTB_ColorPicker");
        let title_w = wide_null(title);
        // SAFETY: Registers once and runs modal GDI color picker popup positioned near cursor.
        unsafe {
            let hinst = GetModuleHandleW(null());
            if !CLASS_REGISTERED.swap(true, std::sync::atomic::Ordering::SeqCst) {
                let wc = WNDCLASSW {
                    style: CS_HREDRAW | CS_VREDRAW,
                    lpfnWndProc: Some(picker_wnd_proc),
                    cbClsExtra: 0,
                    cbWndExtra: 0,
                    hInstance: hinst,
                    hIcon: null_mut(),
                    hCursor: LoadCursorW(null_mut(), std::ptr::without_provenance(32512)), // IDC_ARROW
                    hbrBackground: null_mut(),
                    lpszMenuName: null(),
                    lpszClassName: class_w.as_ptr(),
                };
                RegisterClassW(&wc);
            }

            let mut pt = POINT { x: 400, y: 400 };
            GetCursorPos(&mut pt);
            let sw = GetSystemMetrics(SM_CXSCREEN);
            let sh = GetSystemMetrics(SM_CYSCREEN);
            let x = (pt.x - WIN_W / 2).clamp(16, (sw - WIN_W - 24).max(16));
            let y = (pt.y - WIN_H - 20).clamp(16, (sh - WIN_H - 64).max(16));

            let hwnd = CreateWindowExW(
                WS_EX_TOPMOST,
                class_w.as_ptr(),
                title_w.as_ptr(),
                WS_POPUP | WS_CAPTION | WS_SYSMENU,
                x,
                y,
                WIN_W + 16,
                WIN_H + 38,
                owner,
                null_mut(),
                hinst,
                null(),
            );
            if hwnd.is_null() {
                if let Ok(mut guard) = PICKER.lock() {
                    *guard = None;
                }
                return None;
            }

            let dark: i32 = 1;
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_USE_IMMERSIVE_DARK_MODE as u32,
                (&dark as *const i32).cast(),
                std::mem::size_of::<i32>() as u32,
            );
            let round: i32 = 2; // DWMWCP_ROUND
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_WINDOW_CORNER_PREFERENCE as u32,
                (&round as *const i32).cast(),
                std::mem::size_of::<i32>() as u32,
            );

            SetWindowPos(hwnd, null_mut(), x, y, WIN_W + 16, WIN_H + 38, 0);
            ShowWindow(hwnd, SW_SHOW);

            let mut msg: MSG = std::mem::zeroed();
            while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
                let done = PICKER
                    .lock()
                    .ok()
                    .and_then(|g| g.as_ref().and_then(|s| s.accepted))
                    .is_some();
                if done {
                    break;
                }
            }
        }

        PICKER.lock().ok().and_then(|mut g| {
            let st = g.take()?;
            if st.accepted == Some(true) {
                Some(current_color(&st))
            } else {
                None
            }
        })
    }
}

#[cfg(windows)]
pub use win::pick_color;
