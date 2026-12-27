use std::collections::HashMap;
use std::fs;
use std::os::raw::{c_char, c_void};
use std::ptr;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Mutex, OnceLock};

use crate::cstr_to_str;

static NEXT_CANVAS: AtomicI64 = AtomicI64::new(1);

// ============================================================================
// 1. GRAPHICS: 2D Software Canvas + LIVE Win32 Screen Framebuffer Window + BMP
// ============================================================================

struct Canvas {
    width: usize,
    height: usize,
    /// Native Windows 32-bit BGRA/XRGB pixel layout (`0x00RRGGBB` on little-endian x86_64)
    /// Compatible directly with `StretchDIBits` with zero byte-swapping per frame.
    pixels: Vec<u32>,
    hwnd: isize,
    frames_presented: u64,
}

#[derive(Default, Clone)]
struct WinTracker {
    open: bool,
    mouse_x: i32,
    mouse_y: i32,
    mouse_down: bool,
    typed: String,
}

static CANVASES: OnceLock<Mutex<HashMap<i64, Canvas>>> = OnceLock::new();
static WIN_TRACKERS: OnceLock<Mutex<HashMap<isize, WinTracker>>> = OnceLock::new();
static GFX_CLASS_REGISTERED: OnceLock<bool> = OnceLock::new();

fn canvases() -> &'static Mutex<HashMap<i64, Canvas>> {
    CANVASES.get_or_init(|| Mutex::new(HashMap::new()))
}

fn trackers() -> &'static Mutex<HashMap<isize, WinTracker>> {
    WIN_TRACKERS.get_or_init(|| Mutex::new(HashMap::new()))
}

pub(crate) fn with_canvas_pixels<F: FnOnce(usize, usize, &mut [u32])>(id: i64, f: F) {
    if let Some(c) = canvases().lock().unwrap().get_mut(&id) {
        f(c.width, c.height, &mut c.pixels);
    }
}

#[inline]
fn pack_rgb(r: u8, g: u8, b: u8) -> u32 {
    ((r as u32) << 16) | ((g as u32) << 8) | (b as u32)
}

fn parse_hex_u32(hex: &str) -> u32 {
    let h = hex.trim().trim_start_matches('#');
    if h.len() == 6 {
        if let (Ok(r), Ok(g), Ok(b)) = (
            u8::from_str_radix(&h[0..2], 16),
            u8::from_str_radix(&h[2..4], 16),
            u8::from_str_radix(&h[4..6], 16),
        ) {
            return pack_rgb(r, g, b);
        }
    }
    0x00FF_FFFF
}

