#![allow(clippy::missing_safety_doc)]

pub mod ai;
pub mod collections;
pub mod concurrency_net;
pub mod crypto;
pub mod gpt;
pub mod media_hw;
pub mod modding;
pub mod pe;
pub mod ui;

use std::ffi::{CStr, CString};
use std::fs;
use std::io::{self, Write};
use std::os::raw::{c_char, c_void};
use std::path::Path;
use std::process::Command;
use std::sync::atomic::{AtomicI64, AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

#[no_mangle]
pub extern "C" fn aero_alloc(bytes: i64) -> *mut u8 {
    let sz = bytes.max(1) as usize;
    let mut buf = vec![0u8; sz].into_boxed_slice();
    let ptr = buf.as_mut_ptr();
    std::mem::forget(buf);
    ptr
}

// ============================================================================
// 1. CORE CONSOLE I/O
// ============================================================================

#[no_mangle]
pub unsafe extern "C" fn aero_print_str(s: *const c_char, newline: i32) {
    let text = cstr_to_str(s);
    let mut out = io::stdout().lock();
    let _ = out.write_all(text.as_bytes());
    if newline != 0 {
        let _ = out.write_all(b"\n");
    } else {
        let _ = out.write_all(b" ");
    }
    let _ = out.flush();
}

#[no_mangle]
pub extern "C" fn aero_print_i64(val: i64, newline: i32) {
    if newline != 0 {
        println!("{}", val);
    } else {
        print!("{} ", val);
    }
}

#[no_mangle]
pub extern "C" fn aero_print_f64(val: f64, newline: i32) {
    if newline != 0 {
        println!("{}", val);
    } else {
        print!("{} ", val);
    }
}

#[no_mangle]
pub extern "C" fn aero_print_bool(val: i32, newline: i32) {
    let s = if val != 0 { "true" } else { "false" };
    if newline != 0 {
        println!("{}", s);
    } else {
        print!("{} ", s);
    }
}

#[no_mangle]
pub extern "C" fn aero_print_ptr(ptr_val: *const c_void, newline: i32) {
    if newline != 0 {
        println!("{:p}", ptr_val);
    } else {
        print!("{:p} ", ptr_val);
    }
}

// ============================================================================
// 2. CONTIGUOUS NATIVE ARRAY RUNTIME ({ ptr data, i64 len, i64 cap })
// ============================================================================

#[repr(C)]
pub struct AeroArray {
    pub data: *mut u8,
    pub len: i64,
    pub cap: i64,
    pub elem_size: usize,
}

#[no_mangle]
pub unsafe extern "C" fn aero_arr_new(elem_size: i64, initial_len: i64) -> *mut AeroArray {
    let es = elem_size.max(1) as usize;
    let len = initial_len.max(0) as usize;
    let cap = len.max(8);
    let Some(total) = cap.checked_mul(es) else {
        return std::ptr::null_mut();
    };
    let Ok(layout) = std::alloc::Layout::from_size_align(total, 8) else {
        return std::ptr::null_mut();
    };
    let data = std::alloc::alloc_zeroed(layout);
    if data.is_null() {
        return std::ptr::null_mut();
    }
    Box::into_raw(Box::new(AeroArray {
        data,
        len: len as i64,
        cap: cap as i64,
        elem_size: es,
    }))
}

#[no_mangle]
pub unsafe extern "C" fn aero_arr_free(arr: *mut AeroArray) {
    if arr.is_null() {
        return;
    }
    let boxed = Box::from_raw(arr);
    if !boxed.data.is_null() && boxed.cap > 0 && boxed.elem_size > 0 {
        if let Some(total) = (boxed.cap as usize).checked_mul(boxed.elem_size) {
            if let Ok(layout) = std::alloc::Layout::from_size_align(total, 8) {
                std::alloc::dealloc(boxed.data, layout);
            }
        }
    }
}

#[no_mangle]
pub unsafe extern "C" fn aero_str_free(s: *mut c_char) {
    if !s.is_null() {
        let _ = CString::from_raw(s);
    }
}

unsafe fn aero_arr_grow(arr: *mut AeroArray, fallback_elem_size: usize) -> bool {
    if arr.is_null() {
        return false;
    }
    let a = &mut *arr;
    let es = if a.elem_size > 0 { a.elem_size } else { fallback_elem_size };
    let old_cap = a.cap.max(1) as usize;
    let Some(new_cap) = old_cap.checked_mul(2) else { return false; };
    let Some(old_bytes) = old_cap.checked_mul(es) else { return false; };
    let Some(new_bytes) = new_cap.checked_mul(es) else { return false; };
    let Ok(old_layout) = std::alloc::Layout::from_size_align(old_bytes, 8) else { return false; };
    let new_data = std::alloc::realloc(a.data, old_layout, new_bytes);
    if new_data.is_null() {
        return false;
    }
    a.data = new_data;
    a.cap = new_cap as i64;
    true
}

#[no_mangle]
pub unsafe extern "C" fn aero_arr_push_i64(arr: *mut AeroArray, val: i64) {
    if arr.is_null() || (*arr).len < 0 || (*arr).data.is_null() {
        return;
    }
    if (*arr).len >= (*arr).cap && !aero_arr_grow(arr, 8) {
        return;
    }
    let idx = (*arr).len as usize;
    *((*arr).data as *mut i64).add(idx) = val;
    (*arr).len += 1;
}

#[no_mangle]
pub unsafe extern "C" fn aero_arr_push_i32(arr: *mut AeroArray, val: i32) {
    if arr.is_null() || (*arr).len < 0 || (*arr).data.is_null() {
        return;
    }
    if (*arr).len >= (*arr).cap && !aero_arr_grow(arr, 4) {
        return;
    }
    let idx = (*arr).len as usize;
    *((*arr).data as *mut i32).add(idx) = val;
    (*arr).len += 1;
}

#[no_mangle]
pub unsafe extern "C" fn aero_arr_push_f64(arr: *mut AeroArray, val: f64) {
    if arr.is_null() || (*arr).len < 0 || (*arr).data.is_null() {
        return;
    }
    if (*arr).len >= (*arr).cap && !aero_arr_grow(arr, 8) {
        return;
    }
    let idx = (*arr).len as usize;
    *((*arr).data as *mut f64).add(idx) = val;
    (*arr).len += 1;
}

#[no_mangle]
pub unsafe extern "C" fn aero_arr_push_ptr(arr: *mut AeroArray, val: *const c_void) {
    if arr.is_null() || (*arr).len < 0 || (*arr).data.is_null() {
        return;
    }
    if (*arr).len >= (*arr).cap && !aero_arr_grow(arr, 8) {
        return;
    }
    let idx = (*arr).len as usize;
    *((*arr).data as *mut *const c_void).add(idx) = val;
    (*arr).len += 1;
}

#[no_mangle]
pub unsafe extern "C" fn aero_arr_pop_i64(arr: *mut AeroArray) -> i64 {
    if arr.is_null() || (*arr).len <= 0 { return 0; }
    (*arr).len -= 1;
    *((*arr).data as *const i64).add((*arr).len as usize)
}

#[no_mangle]
pub unsafe extern "C" fn aero_arr_pop_i32(arr: *mut AeroArray) -> i32 {
    if arr.is_null() || (*arr).len <= 0 { return 0; }
    (*arr).len -= 1;
    *((*arr).data as *const i32).add((*arr).len as usize)
}

#[no_mangle]
pub unsafe extern "C" fn aero_arr_pop_f64(arr: *mut AeroArray) -> f64 {
    if arr.is_null() || (*arr).len <= 0 { return 0.0; }
    (*arr).len -= 1;
    *((*arr).data as *const f64).add((*arr).len as usize)
}

#[no_mangle]
pub unsafe extern "C" fn aero_arr_pop_ptr(arr: *mut AeroArray) -> *const c_void {
    if arr.is_null() || (*arr).len <= 0 { return std::ptr::null(); }
    (*arr).len -= 1;
    *((*arr).data as *const *const c_void).add((*arr).len as usize)
}

#[no_mangle]
pub unsafe extern "C" fn aero_arr_clear(arr: *mut AeroArray) {
    if !arr.is_null() {
        (*arr).len = 0;
    }
}

#[no_mangle]
pub unsafe extern "C" fn aero_arr_reverse(arr: *mut AeroArray, elem_size: i64) {
    if arr.is_null() || (*arr).len <= 1 || elem_size <= 0 {
        return;
    }
    let n = (*arr).len as usize;
    let esz = elem_size as usize;
    let mut tmp = vec![0u8; esz];
    let base = (*arr).data;
    for i in 0..n / 2 {
        let j = n - 1 - i;
        std::ptr::copy_nonoverlapping(base.add(i * esz), tmp.as_mut_ptr(), esz);
        std::ptr::copy_nonoverlapping(base.add(j * esz), base.add(i * esz), esz);
        std::ptr::copy_nonoverlapping(tmp.as_ptr(), base.add(j * esz), esz);
    }
}

#[no_mangle]
pub unsafe extern "C" fn aero_arr_contains_i64(arr: *mut AeroArray, val: i64) -> bool {
    if arr.is_null() || (*arr).len <= 0 { return false; }
    let s = std::slice::from_raw_parts((*arr).data as *const i64, (*arr).len as usize);
    s.contains(&val)
}

#[no_mangle]
pub unsafe extern "C" fn aero_arr_contains_i32(arr: *mut AeroArray, val: i32) -> bool {
    if arr.is_null() || (*arr).len <= 0 { return false; }
    let s = std::slice::from_raw_parts((*arr).data as *const i32, (*arr).len as usize);
    s.contains(&val)
}

#[no_mangle]
pub unsafe extern "C" fn aero_arr_contains_f64(arr: *mut AeroArray, val: f64) -> bool {
    if arr.is_null() || (*arr).len <= 0 { return false; }
    let s = std::slice::from_raw_parts((*arr).data as *const f64, (*arr).len as usize);
    s.iter().any(|&x| (x - val).abs() < 1e-9)
}

#[no_mangle]
pub unsafe extern "C" fn aero_arr_contains_str(arr: *mut AeroArray, val: *const c_char) -> bool {
    if arr.is_null() || (*arr).len <= 0 { return false; }
    let target = cstr_to_str(val);
    let s = std::slice::from_raw_parts((*arr).data as *const *const c_char, (*arr).len as usize);
    s.iter().any(|&p| cstr_to_str(p) == target)
}

// ============================================================================
// 3. STRING STANDARD LIBRARY
// ============================================================================

pub(crate) unsafe fn cstr_to_str<'a>(s: *const c_char) -> &'a str {
    if s.is_null() {
        ""
    } else {
        CStr::from_ptr(s).to_str().unwrap_or("")
    }
}

pub(crate) fn alloc_cstr(s: &str) -> *mut c_char {
    let clean = s.replace('\0', "");
    CString::new(clean)
        .unwrap_or_else(|_| CString::new("").unwrap())
        .into_raw()
}

#[no_mangle] pub unsafe extern "C" fn aero_str_len(s: *const c_char) -> i64 { cstr_to_str(s).len() as i64 }
#[no_mangle] pub unsafe extern "C" fn aero_str_concat(a: *const c_char, b: *const c_char) -> *mut c_char {
    let sa = cstr_to_str(a);
    let sb = cstr_to_str(b);
    let mut out = String::with_capacity(sa.len() + sb.len());
    out.push_str(sa);
    out.push_str(sb);
    alloc_cstr(&out)
}
#[no_mangle] pub unsafe extern "C" fn aero_str_eq(a: *const c_char, b: *const c_char) -> bool { cstr_to_str(a) == cstr_to_str(b) }
#[no_mangle] pub unsafe extern "C" fn aero_str_contains(hay: *const c_char, needle: *const c_char) -> bool { cstr_to_str(hay).contains(cstr_to_str(needle)) }
#[no_mangle] pub unsafe extern "C" fn aero_str_starts_with(s: *const c_char, pfx: *const c_char) -> bool { cstr_to_str(s).starts_with(cstr_to_str(pfx)) }
#[no_mangle] pub unsafe extern "C" fn aero_str_ends_with(s: *const c_char, sfx: *const c_char) -> bool { cstr_to_str(s).ends_with(cstr_to_str(sfx)) }
#[no_mangle] pub unsafe extern "C" fn aero_str_replace(s: *const c_char, from: *const c_char, to: *const c_char) -> *mut c_char {
    alloc_cstr(&cstr_to_str(s).replace(cstr_to_str(from), cstr_to_str(to)))
}
#[no_mangle] pub unsafe extern "C" fn aero_str_pop_char(s: *const c_char) -> *mut c_char {
    let mut owned = cstr_to_str(s).to_string();
    owned.pop();
    alloc_cstr(&owned)
}
#[no_mangle] pub unsafe extern "C" fn aero_str_split_left(s: *const c_char, sep: *const c_char) -> *mut c_char {
    let text = cstr_to_str(s);
    let sp = cstr_to_str(sep);
    let left = text.split_once(sp).map(|(l, _)| l).unwrap_or(text);
    alloc_cstr(left.trim())
}
#[no_mangle] pub unsafe extern "C" fn aero_str_split_right(s: *const c_char, sep: *const c_char) -> *mut c_char {
    let text = cstr_to_str(s);
    let sp = cstr_to_str(sep);
    let right = text.split_once(sp).map(|(_, r)| r).unwrap_or("");
    alloc_cstr(right.trim())
}
#[no_mangle] pub extern "C" fn aero_str_from_i64(val: i64) -> *mut c_char { alloc_cstr(&val.to_string()) }
#[no_mangle] pub extern "C" fn aero_str_from_f64(val: f64) -> *mut c_char { alloc_cstr(&val.to_string()) }
#[no_mangle] pub extern "C" fn aero_str_from_bool(val: i32) -> *mut c_char { alloc_cstr(if val != 0 { "true" } else { "false" }) }
#[no_mangle] pub unsafe extern "C" fn aero_str_upper(s: *const c_char) -> *mut c_char { alloc_cstr(&cstr_to_str(s).to_uppercase()) }
#[no_mangle] pub unsafe extern "C" fn aero_str_lower(s: *const c_char) -> *mut c_char { alloc_cstr(&cstr_to_str(s).to_lowercase()) }
#[no_mangle] pub unsafe extern "C" fn aero_str_trim(s: *const c_char) -> *mut c_char { alloc_cstr(cstr_to_str(s).trim()) }
#[no_mangle] pub unsafe extern "C" fn aero_str_byte_at(s: *const c_char, idx: i64) -> u8 {
    let bytes = cstr_to_str(s).as_bytes();
    if idx >= 0 && (idx as usize) < bytes.len() { bytes[idx as usize] } else { 0 }
}
#[no_mangle] pub unsafe extern "C" fn aero_str_to_i64(s: *const c_char) -> i64 {
    cstr_to_str(s).trim().parse::<i64>().unwrap_or(0)
}
#[no_mangle] pub unsafe extern "C" fn aero_str_to_f64(s: *const c_char) -> f64 {
    cstr_to_str(s).trim().parse::<f64>().unwrap_or(0.0)
}
#[no_mangle] pub unsafe extern "C" fn aero_str_repeat(s: *const c_char, n: i64) -> *mut c_char {
    alloc_cstr(&cstr_to_str(s).repeat(n.clamp(0, 100_000) as usize))
}
#[no_mangle] pub unsafe extern "C" fn aero_str_reverse(s: *const c_char) -> *mut c_char {
    let rev: String = cstr_to_str(s).chars().rev().collect();
    alloc_cstr(&rev)
}
#[no_mangle] pub unsafe extern "C" fn aero_str_substring(s: *const c_char, start: i64, len: i64) -> *mut c_char {
    if start < 0 || len <= 0 { return alloc_cstr(""); }
    let sub: String = cstr_to_str(s).chars().skip(start as usize).take(len as usize).collect();
    alloc_cstr(&sub)
}
#[no_mangle] pub unsafe extern "C" fn aero_str_index_of(s: *const c_char, needle: *const c_char) -> i64 {
    let text = cstr_to_str(s);
    let ndl = cstr_to_str(needle);
    match text.find(ndl) {
        Some(byte_idx) => text[..byte_idx].chars().count() as i64,
        None => -1,
    }
}
#[no_mangle] pub unsafe extern "C" fn aero_str_char_at(s: *const c_char, idx: i64) -> *mut c_char {
    if idx < 0 { return alloc_cstr(""); }
    match cstr_to_str(s).chars().nth(idx as usize) {
        Some(c) => alloc_cstr(&c.to_string()),
        None => alloc_cstr(""),
    }
}

