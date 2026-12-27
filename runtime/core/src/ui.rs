use std::collections::HashMap;
use std::os::raw::{c_char, c_int, c_void};
use std::ptr;
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use crate::{alloc_cstr, cstr_to_str};

#[cfg(windows)]
mod win_ui {
    use super::*;

    type Hwnd = isize;
    type Hinstance = isize;
    type Hbrush = isize;
    type Hpen = isize;
    type Hfont = isize;
    type Hdc = isize;
    type Hmenu = isize;
    type Lresult = isize;
    type Wparam = usize;
    type Lparam = isize;
    type VoidCallback = extern "C" fn();

    const WS_OVERLAPPEDWINDOW: u32 = 0x00CF_0000;
    const WS_VISIBLE: u32 = 0x1000_0000;
    const WS_CHILD: u32 = 0x4000_0000;
    const WS_BORDER: u32 = 0x0080_0000;
    const WS_TABSTOP: u32 = 0x0001_0000;
    const WS_VSCROLL: u32 = 0x0020_0000;
    const WS_HSCROLL: u32 = 0x0010_0000;
    const WS_CLIPCHILDREN: u32 = 0x0200_0000;

    const BS_OWNERDRAW: u32 = 0x0000_000B;
    const BS_AUTOCHECKBOX: u32 = 0x0000_0003;
    const BS_GROUPBOX: u32 = 0x0000_0007;
    const ES_AUTOHSCROLL: u32 = 0x0080;
    const ES_MULTILINE: u32 = 0x0004;
    const ES_AUTOVSCROLL: u32 = 0x0040;
    const ES_READONLY: u32 = 0x0800;
    const LBS_NOTIFY: u32 = 0x0001;
    const LBS_NOINTEGRALHEIGHT: u32 = 0x0100;
    const CBS_DROPDOWNLIST: u32 = 0x0003;
    const SS_BITMAP: u32 = 0x000E;
    const SS_NOPREFIX: u32 = 0x0080;
    const SS_CENTERIMAGE: u32 = 0x0200;
    const IMAGE_BITMAP: u32 = 0;
    const IMAGE_ICON: u32 = 1;
    const LR_LOADFROMFILE: u32 = 0x0010;
    const LR_SHARED: u32 = 0x8000;

    const CW_USEDEFAULT: i32 = -0x8000_0000;
    const SW_HIDE: i32 = 0;
    const SW_SHOW: i32 = 5;
    const WM_DESTROY: u32 = 0x0002;
    const WM_COMMAND: u32 = 0x0111;
    const WM_TIMER: u32 = 0x0113;
    const WM_DRAWITEM: u32 = 0x002B;
    const WM_CTLCOLOREDIT: u32 = 0x0133;
    const WM_CTLCOLORLISTBOX: u32 = 0x0134;
    const WM_CTLCOLORBTN: u32 = 0x0135;
    const WM_CTLCOLORSTATIC: u32 = 0x0138;
    const WM_SETFONT: u32 = 0x0030;
    const STM_SETIMAGE: u32 = 0x0172;
    const CB_ADDSTRING: u32 = 0x0143;
    const CB_GETCURSEL: u32 = 0x0147;
    const CB_SETCURSEL: u32 = 0x014E;
    const LB_ADDSTRING: u32 = 0x0180;
    const LB_RESETCONTENT: u32 = 0x0184;
    const LB_SETCURSEL: u32 = 0x0186;
    const LB_GETCURSEL: u32 = 0x0188;
    const BM_GETCHECK: u32 = 0x00F0;
    const PBM_SETPOS: u32 = 0x0402;
    const TBM_SETRANGE: u32 = 0x0406;
    const TBM_SETPOS: u32 = 0x0405;
    const TBM_GETPOS: u32 = 0x0400;
    const TCM_INSERTITEMW: u32 = 0x133E;
    const TCIF_TEXT: u32 = 0x0001;
    const TRANSPARENT: i32 = 1;
    const OPAQUE: i32 = 2;
    const MF_STRING: u32 = 0x0000;
    const DT_CENTER: u32 = 0x0001;
    const DT_VCENTER: u32 = 0x0004;
    const DT_SINGLELINE: u32 = 0x0020;
    const DT_NOPREFIX: u32 = 0x0800;
    const ODS_SELECTED: u32 = 0x0001;
    const PS_SOLID: i32 = 0;

    #[repr(C)]
    struct Rect {
        left: i32,
        top: i32,
        right: i32,
        bottom: i32,
    }

    #[repr(C)]
    struct DrawItemStruct {
        ctl_type: u32,
        ctl_id: u32,
        item_id: u32,
        item_action: u32,
        item_state: u32,
        hwnd_item: Hwnd,
        hdc: Hdc,
        rc_item: Rect,
        item_data: usize,
    }

    #[repr(C)]
    struct InitCommonControlsEx {
        dw_size: u32,
        dw_icc: u32,
    }

    #[repr(C)]
    struct TcItemW {
        mask: u32,
        dw_state: u32,
        dw_state_mask: u32,
        psz_text: *mut u16,
        cch_text_max: i32,
        i_image: i32,
        l_param: isize,
    }

    #[repr(C)]
    struct WndClassExW {
        cb_size: u32,
        style: u32,
        lpfn_wnd_proc: unsafe extern "system" fn(Hwnd, u32, Wparam, Lparam) -> Lresult,
        cb_cls_extra: i32,
        cb_wnd_extra: i32,
        h_instance: Hinstance,
        h_icon: isize,
        h_cursor: isize,
        hbr_background: Hbrush,
        lpsz_menu_name: *const u16,
        lpsz_class_name: *const u16,
        h_icon_sm: isize,
    }

    #[repr(C)]
    struct Msg {
        hwnd: Hwnd,
        message: u32,
        w_param: Wparam,
        l_param: Lparam,
        time: u32,
        pt_x: i32,
        pt_y: i32,
        l_private: u32,
    }

    #[link(name = "kernel32")]
    extern "system" {
        fn GetModuleHandleW(lp_module_name: *const u16) -> Hinstance;
        fn GlobalAlloc(u_flags: u32, dw_bytes: usize) -> isize;
        fn GlobalLock(h_mem: isize) -> *mut c_void;
        fn GlobalUnlock(h_mem: isize) -> i32;
        fn GlobalFree(h_mem: isize) -> isize;
    }

    #[link(name = "comctl32")]
    extern "system" {
        fn InitCommonControlsEx(picce: *const InitCommonControlsEx) -> i32;
    }

    #[link(name = "dwmapi")]
    extern "system" {
        fn DwmSetWindowAttribute(
            hwnd: Hwnd,
            dw_attribute: u32,
            pv_attribute: *const c_void,
            cb_attribute: u32,
        ) -> i32;
    }