// Compact 5x7 ASCII + Turkish bitmap pixel font (each row uses lower 5 bits, MSB = left pixel)
fn glyph_5x7(ch: char) -> [u8; 7] {
    match ch {
        'Ç' | 'ç' => return [0x0E, 0x11, 0x10, 0x10, 0x11, 0x0E, 0x04],
        'Ğ' | 'ğ' => return [0x0A, 0x0E, 0x10, 0x10, 0x17, 0x11, 0x0F],
        'İ' => return [0x04, 0x00, 0x0E, 0x04, 0x04, 0x04, 0x0E],
        'ı' => return [0x0E, 0x04, 0x04, 0x04, 0x04, 0x04, 0x0E],
        'Ö' | 'ö' => return [0x0A, 0x00, 0x0E, 0x11, 0x11, 0x11, 0x0E],
        'Ş' | 'ş' => return [0x0F, 0x10, 0x0E, 0x01, 0x1E, 0x04, 0x04],
        'Ü' | 'ü' => return [0x0A, 0x00, 0x11, 0x11, 0x11, 0x11, 0x0E],
        _ => {}
    }
    match ch.to_ascii_uppercase() {
        'A' => [0x0E, 0x11, 0x11, 0x1F, 0x11, 0x11, 0x11],
        'B' => [0x1E, 0x11, 0x11, 0x1E, 0x11, 0x11, 0x1E],
        'C' => [0x0E, 0x11, 0x10, 0x10, 0x10, 0x11, 0x0E],
        'D' => [0x1C, 0x12, 0x11, 0x11, 0x11, 0x12, 0x1C],
        'E' => [0x1F, 0x10, 0x10, 0x1E, 0x10, 0x10, 0x1F],
        'F' => [0x1F, 0x10, 0x10, 0x1E, 0x10, 0x10, 0x10],
        'G' => [0x0E, 0x11, 0x10, 0x17, 0x11, 0x11, 0x0F],
        'H' => [0x11, 0x11, 0x11, 0x1F, 0x11, 0x11, 0x11],
        'I' => [0x0E, 0x04, 0x04, 0x04, 0x04, 0x04, 0x0E],
        'J' => [0x07, 0x02, 0x02, 0x02, 0x12, 0x12, 0x0C],
        'K' => [0x11, 0x12, 0x14, 0x18, 0x14, 0x12, 0x11],
        'L' => [0x10, 0x10, 0x10, 0x10, 0x10, 0x10, 0x1F],
        'M' => [0x11, 0x1B, 0x15, 0x15, 0x11, 0x11, 0x11],
        'N' => [0x11, 0x19, 0x15, 0x13, 0x11, 0x11, 0x11],
        'O' => [0x0E, 0x11, 0x11, 0x11, 0x11, 0x11, 0x0E],
        'P' => [0x1E, 0x11, 0x11, 0x1E, 0x10, 0x10, 0x10],
        'Q' => [0x0E, 0x11, 0x11, 0x11, 0x15, 0x12, 0x0D],
        'R' => [0x1E, 0x11, 0x11, 0x1E, 0x14, 0x12, 0x11],
        'S' => [0x0F, 0x10, 0x10, 0x0E, 0x01, 0x01, 0x1E],
        'T' => [0x1F, 0x04, 0x04, 0x04, 0x04, 0x04, 0x04],
        'U' => [0x11, 0x11, 0x11, 0x11, 0x11, 0x11, 0x0E],
        'V' => [0x11, 0x11, 0x11, 0x11, 0x11, 0x0A, 0x04],
        'W' => [0x11, 0x11, 0x11, 0x15, 0x15, 0x1B, 0x11],
        'X' => [0x11, 0x11, 0x0A, 0x04, 0x0A, 0x11, 0x11],
        'Y' => [0x11, 0x11, 0x0A, 0x04, 0x04, 0x04, 0x04],
        'Z' => [0x1F, 0x01, 0x02, 0x04, 0x08, 0x10, 0x1F],
        '0' => [0x0E, 0x11, 0x13, 0x15, 0x19, 0x11, 0x0E],
        '1' => [0x04, 0x0C, 0x04, 0x04, 0x04, 0x04, 0x0E],
        '2' => [0x0E, 0x11, 0x01, 0x06, 0x08, 0x10, 0x1F],
        '3' => [0x1E, 0x01, 0x01, 0x0E, 0x01, 0x01, 0x1E],
        '4' => [0x02, 0x06, 0x0A, 0x12, 0x1F, 0x02, 0x02],
        '5' => [0x1F, 0x10, 0x1E, 0x01, 0x01, 0x11, 0x0E],
        '6' => [0x0E, 0x10, 0x10, 0x1E, 0x11, 0x11, 0x0E],
        '7' => [0x1F, 0x01, 0x02, 0x04, 0x08, 0x08, 0x08],
        '8' => [0x0E, 0x11, 0x11, 0x0E, 0x11, 0x11, 0x0E],
        '9' => [0x0E, 0x11, 0x11, 0x0F, 0x01, 0x01, 0x0E],
        ':' => [0x00, 0x04, 0x04, 0x00, 0x04, 0x04, 0x00],
        '.' => [0x00, 0x00, 0x00, 0x00, 0x00, 0x0C, 0x0C],
        ',' => [0x00, 0x00, 0x00, 0x00, 0x04, 0x04, 0x08],
        '!' => [0x04, 0x04, 0x04, 0x04, 0x04, 0x00, 0x04],
        '-' => [0x00, 0x00, 0x00, 0x1F, 0x00, 0x00, 0x00],
        '+' => [0x00, 0x04, 0x04, 0x1F, 0x04, 0x04, 0x00],
        '=' => [0x00, 0x00, 0x1F, 0x00, 0x1F, 0x00, 0x00],
        '/' => [0x01, 0x02, 0x02, 0x04, 0x08, 0x08, 0x10],
        '(' => [0x02, 0x04, 0x08, 0x08, 0x08, 0x04, 0x02],
        ')' => [0x08, 0x04, 0x02, 0x02, 0x02, 0x04, 0x08],
        '[' => [0x0E, 0x08, 0x08, 0x08, 0x08, 0x08, 0x0E],
        ']' => [0x0E, 0x02, 0x02, 0x02, 0x02, 0x02, 0x0E],
        '>' => [0x10, 0x08, 0x04, 0x02, 0x04, 0x08, 0x10],
        '<' => [0x02, 0x04, 0x08, 0x10, 0x08, 0x04, 0x02],
        '|' => [0x04, 0x04, 0x04, 0x04, 0x04, 0x04, 0x04],
        '%' => [0x19, 0x19, 0x02, 0x04, 0x08, 0x13, 0x13],
        '?' => [0x0E, 0x11, 0x01, 0x06, 0x04, 0x00, 0x04],
        '\'' => [0x04, 0x04, 0x08, 0x00, 0x00, 0x00, 0x00],
        '"' => [0x0A, 0x0A, 0x00, 0x00, 0x00, 0x00, 0x00],
        '_' => [0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x1F],
        ';' => [0x00, 0x04, 0x04, 0x00, 0x04, 0x04, 0x08],
        '#' => [0x0A, 0x1F, 0x0A, 0x0A, 0x1F, 0x0A, 0x00],
        '*' => [0x00, 0x0A, 0x04, 0x1F, 0x04, 0x0A, 0x00],
        '@' => [0x0E, 0x11, 0x17, 0x15, 0x17, 0x10, 0x0E],
        ' ' => [0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00],
        _ => [0x0E, 0x11, 0x01, 0x06, 0x04, 0x00, 0x04],
    }
}