// ============================================================================
// 4. MATH, TIME & RANDOM STANDARD LIBRARY
// ============================================================================

#[no_mangle] pub extern "C" fn aero_math_sqrt(x: f64) -> f64 { x.sqrt() }
#[no_mangle] pub extern "C" fn aero_math_sin(x: f64) -> f64 { x.sin() }
#[no_mangle] pub extern "C" fn aero_math_cos(x: f64) -> f64 { x.cos() }
#[no_mangle] pub extern "C" fn aero_math_tan(x: f64) -> f64 { x.tan() }
#[no_mangle] pub extern "C" fn aero_math_abs(x: f64) -> f64 { x.abs() }
#[no_mangle] pub extern "C" fn aero_math_floor(x: f64) -> f64 { x.floor() }
#[no_mangle] pub extern "C" fn aero_math_ceil(x: f64) -> f64 { x.ceil() }
#[no_mangle] pub extern "C" fn aero_math_pow(a: f64, b: f64) -> f64 { a.powf(b) }
#[no_mangle] pub extern "C" fn aero_math_min(a: f64, b: f64) -> f64 { a.min(b) }
#[no_mangle] pub extern "C" fn aero_math_max(a: f64, b: f64) -> f64 { a.max(b) }
#[no_mangle] pub extern "C" fn aero_math_log(x: f64) -> f64 { x.ln() }
#[no_mangle] pub extern "C" fn aero_math_exp(x: f64) -> f64 { x.exp() }
#[no_mangle] pub extern "C" fn aero_math_clamp(x: f64, lo: f64, hi: f64) -> f64 {
    if x.is_nan() || lo.is_nan() || hi.is_nan() { return x; }
    let (mn, mx) = if lo <= hi { (lo, hi) } else { (hi, lo) };
    x.clamp(mn, mx)
}
#[no_mangle] pub extern "C" fn aero_math_abs_i64(x: i64) -> i64 { x.wrapping_abs() }
#[no_mangle] pub extern "C" fn aero_math_min_i64(a: i64, b: i64) -> i64 { a.min(b) }
#[no_mangle] pub extern "C" fn aero_math_max_i64(a: i64, b: i64) -> i64 { a.max(b) }
#[no_mangle] pub extern "C" fn aero_math_pow_i64(base: i64, exp: i64) -> i64 {
    if exp < 0 { return 0; }
    let mut res: i64 = 1;
    let mut b = base;
    let mut e = exp as u64;
    while e > 0 {
        if (e & 1) != 0 { res = res.wrapping_mul(b); }
        b = b.wrapping_mul(b);
        e >>= 1;
    }
    res
}
#[no_mangle] pub extern "C" fn aero_math_round(x: f64) -> f64 { x.round() }
#[no_mangle] pub extern "C" fn aero_math_lerp(a: f64, b: f64, t: f64) -> f64 { a + (b - a) * t }
#[no_mangle] pub extern "C" fn aero_math_sign(x: f64) -> f64 { if x > 0.0 { 1.0 } else if x < 0.0 { -1.0 } else { 0.0 } }
#[no_mangle] pub extern "C" fn aero_math_gcd(a: i64, b: i64) -> i64 {
    let mut ua = a.unsigned_abs();
    let mut ub = b.unsigned_abs();
    while ub != 0 { let t = ua % ub; ua = ub; ub = t; }
    ua as i64
}
#[no_mangle] pub extern "C" fn aero_math_lcm(a: i64, b: i64) -> i64 {
    if a == 0 || b == 0 { return 0; }
    let g = aero_math_gcd(a, b).unsigned_abs().max(1);
    (a.unsigned_abs() / g).wrapping_mul(b.unsigned_abs()) as i64
}
#[no_mangle] pub extern "C" fn aero_math_pi() -> f64 { std::f64::consts::PI }
#[no_mangle] pub extern "C" fn aero_math_e() -> f64 { std::f64::consts::E }