    #[link(name = "user32")]
    extern "system" {
        fn SetProcessDPIAware() -> i32;
        fn AdjustWindowRectEx(lp_rect: *mut Rect, dw_style: u32, b_menu: i32, dw_ex_style: u32) -> i32;
        fn RegisterClassExW(lpwcx: *const WndClassExW) -> u16;
        fn CreateWindowExW(
            dw_ex_style: u32,
            lp_class_name: *const u16,
            lp_window_name: *const u16,
            dw_style: u32,
            x: i32,
            y: i32,
            n_width: i32,
            n_height: i32,
            h_wnd_parent: Hwnd,
            h_menu: Hmenu,
            h_instance: Hinstance,
            lp_param: *mut c_void,
        ) -> Hwnd;
        fn ShowWindow(h_wnd: Hwnd, n_cmd_show: i32) -> i32;
        fn UpdateWindow(h_wnd: Hwnd) -> i32;
        fn InvalidateRect(h_wnd: Hwnd, lp_rect: *const Rect, b_erase: i32) -> i32;
        fn GetMessageW(lp_msg: *mut Msg, h_wnd: Hwnd, min: u32, max: u32) -> i32;
        fn TranslateMessage(lp_msg: *const Msg) -> i32;
        fn DispatchMessageW(lp_msg: *const Msg) -> Lresult;
        fn PostQuitMessage(n_exit_code: i32);
        fn DefWindowProcW(h_wnd: Hwnd, msg: u32, wp: Wparam, lp: Lparam) -> Lresult;
        fn SendMessageW(h_wnd: Hwnd, msg: u32, wp: Wparam, lp: Lparam) -> Lresult;
        fn LoadCursorW(h_instance: Hinstance, lp_cursor_name: *const u16) -> isize;
        fn GetWindowTextW(h_wnd: Hwnd, lp_string: *mut u16, n_max_count: i32) -> i32;
        fn SetWindowTextW(h_wnd: Hwnd, lp_string: *const u16) -> i32;
        fn LoadImageW(hinst: Hinstance, name: *const u16, img_type: u32, cx: i32, cy: i32, fu_load: u32) -> isize;
        fn CreateMenu() -> Hmenu;
        fn AppendMenuW(h_menu: Hmenu, u_flags: u32, u_id_new_item: usize, lp_new_item: *const u16) -> i32;
        fn SetMenu(h_wnd: Hwnd, h_menu: Hmenu) -> i32;
        fn SetTimer(h_wnd: Hwnd, n_id_event: usize, u_elapse: u32, lp_timer_func: *const c_void) -> usize;
        fn FillRect(hdc: Hdc, lprc: *const Rect, hbr: Hbrush) -> i32;
        fn DrawTextW(hdc: Hdc, lpch_text: *const u16, cch_text: i32, lprc: *mut Rect, format: u32) -> i32;
        fn OpenClipboard(h_wnd_new_owner: Hwnd) -> i32;
        fn CloseClipboard() -> i32;
        fn EmptyClipboard() -> i32;
        fn SetClipboardData(u_format: u32, h_mem: isize) -> isize;
        fn GetClipboardData(u_format: u32) -> isize;
    }

    #[link(name = "gdi32")]
    extern "system" {
        fn CreateSolidBrush(color: u32) -> Hbrush;
        fn CreatePen(i_style: i32, c_width: i32, color: u32) -> Hpen;
        fn SelectObject(hdc: Hdc, h: isize) -> isize;
        fn DeleteObject(ho: isize) -> i32;
        fn RoundRect(hdc: Hdc, left: i32, top: i32, right: i32, bottom: i32, width: i32, height: i32) -> i32;
        fn SetTextColor(hdc: Hdc, color: u32) -> u32;
        fn SetBkColor(hdc: Hdc, color: u32) -> u32;
        fn SetBkMode(hdc: Hdc, mode: i32) -> i32;
        fn CreateFontW(
            c_height: i32,
            c_width: i32,
            c_escapement: i32,
            c_orientation: i32,
            c_weight: i32,
            b_italic: u32,
            b_underline: u32,
            b_strike_out: u32,
            i_char_set: u32,
            i_out_precision: u32,
            i_clip_precision: u32,
            i_quality: u32,
            i_pitch_and_family: u32,
            psz_face_name: *const u16,
        ) -> Hfont;
    }

    #[derive(Clone, Copy)]
    struct Placement {
        x: i32,
        y: i32,
        w: i32,
        h: i32,
    }

    #[derive(Clone)]
    enum WidgetKind {
        Text(String, bool),
        Button(String, VoidCallback),
        Input(String),
        Checkbox(String),
        Slider(i32, i32, i32),
        Progress(i32),
        Dropdown(String),
        Panel(String, i32, i32),
        Tabs(String),
        Image(String, i32, i32),
        ListBox(i32, i32),
        TextArea(String, i32, i32),
        LayoutRow,
        LayoutColumn,
    }

    #[derive(Clone)]
    struct WidgetSpec {
        id: i64,
        kind: WidgetKind,
        place: Option<Placement>,
    }

    struct UiState {
        title: String,
        width: i32,
        height: i32,
        bg_colorref: u32,
        surface_colorref: u32,
        bg_brush: Hbrush,
        surface_brush: Hbrush,
        font_ui: Hfont,
        font_bold: Hfont,
        font_mono: Hfont,
        next_widget_id: i64,
        pending_place: Option<Placement>,
        widgets: Vec<WidgetSpec>,
        menu_items: Vec<String>,
        button_callbacks: HashMap<usize, VoidCallback>,
        widget_hwnds: HashMap<i64, Hwnd>,
        hwnd_to_id: HashMap<Hwnd, i64>,
        widget_colors: HashMap<i64, u32>,
        on_init_cb: Option<VoidCallback>,
        timer_ms: u32,
        timer_cb: Option<VoidCallback>,
        int_state: HashMap<String, i64>,
        str_state: HashMap<String, String>,
    }

    static UI_STATE: OnceLock<Mutex<UiState>> = OnceLock::new();