#[cfg(windows)]
mod win_gfx {
    use super::*;

    pub type Hwnd = isize;
    pub type Hinstance = isize;
    pub type Hdc = isize;
    pub type Lresult = isize;
    pub type Wparam = usize;
    pub type Lparam = isize;

    const WS_OVERLAPPEDWINDOW: u32 = 0x00CF_0000;
    const WS_VISIBLE: u32 = 0x1000_0000;
    const CW_USEDEFAULT: i32 = -0x8000_0000;
    const SW_SHOW: i32 = 5;
    const PM_REMOVE: u32 = 0x0001;
    const WM_DESTROY: u32 = 0x0002;
    const WM_CLOSE: u32 = 0x0010;
    const WM_ERASEBKGND: u32 = 0x0014;
    const WM_MOUSEMOVE: u32 = 0x0200;
    const WM_LBUTTONDOWN: u32 = 0x0201;
    const WM_LBUTTONUP: u32 = 0x0202;
    const WM_CHAR: u32 = 0x0102;
    const DIB_RGB_COLORS: u32 = 0;
    const SRCCOPY: u32 = 0x00CC_0020;

    #[repr(C)]
    pub struct Rect {
        pub left: i32,
        pub top: i32,
        pub right: i32,
        pub bottom: i32,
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
        hbr_background: isize,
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

    #[repr(C)]
    struct BitmapInfoHeader {
        bi_size: u32,
        bi_width: i32,
        bi_height: i32,
        bi_planes: u16,
        bi_bit_count: u16,
        bi_compression: u32,
        bi_size_image: u32,
        bi_x_pels_per_meter: i32,
        bi_y_pels_per_meter: i32,
        bi_clr_used: u32,
        bi_clr_important: u32,
    }

    #[repr(C)]
    struct BitmapInfo {
        bmi_header: BitmapInfoHeader,
        bmi_colors: [u32; 1],
    }

    #[link(name = "kernel32")]
    extern "system" {
        fn GetModuleHandleW(lp_module_name: *const u16) -> Hinstance;
    }

    #[link(name = "user32")]
    extern "system" {
        fn SetProcessDPIAware() -> i32;
        fn RegisterClassExW(lpwcx: *const WndClassExW) -> u16;
        fn AdjustWindowRectEx(lp_rect: *mut Rect, dw_style: u32, b_menu: i32, dw_ex_style: u32) -> i32;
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
            h_menu: isize,
            h_instance: Hinstance,
            lp_param: *mut c_void,
        ) -> Hwnd;
        fn ShowWindow(h_wnd: Hwnd, n_cmd_show: i32) -> i32;
        fn UpdateWindow(h_wnd: Hwnd) -> i32;
        fn DestroyWindow(h_wnd: Hwnd) -> i32;
        fn PeekMessageW(lp_msg: *mut Msg, h_wnd: Hwnd, min: u32, max: u32, remove: u32) -> i32;
        fn TranslateMessage(lp_msg: *const Msg) -> i32;
        fn DispatchMessageW(lp_msg: *const Msg) -> Lresult;
        fn DefWindowProcW(h_wnd: Hwnd, msg: u32, wp: Wparam, lp: Lparam) -> Lresult;
        fn LoadCursorW(h_instance: Hinstance, lp_cursor_name: *const u16) -> isize;
        fn GetDC(h_wnd: Hwnd) -> Hdc;
        fn ReleaseDC(h_wnd: Hwnd, h_dc: Hdc) -> i32;
        fn GetClientRect(h_wnd: Hwnd, lp_rect: *mut Rect) -> i32;
    }

    #[link(name = "gdi32")]
    extern "system" {
        fn StretchDIBits(
            hdc: Hdc,
            x_dest: i32,
            y_dest: i32,
            dest_width: i32,
            dest_height: i32,
            x_src: i32,
            y_src: i32,
            src_width: i32,
            src_height: i32,
            lp_bits: *const c_void,
            lp_bmi: *const BitmapInfo,
            i_usage: u32,
            rop: u32,
        ) -> i32;
    }

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    unsafe extern "system" fn gfx_wnd_proc(hwnd: Hwnd, msg: u32, wp: Wparam, lp: Lparam) -> Lresult {
        match msg {
            WM_ERASEBKGND => 1,
            WM_MOUSEMOVE => {
                let x = (lp as i32) & 0xFFFF;
                let y = ((lp as i32) >> 16) & 0xFFFF;
                if let Some(t) = trackers().lock().unwrap().get_mut(&hwnd) {
                    t.mouse_x = x as i16 as i32;
                    t.mouse_y = y as i16 as i32;
                }
                0
            }
            WM_LBUTTONDOWN => {
                if let Some(t) = trackers().lock().unwrap().get_mut(&hwnd) {
                    t.mouse_down = true;
                }
                0
            }
            WM_LBUTTONUP => {
                if let Some(t) = trackers().lock().unwrap().get_mut(&hwnd) {
                    t.mouse_down = false;
                }
                0
            }
            WM_CHAR => {
                let code = wp as u32;
                if let Some(ch) = char::from_u32(code) {
                    if ch == '\x08' || ch == '\r' || ch == '\n' || (code >= 32 && code < 0xD800) {
                        if let Some(t) = trackers().lock().unwrap().get_mut(&hwnd) {
                            if ch == '\r' {
                                t.typed.push('\n');
                            } else {
                                t.typed.push(ch);
                            }
                        }
                    }
                }
                0
            }
            WM_CLOSE => {
                if let Some(t) = trackers().lock().unwrap().get_mut(&hwnd) {
                    t.open = false;
                }
                DestroyWindow(hwnd);
                0
            }
            WM_DESTROY => {
                if let Some(t) = trackers().lock().unwrap().get_mut(&hwnd) {
                    t.open = false;
                }
                0
            }
            _ => DefWindowProcW(hwnd, msg, wp, lp),
        }
    }