static START_INSTANT: OnceLock<Instant> = OnceLock::new();

#[no_mangle]
pub extern "C" fn aero_time_now_ms() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0)
}
#[no_mangle]
pub extern "C" fn aero_time_now_sec() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}
#[no_mangle]
pub extern "C" fn aero_time_perf_ns() -> i64 {
    START_INSTANT.get_or_init(Instant::now).elapsed().as_nanos() as i64
}
#[no_mangle]
pub extern "C" fn aero_time_sleep_ms(ms: i64) {
    if ms > 0 { std::thread::sleep(Duration::from_millis(ms as u64)); }
}

static RNG_STATE: AtomicU64 = AtomicU64::new(0x9E37_79B9_7F4A_7C15);

fn next_u64() -> u64 {
    let prev = RNG_STATE
        .fetch_update(Ordering::SeqCst, Ordering::SeqCst, |cur| {
            let mut x = if cur == 0 { 0x9E37_79B9_7F4A_7C15 } else { cur };
            x ^= x >> 12;
            x ^= x << 25;
            x ^= x >> 27;
            Some(x)
        })
        .unwrap_or(0x9E37_79B9_7F4A_7C15);
    let mut x = if prev == 0 { 0x9E37_79B9_7F4A_7C15 } else { prev };
    x ^= x >> 12;
    x ^= x << 25;
    x ^= x >> 27;
    x.wrapping_mul(0x2545_F491_4F6C_DD1D)
}