    fn state() -> &'static Mutex<UiState> {
        UI_STATE.get_or_init(|| {
            Mutex::new(UiState {
                title: "AERO Application".to_string(),
                width: 960,
                height: 640,
                bg_colorref: parse_hex_colorref("#0F172A"),
                surface_colorref: parse_hex_colorref("#1E293B"),
                bg_brush: 0,
                surface_brush: 0,
                font_ui: 0,
                font_bold: 0,
                font_mono: 0,
                next_widget_id: 1001,
                pending_place: None,
                widgets: Vec::new(),
                menu_items: Vec::new(),
                button_callbacks: HashMap::new(),
                widget_hwnds: HashMap::new(),
                hwnd_to_id: HashMap::new(),
                widget_colors: HashMap::new(),
                on_init_cb: None,
                timer_ms: 0,
                timer_cb: None,
                int_state: HashMap::new(),
                str_state: HashMap::new(),
            })
        })
    }

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    fn normalize_crlf(s: &str) -> String {
        let mut out = String::with_capacity(s.len() + 32);
        let mut prev_cr = false;
        for ch in s.chars() {
            if ch == '\n' && !prev_cr {
                out.push('\r');
            }
            out.push(ch);
            prev_cr = ch == '\r';
        }
        out
    }

    pub fn parse_hex_colorref(hex: &str) -> u32 {
        let h = hex.trim().trim_start_matches('#');
        if h.len() == 6 {
            if let (Ok(r), Ok(g), Ok(b)) = (
                u32::from_str_radix(&h[0..2], 16),
                u32::from_str_radix(&h[2..4], 16),
                u32::from_str_radix(&h[4..6], 16),
            ) {
                return r | (g << 8) | (b << 16);
            }
        }
        0x002A_170F
    }

    fn is_dark_color(c: u32) -> bool {
        let r = c & 0xFF;
        let g = (c >> 8) & 0xFF;
        let b = (c >> 16) & 0xFF;
        ((r * 299 + g * 587 + b * 114) / 1000) < 128
    }

    fn darken_color(c: u32, delta: u32) -> u32 {
        let r = (c & 0xFF).saturating_sub(delta);
        let g = ((c >> 8) & 0xFF).saturating_sub(delta);
        let b = ((c >> 16) & 0xFF).saturating_sub(delta);
        r | (g << 8) | (b << 16)
    }

    fn lighten_color(c: u32, delta: u32) -> u32 {
        let r = ((c & 0xFF) + delta).min(255);
        let g = (((c >> 8) & 0xFF) + delta).min(255);
        let b = (((c >> 16) & 0xFF) + delta).min(255);
        r | (g << 8) | (b << 16)
    }

    unsafe extern "system" fn wnd_proc(hwnd: Hwnd, msg: u32, wp: Wparam, lp: Lparam) -> Lresult {
        match msg {
            WM_COMMAND => {
                let id = wp & 0xFFFF;
                let notify = (wp >> 16) & 0xFFFF;
                if notify == 0 {
                    let cb = state().lock().unwrap().button_callbacks.get(&id).copied();
                    if let Some(f) = cb {
                        f();
                    }
                }
                0
            }
            WM_TIMER => {
                let cb = state().lock().unwrap().timer_cb;
                if let Some(f) = cb {
                    f();
                }
                0
            }
            WM_DRAWITEM => {
                let dis = &*(lp as *const DrawItemStruct);
                let id = dis.ctl_id as i64;
                let (bg_brush, custom_col, font_ui) = {
                    let g = state().lock().unwrap();
                    (g.bg_brush, g.widget_colors.get(&id).copied(), g.font_ui)
                };
                FillRect(dis.hdc, &dis.rc_item, bg_brush);
                let base_col = custom_col.unwrap_or_else(|| parse_hex_colorref("#253349"));
                let pressed = (dis.item_state & ODS_SELECTED) != 0;
                let fill_col = if pressed { darken_color(base_col, 24) } else { base_col };
                let border_col = lighten_color(base_col, 38);

                let br = CreateSolidBrush(fill_col);
                let pen = CreatePen(PS_SOLID, 1, border_col);
                let old_br = SelectObject(dis.hdc, br);
                let old_pen = SelectObject(dis.hdc, pen);
                let old_font = if font_ui != 0 { SelectObject(dis.hdc, font_ui) } else { 0 };

                RoundRect(
                    dis.hdc,
                    dis.rc_item.left,
                    dis.rc_item.top,
                    dis.rc_item.right,
                    dis.rc_item.bottom,
                    8,
                    8,
                );

                let mut buf = [0u16; 256];
                let len = GetWindowTextW(dis.hwnd_item, buf.as_mut_ptr(), buf.len() as i32);
                if len > 0 {
                    SetBkMode(dis.hdc, TRANSPARENT);
                    SetTextColor(dis.hdc, 0x00FF_FFFF);
                    let mut rc = Rect {
                        left: dis.rc_item.left + 4,
                        top: dis.rc_item.top,
                        right: dis.rc_item.right - 4,
                        bottom: dis.rc_item.bottom,
                    };
                    DrawTextW(dis.hdc, buf.as_ptr(), len, &mut rc, DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX);
                }

                if old_font != 0 { SelectObject(dis.hdc, old_font); }
                SelectObject(dis.hdc, old_pen);
                SelectObject(dis.hdc, old_br);
                DeleteObject(pen);
                DeleteObject(br);
                1
            }
            WM_CTLCOLORSTATIC | WM_CTLCOLORBTN => {
                let hdc = wp as Hdc;
                let ctl_hwnd = lp as Hwnd;
                let (bg_color, brush, custom_fg) = {
                    let g = state().lock().unwrap();
                    let wid = g.hwnd_to_id.get(&ctl_hwnd).copied();
                    let fg = wid.and_then(|id| g.widget_colors.get(&id).copied());
                    (g.bg_colorref, g.bg_brush, fg)
                };
                let fg = custom_fg.unwrap_or_else(|| {
                    if is_dark_color(bg_color) { 0x00F1_F5F9 } else { 0x0018_1A20 }
                });
                SetTextColor(hdc, fg);
                SetBkColor(hdc, bg_color);
                SetBkMode(hdc, OPAQUE);
                brush
            }
            WM_CTLCOLOREDIT | WM_CTLCOLORLISTBOX => {
                let hdc = wp as Hdc;
                let (bg_color, surf_color, surf_brush) = {
                    let g = state().lock().unwrap();
                    (g.bg_colorref, g.surface_colorref, g.surface_brush)
                };
                if is_dark_color(bg_color) {
                    SetTextColor(hdc, 0x00F1_F5F9);
                    SetBkColor(hdc, surf_color);
                    surf_brush
                } else {
                    DefWindowProcW(hwnd, msg, wp, lp)
                }
            }
            WM_DESTROY => {
                PostQuitMessage(0);
                0
            }
            _ => DefWindowProcW(hwnd, msg, wp, lp),
        }
    }

    pub fn begin(title: &str) {
        let mut st = state().lock().unwrap();
        st.title = title.to_string();
        st.width = 960;
        st.height = 640;
        st.bg_colorref = parse_hex_colorref("#0F172A");
        st.surface_colorref = parse_hex_colorref("#1E293B");
        st.next_widget_id = 1001;
        st.pending_place = None;
        st.widgets.clear();
        st.menu_items.clear();
        st.button_callbacks.clear();
        st.widget_hwnds.clear();
        st.hwnd_to_id.clear();
        st.widget_colors.clear();
        st.on_init_cb = None;
        st.timer_ms = 0;
        st.timer_cb = None;
    }

    pub fn set_size(w: i32, h: i32) {
        let mut st = state().lock().unwrap();
        st.width = w.max(320);
        st.height = h.max(200);
    }

    pub fn set_bg(hex: &str) {
        let mut st = state().lock().unwrap();
        st.bg_colorref = parse_hex_colorref(hex);
        if is_dark_color(st.bg_colorref) {
            st.surface_colorref = lighten_color(st.bg_colorref, 18);
        } else {
            st.surface_colorref = 0x00FF_FFFF;
        }
    }

    pub fn set_at(x: i32, y: i32, w: i32, h: i32) {
        state().lock().unwrap().pending_place = Some(Placement { x, y, w, h });
    }

    fn push_widget(kind: WidgetKind) -> i64 {
        let mut st = state().lock().unwrap();
        let id = st.next_widget_id;
        st.next_widget_id += 1;
        let place = st.pending_place.take();
        st.widgets.push(WidgetSpec { id, kind, place });
        id
    }

    pub fn add_text(t: &str, bold: bool) -> i64 { push_widget(WidgetKind::Text(t.to_string(), bold)) }
    pub fn add_button(label: &str, cb: VoidCallback) -> i64 { push_widget(WidgetKind::Button(label.to_string(), cb)) }
    pub fn add_input(placeholder: &str) -> i64 { push_widget(WidgetKind::Input(placeholder.to_string())) }
    pub fn add_checkbox(label: &str) -> i64 { push_widget(WidgetKind::Checkbox(label.to_string())) }
    pub fn add_slider(min: i32, max: i32, initial: i32) -> i64 { push_widget(WidgetKind::Slider(min, max, initial)) }
    pub fn add_progress(percent: i32) -> i64 { push_widget(WidgetKind::Progress(percent)) }
    pub fn add_dropdown(csv: &str) -> i64 { push_widget(WidgetKind::Dropdown(csv.to_string())) }
    pub fn add_panel(title: &str, w: i32, h: i32) -> i64 { push_widget(WidgetKind::Panel(title.to_string(), w, h)) }
    pub fn add_tabs(csv: &str) -> i64 { push_widget(WidgetKind::Tabs(csv.to_string())) }
    pub fn add_image(bmp_path: &str, w: i32, h: i32) -> i64 { push_widget(WidgetKind::Image(bmp_path.to_string(), w, h)) }
    pub fn add_listbox(w: i32, h: i32) -> i64 { push_widget(WidgetKind::ListBox(w, h)) }
    pub fn add_textarea(text: &str, w: i32, h: i32) -> i64 { push_widget(WidgetKind::TextArea(text.to_string(), w, h)) }

    pub fn add_menu(label: &str) { state().lock().unwrap().menu_items.push(label.to_string()); }
    pub fn layout_row() { let _ = push_widget(WidgetKind::LayoutRow); }
    pub fn layout_column() { let _ = push_widget(WidgetKind::LayoutColumn); }

    pub fn set_on_init(cb: VoidCallback) { state().lock().unwrap().on_init_cb = Some(cb); }
    pub fn set_timer_cb(ms: i32, cb: VoidCallback) {
        let mut st = state().lock().unwrap();
        st.timer_ms = ms.max(100) as u32;
        st.timer_cb = Some(cb);
    }

    pub fn set_color(id: i64, hex: &str) {
        let col = parse_hex_colorref(hex);
        let hwnd = {
            let mut st = state().lock().unwrap();
            st.widget_colors.insert(id, col);
            st.widget_hwnds.get(&id).copied().unwrap_or(0)
        };
        if hwnd != 0 {
            unsafe {
                InvalidateRect(hwnd, ptr::null(), 1);
                UpdateWindow(hwnd);
            }
        }
    }

    pub fn set_visible(id: i64, vis: bool) {
        let hwnd = state().lock().unwrap().widget_hwnds.get(&id).copied().unwrap_or(0);
        if hwnd != 0 {
            unsafe { ShowWindow(hwnd, if vis { SW_SHOW } else { SW_HIDE }); }
        }
    }

    pub fn read_input_value(id: i64) -> String {
        let hwnd = state().lock().unwrap().widget_hwnds.get(&id).copied().unwrap_or(0);
        if hwnd == 0 { return String::new(); }
        let mut buf = vec![0u16; 2048];
        let len = unsafe { GetWindowTextW(hwnd, buf.as_mut_ptr(), buf.len() as i32) };
        if len > 0 { String::from_utf16_lossy(&buf[..len as usize]) } else { String::new() }
    }

    pub fn read_slider_value(id: i64) -> i64 {
        let hwnd = state().lock().unwrap().widget_hwnds.get(&id).copied().unwrap_or(0);
        if hwnd == 0 { return 0; }
        unsafe { SendMessageW(hwnd, TBM_GETPOS, 0, 0) as i64 }
    }

    pub fn read_checkbox_value(id: i64) -> bool {
        let hwnd = state().lock().unwrap().widget_hwnds.get(&id).copied().unwrap_or(0);
        if hwnd == 0 { return false; }
        unsafe { SendMessageW(hwnd, BM_GETCHECK, 0, 0) != 0 }
    }

    pub fn read_dropdown_index(id: i64) -> i64 {
        let hwnd = state().lock().unwrap().widget_hwnds.get(&id).copied().unwrap_or(0);
        if hwnd == 0 { return -1; }
        unsafe { SendMessageW(hwnd, CB_GETCURSEL, 0, 0) as i64 }
    }

    pub fn listbox_clear(id: i64) {
        let hwnd = state().lock().unwrap().widget_hwnds.get(&id).copied().unwrap_or(0);
        if hwnd != 0 { unsafe { SendMessageW(hwnd, LB_RESETCONTENT, 0, 0); } }
    }

    pub fn listbox_add(id: i64, text: &str) {
        let hwnd = state().lock().unwrap().widget_hwnds.get(&id).copied().unwrap_or(0);
        if hwnd != 0 {
            let w = wide(text);
            unsafe { SendMessageW(hwnd, LB_ADDSTRING, 0, w.as_ptr() as Lparam); }
        }
    }

    pub fn listbox_selected(id: i64) -> i64 {
        let hwnd = state().lock().unwrap().widget_hwnds.get(&id).copied().unwrap_or(0);
        if hwnd == 0 { return -1; }
        unsafe { SendMessageW(hwnd, LB_GETCURSEL, 0, 0) as i64 }
    }

    pub fn listbox_select(id: i64, idx: i32) {
        let hwnd = state().lock().unwrap().widget_hwnds.get(&id).copied().unwrap_or(0);
        if hwnd != 0 { unsafe { SendMessageW(hwnd, LB_SETCURSEL, idx as Wparam, 0); } }
    }

    pub fn update_text(id: i64, text: &str) {
        let hwnd = state().lock().unwrap().widget_hwnds.get(&id).copied().unwrap_or(0);
        if hwnd != 0 {
            let norm = normalize_crlf(text);
            let w = wide(&norm);
            unsafe {
                SetWindowTextW(hwnd, w.as_ptr());
                InvalidateRect(hwnd, ptr::null(), 1);
            }
        }
    }

    pub fn update_progress(id: i64, percent: i32) {
        let hwnd = state().lock().unwrap().widget_hwnds.get(&id).copied().unwrap_or(0);
        if hwnd != 0 {
            unsafe { SendMessageW(hwnd, PBM_SETPOS, percent.clamp(0, 100) as Wparam, 0); }
        }
    }

    pub fn state_set_i64(k: &str, v: i64) { state().lock().unwrap().int_state.insert(k.to_string(), v); }
    pub fn state_get_i64(k: &str) -> i64 { state().lock().unwrap().int_state.get(k).copied().unwrap_or(0) }
    pub fn state_set_str(k: &str, v: &str) { state().lock().unwrap().str_state.insert(k.to_string(), v.to_string()); }
    pub fn state_get_str(k: &str) -> String { state().lock().unwrap().str_state.get(k).cloned().unwrap_or_default() }

    pub fn clipboard_set(text: &str) -> bool {
        const CF_UNICODETEXT: u32 = 13;
        const GMEM_MOVEABLE: u32 = 0x0002;
        let w = wide(text);
        let byte_len = w.len() * std::mem::size_of::<u16>();
        unsafe {
            if OpenClipboard(0) == 0 {
                return false;
            }
            EmptyClipboard();
            let hmem = GlobalAlloc(GMEM_MOVEABLE, byte_len);
            if hmem == 0 {
                CloseClipboard();
                return false;
            }
            let ptr = GlobalLock(hmem) as *mut u16;
            if ptr.is_null() {
                GlobalFree(hmem);
                CloseClipboard();
                return false;
            }
            std::ptr::copy_nonoverlapping(w.as_ptr(), ptr, w.len());
            GlobalUnlock(hmem);
            let res = SetClipboardData(CF_UNICODETEXT, hmem);
            if res == 0 {
                GlobalFree(hmem);
            }
            CloseClipboard();
            res != 0
        }
    }

    pub fn clipboard_get() -> String {
        const CF_UNICODETEXT: u32 = 13;
        #[link(name = "kernel32")]
        extern "system" {
            fn GlobalSize(hmem: isize) -> usize;
        }
        unsafe {
            if OpenClipboard(0) == 0 {
                return String::new();
            }
            let hmem = GetClipboardData(CF_UNICODETEXT);
            if hmem == 0 {
                CloseClipboard();
                return String::new();
            }
            let max_u16 = (GlobalSize(hmem) / 2).min(65536);
            let ptr = GlobalLock(hmem) as *const u16;
            if ptr.is_null() || max_u16 == 0 {
                if !ptr.is_null() {
                    GlobalUnlock(hmem);
                }
                CloseClipboard();
                return String::new();
            }
            let mut len = 0usize;
            while len < max_u16 && *ptr.add(len) != 0 {
                len += 1;
            }
            let slice = std::slice::from_raw_parts(ptr, len);
            let out = String::from_utf16_lossy(slice);
            GlobalUnlock(hmem);
            CloseClipboard();
            out
        }
    }

    unsafe fn make_font(face: &str, height: i32, weight: i32) -> Hfont {
        let wf = wide(face);
        CreateFontW(-height, 0, 0, 0, weight, 0, 0, 0, 1, 0, 0, 5, 0, wf.as_ptr())
    }

    pub fn run_event_loop() {
        unsafe {
            SetProcessDPIAware();
            let icc = InitCommonControlsEx {
                dw_size: std::mem::size_of::<InitCommonControlsEx>() as u32,
                dw_icc: 0x0000_FFFF,
            };
            InitCommonControlsEx(&icc);

            let hinst = GetModuleHandleW(ptr::null());
            let class_name = wide("AERO_NativeWindowClass_v3");

            let font_ui = make_font("Segoe UI", 15, 400);
            let font_bold = make_font("Segoe UI", 16, 700);
            let font_mono = make_font("Consolas", 14, 400);

            let (title, width, height, bg_brush, dark_mode, widgets, menu_items, on_init, timer_ms) = {
                let mut st = state().lock().unwrap();
                st.bg_brush = CreateSolidBrush(st.bg_colorref);
                st.surface_brush = CreateSolidBrush(st.surface_colorref);
                st.font_ui = font_ui;
                st.font_bold = font_bold;
                st.font_mono = font_mono;
                (
                    st.title.clone(),
                    st.width,
                    st.height,
                    st.bg_brush,
                    is_dark_color(st.bg_colorref),
                    st.widgets.clone(),
                    st.menu_items.clone(),
                    st.on_init_cb,
                    st.timer_ms,
                )
            };

            let icon_big = LoadImageW(hinst, 1 as *const u16, IMAGE_ICON, 32, 32, LR_SHARED);
            let icon_sm = LoadImageW(hinst, 1 as *const u16, IMAGE_ICON, 16, 16, LR_SHARED);

            let wc = WndClassExW {
                cb_size: std::mem::size_of::<WndClassExW>() as u32,
                style: 0,
                lpfn_wnd_proc: wnd_proc,
                cb_cls_extra: 0,
                cb_wnd_extra: 0,
                h_instance: hinst,
                h_icon: icon_big,
                h_cursor: LoadCursorW(0, 32512 as *const u16),
                hbr_background: bg_brush,
                lpsz_menu_name: ptr::null(),
                lpsz_class_name: class_name.as_ptr(),
                h_icon_sm: icon_sm,
            };
            RegisterClassExW(&wc);

            let win_style = WS_OVERLAPPEDWINDOW | WS_VISIBLE | WS_CLIPCHILDREN;
            let mut adj = Rect { left: 0, top: 0, right: width, bottom: height };
            AdjustWindowRectEx(&mut adj, win_style, if menu_items.is_empty() { 0 } else { 1 }, 0);
            let outer_w = adj.right - adj.left;
            let outer_h = adj.bottom - adj.top;

            let w_title = wide(&title);
            let hwnd = CreateWindowExW(
                0,
                class_name.as_ptr(),
                w_title.as_ptr(),
                win_style,
                CW_USEDEFAULT,
                CW_USEDEFAULT,
                outer_w,
                outer_h,
                0,
                0,
                hinst,
                ptr::null_mut(),
            );
            if hwnd == 0 {
                return;
            }

            if dark_mode {
                let on: i32 = 1;
                let _ = DwmSetWindowAttribute(hwnd, 20, &on as *const i32 as *const c_void, 4);
            }

            if !menu_items.is_empty() {
                let hmenu = CreateMenu();
                for (idx, m) in menu_items.iter().enumerate() {
                    let wm = wide(m);
                    AppendMenuW(hmenu, MF_STRING, 5000 + idx, wm.as_ptr());
                }
                SetMenu(hwnd, hmenu);
            }

            let mut x = 24;
            let mut y = 20;
            let mut horizontal = false;
            let mut row_max_h = 0;

            let advance = |x: &mut i32, y: &mut i32, row_max_h: &mut i32, w: i32, h: i32, horiz: bool| {
                if horiz {
                    *x += w + 12;
                    if h > *row_max_h { *row_max_h = h; }
                } else {
                    *x = 24;
                    *y += h + 10;
                }
            };

            let register_ctl = |id: i64, ctl: Hwnd| {
                let mut st = state().lock().unwrap();
                st.widget_hwnds.insert(id, ctl);
                st.hwnd_to_id.insert(ctl, id);
            };

            for w in widgets {
                let id = w.id;
                let has_explicit = w.place.is_some();
                let rect_for = |def_w: i32, def_h: i32| -> (i32, i32, i32, i32) {
                    if let Some(p) = w.place {
                        (p.x, p.y, p.w, p.h)
                    } else {
                        (x, y, def_w, def_h)
                    }
                };
                match w.kind {
                    WidgetKind::LayoutRow => { horizontal = true; row_max_h = 0; }
                    WidgetKind::LayoutColumn => {
                        if horizontal && row_max_h > 0 { y += row_max_h + 10; }
                        horizontal = false; x = 24; row_max_h = 0;
                    }
                    WidgetKind::Text(txt, bold) => {
                        let (wx, wy, ww, wh) = rect_for(if horizontal { 180 } else { width - 64 }, 24);
                        let cls = wide("STATIC");
                        let cap = wide(&txt);
                        let ctl = CreateWindowExW(0, cls.as_ptr(), cap.as_ptr(), WS_CHILD | WS_VISIBLE | SS_CENTERIMAGE | SS_NOPREFIX, wx, wy, ww, wh, hwnd, id as Hmenu, hinst, ptr::null_mut());
                        SendMessageW(ctl, WM_SETFONT, (if bold { font_bold } else { font_ui }) as Wparam, 1);
                        register_ctl(id, ctl);
                        if !has_explicit { advance(&mut x, &mut y, &mut row_max_h, ww, wh, horizontal); }
                    }
                    WidgetKind::Button(label, cb) => {
                        state().lock().unwrap().button_callbacks.insert(id as usize, cb);
                        let (wx, wy, ww, wh) = rect_for(150, 32);
                        let cls = wide("BUTTON");
                        let cap = wide(&label);
                        let ctl = CreateWindowExW(0, cls.as_ptr(), cap.as_ptr(), WS_CHILD | WS_VISIBLE | WS_TABSTOP | BS_OWNERDRAW, wx, wy, ww, wh, hwnd, id as Hmenu, hinst, ptr::null_mut());
                        SendMessageW(ctl, WM_SETFONT, font_ui as Wparam, 1);
                        register_ctl(id, ctl);
                        if !has_explicit { advance(&mut x, &mut y, &mut row_max_h, ww, wh, horizontal); }
                    }
                    WidgetKind::Input(ph) => {
                        let (wx, wy, ww, wh) = rect_for(240, 28);
                        let cls = wide("EDIT");
                        let cap = wide(&ph);
                        let ctl = CreateWindowExW(0, cls.as_ptr(), cap.as_ptr(), WS_CHILD | WS_VISIBLE | WS_BORDER | WS_TABSTOP | ES_AUTOHSCROLL, wx, wy, ww, wh, hwnd, id as Hmenu, hinst, ptr::null_mut());
                        SendMessageW(ctl, WM_SETFONT, font_ui as Wparam, 1);
                        register_ctl(id, ctl);
                        if !has_explicit { advance(&mut x, &mut y, &mut row_max_h, ww, wh, horizontal); }
                    }
                    WidgetKind::Checkbox(label) => {
                        let (wx, wy, ww, wh) = rect_for(220, 24);
                        let cls = wide("BUTTON");
                        let cap = wide(&label);
                        let ctl = CreateWindowExW(0, cls.as_ptr(), cap.as_ptr(), WS_CHILD | WS_VISIBLE | WS_TABSTOP | BS_AUTOCHECKBOX, wx, wy, ww, wh, hwnd, id as Hmenu, hinst, ptr::null_mut());
                        SendMessageW(ctl, WM_SETFONT, font_ui as Wparam, 1);
                        register_ctl(id, ctl);
                        if !has_explicit { advance(&mut x, &mut y, &mut row_max_h, ww, wh, horizontal); }
                    }
                    WidgetKind::Slider(min_v, max_v, init_v) => {
                        let (wx, wy, ww, wh) = rect_for(260, 30);
                        let cls = wide("msctls_trackbar32");
                        let cap = wide("");
                        let ctl = CreateWindowExW(0, cls.as_ptr(), cap.as_ptr(), WS_CHILD | WS_VISIBLE | WS_TABSTOP, wx, wy, ww, wh, hwnd, id as Hmenu, hinst, ptr::null_mut());
                        let range_lp = ((max_v as u16 as usize) << 16) | (min_v as u16 as usize);
                        SendMessageW(ctl, TBM_SETRANGE, 1, range_lp as Lparam);
                        SendMessageW(ctl, TBM_SETPOS, 1, init_v as Lparam);
                        register_ctl(id, ctl);
                        if !has_explicit { advance(&mut x, &mut y, &mut row_max_h, ww, wh, horizontal); }
                    }
                    WidgetKind::Progress(pct) => {
                        let (wx, wy, ww, wh) = rect_for(260, 22);
                        let cls = wide("msctls_progress32");
                        let cap = wide("");
                        let ctl = CreateWindowExW(0, cls.as_ptr(), cap.as_ptr(), WS_CHILD | WS_VISIBLE, wx, wy, ww, wh, hwnd, id as Hmenu, hinst, ptr::null_mut());
                        SendMessageW(ctl, PBM_SETPOS, pct.clamp(0, 100) as Wparam, 0);
                        register_ctl(id, ctl);
                        if !has_explicit { advance(&mut x, &mut y, &mut row_max_h, ww, wh, horizontal); }
                    }
                    WidgetKind::Dropdown(csv) => {
                        let (wx, wy, ww, wh) = rect_for(220, 160);
                        let cls = wide("COMBOBOX");
                        let cap = wide("");
                        let ctl = CreateWindowExW(0, cls.as_ptr(), cap.as_ptr(), WS_CHILD | WS_VISIBLE | WS_VSCROLL | CBS_DROPDOWNLIST, wx, wy, ww, wh, hwnd, id as Hmenu, hinst, ptr::null_mut());
                        SendMessageW(ctl, WM_SETFONT, font_ui as Wparam, 1);
                        for part in csv.split(',') {
                            let wp = wide(part.trim());
                            SendMessageW(ctl, CB_ADDSTRING, 0, wp.as_ptr() as Lparam);
                        }
                        SendMessageW(ctl, CB_SETCURSEL, 0, 0);
                        register_ctl(id, ctl);
                        if !has_explicit { advance(&mut x, &mut y, &mut row_max_h, ww, 28, horizontal); }
                    }
                    WidgetKind::Panel(label, pw, ph) => {
                        let (wx, wy, ww, wh) = rect_for(pw.max(120), ph.max(60));
                        let cls = wide("BUTTON");
                        let cap = wide(&label);
                        let ctl = CreateWindowExW(0, cls.as_ptr(), cap.as_ptr(), WS_CHILD | WS_VISIBLE | BS_GROUPBOX, wx, wy, ww, wh, hwnd, id as Hmenu, hinst, ptr::null_mut());
                        SendMessageW(ctl, WM_SETFONT, font_bold as Wparam, 1);
                        register_ctl(id, ctl);
                        if !has_explicit { advance(&mut x, &mut y, &mut row_max_h, ww, wh, horizontal); }
                    }
                    WidgetKind::Tabs(csv) => {
                        let (wx, wy, ww, wh) = rect_for(360, 32);
                        let cls = wide("SysTabControl32");
                        let cap = wide("");
                        let ctl = CreateWindowExW(0, cls.as_ptr(), cap.as_ptr(), WS_CHILD | WS_VISIBLE, wx, wy, ww, wh, hwnd, id as Hmenu, hinst, ptr::null_mut());
                        SendMessageW(ctl, WM_SETFONT, font_ui as Wparam, 1);
                        for (idx, tab) in csv.split(',').enumerate() {
                            let mut wt = wide(tab.trim());
                            let item = TcItemW { mask: TCIF_TEXT, dw_state: 0, dw_state_mask: 0, psz_text: wt.as_mut_ptr(), cch_text_max: wt.len() as i32, i_image: -1, l_param: 0 };
                            SendMessageW(ctl, TCM_INSERTITEMW, idx, &item as *const TcItemW as Lparam);
                        }
                        register_ctl(id, ctl);
                        if !has_explicit { advance(&mut x, &mut y, &mut row_max_h, ww, wh, horizontal); }
                    }
                    WidgetKind::Image(path_str, iw, ih) => {
                        let (wx, wy, ww, wh) = rect_for(iw.max(16), ih.max(16));
                        let cls = wide("STATIC");
                        let cap = wide("");
                        let ctl = CreateWindowExW(0, cls.as_ptr(), cap.as_ptr(), WS_CHILD | WS_VISIBLE | SS_BITMAP, wx, wy, ww, wh, hwnd, id as Hmenu, hinst, ptr::null_mut());
                        let wp = wide(&path_str);
                        let hbmp = LoadImageW(0, wp.as_ptr(), IMAGE_BITMAP, ww, wh, LR_LOADFROMFILE);
                        if hbmp != 0 { SendMessageW(ctl, STM_SETIMAGE, IMAGE_BITMAP as Wparam, hbmp); }
                        register_ctl(id, ctl);
                        if !has_explicit { advance(&mut x, &mut y, &mut row_max_h, ww, wh, horizontal); }
                    }
                    WidgetKind::ListBox(lw, lh) => {
                        let (wx, wy, ww, wh) = rect_for(lw.max(160), lh.max(100));
                        let cls = wide("LISTBOX");
                        let cap = wide("");
                        let ctl = CreateWindowExW(0, cls.as_ptr(), cap.as_ptr(), WS_CHILD | WS_VISIBLE | WS_BORDER | WS_VSCROLL | WS_TABSTOP | LBS_NOTIFY | LBS_NOINTEGRALHEIGHT, wx, wy, ww, wh, hwnd, id as Hmenu, hinst, ptr::null_mut());
                        SendMessageW(ctl, WM_SETFONT, font_mono as Wparam, 1);
                        register_ctl(id, ctl);
                        if !has_explicit { advance(&mut x, &mut y, &mut row_max_h, ww, wh, horizontal); }
                    }
                    WidgetKind::TextArea(txt, tw, th) => {
                        let (wx, wy, ww, wh) = rect_for(tw.max(200), th.max(100));
                        let cls = wide("EDIT");
                        let cap = wide(&normalize_crlf(&txt));
                        let ctl = CreateWindowExW(0, cls.as_ptr(), cap.as_ptr(), WS_CHILD | WS_VISIBLE | WS_BORDER | WS_VSCROLL | WS_HSCROLL | ES_MULTILINE | ES_AUTOVSCROLL | ES_READONLY, wx, wy, ww, wh, hwnd, id as Hmenu, hinst, ptr::null_mut());
                        SendMessageW(ctl, WM_SETFONT, font_mono as Wparam, 1);
                        register_ctl(id, ctl);
                        if !has_explicit { advance(&mut x, &mut y, &mut row_max_h, ww, wh, horizontal); }
                    }
                }
            }

            if let Some(init_fn) = on_init {
                init_fn();
            }
            if timer_ms > 0 {
                SetTimer(hwnd, 9001, timer_ms, ptr::null());
            }

            ShowWindow(hwnd, SW_SHOW);
            UpdateWindow(hwnd);

            if let Ok(ms_str) = std::env::var("AERO_UI_AUTOCLOSE_MS") {
                if let Ok(ms) = ms_str.parse::<u64>() {
                    std::thread::spawn(move || {
                        std::thread::sleep(Duration::from_millis(ms));
                        std::process::exit(0);
                    });
                }
            }

            let mut msg: Msg = std::mem::zeroed();
            while GetMessageW(&mut msg, 0, 0, 0) > 0 {
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
    }
}

#[no_mangle] pub unsafe extern "C" fn aero_ui_window_begin(title: *const c_char) { #[cfg(windows)] win_ui::begin(cstr_to_str(title)); }
#[no_mangle] pub extern "C" fn aero_ui_size(w: c_int, h: c_int) { #[cfg(windows)] win_ui::set_size(w, h); }
#[no_mangle] pub unsafe extern "C" fn aero_ui_background(hex: *const c_char) { #[cfg(windows)] win_ui::set_bg(cstr_to_str(hex)); }
#[no_mangle] pub extern "C" fn aero_ui_at(x: c_int, y: c_int, w: c_int, h: c_int) { #[cfg(windows)] win_ui::set_at(x, y, w, h); }
#[no_mangle] pub unsafe extern "C" fn aero_ui_text(text: *const c_char) -> i64 { #[cfg(windows)] { win_ui::add_text(cstr_to_str(text), false) } #[cfg(not(windows))] { 0 } }
#[no_mangle] pub unsafe extern "C" fn aero_ui_heading(text: *const c_char) -> i64 { #[cfg(windows)] { win_ui::add_text(cstr_to_str(text), true) } #[cfg(not(windows))] { 0 } }
#[no_mangle] pub unsafe extern "C" fn aero_ui_button(label: *const c_char, callback: *const c_void) {
    #[cfg(windows)]
    if !callback.is_null() {
        let cb: extern "C" fn() = std::mem::transmute(callback);
        let _ = win_ui::add_button(cstr_to_str(label), cb);
    }
}
#[no_mangle] pub unsafe extern "C" fn aero_ui_btn(label: *const c_char, callback: *const c_void) -> i64 {
    #[cfg(windows)]
    if !callback.is_null() {
        let cb: extern "C" fn() = std::mem::transmute(callback);
        return win_ui::add_button(cstr_to_str(label), cb);
    }
    0
}
#[no_mangle] pub unsafe extern "C" fn aero_ui_input(placeholder: *const c_char) -> i64 { #[cfg(windows)] { win_ui::add_input(cstr_to_str(placeholder)) } #[cfg(not(windows))] { 0 } }
#[no_mangle] pub unsafe extern "C" fn aero_ui_checkbox(label: *const c_char) -> i64 { #[cfg(windows)] { win_ui::add_checkbox(cstr_to_str(label)) } #[cfg(not(windows))] { 0 } }
#[no_mangle] pub extern "C" fn aero_ui_slider(min_v: c_int, max_v: c_int, init_v: c_int) -> i64 { #[cfg(windows)] { win_ui::add_slider(min_v, max_v, init_v) } #[cfg(not(windows))] { 0 } }
#[no_mangle] pub extern "C" fn aero_ui_progress(pct: c_int) -> i64 { #[cfg(windows)] { win_ui::add_progress(pct) } #[cfg(not(windows))] { 0 } }
#[no_mangle] pub unsafe extern "C" fn aero_ui_dropdown(csv: *const c_char) -> i64 { #[cfg(windows)] { win_ui::add_dropdown(cstr_to_str(csv)) } #[cfg(not(windows))] { 0 } }
#[no_mangle] pub unsafe extern "C" fn aero_ui_panel(title: *const c_char, w: c_int, h: c_int) -> i64 { #[cfg(windows)] { win_ui::add_panel(cstr_to_str(title), w, h) } #[cfg(not(windows))] { 0 } }
#[no_mangle] pub unsafe extern "C" fn aero_ui_tabs(csv: *const c_char) -> i64 { #[cfg(windows)] { win_ui::add_tabs(cstr_to_str(csv)) } #[cfg(not(windows))] { 0 } }
#[no_mangle] pub unsafe extern "C" fn aero_ui_image(path: *const c_char, w: c_int, h: c_int) -> i64 { #[cfg(windows)] { win_ui::add_image(cstr_to_str(path), w, h) } #[cfg(not(windows))] { 0 } }
#[no_mangle] pub extern "C" fn aero_ui_listbox(w: c_int, h: c_int) -> i64 { #[cfg(windows)] { win_ui::add_listbox(w, h) } #[cfg(not(windows))] { 0 } }
#[no_mangle] pub unsafe extern "C" fn aero_ui_textarea(text: *const c_char, w: c_int, h: c_int) -> i64 { #[cfg(windows)] { win_ui::add_textarea(cstr_to_str(text), w, h) } #[cfg(not(windows))] { 0 } }
#[no_mangle] pub unsafe extern "C" fn aero_ui_menu(label: *const c_char) { #[cfg(windows)] win_ui::add_menu(cstr_to_str(label)); }
#[no_mangle] pub extern "C" fn aero_ui_row() { #[cfg(windows)] win_ui::layout_row(); }
#[no_mangle] pub extern "C" fn aero_ui_column() { #[cfg(windows)] win_ui::layout_column(); }
#[no_mangle] pub extern "C" fn aero_ui_input_value(id: i64) -> *mut c_char { #[cfg(windows)] { alloc_cstr(&win_ui::read_input_value(id)) } #[cfg(not(windows))] { alloc_cstr("") } }
#[no_mangle] pub extern "C" fn aero_ui_slider_value(id: i64) -> i64 { #[cfg(windows)] { win_ui::read_slider_value(id) } #[cfg(not(windows))] { 0 } }
#[no_mangle] pub extern "C" fn aero_ui_checkbox_value(id: i64) -> bool { #[cfg(windows)] { win_ui::read_checkbox_value(id) } #[cfg(not(windows))] { false } }
#[no_mangle] pub extern "C" fn aero_ui_dropdown_index(id: i64) -> i64 { #[cfg(windows)] { win_ui::read_dropdown_index(id) } #[cfg(not(windows))] { -1 } }
#[no_mangle] pub extern "C" fn aero_ui_listbox_clear(id: i64) { #[cfg(windows)] win_ui::listbox_clear(id); }
#[no_mangle] pub unsafe extern "C" fn aero_ui_listbox_add(id: i64, text: *const c_char) { #[cfg(windows)] win_ui::listbox_add(id, cstr_to_str(text)); }
#[no_mangle] pub extern "C" fn aero_ui_listbox_selected(id: i64) -> i64 { #[cfg(windows)] { win_ui::listbox_selected(id) } #[cfg(not(windows))] { -1 } }
#[no_mangle] pub extern "C" fn aero_ui_listbox_select(id: i64, idx: c_int) { #[cfg(windows)] win_ui::listbox_select(id, idx); }
#[no_mangle] pub unsafe extern "C" fn aero_ui_set_text(id: i64, text: *const c_char) { #[cfg(windows)] win_ui::update_text(id, cstr_to_str(text)); }
#[no_mangle] pub extern "C" fn aero_ui_set_progress(id: i64, pct: c_int) { #[cfg(windows)] win_ui::update_progress(id, pct); }
#[no_mangle] pub extern "C" fn aero_ui_set_visible(id: i64, vis: bool) { #[cfg(windows)] win_ui::set_visible(id, vis); }
#[no_mangle] pub unsafe extern "C" fn aero_ui_set_color(id: i64, hex: *const c_char) { #[cfg(windows)] win_ui::set_color(id, cstr_to_str(hex)); }
#[no_mangle] pub unsafe extern "C" fn aero_ui_on_init(cb: *const c_void) {
    #[cfg(windows)]
    if !cb.is_null() {
        let f: extern "C" fn() = std::mem::transmute(cb);
        win_ui::set_on_init(f);
    }
}
#[no_mangle] pub unsafe extern "C" fn aero_ui_set_timer(ms: c_int, cb: *const c_void) {
    #[cfg(windows)]
    if !cb.is_null() {
        let f: extern "C" fn() = std::mem::transmute(cb);
        win_ui::set_timer_cb(ms, f);
    }
}
#[no_mangle] pub unsafe extern "C" fn aero_ui_state_set(k: *const c_char, v: i64) { #[cfg(windows)] win_ui::state_set_i64(cstr_to_str(k), v); }
#[no_mangle] pub unsafe extern "C" fn aero_ui_state_get(k: *const c_char) -> i64 { #[cfg(windows)] { win_ui::state_get_i64(cstr_to_str(k)) } #[cfg(not(windows))] { 0 } }
#[no_mangle] pub unsafe extern "C" fn aero_ui_state_set_str(k: *const c_char, v: *const c_char) { #[cfg(windows)] win_ui::state_set_str(cstr_to_str(k), cstr_to_str(v)); }
#[no_mangle] pub unsafe extern "C" fn aero_ui_state_get_str(k: *const c_char) -> *mut c_char { #[cfg(windows)] { alloc_cstr(&win_ui::state_get_str(cstr_to_str(k))) } #[cfg(not(windows))] { alloc_cstr("") } }
#[no_mangle] pub unsafe extern "C" fn aero_ui_clipboard_set(text: *const c_char) -> bool { #[cfg(windows)] { win_ui::clipboard_set(cstr_to_str(text)) } #[cfg(not(windows))] { false } }
#[no_mangle] pub extern "C" fn aero_ui_clipboard_get() -> *mut c_char { #[cfg(windows)] { alloc_cstr(&win_ui::clipboard_get()) } #[cfg(not(windows))] { alloc_cstr("") } }
#[no_mangle] pub extern "C" fn aero_ui_window_run() { #[cfg(windows)] win_ui::run_event_loop(); }