    pub fn create_window(title: &str, width: i32, height: i32) -> Hwnd {
        unsafe {
            SetProcessDPIAware();
            let hinst = GetModuleHandleW(ptr::null());
            let cls_name = wide("AERO_GfxWindowClass");

            GFX_CLASS_REGISTERED.get_or_init(|| {
                let wc = WndClassExW {
                    cb_size: std::mem::size_of::<WndClassExW>() as u32,
                    style: 0x0003,
                    lpfn_wnd_proc: gfx_wnd_proc,
                    cb_cls_extra: 0,
                    cb_wnd_extra: 0,
                    h_instance: hinst,
                    h_icon: 0,
                    h_cursor: LoadCursorW(0, 32512 as *const u16),
                    hbr_background: 0,
                    lpsz_menu_name: ptr::null(),
                    lpsz_class_name: cls_name.as_ptr(),
                    h_icon_sm: 0,
                };
                RegisterClassExW(&wc) != 0
            });

            let mut rc = Rect {
                left: 0,
                top: 0,
                right: width,
                bottom: height,
            };
            AdjustWindowRectEx(&mut rc, WS_OVERLAPPEDWINDOW, 0, 0);
            let outer_w = rc.right - rc.left;
            let outer_h = rc.bottom - rc.top;

            let title_w = wide(title);
            let hwnd = CreateWindowExW(
                0,
                cls_name.as_ptr(),
                title_w.as_ptr(),
                WS_OVERLAPPEDWINDOW | WS_VISIBLE,
                CW_USEDEFAULT,
                CW_USEDEFAULT,
                outer_w,
                outer_h,
                0,
                0,
                hinst,
                ptr::null_mut(),
            );
            if hwnd != 0 {
                trackers().lock().unwrap().insert(
                    hwnd,
                    WinTracker {
                        open: true,
                        mouse_x: 0,
                        mouse_y: 0,
                        mouse_down: false,
                        typed: String::new(),
                    },
                );
                ShowWindow(hwnd, SW_SHOW);
                UpdateWindow(hwnd);
            }
            hwnd
        }
    }