#[no_mangle] pub extern "C" fn aero_rand_seed(seed: i64) { RNG_STATE.store(if seed == 0 { 0x9E37_79B9_7F4A_7C15 } else { seed as u64 }, Ordering::SeqCst); }
#[no_mangle] pub extern "C" fn aero_rand_i64() -> i64 { (next_u64() & 0x7FFF_FFFF_FFFF_FFFF) as i64 }
#[no_mangle] pub extern "C" fn aero_rand_range(min_val: i64, max_val: i64) -> i64 {
    if max_val <= min_val { return min_val; }
    let span = (max_val as i128 - min_val as i128) as u128;
    (min_val as i128 + (next_u64() as u128 % span) as i128) as i64
}
#[no_mangle] pub extern "C" fn aero_rand_f64() -> f64 { (next_u64() >> 11) as f64 * (1.0 / ((1u64 << 53) as f64)) }

// ============================================================================
// 5. FILESYSTEM, ADD FILE & SYSTEM STANDARD LIBRARY
// ============================================================================

#[no_mangle] pub unsafe extern "C" fn aero_fs_exists(path: *const c_char) -> bool { Path::new(cstr_to_str(path)).exists() }
#[no_mangle] pub unsafe extern "C" fn aero_fs_write_text(path: *const c_char, content: *const c_char) -> bool {
    let p = Path::new(cstr_to_str(path));
    if let Some(parent) = p.parent() {
        if !parent.as_os_str().is_empty() { let _ = fs::create_dir_all(parent); }
    }
    fs::write(p, cstr_to_str(content)).is_ok()
}
#[no_mangle] pub unsafe extern "C" fn aero_fs_read_text(path: *const c_char) -> *mut c_char {
    alloc_cstr(&fs::read_to_string(cstr_to_str(path)).unwrap_or_default())
}
#[no_mangle] pub unsafe extern "C" fn aero_fs_add_file(path: *const c_char) -> bool {
    let p_str = cstr_to_str(path);
    if p_str.is_empty() {
        eprintln!("AERO RUNTIME ERROR E701: File path cannot be empty.");
        return false;
    }
    let p = Path::new(p_str);
    if p.exists() {
        eprintln!("AERO RUNTIME ERROR E702: File '{}' already exists (refusing to overwrite).", p_str);
        return false;
    }
    if let Some(parent) = p.parent() {
        if !parent.as_os_str().is_empty() {
            if let Err(e) = fs::create_dir_all(parent) {
                eprintln!("AERO RUNTIME ERROR E703: Failed to create directory '{}': {}", parent.display(), e);
                return false;
            }
        }
    }
    match fs::OpenOptions::new().write(true).create_new(true).open(p) {
        Ok(_) => true,
        Err(e) => {
            eprintln!("AERO RUNTIME ERROR E704: Failed to create file '{}': {}", p_str, e);
            false
        }
    }
}
#[no_mangle] pub unsafe extern "C" fn aero_fs_delete_file(path: *const c_char) -> bool { fs::remove_file(cstr_to_str(path)).is_ok() }
#[no_mangle] pub unsafe extern "C" fn aero_fs_create_dir(path: *const c_char) -> bool { fs::create_dir_all(cstr_to_str(path)).is_ok() }
#[no_mangle] pub unsafe extern "C" fn aero_fs_append_text(path: *const c_char, content: *const c_char) -> bool {
    let p = Path::new(cstr_to_str(path));
    if let Some(parent) = p.parent() {
        if !parent.as_os_str().is_empty() { let _ = fs::create_dir_all(parent); }
    }
    fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(p)
        .and_then(|mut f| f.write_all(cstr_to_str(content).as_bytes()))
        .is_ok()
}
#[no_mangle] pub unsafe extern "C" fn aero_fs_list_dir(path: *const c_char) -> *mut c_char {
    let Ok(rd) = fs::read_dir(cstr_to_str(path)) else { return alloc_cstr(""); };
    let mut names: Vec<String> = rd
        .filter_map(|e| e.ok())
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    alloc_cstr(&names.join("\n"))
}
#[no_mangle] pub unsafe extern "C" fn aero_fs_file_size(path: *const c_char) -> i64 {
    fs::metadata(cstr_to_str(path)).map(|m| m.len() as i64).unwrap_or(-1)
}
#[no_mangle] pub unsafe extern "C" fn aero_fs_copy_file(src: *const c_char, dst: *const c_char) -> bool {
    fs::copy(cstr_to_str(src), cstr_to_str(dst)).is_ok()
}

#[no_mangle] pub extern "C" fn aero_sys_os_name() -> *mut c_char { alloc_cstr(std::env::consts::OS) }
#[no_mangle] pub extern "C" fn aero_sys_arch() -> *mut c_char { alloc_cstr(std::env::consts::ARCH) }
#[no_mangle] pub extern "C" fn aero_sys_cwd() -> *mut c_char { alloc_cstr(&std::env::current_dir().map(|p| p.display().to_string()).unwrap_or_default()) }
#[no_mangle] pub unsafe extern "C" fn aero_sys_env_get(key: *const c_char) -> *mut c_char { alloc_cstr(&std::env::var(cstr_to_str(key)).unwrap_or_default()) }
#[no_mangle] pub unsafe extern "C" fn aero_sys_exec(cmd: *const c_char) -> *mut c_char {
    let c = cstr_to_str(cmd);
    let output = if cfg!(windows) {
        Command::new("cmd").args(["/C", c]).output()
    } else {
        Command::new("sh").args(["-c", c]).output()
    };
    match output {
        Ok(o) => {
            let mut s = String::from_utf8_lossy(&o.stdout).into_owned();
            if s.is_empty() && !o.stderr.is_empty() {
                s = String::from_utf8_lossy(&o.stderr).into_owned();
            }
            alloc_cstr(s.trim_end())
        }
        Err(_) => alloc_cstr(""),
    }
}
#[no_mangle] pub extern "C" fn aero_sys_args() -> *mut c_char {
    let args: Vec<String> = std::env::args().skip(1).collect();
    alloc_cstr(&args.join(" "))
}
#[no_mangle] pub extern "C" fn aero_sys_platform_info() -> *mut c_char {
    let cores = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(1);
    alloc_cstr(&format!("{}-{} ({} threads)", std::env::consts::OS, std::env::consts::ARCH, cores))
}
#[no_mangle] pub extern "C" fn aero_sys_cpu_count() -> i64 { std::thread::available_parallelism().map(|n| n.get() as i64).unwrap_or(1) }
#[no_mangle] pub extern "C" fn aero_sys_exit(code: i32) { std::process::exit(code); }