    pub fn pump_events(hwnd: Hwnd) {
        unsafe {
            let mut msg: Msg = std::mem::zeroed();
            while PeekMessageW(&mut msg, hwnd, 0, 0, PM_REMOVE) != 0 {
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
    }

    pub fn present_pixels(hwnd: Hwnd, width: i32, height: i32, pixels: &[u32]) {
        if hwnd == 0 || pixels.is_empty() {
            return;
        }
        unsafe {
            let hdc = GetDC(hwnd);
            if hdc == 0 {
                return;
            }
            let mut rc = Rect { left: 0, top: 0, right: width, bottom: height };
            GetClientRect(hwnd, &mut rc);
            let dest_w = (rc.right - rc.left).max(1);
            let dest_h = (rc.bottom - rc.top).max(1);

            let bmi = BitmapInfo {
                bmi_header: BitmapInfoHeader {
                    bi_size: std::mem::size_of::<BitmapInfoHeader>() as u32,
                    bi_width: width,
                    bi_height: -height, // negative height = top-down DIB
                    bi_planes: 1,
                    bi_bit_count: 32,
                    bi_compression: 0, // BI_RGB
                    bi_size_image: 0,
                    bi_x_pels_per_meter: 0,
                    bi_y_pels_per_meter: 0,
                    bi_clr_used: 0,
                    bi_clr_important: 0,
                },
                bmi_colors: [0],
            };

            StretchDIBits(
                hdc,
                0,
                0,
                dest_w,
                dest_h,
                0,
                0,
                width,
                height,
                pixels.as_ptr() as *const c_void,
                &bmi,
                DIB_RGB_COLORS,
                SRCCOPY,
            );
            ReleaseDC(hwnd, hdc);
        }
    }

    pub fn destroy(hwnd: Hwnd) {
        if hwnd != 0 {
            unsafe {
                DestroyWindow(hwnd);
            }
            trackers().lock().unwrap().remove(&hwnd);
        }
    }
}

#[no_mangle]
pub unsafe extern "C" fn aero_gfx_window(title: *const c_char, w: i32, h: i32) -> i64 {
    let width = w.clamp(64, 3840) as usize;
    let height = h.clamp(64, 2160) as usize;
    #[cfg(windows)]
    let hwnd = win_gfx::create_window(cstr_to_str(title), width as i32, height as i32);
    #[cfg(not(windows))]
    let hwnd: isize = 0;

    let id = NEXT_CANVAS.fetch_add(1, Ordering::Relaxed);
    canvases().lock().unwrap().insert(
        id,
        Canvas {
            width,
            height,
            pixels: vec![0x0010_141C; width * height],
            hwnd,
            frames_presented: 0,
        },
    );
    id
}

#[no_mangle]
pub extern "C" fn aero_gfx_is_open(id: i64) -> bool {
    let (hwnd, presented) = {
        let guard = canvases().lock().unwrap();
        let Some(c) = guard.get(&id) else {
            return false;
        };
        (c.hwnd, c.frames_presented)
    };
    if hwnd == 0 {
        return false;
    }
    if let Ok(max_str) = std::env::var("AERO_GFX_MAX_FRAMES") {
        if let Ok(max_f) = max_str.parse::<u64>() {
            if presented >= max_f {
                return false;
            }
        }
    }
    #[cfg(windows)]
    win_gfx::pump_events(hwnd);
    trackers().lock().unwrap().get(&hwnd).is_some_and(|t| t.open)
}

#[no_mangle]
pub extern "C" fn aero_gfx_present(id: i64) {
    let mut guard = canvases().lock().unwrap();
    if let Some(c) = guard.get_mut(&id) {
        #[cfg(windows)]
        if c.hwnd != 0 {
            win_gfx::present_pixels(c.hwnd, c.width as i32, c.height as i32, &c.pixels);
            win_gfx::pump_events(c.hwnd);
        }
        c.frames_presented += 1;
    }
}

#[no_mangle]
pub extern "C" fn aero_gfx_close(id: i64) {
    if let Some(c) = canvases().lock().unwrap().remove(&id) {
        #[cfg(windows)]
        if c.hwnd != 0 {
            win_gfx::destroy(c.hwnd);
        }
    }
}

#[no_mangle]
pub extern "C" fn aero_gfx_mouse_x(id: i64) -> i32 {
    let hwnd = canvases().lock().unwrap().get(&id).map(|c| c.hwnd).unwrap_or(0);
    trackers().lock().unwrap().get(&hwnd).map(|t| t.mouse_x).unwrap_or(0)
}

#[no_mangle]
pub extern "C" fn aero_gfx_mouse_y(id: i64) -> i32 {
    let hwnd = canvases().lock().unwrap().get(&id).map(|c| c.hwnd).unwrap_or(0);
    trackers().lock().unwrap().get(&hwnd).map(|t| t.mouse_y).unwrap_or(0)
}

#[no_mangle]
pub extern "C" fn aero_gfx_mouse_down(id: i64) -> bool {
    let hwnd = canvases().lock().unwrap().get(&id).map(|c| c.hwnd).unwrap_or(0);
    trackers().lock().unwrap().get(&hwnd).is_some_and(|t| t.mouse_down)
}

#[no_mangle]
pub extern "C" fn aero_gfx_poll_chars(id: i64) -> *mut c_char {
    let hwnd = canvases().lock().unwrap().get(&id).map(|c| c.hwnd).unwrap_or(0);
    let s = trackers()
        .lock()
        .unwrap()
        .get_mut(&hwnd)
        .map(|t| std::mem::take(&mut t.typed))
        .unwrap_or_default();
    crate::alloc_cstr(&s)
}

#[no_mangle]
pub extern "C" fn aero_gfx_canvas_new(w: i32, h: i32) -> i64 {
    let width = w.clamp(1, 4096) as usize;
    let height = h.clamp(1, 4096) as usize;
    let id = NEXT_CANVAS.fetch_add(1, Ordering::Relaxed);
    canvases().lock().unwrap().insert(
        id,
        Canvas {
            width,
            height,
            pixels: vec![0; width * height],
            hwnd: 0,
            frames_presented: 0,
        },
    );
    id
}

#[no_mangle]
pub unsafe extern "C" fn aero_gfx_clear(id: i64, hex: *const c_char) {
    let col = parse_hex_u32(cstr_to_str(hex));
    if let Some(c) = canvases().lock().unwrap().get_mut(&id) {
        c.pixels.fill(col);
    }
}

#[no_mangle]
pub extern "C" fn aero_gfx_clear_rgb(id: i64, r: i32, g: i32, b: i32) {
    let col = pack_rgb(r.clamp(0, 255) as u8, g.clamp(0, 255) as u8, b.clamp(0, 255) as u8);
    if let Some(c) = canvases().lock().unwrap().get_mut(&id) {
        c.pixels.fill(col);
    }
}

#[no_mangle]
pub unsafe extern "C" fn aero_gfx_set_pixel(id: i64, x: i32, y: i32, hex: *const c_char) {
    let col = parse_hex_u32(cstr_to_str(hex));
    if let Some(c) = canvases().lock().unwrap().get_mut(&id) {
        if x >= 0 && y >= 0 && (x as usize) < c.width && (y as usize) < c.height {
            c.pixels[(y as usize) * c.width + (x as usize)] = col;
        }
    }
}

#[no_mangle]
pub extern "C" fn aero_gfx_set_pixel_rgb(id: i64, x: i32, y: i32, r: i32, g: i32, b: i32) {
    let col = pack_rgb(r.clamp(0, 255) as u8, g.clamp(0, 255) as u8, b.clamp(0, 255) as u8);
    if let Some(c) = canvases().lock().unwrap().get_mut(&id) {
        if x >= 0 && y >= 0 && (x as usize) < c.width && (y as usize) < c.height {
            c.pixels[(y as usize) * c.width + (x as usize)] = col;
        }
    }
}

#[no_mangle]
pub unsafe extern "C" fn aero_gfx_fill_rect(id: i64, x: i32, y: i32, w: i32, h: i32, hex: *const c_char) {
    let col = parse_hex_u32(cstr_to_str(hex));
    if let Some(c) = canvases().lock().unwrap().get_mut(&id) {
        let x0 = x.clamp(0, c.width as i32) as usize;
        let y0 = y.clamp(0, c.height as i32) as usize;
        let x1 = (x + w).clamp(0, c.width as i32) as usize;
        let y1 = (y + h).clamp(0, c.height as i32) as usize;
        if x0 >= x1 || y0 >= y1 {
            return;
        }
        for py in y0..y1 {
            let row = py * c.width;
            c.pixels[row + x0..row + x1].fill(col);
        }
    }
}

#[no_mangle]
pub unsafe extern "C" fn aero_gfx_draw_rect(id: i64, x: i32, y: i32, w: i32, h: i32, hex: *const c_char) {
    if w <= 0 || h <= 0 {
        return;
    }
    let col = parse_hex_u32(cstr_to_str(hex));
    if let Some(c) = canvases().lock().unwrap().get_mut(&id) {
        let x2 = x + w - 1;
        let y2 = y + h - 1;
        for px in x..=x2 {
            if px >= 0 && (px as usize) < c.width {
                if y >= 0 && (y as usize) < c.height {
                    c.pixels[(y as usize) * c.width + (px as usize)] = col;
                }
                if y2 >= 0 && (y2 as usize) < c.height {
                    c.pixels[(y2 as usize) * c.width + (px as usize)] = col;
                }
            }
        }
        for py in y..=y2 {
            if py >= 0 && (py as usize) < c.height {
                if x >= 0 && (x as usize) < c.width {
                    c.pixels[(py as usize) * c.width + (x as usize)] = col;
                }
                if x2 >= 0 && (x2 as usize) < c.width {
                    c.pixels[(py as usize) * c.width + (x2 as usize)] = col;
                }
            }
        }
    }
}

#[no_mangle]
pub unsafe extern "C" fn aero_gfx_draw_circle(id: i64, cx: i32, cy: i32, r: i32, hex: *const c_char) {
    if r < 0 {
        return;
    }
    let col = parse_hex_u32(cstr_to_str(hex));
    if let Some(c) = canvases().lock().unwrap_or_else(|e| e.into_inner()).get_mut(&id) {
        let r64 = (r as i64).min(16384);
        let r2 = r64 * r64;
        for dy in -r64..=r64 {
            let py = (cy as i64) + dy;
            if py < 0 || (py as usize) >= c.height {
                continue;
            }
            for dx in -r64..=r64 {
                if dx * dx + dy * dy <= r2 {
                    let px = (cx as i64) + dx;
                    if px >= 0 && (px as usize) < c.width {
                        c.pixels[(py as usize) * c.width + (px as usize)] = col;
                    }
                }
            }
        }
    }
}

#[no_mangle]
pub unsafe extern "C" fn aero_gfx_draw_line(id: i64, x0: i32, y0: i32, x1: i32, y1: i32, hex: *const c_char) {
    let col = parse_hex_u32(cstr_to_str(hex));
    if let Some(c) = canvases().lock().unwrap_or_else(|e| e.into_inner()).get_mut(&id) {
        let mut x0 = x0 as i64;
        let mut y0 = y0 as i64;
        let x1 = x1 as i64;
        let y1 = y1 as i64;
        let dx = (x1 - x0).abs();
        let sx: i64 = if x0 < x1 { 1 } else { -1 };
        let dy = -(y1 - y0).abs();
        let sy: i64 = if y0 < y1 { 1 } else { -1 };
        let mut err = dx + dy;
        let max_steps = (dx - dy).min(1_000_000) + 1;
        for _ in 0..max_steps {
            if x0 >= 0 && y0 >= 0 && (x0 as usize) < c.width && (y0 as usize) < c.height {
                c.pixels[(y0 as usize) * c.width + (x0 as usize)] = col;
            }
            if x0 == x1 && y0 == y1 {
                break;
            }
            let e2 = 2 * err;
            if e2 >= dy {
                err += dy;
                x0 += sx;
            }
            if e2 <= dx {
                err += dx;
                y0 += sy;
            }
        }
    }
}

#[no_mangle]
pub unsafe extern "C" fn aero_gfx_draw_text(id: i64, x: i32, y: i32, text: *const c_char, hex: *const c_char) {
    let s = cstr_to_str(text);
    let col = parse_hex_u32(cstr_to_str(hex));
    let scale = 2i32;
    if let Some(c) = canvases().lock().unwrap().get_mut(&id) {
        let mut cur_x = x;
        let mut cur_y = y;
        for ch in s.chars() {
            if ch == '\n' {
                cur_x = x;
                cur_y += 9 * scale;
                continue;
            }
            let bits = glyph_5x7(ch);
            for (row_idx, row_bits) in bits.iter().enumerate() {
                for col_idx in 0..5 {
                    if (row_bits >> (4 - col_idx)) & 1 != 0 {
                        for sy in 0..scale {
                            for sx in 0..scale {
                                let px = cur_x + col_idx * scale + sx;
                                let py = cur_y + (row_idx as i32) * scale + sy;
                                if px >= 0 && py >= 0 && (px as usize) < c.width && (py as usize) < c.height {
                                    c.pixels[(py as usize) * c.width + (px as usize)] = col;
                                }
                            }
                        }
                    }
                }
            }
            cur_x += 6 * scale;
        }
    }
}

#[no_mangle]
pub unsafe extern "C" fn aero_gfx_save_bmp(id: i64, path: *const c_char) -> bool {
    let p_str = cstr_to_str(path);
    let guard = canvases().lock().unwrap();
    let Some(c) = guard.get(&id) else {
        return false;
    };
    if let Some(parent) = std::path::Path::new(p_str).parent() {
        if !parent.as_os_str().is_empty() {
            let _ = fs::create_dir_all(parent);
        }
    }
    let row_stride = (c.width * 3 + 3) & !3;
    let img_size = (row_stride * c.height) as u32;
    let file_size = 54 + img_size;

    let mut buf = Vec::with_capacity(file_size as usize);
    buf.extend_from_slice(b"BM");
    buf.extend_from_slice(&file_size.to_le_bytes());
    buf.extend_from_slice(&0u32.to_le_bytes());
    buf.extend_from_slice(&54u32.to_le_bytes());
    buf.extend_from_slice(&40u32.to_le_bytes());
    buf.extend_from_slice(&(c.width as i32).to_le_bytes());
    buf.extend_from_slice(&(c.height as i32).to_le_bytes());
    buf.extend_from_slice(&1u16.to_le_bytes());
    buf.extend_from_slice(&24u16.to_le_bytes());
    buf.extend_from_slice(&0u32.to_le_bytes());
    buf.extend_from_slice(&img_size.to_le_bytes());
    buf.extend_from_slice(&2835i32.to_le_bytes());
    buf.extend_from_slice(&2835i32.to_le_bytes());
    buf.extend_from_slice(&0u32.to_le_bytes());
    buf.extend_from_slice(&0u32.to_le_bytes());

    let pad = row_stride - c.width * 3;
    for y in (0..c.height).rev() {
        for x in 0..c.width {
            let rgb = c.pixels[y * c.width + x];
            let r = ((rgb >> 16) & 0xFF) as u8;
            let g = ((rgb >> 8) & 0xFF) as u8;
            let b = (rgb & 0xFF) as u8;
            buf.push(b);
            buf.push(g);
            buf.push(r);
        }
        for _ in 0..pad {
            buf.push(0);
        }
    }
    fs::write(p_str, buf).is_ok()
}

#[no_mangle]
pub extern "C" fn aero_gfx_canvas_free(id: i64) {
    aero_gfx_close(id);
}

// ============================================================================
// 2. AUDIO: PCM 16-bit 44.1kHz WAV Sine Synthesizer & Win32 Beep
// ============================================================================

#[no_mangle]
pub unsafe extern "C" fn aero_audio_write_sine_wav(path: *const c_char, freq_hz: f64, duration_ms: i32) -> bool {
    let p_str = cstr_to_str(path);
    if let Some(parent) = std::path::Path::new(p_str).parent() {
        if !parent.as_os_str().is_empty() {
            let _ = fs::create_dir_all(parent);
        }
    }
    let sample_rate: u32 = 44_100;
    let num_samples = ((sample_rate as f64) * (duration_ms.max(10) as f64 / 1000.0)) as u32;
    let data_bytes = num_samples * 2;
    let mut buf = Vec::with_capacity((44 + data_bytes) as usize);

    buf.extend_from_slice(b"RIFF");
    buf.extend_from_slice(&(36 + data_bytes).to_le_bytes());
    buf.extend_from_slice(b"WAVE");
    buf.extend_from_slice(b"fmt ");
    buf.extend_from_slice(&16u32.to_le_bytes());
    buf.extend_from_slice(&1u16.to_le_bytes());
    buf.extend_from_slice(&1u16.to_le_bytes());
    buf.extend_from_slice(&sample_rate.to_le_bytes());
    buf.extend_from_slice(&(sample_rate * 2).to_le_bytes());
    buf.extend_from_slice(&2u16.to_le_bytes());
    buf.extend_from_slice(&16u16.to_le_bytes());
    buf.extend_from_slice(b"data");
    buf.extend_from_slice(&data_bytes.to_le_bytes());

    let two_pi = std::f64::consts::PI * 2.0;
    for i in 0..num_samples {
        let t = (i as f64) / (sample_rate as f64);
        let sample = ((t * freq_hz * two_pi).sin() * 14000.0) as i16;
        buf.extend_from_slice(&sample.to_le_bytes());
    }
    fs::write(p_str, buf).is_ok()
}

#[cfg(windows)]
mod win_hw_input {
    #[repr(C)]
    pub struct Point {
        pub x: i32,
        pub y: i32,
    }

    #[repr(C)]
    pub struct MemoryStatusEx {
        pub dw_length: u32,
        pub dw_memory_load: u32,
        pub ull_total_phys: u64,
        pub ull_avail_phys: u64,
        pub ull_total_page_file: u64,
        pub ull_avail_page_file: u64,
        pub ull_total_virtual: u64,
        pub ull_avail_virtual: u64,
        pub ull_avail_extended_virtual: u64,
    }

    #[link(name = "user32")]
    extern "system" {
        pub fn GetAsyncKeyState(v_key: i32) -> i16;
        pub fn GetCursorPos(lp_point: *mut Point) -> i32;
    }

    #[link(name = "kernel32")]
    extern "system" {
        pub fn GlobalMemoryStatusEx(lp_buffer: *mut MemoryStatusEx) -> i32;
        pub fn Beep(dw_freq: u32, dw_duration: u32) -> i32;
    }
}

#[no_mangle]
pub extern "C" fn aero_audio_beep(freq_hz: i32, duration_ms: i32) -> bool {
    #[cfg(windows)]
    unsafe {
        win_hw_input::Beep(freq_hz.clamp(37, 32767) as u32, duration_ms.max(1) as u32) != 0
    }
    #[cfg(not(windows))]
    {
        let _ = (freq_hz, duration_ms);
        false
    }
}

// ============================================================================
// 3. KEYBOARD, MOUSE & HARDWARE TELEMETRY
// ============================================================================

#[no_mangle]
pub extern "C" fn aero_kb_is_key_down(vk: i32) -> bool {
    #[cfg(windows)]
    unsafe {
        (win_hw_input::GetAsyncKeyState(vk) as u16 & 0x8000) != 0
    }
    #[cfg(not(windows))]
    {
        let _ = vk;
        false
    }
}

#[no_mangle]
pub extern "C" fn aero_mouse_x() -> i32 {
    #[cfg(windows)]
    unsafe {
        let mut pt = win_hw_input::Point { x: 0, y: 0 };
        if win_hw_input::GetCursorPos(&mut pt) != 0 { pt.x } else { 0 }
    }
    #[cfg(not(windows))]
    { 0 }
}

#[no_mangle]
pub extern "C" fn aero_mouse_y() -> i32 {
    #[cfg(windows)]
    unsafe {
        let mut pt = win_hw_input::Point { x: 0, y: 0 };
        if win_hw_input::GetCursorPos(&mut pt) != 0 { pt.y } else { 0 }
    }
    #[cfg(not(windows))]
    { 0 }
}

#[no_mangle]
pub extern "C" fn aero_mouse_is_left_down() -> bool {
    aero_kb_is_key_down(0x01)
}

#[no_mangle]
pub extern "C" fn aero_mouse_is_right_down() -> bool {
    aero_kb_is_key_down(0x02)
}

#[no_mangle]
pub extern "C" fn aero_hw_total_ram_mb() -> i64 {
    #[cfg(windows)]
    unsafe {
        let mut st: win_hw_input::MemoryStatusEx = std::mem::zeroed();
        st.dw_length = std::mem::size_of::<win_hw_input::MemoryStatusEx>() as u32;
        if win_hw_input::GlobalMemoryStatusEx(&mut st) != 0 {
            (st.ull_total_phys / (1024 * 1024)) as i64
        } else {
            0
        }
    }
    #[cfg(not(windows))]
    { 0 }
}

#[no_mangle]
pub extern "C" fn aero_hw_avail_ram_mb() -> i64 {
    #[cfg(windows)]
    unsafe {
        let mut st: win_hw_input::MemoryStatusEx = std::mem::zeroed();
        st.dw_length = std::mem::size_of::<win_hw_input::MemoryStatusEx>() as u32;
        if win_hw_input::GlobalMemoryStatusEx(&mut st) != 0 {
            (st.ull_avail_phys / (1024 * 1024)) as i64
        } else {
            0
        }
    }
    #[cfg(not(windows))]
    { 0 }
}