#[cfg(windows)]
#[link(name = "kernel32")]
extern "system" {
    fn SetConsoleCP(w_code_page_id: u32) -> i32;
    fn SetConsoleOutputCP(w_code_page_id: u32) -> i32;
}

#[no_mangle]
pub unsafe extern "C" fn aero_sys_read_line(prompt: *const c_char) -> *mut c_char {
    #[cfg(windows)]
    {
        SetConsoleCP(65001);
        SetConsoleOutputCP(65001);
    }
    let p = cstr_to_str(prompt);
    if !p.is_empty() {
        let mut out = io::stdout().lock();
        let _ = out.write_all(p.as_bytes());
        let _ = out.flush();
    }
    let mut line = String::new();
    let _ = io::stdin().read_line(&mut line);
    while line.ends_with('\n') || line.ends_with('\r') {
        line.pop();
    }
    alloc_cstr(line.trim_start_matches('\u{FEFF}'))
}
#[no_mangle] pub unsafe extern "C" fn aero_debug_assert(cond: bool, msg: *const c_char) {
    if !cond {
        eprintln!("AERO ASSERTION FAILED: {}", cstr_to_str(msg));
        std::process::exit(1);
    }
}

// ============================================================================
// 6. SAFE READ-ONLY PROCESS METADATA & LAUNCH (memory.* / process.*)
// ============================================================================

#[cfg(windows)]
mod win_proc {
    const TH32CS_SNAPPROCESS: u32 = 0x0000_0002;
    const INVALID_HANDLE_VALUE: isize = -1;
    const PROCESS_QUERY_LIMITED_INFORMATION: u32 = 0x1000;

    #[repr(C)]
    pub struct ProcessEntry32W {
        pub dw_size: u32,
        pub cnt_usage: u32,
        pub th32_process_id: u32,
        pub th32_default_heap_id: usize,
        pub th32_module_id: u32,
        pub cnt_threads: u32,
        pub th32_parent_process_id: u32,
        pub pc_pri_class_base: i32,
        pub dw_flags: u32,
        pub sz_exe_file: [u16; 260],
    }

    extern "system" {
        fn CreateToolhelp32Snapshot(dw_flags: u32, th32_process_id: u32) -> isize;
        fn Process32FirstW(h_snapshot: isize, lppe: *mut ProcessEntry32W) -> i32;
        fn Process32NextW(h_snapshot: isize, lppe: *mut ProcessEntry32W) -> i32;
        fn OpenProcess(dw_desired_access: u32, b_inherit_handle: i32, dw_process_id: u32) -> isize;
        fn QueryFullProcessImageNameW(
            h_process: isize,
            dw_flags: u32,
            lp_exe_name: *mut u16,
            lpdw_size: *mut u32,
        ) -> i32;
        fn CloseHandle(h_object: isize) -> i32;
    }

    pub fn find_process_name_by_pid(target_pid: u32) -> Option<String> {
        if target_pid == 0 {
            return None;
        }
        unsafe {
            let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
            if snap == INVALID_HANDLE_VALUE { return None; }
            let mut entry: ProcessEntry32W = std::mem::zeroed();
            entry.dw_size = std::mem::size_of::<ProcessEntry32W>() as u32;
            let mut found = None;
            if Process32FirstW(snap, &mut entry) != 0 {
                loop {
                    if entry.th32_process_id == target_pid {
                        let end = entry.sz_exe_file.iter().position(|&c| c == 0).unwrap_or(260);
                        found = Some(String::from_utf16_lossy(&entry.sz_exe_file[..end]));
                        break;
                    }
                    if Process32NextW(snap, &mut entry) == 0 { break; }
                }
            }
            CloseHandle(snap);
            found
        }
    }

    /// Safe read-only metadata query (PROCESS_QUERY_LIMITED_INFORMATION only; never VM read/write).
    pub fn query_exe_path(target_pid: u32) -> Option<String> {
        if target_pid <= 4 {
            return None;
        }
        unsafe {
            let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, target_pid);
            if h == 0 || h == INVALID_HANDLE_VALUE {
                return None;
            }
            let mut buf = [0u16; 1024];
            let mut size = buf.len() as u32;
            let ok = QueryFullProcessImageNameW(h, 0, buf.as_mut_ptr(), &mut size);
            CloseHandle(h);
            if ok != 0 && size > 0 {
                Some(String::from_utf16_lossy(&buf[..size as usize]))
            } else {
                None
            }
        }
    }

    pub fn find_process_pid(target_name: &str) -> Option<(u32, u32)> {
        unsafe {
            let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
            if snap == INVALID_HANDLE_VALUE { return None; }
            let mut entry: ProcessEntry32W = std::mem::zeroed();
            entry.dw_size = std::mem::size_of::<ProcessEntry32W>() as u32;
            let mut found = None;
            if Process32FirstW(snap, &mut entry) != 0 {
                loop {
                    let end = entry.sz_exe_file.iter().position(|&c| c == 0).unwrap_or(260);
                    let name = String::from_utf16_lossy(&entry.sz_exe_file[..end]);
                    if name.eq_ignore_ascii_case(target_name) {
                        found = Some((entry.th32_process_id, entry.cnt_threads));
                        break;
                    }
                    if Process32NextW(snap, &mut entry) == 0 { break; }
                }
            }
            CloseHandle(snap);
            found
        }
    }

    pub fn list_processes() -> String {
        let mut names = Vec::new();
        unsafe {
            let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
            if snap == INVALID_HANDLE_VALUE { return String::new(); }
            let mut entry: ProcessEntry32W = std::mem::zeroed();
            entry.dw_size = std::mem::size_of::<ProcessEntry32W>() as u32;
            if Process32FirstW(snap, &mut entry) != 0 {
                loop {
                    let end = entry.sz_exe_file.iter().position(|&c| c == 0).unwrap_or(260);
                    let name = String::from_utf16_lossy(&entry.sz_exe_file[..end]);
                    names.push(format!("{}:{}", entry.th32_process_id, name));
                    if Process32NextW(snap, &mut entry) == 0 { break; }
                }
            }
            CloseHandle(snap);
        }
        names.join("\n")
    }
}

static SELECTED_PID: AtomicI64 = AtomicI64::new(-1);
static SELECTED_NAME: OnceLock<Mutex<String>> = OnceLock::new();

#[no_mangle] pub unsafe extern "C" fn aero_mem_get(name: *const c_char) -> bool {
    let target = cstr_to_str(name);
    if let Ok(mut guard) = SELECTED_NAME.get_or_init(|| Mutex::new(String::new())).lock() {
        *guard = target.to_string();
    }
    #[cfg(windows)]
    if let Some((pid, _)) = win_proc::find_process_pid(target) {
        SELECTED_PID.store(pid as i64, Ordering::Relaxed);
        return true;
    }
    SELECTED_PID.store(-1, Ordering::Relaxed);
    false
}
#[no_mangle] pub extern "C" fn aero_mem_pid() -> i64 { SELECTED_PID.load(Ordering::Relaxed) }
#[no_mangle] pub extern "C" fn aero_mem_is_running() -> bool {
    let pid = SELECTED_PID.load(Ordering::Relaxed);
    if pid <= 0 {
        return false;
    }
    let alive = aero_proc_exists_pid(pid);
    if !alive {
        SELECTED_PID.store(-1, Ordering::Relaxed);
    }
    alive
}
#[no_mangle] pub extern "C" fn aero_mem_status() -> *mut c_char { alloc_cstr(if SELECTED_PID.load(Ordering::Relaxed) > 0 { "running" } else { "not_found" }) }
#[no_mangle] pub extern "C" fn aero_mem_info() -> *mut c_char {
    let pid = SELECTED_PID.load(Ordering::Relaxed);
    let name = SELECTED_NAME.get().and_then(|m| m.lock().ok()).map(|g| g.clone()).unwrap_or_default();
    alloc_cstr(&format!("process={} pid={}", name, pid))
}
#[no_mangle] pub unsafe extern "C" fn aero_proc_exists(name: *const c_char) -> bool {
    #[cfg(windows)] { win_proc::find_process_pid(cstr_to_str(name)).is_some() }
    #[cfg(not(windows))] { let _ = name; false }
}
#[no_mangle] pub extern "C" fn aero_proc_exists_pid(pid: i64) -> bool {
    if pid <= 0 { return false; }
    #[cfg(windows)] { win_proc::find_process_name_by_pid(pid as u32).is_some() }
    #[cfg(not(windows))] { false }
}
#[no_mangle] pub extern "C" fn aero_proc_name_by_pid(pid: i64) -> *mut c_char {
    if pid <= 0 { return alloc_cstr(""); }
    #[cfg(windows)] { alloc_cstr(&win_proc::find_process_name_by_pid(pid as u32).unwrap_or_default()) }
    #[cfg(not(windows))] { alloc_cstr("") }
}
#[no_mangle] pub extern "C" fn aero_proc_exe_path(pid: i64) -> *mut c_char {
    if pid <= 4 { return alloc_cstr(""); }
    #[cfg(windows)] { alloc_cstr(&win_proc::query_exe_path(pid as u32).unwrap_or_default()) }
    #[cfg(not(windows))] { alloc_cstr("") }
}
#[no_mangle] pub unsafe extern "C" fn aero_proc_is_protected(pid: i64, name: *const c_char) -> bool {
    if pid <= 4 { return true; }
    let low = cstr_to_str(name).trim().to_ascii_lowercase();
    let denied = [
        "system", "system idle process", "registry", "memory compression", "secure system",
        "smss.exe", "csrss.exe", "wininit.exe", "winlogon.exe", "services.exe",
        "lsass.exe", "lsaiso.exe", "svchost.exe", "dwm.exe", "fontdrvhost.exe",
        "msmpeng.exe", "nissrv.exe", "securityhealthservice.exe", "sgrmbroker.exe",
        "audiodg.exe", "spoolsv.exe", "wudfhost.exe", "dashost.exe", "sihost.exe",
        "taskmgr.exe", "searchindexer.exe", "tiworker.exe", "trustedinstaller.exe",
    ];
    if denied.contains(&low.as_str()) {
        return true;
    }
    #[cfg(windows)]
    {
        // If even limited read-only query fails, treat process as protected/unauthorized!
        if win_proc::query_exe_path(pid as u32).is_none() {
            return true;
        }
    }
    false
}
#[no_mangle] pub extern "C" fn aero_proc_current_pid() -> i64 { std::process::id() as i64 }
#[no_mangle] pub extern "C" fn aero_proc_list() -> *mut c_char {
    #[cfg(windows)] { alloc_cstr(&win_proc::list_processes()) }
    #[cfg(not(windows))] { alloc_cstr("") }
}
#[no_mangle] pub unsafe extern "C" fn aero_proc_start(cmd: *const c_char, args: *const c_char) -> i64 {
    let prog = cstr_to_str(cmd);
    let arg_str = cstr_to_str(args);
    let mut c = Command::new(prog);
    if !arg_str.trim().is_empty() {
        for part in arg_str.split_whitespace() {
            c.arg(part);
        }
    }
    match c.spawn() {
        Ok(child) => child.id() as i64,
        Err(_) => -1,
    }
}
