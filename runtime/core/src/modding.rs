// ============================================================================
// AERO SAFE MODDING & SANDBOXED MEMORY-EDITING ARCHITECTURE
//   Namespaces: `use modding` and `use memedit`
//
// Security & Safety Guarantees:
//   1. Strictly IN-PROCESS / SANDBOXED: never touches external OS processes,
//      never performs DLL/code injection, never bypasses OS access controls.
//   2. Host Opt-In State Registry: host apps explicitly expose named state
//      slots with min/max clamping and readonly protection.
//   3. Capability Sandbox & Audit Trail: every mod declares explicit
//      capabilities (`state:read`, `state:write`, `event:hook`, `event:emit`,
//      `mem:read`, `mem:write`, `patch:apply`); every unauthorized access is
//      blocked and recorded with violation counters.
//   4. Bounds-Checked Sandboxed Memory Buffers (`memedit`): typed LE R/W,
//      multi-pass value & AOB wildcard pattern scanning, snapshots, diffs,
//      per-write undo stack, SHA-256 integrity hashes, and safe `.bak` file
//      saving — exclusively on AERO-owned buffers and local files.
// ============================================================================

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::os::raw::{c_char, c_void};
use std::path::Path;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Mutex, OnceLock};

use crate::crypto::sha256_hex;
use crate::{alloc_cstr, cstr_to_str};

const MAX_BUFFER_BYTES: usize = 256 * 1024 * 1024; // 256 MiB hard safety cap
const MAX_UNDO_ENTRIES: usize = 4096;

static NEXT_ID: AtomicI64 = AtomicI64::new(1);

fn fresh_id() -> i64 {
    NEXT_ID.fetch_add(1, Ordering::Relaxed)
}

// ============================================================================
// PART 1: SAFE CAPABILITY-BASED MODDING RUNTIME (`use modding`)
// ============================================================================

#[derive(Clone, Debug)]
enum StateValue {
    Int { val: i64, min: i64, max: i64 },
    Float { val: f64, min: f64, max: f64 },
    Bool { val: bool },
    Str { val: String },
}

#[derive(Clone, Debug)]
struct StateEntry {
    value: StateValue,
    writable: bool,
}

#[derive(Clone, Debug)]
struct ModInfo {
    id: String,
    name: String,
    version: String,
    author: String,
    permissions: HashSet<String>,
    enabled: bool,
}

#[derive(Clone, Debug)]
struct EventHook {
    id: i64,
    owner_mod: String,
    event: String,
    fn_addr: usize,
    has_payload: bool,
}

#[derive(Clone, Debug)]
struct FilterHook {
    id: i64,
    owner_mod: String,
    hook: String,
    priority: i32,
    fn_addr: usize,
}

#[derive(Default)]
struct ModRuntime {
    states: BTreeMap<String, StateEntry>,
    mods: BTreeMap<String, ModInfo>,
    active_mod: Option<String>,
    event_hooks: Vec<EventHook>,
    filter_hooks: Vec<FilterHook>,
    state_snapshots: HashMap<i64, BTreeMap<String, StateEntry>>,
    audit: Vec<String>,
    violations: i64,
}

static MOD_RT: OnceLock<Mutex<ModRuntime>> = OnceLock::new();

fn mod_rt() -> &'static Mutex<ModRuntime> {
    MOD_RT.get_or_init(|| Mutex::new(ModRuntime::default()))
}

fn is_valid_permission(p: &str) -> bool {
    matches!(
        p,
        "state:read"
            | "state:write"
            | "event:hook"
            | "event:emit"
            | "mem:read"
            | "mem:write"
            | "patch:apply"
    )
}

thread_local! {
    static TL_ACTIVE_MOD: std::cell::RefCell<Option<String>> = const { std::cell::RefCell::new(None) };
    static TL_CALLBACK_DEPTH: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

fn tl_active_mod() -> Option<String> {
    TL_ACTIVE_MOD.with(|c| c.borrow().clone())
}

fn tl_set_active_mod(val: Option<String>) {
    TL_ACTIVE_MOD.with(|c| *c.borrow_mut() = val);
}

fn tl_callback_depth() -> usize {
    TL_CALLBACK_DEPTH.with(|c| c.get())
}

fn is_safe_mod_file_path(raw: &str) -> bool {
    use std::path::Component;
    if raw.is_empty() || raw.starts_with("\\\\") || raw.contains('\0') {
        return false;
    }
    let p = Path::new(raw);
    if p.is_absolute() {
        return false;
    }
    let mut depth: i32 = 0;
    for comp in p.components() {
        match comp {
            Component::Prefix(_) | Component::RootDir => return false,
            Component::CurDir => {}
            Component::ParentDir => {
                depth -= 1;
                if depth < 0 {
                    return false;
                }
            }
            Component::Normal(_) => depth += 1,
        }
    }
    true
}

impl ModRuntime {
    fn actor_label(&self) -> String {
        tl_active_mod()
            .or_else(|| self.active_mod.clone())
            .unwrap_or_else(|| "host".to_string())
    }

    fn current_mod(&self) -> Option<String> {
        tl_active_mod().or_else(|| self.active_mod.clone())
    }

    fn log(&mut self, msg: String) {
        if self.audit.len() >= 10_000 {
            self.audit.remove(0);
        }
        self.audit.push(msg);
    }

    fn record_violation(&mut self, action: &str, detail: &str) {
        self.violations += 1;
        let actor = self.actor_label();
        self.log(format!(
            "[DENIED][mod={}] {} -> {}",
            actor, action, detail
        ));
    }

    fn check_perm(&mut self, perm: &str, action: &str) -> bool {
        let Some(mid) = self.current_mod() else {
            return true; // Trusted host context
        };
        let Some(info) = self.mods.get(&mid) else {
            self.record_violation(action, "unknown active mod");
            return false;
        };
        if !info.enabled {
            self.record_violation(action, "mod is disabled");
            return false;
        }
        if !info.permissions.contains(perm) {
            self.record_violation(action, &format!("missing capability '{}'", perm));
            return false;
        }
        true
    }
}

fn check_mem_perm(perm: &str, action: &str) -> bool {
    let mut rt = mod_rt().lock().unwrap_or_else(|e| e.into_inner());
    rt.check_perm(perm, action)
}

fn is_host_context() -> bool {
    let rt = mod_rt().lock().unwrap_or_else(|e| e.into_inner());
    rt.current_mod().is_none()
}

fn log_mod_audit(msg: String) {
    let mut rt = mod_rt().lock().unwrap();
    rt.log(msg);
}

// --- Exposed Host State Registry ---

#[no_mangle]
pub unsafe extern "C" fn aero_mod_expose_int(
    key: *const c_char,
    val: i64,
    min_val: i64,
    max_val: i64,
    writable: bool,
) -> bool {
    let k = cstr_to_str(key).trim().to_string();
    if k.is_empty() {
        return false;
    }
    let mut rt = mod_rt().lock().unwrap();
    if rt.active_mod.is_some() {
        rt.record_violation("expose_int", "only host may expose new state slots");
        return false;
    }
    let (lo, hi) = if min_val <= max_val {
        (min_val, max_val)
    } else {
        (max_val, min_val)
    };
    let clamped = val.clamp(lo, hi);
    rt.states.insert(
        k.clone(),
        StateEntry {
            value: StateValue::Int {
                val: clamped,
                min: lo,
                max: hi,
            },
            writable,
        },
    );
    rt.log(format!(
        "[EXPOSE][host] {} = {} (int64, range=[{}..{}], {})",
        k,
        clamped,
        lo,
        hi,
        if writable { "RW" } else { "RO" }
    ));
    true
}

#[no_mangle]
pub unsafe extern "C" fn aero_mod_expose_float(
    key: *const c_char,
    val: f64,
    min_val: f64,
    max_val: f64,
    writable: bool,
) -> bool {
    let k = cstr_to_str(key).trim().to_string();
    if k.is_empty() || !val.is_finite() || !min_val.is_finite() || !max_val.is_finite() {
        return false;
    }
    let mut rt = mod_rt().lock().unwrap();
    if rt.active_mod.is_some() {
        rt.record_violation("expose_float", "only host may expose new state slots");
        return false;
    }
    let (lo, hi) = if min_val <= max_val {
        (min_val, max_val)
    } else {
        (max_val, min_val)
    };
    let clamped = val.clamp(lo, hi);
    rt.states.insert(
        k.clone(),
        StateEntry {
            value: StateValue::Float {
                val: clamped,
                min: lo,
                max: hi,
            },
            writable,
        },
    );
    rt.log(format!(
        "[EXPOSE][host] {} = {} (float64, range=[{}..{}], {})",
        k,
        clamped,
        lo,
        hi,
        if writable { "RW" } else { "RO" }
    ));
    true
}

#[no_mangle]
pub unsafe extern "C" fn aero_mod_expose_bool(
    key: *const c_char,
    val: bool,
    writable: bool,
) -> bool {
    let k = cstr_to_str(key).trim().to_string();
    if k.is_empty() {
        return false;
    }
    let mut rt = mod_rt().lock().unwrap();
    if rt.active_mod.is_some() {
        rt.record_violation("expose_bool", "only host may expose new state slots");
        return false;
    }
    rt.states.insert(
        k.clone(),
        StateEntry {
            value: StateValue::Bool { val },
            writable,
        },
    );
    rt.log(format!(
        "[EXPOSE][host] {} = {} (bool, {})",
        k,
        val,
        if writable { "RW" } else { "RO" }
    ));
    true
}

#[no_mangle]
pub unsafe extern "C" fn aero_mod_expose_str(
    key: *const c_char,
    val: *const c_char,
    writable: bool,
) -> bool {
    let k = cstr_to_str(key).trim().to_string();
    if k.is_empty() {
        return false;
    }
    let v = cstr_to_str(val).to_string();
    let mut rt = mod_rt().lock().unwrap();
    if rt.active_mod.is_some() {
        rt.record_violation("expose_str", "only host may expose new state slots");
        return false;
    }
    rt.states.insert(
        k.clone(),
        StateEntry {
            value: StateValue::Str { val: v.clone() },
            writable,
        },
    );
    rt.log(format!(
        "[EXPOSE][host] {} = \"{}\" (string, {})",
        k,
        v,
        if writable { "RW" } else { "RO" }
    ));
    true
}

#[no_mangle]
pub unsafe extern "C" fn aero_mod_has_state(key: *const c_char) -> bool {
    let k = cstr_to_str(key);
    mod_rt().lock().unwrap().states.contains_key(k)
}

#[no_mangle]
pub unsafe extern "C" fn aero_mod_get_int(key: *const c_char) -> i64 {
    let k = cstr_to_str(key);
    let mut rt = mod_rt().lock().unwrap();
    if !rt.check_perm("state:read", &format!("get_int({})", k)) {
        return 0;
    }
    match rt.states.get(k).map(|e| &e.value) {
        Some(StateValue::Int { val, .. }) => *val,
        _ => 0,
    }
}

#[no_mangle]
pub unsafe extern "C" fn aero_mod_get_float(key: *const c_char) -> f64 {
    let k = cstr_to_str(key);
    let mut rt = mod_rt().lock().unwrap();
    if !rt.check_perm("state:read", &format!("get_float({})", k)) {
        return 0.0;
    }
    match rt.states.get(k).map(|e| &e.value) {
        Some(StateValue::Float { val, .. }) => *val,
        Some(StateValue::Int { val, .. }) => *val as f64,
        _ => 0.0,
    }
}

#[no_mangle]
pub unsafe extern "C" fn aero_mod_get_bool(key: *const c_char) -> bool {
    let k = cstr_to_str(key);
    let mut rt = mod_rt().lock().unwrap();
    if !rt.check_perm("state:read", &format!("get_bool({})", k)) {
        return false;
    }
    match rt.states.get(k).map(|e| &e.value) {
        Some(StateValue::Bool { val }) => *val,
        _ => false,
    }
}

#[no_mangle]
pub unsafe extern "C" fn aero_mod_get_str(key: *const c_char) -> *mut c_char {
    let k = cstr_to_str(key);
    let mut rt = mod_rt().lock().unwrap();
    if !rt.check_perm("state:read", &format!("get_str({})", k)) {
        return alloc_cstr("");
    }
    let s = match rt.states.get(k).map(|e| &e.value) {
        Some(StateValue::Str { val }) => val.clone(),
        _ => String::new(),
    };
    alloc_cstr(&s)
}

#[no_mangle]
pub unsafe extern "C" fn aero_mod_set_int(key: *const c_char, new_val: i64) -> bool {
    let k = cstr_to_str(key);
    let mut rt = mod_rt().lock().unwrap();
    if !rt.check_perm("state:write", &format!("set_int({}, {})", k, new_val)) {
        return false;
    }
    let is_mod = rt.active_mod.is_some();
    let actor = rt.actor_label();
    let Some(entry) = rt.states.get_mut(k) else {
        rt.record_violation(&format!("set_int({})", k), "state key not exposed");
        return false;
    };
    if is_mod && !entry.writable {
        rt.record_violation(&format!("set_int({})", k), "state slot is read-only");
        return false;
    }
    match &mut entry.value {
        StateValue::Int { val, min, max } => {
            let old = *val;
            let clamped = new_val.clamp(*min, *max);
            *val = clamped;
            let note = if clamped != new_val {
                format!(" (clamped from {})", new_val)
            } else {
                String::new()
            };
            rt.log(format!(
                "[STATE][{}] {} : {} -> {}{}",
                actor, k, old, clamped, note
            ));
            true
        }
        _ => {
            rt.record_violation(&format!("set_int({})", k), "type mismatch (not int64)");
            false
        }
    }
}

#[no_mangle]
pub unsafe extern "C" fn aero_mod_set_float(key: *const c_char, new_val: f64) -> bool {
    let k = cstr_to_str(key);
    let mut rt = mod_rt().lock().unwrap();
    if !new_val.is_finite() {
        rt.record_violation(&format!("set_float({})", k), "non-finite float rejected");
        return false;
    }
    if !rt.check_perm("state:write", &format!("set_float({}, {})", k, new_val)) {
        return false;
    }
    let is_mod = rt.active_mod.is_some();
    let actor = rt.actor_label();
    let Some(entry) = rt.states.get_mut(k) else {
        rt.record_violation(&format!("set_float({})", k), "state key not exposed");
        return false;
    };
    if is_mod && !entry.writable {
        rt.record_violation(&format!("set_float({})", k), "state slot is read-only");
        return false;
    }
    match &mut entry.value {
        StateValue::Float { val, min, max } => {
            let old = *val;
            let clamped = new_val.clamp(*min, *max);
            *val = clamped;
            rt.log(format!("[STATE][{}] {} : {} -> {}", actor, k, old, clamped));
            true
        }
        _ => {
            rt.record_violation(&format!("set_float({})", k), "type mismatch (not float64)");
            false
        }
    }
}

#[no_mangle]
pub unsafe extern "C" fn aero_mod_set_bool(key: *const c_char, new_val: bool) -> bool {
    let k = cstr_to_str(key);
    let mut rt = mod_rt().lock().unwrap();
    if !rt.check_perm("state:write", &format!("set_bool({}, {})", k, new_val)) {
        return false;
    }
    let is_mod = rt.active_mod.is_some();
    let actor = rt.actor_label();
    let Some(entry) = rt.states.get_mut(k) else {
        rt.record_violation(&format!("set_bool({})", k), "state key not exposed");
        return false;
    };
    if is_mod && !entry.writable {
        rt.record_violation(&format!("set_bool({})", k), "state slot is read-only");
        return false;
    }
    match &mut entry.value {
        StateValue::Bool { val } => {
            let old = *val;
            *val = new_val;
            rt.log(format!("[STATE][{}] {} : {} -> {}", actor, k, old, new_val));
            true
        }
        _ => {
            rt.record_violation(&format!("set_bool({})", k), "type mismatch (not bool)");
            false
        }
    }
}

#[no_mangle]
pub unsafe extern "C" fn aero_mod_set_str(key: *const c_char, new_val: *const c_char) -> bool {
    let k = cstr_to_str(key);
    let v = cstr_to_str(new_val).to_string();
    let mut rt = mod_rt().lock().unwrap();
    if !rt.check_perm("state:write", &format!("set_str({})", k)) {
        return false;
    }
    let is_mod = rt.active_mod.is_some();
    let actor = rt.actor_label();
    let Some(entry) = rt.states.get_mut(k) else {
        rt.record_violation(&format!("set_str({})", k), "state key not exposed");
        return false;
    };
    if is_mod && !entry.writable {
        rt.record_violation(&format!("set_str({})", k), "state slot is read-only");
        return false;
    }
    match &mut entry.value {
        StateValue::Str { val } => {
            let old = val.clone();
            *val = v.clone();
            rt.log(format!(
                "[STATE][{}] {} : \"{}\" -> \"{}\"",
                actor, k, old, v
            ));
            true
        }
        _ => {
            rt.record_violation(&format!("set_str({})", k), "type mismatch (not string)");
            false
        }
    }
}

#[no_mangle]
pub extern "C" fn aero_mod_list_states() -> *mut c_char {
    let mut rt = mod_rt().lock().unwrap_or_else(|e| e.into_inner());
    if !rt.check_perm("state:read", "list_states") {
        return alloc_cstr("");
    }
    let mut lines = Vec::new();
    for (k, e) in &rt.states {
        let mode = if e.writable { "RW" } else { "RO" };
        let desc = match &e.value {
            StateValue::Int { val, min, max } => {
                format!("{} = {} [int64 {}..{}, {}]", k, val, min, max, mode)
            }
            StateValue::Float { val, min, max } => {
                format!("{} = {} [float64 {}..{}, {}]", k, val, min, max, mode)
            }
            StateValue::Bool { val } => format!("{} = {} [bool, {}]", k, val, mode),
            StateValue::Str { val } => format!("{} = \"{}\" [string, {}]", k, val, mode),
        };
        lines.push(desc);
    }
    alloc_cstr(&lines.join("\n"))
}

// --- Mod Registry & Capability Sandbox ---

#[no_mangle]
pub unsafe extern "C" fn aero_mod_register(
    id: *const c_char,
    name: *const c_char,
    version: *const c_char,
    author: *const c_char,
    perms_csv: *const c_char,
) -> bool {
    let mid = cstr_to_str(id).trim().to_string();
    if mid.is_empty() || mid == "host" {
        return false;
    }
    let mname = cstr_to_str(name).trim().to_string();
    let mver = cstr_to_str(version).trim().to_string();
    let mauth = cstr_to_str(author).trim().to_string();
    let pcsv = cstr_to_str(perms_csv);

    let mut perms = HashSet::new();
    for raw in pcsv.split(',') {
        let p = raw.trim();
        if p.is_empty() {
            continue;
        }
        if !is_valid_permission(p) {
            let mut rt = mod_rt().lock().unwrap();
            rt.record_violation(
                &format!("register_mod({})", mid),
                &format!("unknown permission '{}'", p),
            );
            return false;
        }
        perms.insert(p.to_string());
    }

    let mut rt = mod_rt().lock().unwrap();
    if rt.active_mod.is_some() {
        rt.record_violation("register_mod", "mods cannot self-register other mods");
        return false;
    }
    rt.mods.insert(
        mid.clone(),
        ModInfo {
            id: mid.clone(),
            name: mname.clone(),
            version: mver.clone(),
            author: mauth.clone(),
            permissions: perms.clone(),
            enabled: true,
        },
    );
    let mut plist: Vec<_> = perms.into_iter().collect();
    plist.sort();
    rt.log(format!(
        "[MOD][REGISTER] id={} name=\"{}\" v{} by {} caps=[{}]",
        mid,
        mname,
        mver,
        mauth,
        plist.join(",")
    ));
    true
}

#[no_mangle]
pub unsafe extern "C" fn aero_mod_enable(id: *const c_char, enabled: bool) -> bool {
    let mid = cstr_to_str(id);
    let mut rt = mod_rt().lock().unwrap();
    if rt.active_mod.is_some() {
        rt.record_violation("enable_mod", "only host may toggle mods");
        return false;
    }
    if let Some(m) = rt.mods.get_mut(mid) {
        m.enabled = enabled;
        rt.log(format!(
            "[MOD][TOGGLE] {} -> {}",
            mid,
            if enabled { "ENABLED" } else { "DISABLED" }
        ));
        true
    } else {
        false
    }
}

#[no_mangle]
pub unsafe extern "C" fn aero_mod_is_enabled(id: *const c_char) -> bool {
    let mid = cstr_to_str(id);
    mod_rt()
        .lock()
        .unwrap()
        .mods
        .get(mid)
        .map(|m| m.enabled)
        .unwrap_or(false)
}

#[no_mangle]
pub extern "C" fn aero_mod_count() -> i64 {
    mod_rt().lock().unwrap().mods.len() as i64
}

#[no_mangle]
pub extern "C" fn aero_mod_list() -> *mut c_char {
    let rt = mod_rt().lock().unwrap();
    let mut out = Vec::new();
    for m in rt.mods.values() {
        let mut caps: Vec<_> = m.permissions.iter().cloned().collect();
        caps.sort();
        out.push(format!(
            "{} ({} v{} by {}) [{}] caps=[{}]",
            m.id,
            m.name,
            m.version,
            m.author,
            if m.enabled { "ON" } else { "OFF" },
            caps.join(",")
        ));
    }
    alloc_cstr(&out.join("\n"))
}

#[no_mangle]
pub unsafe extern "C" fn aero_mod_require(id: *const c_char) -> bool {
    let mid = cstr_to_str(id);
    let mut rt = mod_rt().lock().unwrap();
    let ok = rt.mods.get(mid).map(|m| m.enabled).unwrap_or(false);
    if !ok {
        rt.record_violation(&format!("require_mod({})", mid), "required mod missing or disabled");
    }
    ok
}

#[no_mangle]
pub unsafe extern "C" fn aero_mod_begin(id: *const c_char) -> bool {
    let mid = cstr_to_str(id);
    let mut rt = mod_rt().lock().unwrap_or_else(|e| e.into_inner());
    if rt.current_mod().is_some() {
        rt.record_violation(&format!("begin_mod({})", mid), "cannot switch mod context from inside a mod");
        return false;
    }
    let Some(m) = rt.mods.get(mid) else {
        rt.record_violation(&format!("begin_mod({})", mid), "unregistered mod");
        return false;
    };
    if !m.enabled {
        rt.record_violation(&format!("begin_mod({})", mid), "mod is disabled");
        return false;
    }
    tl_set_active_mod(Some(mid.to_string()));
    rt.active_mod = Some(mid.to_string());
    true
}

#[no_mangle]
pub extern "C" fn aero_mod_end() {
    if tl_callback_depth() > 0 {
        let mut rt = mod_rt().lock().unwrap_or_else(|e| e.into_inner());
        rt.record_violation("end_mod", "mod callbacks cannot escape sandbox via end_mod()");
        return;
    }
    tl_set_active_mod(None);
    let mut rt = mod_rt().lock().unwrap_or_else(|e| e.into_inner());
    rt.active_mod = None;
}

#[no_mangle]
pub extern "C" fn aero_mod_active() -> *mut c_char {
    let rt = mod_rt().lock().unwrap();
    alloc_cstr(&rt.actor_label())
}

#[no_mangle]
pub unsafe extern "C" fn aero_mod_has_perm(id: *const c_char, perm: *const c_char) -> bool {
    let mid = cstr_to_str(id);
    let p = cstr_to_str(perm);
    mod_rt()
        .lock()
        .unwrap()
        .mods
        .get(mid)
        .map(|m| m.enabled && m.permissions.contains(p))
        .unwrap_or(false)
}

// --- Safe Deterministic Event & Filter Hook Pipeline ---

#[no_mangle]
pub unsafe extern "C" fn aero_mod_on(event: *const c_char, cb: *const c_void) -> i64 {
    if cb.is_null() {
        return -1;
    }
    let ev = cstr_to_str(event).trim().to_string();
    let mut rt = mod_rt().lock().unwrap();
    if !rt.check_perm("event:hook", &format!("on({})", ev)) {
        return -1;
    }
    let owner = rt.actor_label();
    let hid = fresh_id();
    rt.event_hooks.push(EventHook {
        id: hid,
        owner_mod: owner.clone(),
        event: ev.clone(),
        fn_addr: cb as usize,
        has_payload: true,
    });
    rt.log(format!("[HOOK][{}] subscribed event '{}' (id={})", owner, ev, hid));
    hid
}

#[no_mangle]
pub unsafe extern "C" fn aero_mod_on_notify(event: *const c_char, cb: *const c_void) -> i64 {
    if cb.is_null() {
        return -1;
    }
    let ev = cstr_to_str(event).trim().to_string();
    let mut rt = mod_rt().lock().unwrap();
    if !rt.check_perm("event:hook", &format!("on_notify({})", ev)) {
        return -1;
    }
    let owner = rt.actor_label();
    let hid = fresh_id();
    rt.event_hooks.push(EventHook {
        id: hid,
        owner_mod: owner.clone(),
        event: ev.clone(),
        fn_addr: cb as usize,
        has_payload: false,
    });
    rt.log(format!("[HOOK][{}] subscribed notify '{}' (id={})", owner, ev, hid));
    hid
}

#[no_mangle]
pub unsafe extern "C" fn aero_mod_on_filter(
    hook: *const c_char,
    priority: i32,
    cb: *const c_void,
) -> i64 {
    if cb.is_null() {
        return -1;
    }
    let hk = cstr_to_str(hook).trim().to_string();
    let mut rt = mod_rt().lock().unwrap();
    if !rt.check_perm("event:hook", &format!("on_filter({})", hk)) {
        return -1;
    }
    let owner = rt.actor_label();
    let hid = fresh_id();
    rt.filter_hooks.push(FilterHook {
        id: hid,
        owner_mod: owner.clone(),
        hook: hk.clone(),
        priority,
        fn_addr: cb as usize,
    });
    rt.filter_hooks.sort_by_key(|f| (f.priority, f.id));
    rt.log(format!(
        "[FILTER][{}] hooked '{}' prio={} (id={})",
        owner, hk, priority, hid
    ));
    hid
}

#[no_mangle]
pub extern "C" fn aero_mod_unhook(hook_id: i64) -> bool {
    let mut rt = mod_rt().lock().unwrap_or_else(|e| e.into_inner());
    let caller = rt.current_mod();
    if let Some(ref mid) = caller {
        let owns_ev = rt.event_hooks.iter().any(|h| h.id == hook_id && h.owner_mod == *mid);
        let owns_fl = rt.filter_hooks.iter().any(|h| h.id == hook_id && h.owner_mod == *mid);
        if !owns_ev && !owns_fl {
            rt.record_violation(&format!("unhook({})", hook_id), "mods may only unhook their own hooks");
            return false;
        }
    }
    let b1 = rt.event_hooks.len();
    rt.event_hooks.retain(|h| h.id != hook_id);
    let b2 = rt.filter_hooks.len();
    rt.filter_hooks.retain(|h| h.id != hook_id);
    rt.event_hooks.len() < b1 || rt.filter_hooks.len() < b2
}

#[no_mangle]
pub unsafe extern "C" fn aero_mod_emit(event: *const c_char, payload: i64) -> i64 {
    let ev = cstr_to_str(event);
    let to_call: Vec<(String, usize, bool)> = {
        let mut rt = mod_rt().lock().unwrap_or_else(|e| e.into_inner());
        if !rt.check_perm("event:emit", &format!("emit({})", ev)) {
            return 0;
        }
        rt.event_hooks
            .iter()
            .filter(|h| {
                h.event == ev
                    && h.has_payload
                    && (h.owner_mod == "host"
                        || rt
                            .mods
                            .get(&h.owner_mod)
                            .map(|m| m.enabled)
                            .unwrap_or(false))
            })
            .map(|h| (h.owner_mod.clone(), h.fn_addr, h.has_payload))
            .collect()
    };

    let prev_mod = tl_active_mod();
    let mut count = 0i64;
    for (owner, addr, _) in to_call {
        let next = if owner == "host" { None } else { Some(owner) };
        tl_set_active_mod(next);
        TL_CALLBACK_DEPTH.with(|c| c.set(c.get() + 1));
        let f: extern "C" fn(i64) = std::mem::transmute(addr);
        f(payload);
        TL_CALLBACK_DEPTH.with(|c| c.set(c.get().saturating_sub(1)));
        count += 1;
    }
    tl_set_active_mod(prev_mod);
    count
}

#[no_mangle]
pub unsafe extern "C" fn aero_mod_emit_notify(event: *const c_char) -> i64 {
    let ev = cstr_to_str(event);
    let to_call: Vec<(String, usize)> = {
        let mut rt = mod_rt().lock().unwrap_or_else(|e| e.into_inner());
        if !rt.check_perm("event:emit", &format!("emit_notify({})", ev)) {
            return 0;
        }
        rt.event_hooks
            .iter()
            .filter(|h| {
                h.event == ev
                    && !h.has_payload
                    && (h.owner_mod == "host"
                        || rt
                            .mods
                            .get(&h.owner_mod)
                            .map(|m| m.enabled)
                            .unwrap_or(false))
            })
            .map(|h| (h.owner_mod.clone(), h.fn_addr))
            .collect()
    };

    let prev_mod = tl_active_mod();
    let mut count = 0i64;
    for (owner, addr) in to_call {
        let next = if owner == "host" { None } else { Some(owner) };
        tl_set_active_mod(next);
        TL_CALLBACK_DEPTH.with(|c| c.set(c.get() + 1));
        let f: extern "C" fn() = std::mem::transmute(addr);
        f();
        TL_CALLBACK_DEPTH.with(|c| c.set(c.get().saturating_sub(1)));
        count += 1;
    }
    tl_set_active_mod(prev_mod);
    count
}

#[no_mangle]
pub unsafe extern "C" fn aero_mod_emit_filter(hook: *const c_char, initial_val: i64) -> i64 {
    let hk = cstr_to_str(hook);
    let to_call: Vec<(String, usize)> = {
        let mut rt = mod_rt().lock().unwrap_or_else(|e| e.into_inner());
        if !rt.check_perm("event:emit", &format!("emit_filter({})", hk)) {
            return initial_val;
        }
        rt.filter_hooks
            .iter()
            .filter(|h| {
                h.hook == hk
                    && (h.owner_mod == "host"
                        || rt
                            .mods
                            .get(&h.owner_mod)
                            .map(|m| m.enabled)
                            .unwrap_or(false))
            })
            .map(|h| (h.owner_mod.clone(), h.fn_addr))
            .collect()
    };

    let prev_mod = tl_active_mod();
    let mut cur = initial_val;
    for (owner, addr) in to_call {
        let next = if owner == "host" { None } else { Some(owner) };
        tl_set_active_mod(next);
        TL_CALLBACK_DEPTH.with(|c| c.set(c.get() + 1));
        let f: extern "C" fn(i64) -> i64 = std::mem::transmute(addr);
        cur = f(cur);
        TL_CALLBACK_DEPTH.with(|c| c.set(c.get().saturating_sub(1)));
    }
    tl_set_active_mod(prev_mod);
    cur
}

// --- Atomic State Snapshots, Declarative `.amod` Patch Loader & Audit ---

#[no_mangle]
pub extern "C" fn aero_mod_snapshot_state() -> i64 {
    let mut rt = mod_rt().lock().unwrap_or_else(|e| e.into_inner());
    if !rt.check_perm("state:read", "snapshot_state") {
        return -1;
    }
    let sid = fresh_id();
    let snap = rt.states.clone();
    rt.state_snapshots.insert(sid, snap);
    rt.log(format!("[SNAPSHOT] state snapshot id={}", sid));
    sid
}

#[no_mangle]
pub extern "C" fn aero_mod_snapshot_free(snap_id: i64) {
    let mut rt = mod_rt().lock().unwrap_or_else(|e| e.into_inner());
    if rt.current_mod().is_some() {
        rt.record_violation("snapshot_free", "only host may free state snapshots");
        return;
    }
    rt.state_snapshots.remove(&snap_id);
}

#[no_mangle]
pub extern "C" fn aero_mod_rollback_state(snap_id: i64) -> bool {
    let mut rt = mod_rt().lock().unwrap_or_else(|e| e.into_inner());
    if rt.current_mod().is_some() {
        rt.record_violation("rollback_state", "only host may rollback state snapshots");
        return false;
    }
    if let Some(snap) = rt.state_snapshots.get(&snap_id).cloned() {
        rt.states = snap;
        rt.log(format!("[ROLLBACK] restored state snapshot id={}", snap_id));
        true
    } else {
        false
    }
}

/// Safe data-driven `.amod` mod patch loader (zero native code execution!).
/// Format:
///   id = "mod_id"
///   name = "My Mod"
///   version = "1.0.0"
///   author = "User"
///   permissions = "state:read,state:write,patch:apply"
///   strict = true
///
///   [state]
///   player.hp = 250
///   player.speed = 18.5
///   game.title = "Modded AERO"
#[no_mangle]
pub unsafe extern "C" fn aero_mod_load_patch_file(path: *const c_char) -> bool {
    let p = cstr_to_str(path);
    if !is_host_context() {
        let mut rt = mod_rt().lock().unwrap();
        rt.record_violation("load_patch_file", "only host may load .amod patch files");
        return false;
    }
    let Ok(content) = fs::read_to_string(p) else {
        log_mod_audit(format!("[PATCH][ERROR] cannot read '{}'", p));
        return false;
    };

    let mut id = String::new();
    let mut name = String::new();
    let mut version = "1.0.0".to_string();
    let mut author = "unknown".to_string();
    let mut perms_csv = String::new();
    let mut strict = true;
    let mut section = "meta".to_string();
    let mut state_patches: Vec<(String, String)> = Vec::new();

    for raw_line in content.lines() {
        // Strip comments (# or //) only outside double-quoted strings
        let mut clean = String::new();
        let mut in_q = false;
        let bytes = raw_line.as_bytes();
        let mut i = 0;
        while i < bytes.len() {
            let b = bytes[i];
            if b == b'"' {
                in_q = !in_q;
                clean.push('"');
                i += 1;
            } else if !in_q && b == b'#' {
                break;
            } else if !in_q && b == b'/' && i + 1 < bytes.len() && bytes[i + 1] == b'/' {
                break;
            } else if let Some(ch) = raw_line[i..].chars().next() {
                clean.push(ch);
                i += ch.len_utf8();
            } else {
                break;
            }
        }
        let line = clean.trim();
        if line.is_empty() {
            continue;
        }
        if line.starts_with('[') && line.ends_with(']') {
            section = line[1..line.len() - 1].trim().to_ascii_lowercase();
            continue;
        }
        let Some((k_raw, v_raw)) = line.split_once('=') else {
            continue;
        };
        let k = k_raw.trim();
        let v = v_raw.trim().trim_matches('"');
        if section == "meta" {
            match k {
                "id" => id = v.to_string(),
                "name" => name = v.to_string(),
                "version" => version = v.to_string(),
                "author" => author = v.to_string(),
                "permissions" => perms_csv = v.to_string(),
                "strict" => strict = v.eq_ignore_ascii_case("true"),
                _ => {}
            }
        } else if section == "state" {
            state_patches.push((k.to_string(), v_raw.trim().to_string()));
        }
    }

    if id.is_empty() {
        log_mod_audit(format!("[PATCH][ERROR] missing 'id' in '{}'", p));
        return false;
    }
    if name.is_empty() {
        name = id.clone();
    }

    let c_id = alloc_cstr(&id);
    let c_name = alloc_cstr(&name);
    let c_ver = alloc_cstr(&version);
    let c_auth = alloc_cstr(&author);
    let c_perms = alloc_cstr(&perms_csv);
    let reg_ok = aero_mod_register(c_id, c_name, c_ver, c_auth, c_perms);
    let _ = std::ffi::CString::from_raw(c_name);
    let _ = std::ffi::CString::from_raw(c_ver);
    let _ = std::ffi::CString::from_raw(c_auth);
    let _ = std::ffi::CString::from_raw(c_perms);
    if !reg_ok {
        let _ = std::ffi::CString::from_raw(c_id);
        return false;
    }

    let snap_id = aero_mod_snapshot_state();
    if !aero_mod_begin(c_id) {
        let _ = std::ffi::CString::from_raw(c_id);
        return false;
    }

    let mut all_ok = true;
    {
        let mut rt = mod_rt().lock().unwrap();
        if !rt.check_perm("patch:apply", &format!("load_patch_file({})", p)) {
            all_ok = false;
        }
    }

    if all_ok {
        for (k, raw_v) in state_patches {
            let kind = {
                let rt = mod_rt().lock().unwrap();
                rt.states.get(&k).map(|e| match e.value {
                    StateValue::Int { .. } => 0,
                    StateValue::Float { .. } => 1,
                    StateValue::Bool { .. } => 2,
                    StateValue::Str { .. } => 3,
                })
            };
            let ck = alloc_cstr(&k);
            let ok = match kind {
                Some(0) => raw_v
                    .trim_matches('"')
                    .parse::<i64>()
                    .map(|n| aero_mod_set_int(ck, n))
                    .unwrap_or(false),
                Some(1) => raw_v
                    .trim_matches('"')
                    .parse::<f64>()
                    .map(|f| aero_mod_set_float(ck, f))
                    .unwrap_or(false),
                Some(2) => {
                    let b = raw_v.trim_matches('"');
                    if b.eq_ignore_ascii_case("true") {
                        aero_mod_set_bool(ck, true)
                    } else if b.eq_ignore_ascii_case("false") {
                        aero_mod_set_bool(ck, false)
                    } else {
                        false
                    }
                }
                Some(3) => {
                    let unq = raw_v.trim_matches('"');
                    let cv = alloc_cstr(unq);
                    let r = aero_mod_set_str(ck, cv);
                    let _ = std::ffi::CString::from_raw(cv);
                    r
                }
                _ => {
                    let mut rt = mod_rt().lock().unwrap();
                    rt.record_violation(&format!("patch({})", k), "target state key not exposed");
                    false
                }
            };
            let _ = std::ffi::CString::from_raw(ck);
            if !ok {
                all_ok = false;
                if strict {
                    break;
                }
            }
        }
    }

    aero_mod_end();
    let _ = std::ffi::CString::from_raw(c_id);

    if !all_ok && strict {
        aero_mod_rollback_state(snap_id);
        log_mod_audit(format!(
            "[PATCH][ROLLED_BACK] '{}' failed strict verification; state restored",
            p
        ));
        return false;
    }

    log_mod_audit(format!(
        "[PATCH][APPLIED] mod='{}' from '{}' (all_ok={})",
        id, p, all_ok
    ));
    all_ok
}

#[no_mangle]
pub extern "C" fn aero_mod_audit_log() -> *mut c_char {
    let rt = mod_rt().lock().unwrap();
    alloc_cstr(&rt.audit.join("\n"))
}

#[no_mangle]
pub extern "C" fn aero_mod_violation_count() -> i64 {
    mod_rt().lock().unwrap().violations
}

#[no_mangle]
pub extern "C" fn aero_mod_clear_audit() {
    let mut rt = mod_rt().lock().unwrap_or_else(|e| e.into_inner());
    if rt.current_mod().is_some() {
        rt.record_violation("clear_audit", "only host may clear audit logs");
        return;
    }
    rt.audit.clear();
    rt.violations = 0;
}

#[no_mangle]
pub extern "C" fn aero_mod_reset() {
    let mut rt = mod_rt().lock().unwrap_or_else(|e| e.into_inner());
    if rt.current_mod().is_some() {
        rt.record_violation("reset", "only host may reset modding runtime");
        return;
    }
    tl_set_active_mod(None);
    *rt = ModRuntime::default();
}

// ============================================================================
// PART 2: SANDBOXED IN-PROCESS MEMORY & SAVE-FILE EDITOR (`use memedit`)
// ============================================================================

#[derive(Clone)]
struct UndoEntry {
    offset: usize,
    old_bytes: Vec<u8>,
}

struct SafeBuffer {
    data: Vec<u8>,
    readonly: bool,
    undo: Vec<UndoEntry>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ScanValueKind {
    U8,
    I16,
    U16,
    I32,
    I64,
    F32,
    F64,
    Str,
    Utf16,
    Pointer,
    Bytes,
    Mixed,
}

impl ScanValueKind {
    fn label(self) -> &'static str {
        match self {
            ScanValueKind::U8 => "BYTE",
            ScanValueKind::I16 | ScanValueKind::U16 => "WORD",
            ScanValueKind::I32 => "INT",
            ScanValueKind::I64 => "INT64",
            ScanValueKind::F32 => "FLOAT",
            ScanValueKind::F64 => "DOUBLE",
            ScanValueKind::Str => "STRING",
            ScanValueKind::Utf16 => "UTF16",
            ScanValueKind::Pointer => "POINTER",
            ScanValueKind::Bytes => "AOB",
            ScanValueKind::Mixed => "ALL",
        }
    }
}

struct ScanSession {
    buf_id: i64,
    kind: ScanValueKind,
    offsets: Vec<usize>,
    /// Previous values captured at each offset (for Changed / Increased / Decreased narrowing)
    prev_bytes: Vec<Vec<u8>>,
    /// Per-hit value kind (used for ALL VALUES multi-type scans; empty means all hits use `self.kind`)
    hit_kinds: Vec<ScanValueKind>,
}

struct MemSnapshot {
    buf_id: i64,
    data: Vec<u8>,
}

#[derive(Clone)]
struct FreezeEntry {
    id: i64,
    buf_id: i64,
    offset: usize,
    type_name: String,
    val_str: String,
    label: String,
    enabled: bool,
}

#[derive(Clone)]
struct WriteHit {
    timestamp_ms: u128,
    offset: usize,
    writer: String,
    op: String,
    old_bytes: Vec<u8>,
    new_bytes: Vec<u8>,
}

#[derive(Clone)]
struct WriteWatchpoint {
    id: i64,
    buf_id: i64,
    start: usize,
    size: usize,
    label: String,
    hits: Vec<WriteHit>,
}

#[derive(Default)]
struct MemEditStore {
    buffers: HashMap<i64, SafeBuffer>,
    scans: HashMap<i64, ScanSession>,
    snapshots: HashMap<i64, MemSnapshot>,
    freezes: Vec<FreezeEntry>,
    watchpoints: HashMap<i64, WriteWatchpoint>,
    writer_tag: Option<String>,
}

static MEM_STORE: OnceLock<Mutex<MemEditStore>> = OnceLock::new();

fn mem_store() -> &'static Mutex<MemEditStore> {
    MEM_STORE.get_or_init(|| Mutex::new(MemEditStore::default()))
}

fn now_epoch_ms() -> u128 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0)
}

fn bytes_to_hex_spaced(bs: &[u8]) -> String {
    bs.iter()
        .map(|b| format!("{:02X}", b))
        .collect::<Vec<_>>()
        .join(" ")
}

fn format_bytes_decoded(bs: &[u8]) -> String {
    match bs.len() {
        1 => format!("u8={} (0x{:02X})", bs[0], bs[0]),
        2 => {
            let v = u16::from_le_bytes([bs[0], bs[1]]);
            format!("u16={} / i16={}", v, v as i16)
        }
        4 => {
            let vi = i32::from_le_bytes([bs[0], bs[1], bs[2], bs[3]]);
            let vf = f32::from_le_bytes([bs[0], bs[1], bs[2], bs[3]]);
            if vf.is_finite() && vf.abs() >= 1e-4 && vf.abs() < 1e12 {
                format!("i32={} / f32={:.4}", vi, vf)
            } else {
                format!("i32={}", vi)
            }
        }
        8 => {
            let vi = i64::from_le_bytes([bs[0], bs[1], bs[2], bs[3], bs[4], bs[5], bs[6], bs[7]]);
            let vf = f64::from_le_bytes([bs[0], bs[1], bs[2], bs[3], bs[4], bs[5], bs[6], bs[7]]);
            if vf.is_finite() && vf.abs() >= 1e-6 && vf.abs() < 1e15 {
                format!("i64={} / f64={:.4}", vi, vf)
            } else {
                format!("i64={}", vi)
            }
        }
        _ => format!("[{}]", bytes_to_hex_spaced(&bs[..bs.len().min(16)])),
    }
}

impl SafeBuffer {
    fn write_slice_old(&mut self, offset: usize, bytes: &[u8]) -> Option<Vec<u8>> {
        if self.readonly {
            return None;
        }
        let end = offset.checked_add(bytes.len())?;
        if end > self.data.len() {
            return None;
        }
        let old_bytes = self.data[offset..end].to_vec();
        if self.undo.len() >= MAX_UNDO_ENTRIES {
            self.undo.remove(0);
        }
        self.undo.push(UndoEntry {
            offset,
            old_bytes: old_bytes.clone(),
        });
        self.data[offset..end].copy_from_slice(bytes);
        Some(old_bytes)
    }
}

impl MemEditStore {
    fn resolve_writer(&self, override_tag: Option<&str>) -> String {
        if let Some(t) = override_tag {
            return t.to_string();
        }
        if let Some(ref tag) = self.writer_tag {
            if !tag.is_empty() {
                return tag.clone();
            }
        }
        if let Ok(rt) = mod_rt().try_lock() {
            if let Some(ref m) = rt.active_mod {
                return format!("mod:{}", m);
            }
        }
        "host".to_string()
    }

    fn write_tracked(
        &mut self,
        buf_id: i64,
        offset: usize,
        bytes: &[u8],
        op: &str,
        override_tag: Option<&str>,
    ) -> bool {
        let old_bytes = {
            let Some(b) = self.buffers.get_mut(&buf_id) else {
                return false;
            };
            let Some(old) = b.write_slice_old(offset, bytes) else {
                return false;
            };
            old
        };
        if !self.watchpoints.is_empty() && !bytes.is_empty() {
            let w_start = offset;
            let w_end = offset.saturating_add(bytes.len());
            let writer = self.resolve_writer(override_tag);
            let ts = now_epoch_ms();
            for wp in self.watchpoints.values_mut() {
                if wp.buf_id == buf_id {
                    let wp_end = wp.start.saturating_add(wp.size.max(1));
                    if w_start < wp_end && w_end > wp.start {
                        if wp.hits.len() >= 4096 {
                            wp.hits.remove(0);
                        }
                        wp.hits.push(WriteHit {
                            timestamp_ms: ts,
                            offset,
                            writer: writer.clone(),
                            op: op.to_string(),
                            old_bytes: old_bytes.clone(),
                            new_bytes: bytes.to_vec(),
                        });
                    }
                }
            }
        }
        true
    }
}

#[no_mangle]
pub extern "C" fn aero_memedit_alloc(size: i64) -> i64 {
    if !check_mem_perm("mem:write", "memedit.alloc") {
        return -1;
    }
    if size <= 0 || (size as usize) > MAX_BUFFER_BYTES {
        return -1;
    }
    let id = fresh_id();
    let mut store = mem_store().lock().unwrap();
    store.buffers.insert(
        id,
        SafeBuffer {
            data: vec![0u8; size as usize],
            readonly: false,
            undo: Vec::new(),
        },
    );
    id
}

#[no_mangle]
pub unsafe extern "C" fn aero_memedit_load_file(path: *const c_char) -> i64 {
    if !check_mem_perm("mem:read", "memedit.load_file") {
        return -1;
    }
    let p = cstr_to_str(path);
    if !is_host_context() && !is_safe_mod_file_path(p) {
        let mut rt = mod_rt().lock().unwrap_or_else(|e| e.into_inner());
        rt.record_violation("memedit.load_file", "mods cannot access absolute/UNC/parent paths");
        return -1;
    }
    let Ok(meta) = fs::metadata(p) else {
        return -1;
    };
    if meta.len() > MAX_BUFFER_BYTES as u64 {
        return -1;
    }
    let Ok(data) = fs::read(p) else {
        return -1;
    };
    let id = fresh_id();
    let mut store = mem_store().lock().unwrap_or_else(|e| e.into_inner());
    store.buffers.insert(
        id,
        SafeBuffer {
            data,
            readonly: false,
            undo: Vec::new(),
        },
    );
    id
}

#[no_mangle]
pub unsafe extern "C" fn aero_memedit_save_file(
    buf_id: i64,
    path: *const c_char,
    make_backup: bool,
) -> bool {
    if !check_mem_perm("mem:write", "memedit.save_file") {
        return false;
    }
    let p_str = cstr_to_str(path);
    if p_str.is_empty() {
        return false;
    }
    if !is_host_context() && !is_safe_mod_file_path(p_str) {
        let mut rt = mod_rt().lock().unwrap_or_else(|e| e.into_inner());
        rt.record_violation("memedit.save_file", "mods cannot write absolute/UNC/parent paths");
        return false;
    }
    let bytes = {
        let store = mem_store().lock().unwrap();
        let Some(b) = store.buffers.get(&buf_id) else {
            return false;
        };
        b.data.clone()
    };
    let p = Path::new(p_str);
    if let Some(parent) = p.parent() {
        if !parent.as_os_str().is_empty() {
            let _ = fs::create_dir_all(parent);
        }
    }
    if make_backup && p.exists() {
        let bak = format!("{}.bak", p_str);
        if fs::copy(p, &bak).is_err() {
            return false;
        }
    }
    fs::write(p, &bytes).is_ok()
}

#[no_mangle]
pub extern "C" fn aero_memedit_size(buf_id: i64) -> i64 {
    mem_store()
        .lock()
        .unwrap()
        .buffers
        .get(&buf_id)
        .map(|b| b.data.len() as i64)
        .unwrap_or(-1)
}

#[no_mangle]
pub extern "C" fn aero_memedit_set_readonly(buf_id: i64, ro: bool) {
    if !is_host_context() {
        let mut rt = mod_rt().lock().unwrap();
        rt.record_violation("memedit.set_readonly", "only host may change buffer readonly lock");
        return;
    }
    if let Some(b) = mem_store().lock().unwrap().buffers.get_mut(&buf_id) {
        b.readonly = ro;
    }
}

#[no_mangle]
pub extern "C" fn aero_memedit_is_readonly(buf_id: i64) -> bool {
    mem_store()
        .lock()
        .unwrap()
        .buffers
        .get(&buf_id)
        .map(|b| b.readonly)
        .unwrap_or(true)
}

#[no_mangle]
pub extern "C" fn aero_memedit_sha256(buf_id: i64) -> *mut c_char {
    if !check_mem_perm("mem:read", "memedit.sha256") {
        return alloc_cstr("");
    }
    let store = mem_store().lock().unwrap();
    let h = store
        .buffers
        .get(&buf_id)
        .map(|b| sha256_hex(&b.data))
        .unwrap_or_default();
    alloc_cstr(&h)
}

#[no_mangle]
pub extern "C" fn aero_memedit_free(buf_id: i64) {
    if !check_mem_perm("mem:write", "memedit.free") {
        return;
    }
    let mut store = mem_store().lock().unwrap_or_else(|e| e.into_inner());
    store.buffers.remove(&buf_id);
    store.scans.retain(|_, s| s.buf_id != buf_id);
    store.snapshots.retain(|_, s| s.buf_id != buf_id);
    store.freezes.retain(|f| f.buf_id != buf_id);
    store.watchpoints.retain(|_, w| w.buf_id != buf_id);
}

// --- Bounds-Checked Typed Little-Endian Reads & Writes ---

#[no_mangle]
pub extern "C" fn aero_memedit_read_u8(buf_id: i64, off: i64) -> i64 {
    if off < 0 || !check_mem_perm("mem:read", "memedit.read_u8") {
        return -1;
    }
    let store = mem_store().lock().unwrap();
    let Some(b) = store.buffers.get(&buf_id) else {
        return -1;
    };
    b.data.get(off as usize).map(|&v| v as i64).unwrap_or(-1)
}

#[no_mangle]
pub extern "C" fn aero_memedit_read_i32(buf_id: i64, off: i64) -> i64 {
    if off < 0 || !check_mem_perm("mem:read", "memedit.read_i32") {
        return 0;
    }
    let o = off as usize;
    let store = mem_store().lock().unwrap();
    let Some(b) = store.buffers.get(&buf_id) else {
        return 0;
    };
    let Some(sl) = b.data.get(o..o.saturating_add(4)) else {
        return 0;
    };
    i32::from_le_bytes([sl[0], sl[1], sl[2], sl[3]]) as i64
}

#[no_mangle]
pub extern "C" fn aero_memedit_read_i64(buf_id: i64, off: i64) -> i64 {
    if off < 0 || !check_mem_perm("mem:read", "memedit.read_i64") {
        return 0;
    }
    let o = off as usize;
    let store = mem_store().lock().unwrap();
    let Some(b) = store.buffers.get(&buf_id) else {
        return 0;
    };
    let Some(sl) = b.data.get(o..o.saturating_add(8)) else {
        return 0;
    };
    i64::from_le_bytes([sl[0], sl[1], sl[2], sl[3], sl[4], sl[5], sl[6], sl[7]])
}

#[no_mangle]
pub extern "C" fn aero_memedit_read_f32(buf_id: i64, off: i64) -> f64 {
    if off < 0 || !check_mem_perm("mem:read", "memedit.read_f32") {
        return 0.0;
    }
    let o = off as usize;
    let store = mem_store().lock().unwrap();
    let Some(b) = store.buffers.get(&buf_id) else {
        return 0.0;
    };
    let Some(sl) = b.data.get(o..o.saturating_add(4)) else {
        return 0.0;
    };
    f32::from_le_bytes([sl[0], sl[1], sl[2], sl[3]]) as f64
}

#[no_mangle]
pub extern "C" fn aero_memedit_read_f64(buf_id: i64, off: i64) -> f64 {
    if off < 0 || !check_mem_perm("mem:read", "memedit.read_f64") {
        return 0.0;
    }
    let o = off as usize;
    let store = mem_store().lock().unwrap();
    let Some(b) = store.buffers.get(&buf_id) else {
        return 0.0;
    };
    let Some(sl) = b.data.get(o..o.saturating_add(8)) else {
        return 0.0;
    };
    f64::from_le_bytes([sl[0], sl[1], sl[2], sl[3], sl[4], sl[5], sl[6], sl[7]])
}

#[no_mangle]
pub extern "C" fn aero_memedit_read_str(buf_id: i64, off: i64, max_len: i64) -> *mut c_char {
    if off < 0 || max_len <= 0 || !check_mem_perm("mem:read", "memedit.read_str") {
        return alloc_cstr("");
    }
    let o = off as usize;
    let store = mem_store().lock().unwrap();
    let Some(b) = store.buffers.get(&buf_id) else {
        return alloc_cstr("");
    };
    if o >= b.data.len() {
        return alloc_cstr("");
    }
    let end = o.saturating_add(max_len as usize).min(b.data.len());
    let sl = &b.data[o..end];
    let nul = sl.iter().position(|&c| c == 0).unwrap_or(sl.len());
    alloc_cstr(&String::from_utf8_lossy(&sl[..nul]))
}

#[no_mangle]
pub extern "C" fn aero_memedit_write_u8(buf_id: i64, off: i64, val: i64) -> bool {
    if off < 0 || !check_mem_perm("mem:write", "memedit.write_u8") {
        return false;
    }
    let mut store = mem_store().lock().unwrap();
    store.write_tracked(buf_id, off as usize, &[(val & 0xFF) as u8], "write_u8", None)
}

#[no_mangle]
pub extern "C" fn aero_memedit_write_i32(buf_id: i64, off: i64, val: i64) -> bool {
    if off < 0 || !check_mem_perm("mem:write", "memedit.write_i32") {
        return false;
    }
    let mut store = mem_store().lock().unwrap();
    store.write_tracked(buf_id, off as usize, &(val as i32).to_le_bytes(), "write_i32", None)
}

#[no_mangle]
pub extern "C" fn aero_memedit_write_i64(buf_id: i64, off: i64, val: i64) -> bool {
    if off < 0 || !check_mem_perm("mem:write", "memedit.write_i64") {
        return false;
    }
    let mut store = mem_store().lock().unwrap();
    store.write_tracked(buf_id, off as usize, &val.to_le_bytes(), "write_i64", None)
}

#[no_mangle]
pub extern "C" fn aero_memedit_write_f32(buf_id: i64, off: i64, val: f64) -> bool {
    if off < 0 || !val.is_finite() || !check_mem_perm("mem:write", "memedit.write_f32") {
        return false;
    }
    let mut store = mem_store().lock().unwrap();
    store.write_tracked(buf_id, off as usize, &(val as f32).to_le_bytes(), "write_f32", None)
}

#[no_mangle]
pub extern "C" fn aero_memedit_write_f64(buf_id: i64, off: i64, val: f64) -> bool {
    if off < 0 || !val.is_finite() || !check_mem_perm("mem:write", "memedit.write_f64") {
        return false;
    }
    let mut store = mem_store().lock().unwrap();
    store.write_tracked(buf_id, off as usize, &val.to_le_bytes(), "write_f64", None)
}

#[no_mangle]
pub unsafe extern "C" fn aero_memedit_write_str(
    buf_id: i64,
    off: i64,
    text: *const c_char,
) -> bool {
    if off < 0 || !check_mem_perm("mem:write", "memedit.write_str") {
        return false;
    }
    let s = cstr_to_str(text);
    let mut store = mem_store().lock().unwrap();
    store.write_tracked(buf_id, off as usize, s.as_bytes(), "write_str", None)
}

#[no_mangle]
pub unsafe extern "C" fn aero_memedit_patch_bytes(
    buf_id: i64,
    off: i64,
    hex_str: *const c_char,
) -> bool {
    if off < 0 || !check_mem_perm("mem:write", "memedit.patch_bytes") {
        return false;
    }
    let raw = cstr_to_str(hex_str);
    let mut bytes = Vec::new();
    for tok in raw.split_whitespace() {
        let clean = tok.trim_start_matches("0x").trim_start_matches("0X");
        let Ok(b) = u8::from_str_radix(clean, 16) else {
            return false;
        };
        bytes.push(b);
    }
    if bytes.is_empty() {
        return false;
    }
    let mut store = mem_store().lock().unwrap();
    store.write_tracked(buf_id, off as usize, &bytes, "patch_bytes", None)
}

#[no_mangle]
pub extern "C" fn aero_memedit_hex_dump(buf_id: i64, off: i64, len: i64) -> *mut c_char {
    if off < 0 || len <= 0 || !check_mem_perm("mem:read", "memedit.hex_dump") {
        return alloc_cstr("");
    }
    let store = mem_store().lock().unwrap();
    let Some(b) = store.buffers.get(&buf_id) else {
        return alloc_cstr("");
    };
    let start = (off as usize).min(b.data.len());
    let end = (start + (len as usize).min(4096)).min(b.data.len());
    let slice = &b.data[start..end];
    let mut out = String::new();
    for (row_idx, chunk) in slice.chunks(16).enumerate() {
        let addr = start + row_idx * 16;
        out.push_str(&format!("{:08X}: ", addr));
        for i in 0..16 {
            if i < chunk.len() {
                out.push_str(&format!("{:02X} ", chunk[i]));
            } else {
                out.push_str("   ");
            }
        }
        out.push('|');
        for &byte in chunk {
            let ch = if (0x20..=0x7E).contains(&byte) {
                byte as char
            } else {
                '.'
            };
            out.push(ch);
        }
        out.push_str("|\n");
    }
    alloc_cstr(out.trim_end())
}

// --- Multi-Pass Value & AOB Pattern Scanner (Sandboxed Buffer Only) ---

const MAX_SCAN_HITS: usize = 500_000;

#[no_mangle]
pub extern "C" fn aero_memedit_scan_i32(buf_id: i64, target: i64) -> i64 {
    if !check_mem_perm("mem:read", "memedit.scan_i32") {
        return -1;
    }
    let needle = (target as i32).to_le_bytes();
    let mut store = mem_store().lock().unwrap_or_else(|e| e.into_inner());
    let Some(b) = store.buffers.get(&buf_id) else {
        return -1;
    };
    let mut offsets = Vec::new();
    let mut prev_bytes = Vec::new();
    if b.data.len() >= 4 {
        for i in 0..=(b.data.len() - 4) {
            if b.data[i..i + 4] == needle {
                offsets.push(i);
                prev_bytes.push(needle.to_vec());
                if offsets.len() >= MAX_SCAN_HITS {
                    break;
                }
            }
        }
    }
    let sid = fresh_id();
    store.scans.insert(
        sid,
        ScanSession {
            buf_id,
            kind: ScanValueKind::I32,
            offsets,
            prev_bytes,
            hit_kinds: Vec::new(),
        },
    );
    sid
}

#[no_mangle]
pub extern "C" fn aero_memedit_scan_i64(buf_id: i64, target: i64) -> i64 {
    if !check_mem_perm("mem:read", "memedit.scan_i64") {
        return -1;
    }
    let needle = target.to_le_bytes();
    let mut store = mem_store().lock().unwrap();
    let Some(b) = store.buffers.get(&buf_id) else {
        return -1;
    };
    let mut offsets = Vec::new();
    let mut prev_bytes = Vec::new();
    if b.data.len() >= 8 {
        for i in 0..=(b.data.len() - 8) {
            if b.data[i..i + 8] == needle {
                offsets.push(i);
                prev_bytes.push(needle.to_vec());
                if offsets.len() >= MAX_SCAN_HITS {
                    break;
                }
            }
        }
    }
    let sid = fresh_id();
    store.scans.insert(
        sid,
        ScanSession {
            buf_id,
            kind: ScanValueKind::I64,
            offsets,
            prev_bytes,
            hit_kinds: Vec::new(),
        },
    );
    sid
}

#[no_mangle]
pub extern "C" fn aero_memedit_scan_f32(buf_id: i64, target: f64, eps: f64) -> i64 {
    if !check_mem_perm("mem:read", "memedit.scan_f32") {
        return -1;
    }
    let tol = eps.abs().max(1e-6);
    let mut store = mem_store().lock().unwrap();
    let Some(b) = store.buffers.get(&buf_id) else {
        return -1;
    };
    let mut offsets = Vec::new();
    let mut prev_bytes = Vec::new();
    if b.data.len() >= 4 {
        for i in 0..=(b.data.len() - 4) {
            let sl = &b.data[i..i + 4];
            let v = f32::from_le_bytes([sl[0], sl[1], sl[2], sl[3]]) as f64;
            if v.is_finite() && (v - target).abs() <= tol {
                offsets.push(i);
                prev_bytes.push(sl.to_vec());
                if offsets.len() >= MAX_SCAN_HITS {
                    break;
                }
            }
        }
    }
    let sid = fresh_id();
    store.scans.insert(
        sid,
        ScanSession {
            buf_id,
            kind: ScanValueKind::F32,
            offsets,
            prev_bytes,
            hit_kinds: Vec::new(),
        },
    );
    sid
}

#[no_mangle]
pub extern "C" fn aero_memedit_scan_f64(buf_id: i64, target: f64, eps: f64) -> i64 {
    if !check_mem_perm("mem:read", "memedit.scan_f64") {
        return -1;
    }
    let tol = eps.abs().max(1e-9);
    let mut store = mem_store().lock().unwrap();
    let Some(b) = store.buffers.get(&buf_id) else {
        return -1;
    };
    let mut offsets = Vec::new();
    let mut prev_bytes = Vec::new();
    if b.data.len() >= 8 {
        for i in 0..=(b.data.len() - 8) {
            let sl = &b.data[i..i + 8];
            let v = f64::from_le_bytes([
                sl[0], sl[1], sl[2], sl[3], sl[4], sl[5], sl[6], sl[7],
            ]);
            if v.is_finite() && (v - target).abs() <= tol {
                offsets.push(i);
                prev_bytes.push(sl.to_vec());
                if offsets.len() >= MAX_SCAN_HITS {
                    break;
                }
            }
        }
    }
    let sid = fresh_id();
    store.scans.insert(
        sid,
        ScanSession {
            buf_id,
            kind: ScanValueKind::F64,
            offsets,
            prev_bytes,
            hit_kinds: Vec::new(),
        },
    );
    sid
}

#[no_mangle]
pub unsafe extern "C" fn aero_memedit_scan_pattern(
    buf_id: i64,
    pattern: *const c_char,
) -> i64 {
    if !check_mem_perm("mem:read", "memedit.scan_pattern") {
        return -1;
    }
    let pat_str = cstr_to_str(pattern);
    let mut pat: Vec<Option<u8>> = Vec::new();
    for tok in pat_str.split_whitespace() {
        if tok == "?" || tok == "??" {
            pat.push(None);
        } else {
            let clean = tok.trim_start_matches("0x").trim_start_matches("0X");
            let Ok(b) = u8::from_str_radix(clean, 16) else {
                return -1;
            };
            pat.push(Some(b));
        }
    }
    if pat.is_empty() {
        return -1;
    }
    let mut store = mem_store().lock().unwrap();
    let Some(b) = store.buffers.get(&buf_id) else {
        return -1;
    };
    let plen = pat.len();
    let mut offsets = Vec::new();
    let mut prev_bytes = Vec::new();
    if b.data.len() >= plen {
        for i in 0..=(b.data.len() - plen) {
            let mut matched = true;
            for (j, expected) in pat.iter().enumerate() {
                if let Some(exp) = expected {
                    if b.data[i + j] != *exp {
                        matched = false;
                        break;
                    }
                }
            }
            if matched {
                offsets.push(i);
                prev_bytes.push(b.data[i..i + plen].to_vec());
            }
        }
    }
    let sid = fresh_id();
    store.scans.insert(
        sid,
        ScanSession {
            buf_id,
            kind: ScanValueKind::Bytes,
            offsets,
            prev_bytes,
            hit_kinds: Vec::new(),
        },
    );
    sid
}

fn narrow_scan<F>(scan_id: i64, predicate: F) -> i64
where
    F: Fn(&[u8], &[u8], ScanValueKind) -> bool,
{
    if !check_mem_perm("mem:read", "memedit.next_scan") {
        return -1;
    }
    let mut store = mem_store().lock().unwrap();
    let Some(sess) = store.scans.get(&scan_id) else {
        return -1;
    };
    let buf_id = sess.buf_id;
    let kind = sess.kind;
    let old_offsets = sess.offsets.clone();
    let old_prev = sess.prev_bytes.clone();
    let old_kinds = sess.hit_kinds.clone();

    let Some(buf) = store.buffers.get(&buf_id) else {
        return -1;
    };
    let mut new_offsets = Vec::new();
    let mut new_prev = Vec::new();
    let mut new_kinds = Vec::new();
    for (idx, (off, prev)) in old_offsets.into_iter().zip(old_prev.into_iter()).enumerate() {
        let width = prev.len();
        let eff_kind = old_kinds.get(idx).copied().unwrap_or(kind);
        if let Some(cur) = buf.data.get(off..off.saturating_add(width)) {
            if predicate(prev.as_slice(), cur, eff_kind) {
                new_offsets.push(off);
                new_prev.push(cur.to_vec());
                if !old_kinds.is_empty() {
                    new_kinds.push(eff_kind);
                }
            }
        }
    }
    let count = new_offsets.len() as i64;
    if let Some(sess_mut) = store.scans.get_mut(&scan_id) {
        sess_mut.offsets = new_offsets;
        sess_mut.prev_bytes = new_prev;
        sess_mut.hit_kinds = new_kinds;
    }
    count
}

#[no_mangle]
pub extern "C" fn aero_memedit_next_scan_i32(scan_id: i64, target: i64) -> i64 {
    let needle = (target as i32).to_le_bytes();
    narrow_scan(scan_id, |_prev, cur, _k| cur.len() == 4 && cur == needle)
}

#[no_mangle]
pub extern "C" fn aero_memedit_next_scan_changed(scan_id: i64) -> i64 {
    narrow_scan(scan_id, |prev, cur, _k| prev != cur)
}

#[no_mangle]
pub extern "C" fn aero_memedit_next_scan_unchanged(scan_id: i64) -> i64 {
    narrow_scan(scan_id, |prev, cur, _k| prev == cur)
}

#[no_mangle]
pub extern "C" fn aero_memedit_next_scan_increased(scan_id: i64) -> i64 {
    narrow_scan(scan_id, |prev, cur, kind| match kind {
        ScanValueKind::U8 if prev.len() == 1 && cur.len() == 1 => cur[0] > prev[0],
        ScanValueKind::I16 if prev.len() == 2 && cur.len() == 2 => {
            i16::from_le_bytes([cur[0], cur[1]]) > i16::from_le_bytes([prev[0], prev[1]])
        }
        ScanValueKind::U16 if prev.len() == 2 && cur.len() == 2 => {
            u16::from_le_bytes([cur[0], cur[1]]) > u16::from_le_bytes([prev[0], prev[1]])
        }
        ScanValueKind::I32 if prev.len() == 4 && cur.len() == 4 => {
            let a = i32::from_le_bytes([prev[0], prev[1], prev[2], prev[3]]);
            let b = i32::from_le_bytes([cur[0], cur[1], cur[2], cur[3]]);
            b > a
        }
        ScanValueKind::I64 | ScanValueKind::Pointer if prev.len() == 8 && cur.len() == 8 => {
            let a = i64::from_le_bytes([
                prev[0], prev[1], prev[2], prev[3], prev[4], prev[5], prev[6], prev[7],
            ]);
            let b = i64::from_le_bytes([
                cur[0], cur[1], cur[2], cur[3], cur[4], cur[5], cur[6], cur[7],
            ]);
            b > a
        }
        ScanValueKind::F32 if prev.len() == 4 && cur.len() == 4 => {
            let a = f32::from_le_bytes([prev[0], prev[1], prev[2], prev[3]]);
            let b = f32::from_le_bytes([cur[0], cur[1], cur[2], cur[3]]);
            b > a
        }
        ScanValueKind::F64 if prev.len() == 8 && cur.len() == 8 => {
            let a = f64::from_le_bytes([
                prev[0], prev[1], prev[2], prev[3], prev[4], prev[5], prev[6], prev[7],
            ]);
            let b = f64::from_le_bytes([
                cur[0], cur[1], cur[2], cur[3], cur[4], cur[5], cur[6], cur[7],
            ]);
            b > a
        }
        _ => cur > prev,
    })
}

#[no_mangle]
pub extern "C" fn aero_memedit_next_scan_decreased(scan_id: i64) -> i64 {
    narrow_scan(scan_id, |prev, cur, kind| match kind {
        ScanValueKind::U8 if prev.len() == 1 && cur.len() == 1 => cur[0] < prev[0],
        ScanValueKind::I16 if prev.len() == 2 && cur.len() == 2 => {
            i16::from_le_bytes([cur[0], cur[1]]) < i16::from_le_bytes([prev[0], prev[1]])
        }
        ScanValueKind::U16 if prev.len() == 2 && cur.len() == 2 => {
            u16::from_le_bytes([cur[0], cur[1]]) < u16::from_le_bytes([prev[0], prev[1]])
        }
        ScanValueKind::I32 if prev.len() == 4 && cur.len() == 4 => {
            let a = i32::from_le_bytes([prev[0], prev[1], prev[2], prev[3]]);
            let b = i32::from_le_bytes([cur[0], cur[1], cur[2], cur[3]]);
            b < a
        }
        ScanValueKind::I64 | ScanValueKind::Pointer if prev.len() == 8 && cur.len() == 8 => {
            let a = i64::from_le_bytes([
                prev[0], prev[1], prev[2], prev[3], prev[4], prev[5], prev[6], prev[7],
            ]);
            let b = i64::from_le_bytes([
                cur[0], cur[1], cur[2], cur[3], cur[4], cur[5], cur[6], cur[7],
            ]);
            b < a
        }
        ScanValueKind::F32 if prev.len() == 4 && cur.len() == 4 => {
            let a = f32::from_le_bytes([prev[0], prev[1], prev[2], prev[3]]);
            let b = f32::from_le_bytes([cur[0], cur[1], cur[2], cur[3]]);
            b < a
        }
        ScanValueKind::F64 if prev.len() == 8 && cur.len() == 8 => {
            let a = f64::from_le_bytes([
                prev[0], prev[1], prev[2], prev[3], prev[4], prev[5], prev[6], prev[7],
            ]);
            let b = f64::from_le_bytes([
                cur[0], cur[1], cur[2], cur[3], cur[4], cur[5], cur[6], cur[7],
            ]);
            b < a
        }
        _ => cur < prev,
    })
}

#[no_mangle]
pub extern "C" fn aero_memedit_scan_count(scan_id: i64) -> i64 {
    mem_store()
        .lock()
        .unwrap()
        .scans
        .get(&scan_id)
        .map(|s| s.offsets.len() as i64)
        .unwrap_or(0)
}

#[no_mangle]
pub extern "C" fn aero_memedit_scan_get(scan_id: i64, idx: i64) -> i64 {
    if idx < 0 {
        return -1;
    }
    mem_store()
        .lock()
        .unwrap()
        .scans
        .get(&scan_id)
        .and_then(|s| s.offsets.get(idx as usize).copied())
        .map(|o| o as i64)
        .unwrap_or(-1)
}

#[no_mangle]
pub extern "C" fn aero_memedit_scan_free(scan_id: i64) {
    mem_store().lock().unwrap().scans.remove(&scan_id);
}

// --- Atomic Snapshots, Byte Diffing & Undo Stack ---

#[no_mangle]
pub extern "C" fn aero_memedit_snapshot(buf_id: i64) -> i64 {
    if !check_mem_perm("mem:read", "memedit.snapshot") {
        return -1;
    }
    let mut store = mem_store().lock().unwrap();
    let Some(b) = store.buffers.get(&buf_id) else {
        return -1;
    };
    let snap = b.data.clone();
    let sid = fresh_id();
    store.snapshots.insert(sid, MemSnapshot { buf_id, data: snap });
    sid
}

#[no_mangle]
pub extern "C" fn aero_memedit_restore(buf_id: i64, snap_id: i64) -> bool {
    if !check_mem_perm("mem:write", "memedit.restore") {
        return false;
    }
    let mut store = mem_store().lock().unwrap();
    let Some(snap) = store.snapshots.get(&snap_id) else {
        return false;
    };
    if snap.buf_id != buf_id {
        return false;
    }
    let snap_data = snap.data.clone();
    let Some(b) = store.buffers.get_mut(&buf_id) else {
        return false;
    };
    if b.readonly {
        return false;
    }
    b.data = snap_data;
    b.undo.clear();
    true
}

#[no_mangle]
pub extern "C" fn aero_memedit_diff_count(buf_id: i64, snap_id: i64) -> i64 {
    let store = mem_store().lock().unwrap();
    let (Some(b), Some(s)) = (store.buffers.get(&buf_id), store.snapshots.get(&snap_id)) else {
        return -1;
    };
    let common = b.data.len().min(s.data.len());
    let mut diffs = (b.data.len() as i64 - s.data.len() as i64).abs();
    for i in 0..common {
        if b.data[i] != s.data[i] {
            diffs += 1;
        }
    }
    diffs
}

#[no_mangle]
pub extern "C" fn aero_memedit_diff_summary(buf_id: i64, snap_id: i64) -> *mut c_char {
    let store = mem_store().lock().unwrap();
    let (Some(b), Some(s)) = (store.buffers.get(&buf_id), store.snapshots.get(&snap_id)) else {
        return alloc_cstr("");
    };
    let common = b.data.len().min(s.data.len());
    let mut lines = Vec::new();
    for i in 0..common {
        if b.data[i] != s.data[i] {
            lines.push(format!("0x{:08X}: {:02X} -> {:02X}", i, s.data[i], b.data[i]));
            if lines.len() >= 128 {
                lines.push("... (truncated at 128 byte diffs)".to_string());
                break;
            }
        }
    }
    alloc_cstr(&lines.join("\n"))
}

#[no_mangle]
pub extern "C" fn aero_memedit_undo(buf_id: i64) -> bool {
    if !check_mem_perm("mem:write", "memedit.undo") {
        return false;
    }
    let mut store = mem_store().lock().unwrap();
    let Some(b) = store.buffers.get_mut(&buf_id) else {
        return false;
    };
    if b.readonly {
        return false;
    }
    let Some(entry) = b.undo.pop() else {
        return false;
    };
    let end = entry.offset + entry.old_bytes.len();
    if end > b.data.len() {
        return false;
    }
    b.data[entry.offset..end].copy_from_slice(&entry.old_bytes);
    true
}

#[no_mangle]
pub extern "C" fn aero_memedit_undo_depth(buf_id: i64) -> i64 {
    mem_store()
        .lock()
        .unwrap()
        .buffers
        .get(&buf_id)
        .map(|b| b.undo.len() as i64)
        .unwrap_or(0)
}

#[no_mangle]
pub extern "C" fn aero_memedit_snapshot_free(snap_id: i64) {
    mem_store().lock().unwrap().snapshots.remove(&snap_id);
}

// --- HookEngine Parity Extensions: i16/u32 R/W, Unknown Init, Parallel Multi-Thread Scan,
//     UTF-8/UTF-16 Scan, Pointer Scanner & Chain Resolver, Hex & Safe Formula/Condition Eval ---

#[no_mangle]
pub extern "C" fn aero_memedit_read_i16(buf_id: i64, off: i64) -> i64 {
    if off < 0 || !check_mem_perm("mem:read", "memedit.read_i16") {
        return 0;
    }
    let o = off as usize;
    let store = mem_store().lock().unwrap();
    let Some(b) = store.buffers.get(&buf_id) else {
        return 0;
    };
    let Some(sl) = b.data.get(o..o.saturating_add(2)) else {
        return 0;
    };
    i16::from_le_bytes([sl[0], sl[1]]) as i64
}

#[no_mangle]
pub extern "C" fn aero_memedit_write_i16(buf_id: i64, off: i64, val: i64) -> bool {
    if off < 0 || !check_mem_perm("mem:write", "memedit.write_i16") {
        return false;
    }
    let mut store = mem_store().lock().unwrap();
    store.write_tracked(buf_id, off as usize, &(val as i16).to_le_bytes(), "write_i16", None)
}

#[no_mangle]
pub extern "C" fn aero_memedit_read_u32(buf_id: i64, off: i64) -> i64 {
    if off < 0 || !check_mem_perm("mem:read", "memedit.read_u32") {
        return 0;
    }
    let o = off as usize;
    let store = mem_store().lock().unwrap();
    let Some(b) = store.buffers.get(&buf_id) else {
        return 0;
    };
    let Some(sl) = b.data.get(o..o.saturating_add(4)) else {
        return 0;
    };
    u32::from_le_bytes([sl[0], sl[1], sl[2], sl[3]]) as i64
}

#[no_mangle]
pub extern "C" fn aero_memedit_write_u32(buf_id: i64, off: i64, val: i64) -> bool {
    if off < 0 || !check_mem_perm("mem:write", "memedit.write_u32") {
        return false;
    }
    let mut store = mem_store().lock().unwrap();
    store.write_tracked(buf_id, off as usize, &(val as u32).to_le_bytes(), "write_u32", None)
}

#[no_mangle]
pub extern "C" fn aero_memedit_scan_unknown_init(buf_id: i64, width: i64) -> i64 {
    if !check_mem_perm("mem:read", "memedit.scan_unknown_init") {
        return -1;
    }
    let w = match width {
        1 => 1usize,
        2 => 2usize,
        8 => 8usize,
        _ => 4usize,
    };
    let kind = match w {
        1 => ScanValueKind::U8,
        2 => ScanValueKind::I16,
        4 => ScanValueKind::I32,
        8 => ScanValueKind::I64,
        _ => ScanValueKind::Bytes,
    };
    let mut store = mem_store().lock().unwrap();
    let Some(b) = store.buffers.get(&buf_id) else {
        return -1;
    };
    let max_slots = (b.data.len() / w).min(500_000);
    let mut offsets = Vec::with_capacity(max_slots);
    let mut prev_bytes = Vec::with_capacity(max_slots);
    for idx in 0..max_slots {
        let off = idx * w;
        offsets.push(off);
        prev_bytes.push(b.data[off..off + w].to_vec());
    }
    let sid = fresh_id();
    store.scans.insert(
        sid,
        ScanSession {
            buf_id,
            kind,
            offsets,
            prev_bytes,
            hit_kinds: Vec::new(),
        },
    );
    sid
}

#[no_mangle]
pub extern "C" fn aero_memedit_scan_u8(buf_id: i64, target: i64) -> i64 {
    if !check_mem_perm("mem:read", "memedit.scan_u8") {
        return -1;
    }
    let bval = (target & 0xFF) as u8;
    let mut store = mem_store().lock().unwrap();
    let Some(b) = store.buffers.get(&buf_id) else {
        return -1;
    };
    let mut offsets = Vec::new();
    let mut prev_bytes = Vec::new();
    for (i, &v) in b.data.iter().enumerate() {
        if v == bval {
            offsets.push(i);
            prev_bytes.push(vec![v]);
            if offsets.len() >= 500_000 {
                break;
            }
        }
    }
    let sid = fresh_id();
    store.scans.insert(
        sid,
        ScanSession {
            buf_id,
            kind: ScanValueKind::U8,
            offsets,
            prev_bytes,
            hit_kinds: Vec::new(),
        },
    );
    sid
}

#[no_mangle]
pub extern "C" fn aero_memedit_scan_i16(buf_id: i64, target: i64) -> i64 {
    if !check_mem_perm("mem:read", "memedit.scan_i16") {
        return -1;
    }
    let needle = (target as i16).to_le_bytes();
    let mut store = mem_store().lock().unwrap();
    let Some(b) = store.buffers.get(&buf_id) else {
        return -1;
    };
    let mut offsets = Vec::new();
    let mut prev_bytes = Vec::new();
    if b.data.len() >= 2 {
        for i in 0..=(b.data.len() - 2) {
            if b.data[i..i + 2] == needle {
                offsets.push(i);
                prev_bytes.push(needle.to_vec());
                if offsets.len() >= 500_000 {
                    break;
                }
            }
        }
    }
    let sid = fresh_id();
    store.scans.insert(
        sid,
        ScanSession {
            buf_id,
            kind: ScanValueKind::I16,
            offsets,
            prev_bytes,
            hit_kinds: Vec::new(),
        },
    );
    sid
}

#[no_mangle]
pub unsafe extern "C" fn aero_memedit_scan_str(buf_id: i64, text: *const c_char) -> i64 {
    if !check_mem_perm("mem:read", "memedit.scan_str") {
        return -1;
    }
    let needle = cstr_to_str(text).as_bytes().to_vec();
    if needle.is_empty() {
        return -1;
    }
    let mut store = mem_store().lock().unwrap();
    let Some(b) = store.buffers.get(&buf_id) else {
        return -1;
    };
    let mut offsets = Vec::new();
    let mut prev_bytes = Vec::new();
    let nlen = needle.len();
    if b.data.len() >= nlen {
        for i in 0..=(b.data.len() - nlen) {
            if b.data[i..i + nlen] == needle[..] {
                offsets.push(i);
                prev_bytes.push(needle.clone());
                if offsets.len() >= 100_000 {
                    break;
                }
            }
        }
    }
    let sid = fresh_id();
    store.scans.insert(
        sid,
        ScanSession {
            buf_id,
            kind: ScanValueKind::Str,
            offsets,
            prev_bytes,
            hit_kinds: Vec::new(),
        },
    );
    sid
}

#[no_mangle]
pub unsafe extern "C" fn aero_memedit_scan_utf16(buf_id: i64, text: *const c_char) -> i64 {
    if !check_mem_perm("mem:read", "memedit.scan_utf16") {
        return -1;
    }
    let s = cstr_to_str(text);
    let mut needle = Vec::with_capacity(s.len() * 2);
    for u in s.encode_utf16() {
        needle.extend_from_slice(&u.to_le_bytes());
    }
    if needle.is_empty() {
        return -1;
    }
    let mut store = mem_store().lock().unwrap();
    let Some(b) = store.buffers.get(&buf_id) else {
        return -1;
    };
    let mut offsets = Vec::new();
    let mut prev_bytes = Vec::new();
    let nlen = needle.len();
    if b.data.len() >= nlen {
        for i in 0..=(b.data.len() - nlen) {
            if b.data[i..i + nlen] == needle[..] {
                offsets.push(i);
                prev_bytes.push(needle.clone());
                if offsets.len() >= 100_000 {
                    break;
                }
            }
        }
    }
    let sid = fresh_id();
    store.scans.insert(
        sid,
        ScanSession {
            buf_id,
            kind: ScanValueKind::Utf16,
            offsets,
            prev_bytes,
            hit_kinds: Vec::new(),
        },
    );
    sid
}

#[no_mangle]
pub extern "C" fn aero_memedit_scan_i32_parallel(
    buf_id: i64,
    target: i64,
    threads: i64,
) -> i64 {
    if !check_mem_perm("mem:read", "memedit.scan_i32_parallel") {
        return -1;
    }
    let needle = (target as i32).to_le_bytes();
    let worker_count = if threads <= 0 {
        std::thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(4)
    } else {
        (threads as usize).clamp(1, 32)
    };

    let mut store = mem_store().lock().unwrap();
    let Some(b) = store.buffers.get(&buf_id) else {
        return -1;
    };
    let data = b.data.as_slice();
    let len = data.len();
    if len < 4 {
        let sid = fresh_id();
        store.scans.insert(
            sid,
            ScanSession {
                buf_id,
                kind: ScanValueKind::I32,
                offsets: Vec::new(),
                prev_bytes: Vec::new(),
                hit_kinds: Vec::new(),
            },
        );
        return sid;
    }

    let total_positions = len - 3;
    let chunk = (total_positions + worker_count - 1) / worker_count;
    let mut merged: Vec<usize> = std::thread::scope(|sc| {
        let mut handles = Vec::with_capacity(worker_count);
        for w in 0..worker_count {
            let start = w * chunk;
            if start >= total_positions {
                break;
            }
            let end = (start + chunk).min(total_positions);
            handles.push(sc.spawn(move || {
                let mut local = Vec::new();
                let b0 = needle[0];
                let b1 = needle[1];
                let b2 = needle[2];
                let b3 = needle[3];
                for i in start..end {
                    if data[i] == b0
                        && data[i + 1] == b1
                        && data[i + 2] == b2
                        && data[i + 3] == b3
                    {
                        local.push(i);
                    }
                }
                local
            }));
        }
        let mut all = Vec::new();
        for h in handles {
            if let Ok(part) = h.join() {
                all.extend(part);
            }
        }
        all
    });
    merged.truncate(500_000);
    let prev_bytes = vec![needle.to_vec(); merged.len()];
    let sid = fresh_id();
    store.scans.insert(
        sid,
        ScanSession {
            buf_id,
            kind: ScanValueKind::I32,
            offsets: merged,
            prev_bytes,
            hit_kinds: Vec::new(),
        },
    );
    sid
}

#[no_mangle]
pub unsafe extern "C" fn aero_memedit_scan_pattern_parallel(
    buf_id: i64,
    pattern: *const c_char,
    threads: i64,
) -> i64 {
    if !check_mem_perm("mem:read", "memedit.scan_pattern_parallel") {
        return -1;
    }
    let pat_str = cstr_to_str(pattern);
    let mut pat: Vec<Option<u8>> = Vec::new();
    for tok in pat_str.split_whitespace() {
        if tok == "?" || tok == "??" || tok == "xx" || tok == "XX" {
            pat.push(None);
        } else {
            let clean = tok.trim_start_matches("0x").trim_start_matches("0X");
            let Ok(b) = u8::from_str_radix(clean, 16) else {
                return -1;
            };
            pat.push(Some(b));
        }
    }
    if pat.is_empty() {
        return -1;
    }
    let worker_count = if threads <= 0 {
        std::thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(4)
    } else {
        (threads as usize).clamp(1, 32)
    };

    let mut store = mem_store().lock().unwrap();
    let Some(b) = store.buffers.get(&buf_id) else {
        return -1;
    };
    let data = b.data.as_slice();
    let plen = pat.len();
    if data.len() < plen {
        let sid = fresh_id();
        store.scans.insert(
            sid,
            ScanSession {
                buf_id,
                kind: ScanValueKind::Bytes,
                offsets: Vec::new(),
                prev_bytes: Vec::new(),
                hit_kinds: Vec::new(),
            },
        );
        return sid;
    }

    // Anchor optimization: find first concrete byte to skip non-matching positions rapidly
    let anchor = pat
        .iter()
        .enumerate()
        .find_map(|(idx, opt)| opt.map(|byte| (idx, byte)));
    let total_positions = data.len() - plen + 1;
    let chunk = (total_positions + worker_count - 1) / worker_count;
    let pat_ref = pat.as_slice();

    let mut merged: Vec<usize> = std::thread::scope(|sc| {
        let mut handles = Vec::with_capacity(worker_count);
        for w in 0..worker_count {
            let start = w * chunk;
            if start >= total_positions {
                break;
            }
            let end = (start + chunk).min(total_positions);
            handles.push(sc.spawn(move || {
                let mut local = Vec::new();
                for i in start..end {
                    if let Some((aidx, abyte)) = anchor {
                        if data[i + aidx] != abyte {
                            continue;
                        }
                    }
                    let mut ok = true;
                    for (j, exp) in pat_ref.iter().enumerate() {
                        if let Some(eb) = exp {
                            if data[i + j] != *eb {
                                ok = false;
                                break;
                            }
                        }
                    }
                    if ok {
                        local.push(i);
                    }
                }
                local
            }));
        }
        let mut all = Vec::new();
        for h in handles {
            if let Ok(part) = h.join() {
                all.extend(part);
            }
        }
        all
    });
    merged.truncate(500_000);
    let prev_bytes: Vec<Vec<u8>> = merged
        .iter()
        .map(|&off| data[off..off + plen].to_vec())
        .collect();
    let sid = fresh_id();
    store.scans.insert(
        sid,
        ScanSession {
            buf_id,
            kind: ScanValueKind::Bytes,
            offsets: merged,
            prev_bytes,
            hit_kinds: Vec::new(),
        },
    );
    sid
}

#[no_mangle]
pub extern "C" fn aero_memedit_next_scan_f32(scan_id: i64, target: f64, eps: f64) -> i64 {
    let tol = eps.abs().max(1e-5);
    narrow_scan(scan_id, |_prev, cur, _k| {
        if cur.len() != 4 {
            return false;
        }
        let v = f32::from_le_bytes([cur[0], cur[1], cur[2], cur[3]]) as f64;
        v.is_finite() && (v - target).abs() <= tol
    })
}

#[no_mangle]
pub extern "C" fn aero_memedit_next_scan_f64(scan_id: i64, target: f64, eps: f64) -> i64 {
    let tol = eps.abs().max(1e-9);
    narrow_scan(scan_id, |_prev, cur, _k| {
        if cur.len() != 8 {
            return false;
        }
        let v = f64::from_le_bytes([
            cur[0], cur[1], cur[2], cur[3], cur[4], cur[5], cur[6], cur[7],
        ]);
        v.is_finite() && (v - target).abs() <= tol
    })
}

#[no_mangle]
pub extern "C" fn aero_memedit_scan_pointer(
    buf_id: i64,
    target_off: i64,
    max_delta: i64,
    ptr_width: i64,
) -> i64 {
    if target_off < 0 || max_delta < 0 || !check_mem_perm("mem:read", "memedit.scan_pointer") {
        return -1;
    }
    let w = if ptr_width == 4 { 4usize } else { 8usize };
    let lo = target_off.saturating_sub(max_delta).max(0) as u64;
    let hi = target_off.saturating_add(max_delta) as u64;

    let mut store = mem_store().lock().unwrap();
    let Some(b) = store.buffers.get(&buf_id) else {
        return -1;
    };
    let mut offsets = Vec::new();
    let mut prev_bytes = Vec::new();
    let mut pos = 0usize;
    while pos + w <= b.data.len() {
        let ptr_val = if w == 8 {
            u64::from_le_bytes([
                b.data[pos],
                b.data[pos + 1],
                b.data[pos + 2],
                b.data[pos + 3],
                b.data[pos + 4],
                b.data[pos + 5],
                b.data[pos + 6],
                b.data[pos + 7],
            ])
        } else {
            u32::from_le_bytes([
                b.data[pos],
                b.data[pos + 1],
                b.data[pos + 2],
                b.data[pos + 3],
            ]) as u64
        };
        if (ptr_val != 0 || target_off == 0) && ptr_val >= lo && ptr_val <= hi {
            offsets.push(pos);
            prev_bytes.push(b.data[pos..pos + w].to_vec());
            if offsets.len() >= 100_000 {
                break;
            }
        }
        pos += w;
    }
    let sid = fresh_id();
    store.scans.insert(
        sid,
        ScanSession {
            buf_id,
            kind: ScanValueKind::Pointer,
            offsets,
            prev_bytes,
            hit_kinds: Vec::new(),
        },
    );
    sid
}

fn parse_int_or_hex(raw: &str) -> Option<i64> {
    let s = raw.trim().trim_start_matches('+');
    if s.is_empty() {
        return None;
    }
    if let Some(neg) = s.strip_prefix('-') {
        if neg.starts_with('-') || neg.starts_with('+') {
            return None;
        }
        if let Some(hx) = neg.strip_prefix("0x").or_else(|| neg.strip_prefix("0X")) {
            let u = u64::from_str_radix(hx, 16).ok()?;
            return (0u64.wrapping_sub(u) as i64).into();
        }
        return s.parse::<i64>().ok();
    }
    if let Some(hx) = s.strip_prefix("0x").or_else(|| s.strip_prefix("0X")) {
        i64::from_str_radix(hx, 16).ok()
    } else {
        s.parse::<i64>().ok()
    }
}

#[no_mangle]
pub unsafe extern "C" fn aero_memedit_resolve_chain(
    buf_id: i64,
    base_off: i64,
    offsets_csv: *const c_char,
    ptr_width: i64,
) -> i64 {
    if base_off < 0 || !check_mem_perm("mem:read", "memedit.resolve_chain") {
        return -1;
    }
    let csv = cstr_to_str(offsets_csv);
    let w = if ptr_width == 4 { 4usize } else { 8usize };
    let store = mem_store().lock().unwrap();
    let Some(b) = store.buffers.get(&buf_id) else {
        return -1;
    };
    let mut addr = base_off;
    for tok in csv.split(|c| c == ',' || c == '|' || c == ';') {
        let t = tok.trim();
        if t.is_empty() {
            continue;
        }
        let Some(delta) = parse_int_or_hex(t) else {
            return -1;
        };
        if addr < 0 || (addr as usize) + w > b.data.len() {
            return -1;
        }
        let o = addr as usize;
        let ptr_val = if w == 8 {
            i64::from_le_bytes([
                b.data[o],
                b.data[o + 1],
                b.data[o + 2],
                b.data[o + 3],
                b.data[o + 4],
                b.data[o + 5],
                b.data[o + 6],
                b.data[o + 7],
            ])
        } else {
            u32::from_le_bytes([b.data[o], b.data[o + 1], b.data[o + 2], b.data[o + 3]]) as i64
        };
        if ptr_val <= 0 {
            return -1;
        }
        addr = ptr_val.saturating_add(delta);
    }
    if addr < 0 || (addr as usize) >= b.data.len() {
        return -1;
    }
    addr
}

#[no_mangle]
pub extern "C" fn aero_memedit_to_hex(val: i64) -> *mut c_char {
    if val < 0 {
        alloc_cstr(&format!("-0x{:X}", val.unsigned_abs()))
    } else {
        alloc_cstr(&format!("0x{:08X}", val as u64))
    }
}

#[no_mangle]
pub unsafe extern "C" fn aero_memedit_parse_hex(s: *const c_char) -> i64 {
    parse_int_or_hex(cstr_to_str(s)).unwrap_or(0)
}

// --- Pure Rust Safe Recursive-Descent Expression & Condition Evaluator (for HT Engine) ---

const MAX_EXPR_DEPTH: usize = 64;

struct ExprParser<'a> {
    bytes: &'a [u8],
    pos: usize,
    current: f64,
    depth: usize,
}

impl<'a> ExprParser<'a> {
    fn new(src: &'a str, current: f64) -> Self {
        Self {
            bytes: src.as_bytes(),
            pos: 0,
            current,
            depth: 0,
        }
    }

    fn skip_ws(&mut self) {
        while self.pos < self.bytes.len() && self.bytes[self.pos].is_ascii_whitespace() {
            self.pos += 1;
        }
    }

    fn peek(&mut self) -> Option<u8> {
        self.skip_ws();
        self.bytes.get(self.pos).copied()
    }

    fn starts_with(&mut self, s: &str) -> bool {
        self.skip_ws();
        self.bytes[self.pos..].starts_with(s.as_bytes())
    }

    fn parse_or(&mut self) -> Option<f64> {
        let mut lhs = self.parse_and()?;
        loop {
            if self.starts_with("||") {
                self.pos += 2;
                let rhs = self.parse_and()?;
                lhs = if lhs != 0.0 || rhs != 0.0 { 1.0 } else { 0.0 };
            } else {
                break;
            }
        }
        Some(lhs)
    }

    fn parse_and(&mut self) -> Option<f64> {
        let mut lhs = self.parse_cmp()?;
        loop {
            if self.starts_with("&&") {
                self.pos += 2;
                let rhs = self.parse_cmp()?;
                lhs = if lhs != 0.0 && rhs != 0.0 { 1.0 } else { 0.0 };
            } else {
                break;
            }
        }
        Some(lhs)
    }

    fn parse_cmp(&mut self) -> Option<f64> {
        let mut lhs = self.parse_add()?;
        loop {
            if self.starts_with("==") {
                self.pos += 2;
                let rhs = self.parse_add()?;
                lhs = if (lhs - rhs).abs() < 1e-9 { 1.0 } else { 0.0 };
            } else if self.starts_with("!=") {
                self.pos += 2;
                let rhs = self.parse_add()?;
                lhs = if (lhs - rhs).abs() >= 1e-9 { 1.0 } else { 0.0 };
            } else if self.starts_with("<=") {
                self.pos += 2;
                let rhs = self.parse_add()?;
                lhs = if lhs <= rhs { 1.0 } else { 0.0 };
            } else if self.starts_with(">=") {
                self.pos += 2;
                let rhs = self.parse_add()?;
                lhs = if lhs >= rhs { 1.0 } else { 0.0 };
            } else if self.peek() == Some(b'<') {
                self.pos += 1;
                let rhs = self.parse_add()?;
                lhs = if lhs < rhs { 1.0 } else { 0.0 };
            } else if self.peek() == Some(b'>') {
                self.pos += 1;
                let rhs = self.parse_add()?;
                lhs = if lhs > rhs { 1.0 } else { 0.0 };
            } else {
                break;
            }
        }
        Some(lhs)
    }

    fn parse_add(&mut self) -> Option<f64> {
        let mut lhs = self.parse_mul()?;
        loop {
            match self.peek() {
                Some(b'+') => {
                    self.pos += 1;
                    lhs += self.parse_mul()?;
                }
                Some(b'-') => {
                    self.pos += 1;
                    lhs -= self.parse_mul()?;
                }
                _ => break,
            }
        }
        Some(lhs)
    }

    fn parse_mul(&mut self) -> Option<f64> {
        let mut lhs = self.parse_unary()?;
        loop {
            match self.peek() {
                Some(b'*') => {
                    self.pos += 1;
                    lhs *= self.parse_unary()?;
                }
                Some(b'/') => {
                    self.pos += 1;
                    let rhs = self.parse_unary()?;
                    if rhs.abs() < 1e-12 {
                        return None;
                    }
                    lhs /= rhs;
                }
                Some(b'%') => {
                    self.pos += 1;
                    let rhs = self.parse_unary()?;
                    if rhs.abs() < 1e-12 {
                        return None;
                    }
                    lhs %= rhs;
                }
                _ => break,
            }
        }
        Some(lhs)
    }

    fn parse_unary(&mut self) -> Option<f64> {
        match self.peek() {
            Some(b'-') => {
                self.pos += 1;
                Some(-self.parse_unary()?)
            }
            Some(b'+') => {
                self.pos += 1;
                self.parse_unary()
            }
            Some(b'!') => {
                self.pos += 1;
                let v = self.parse_unary()?;
                Some(if v == 0.0 { 1.0 } else { 0.0 })
            }
            _ => self.parse_primary(),
        }
    }

    fn parse_primary(&mut self) -> Option<f64> {
        if self.depth >= MAX_EXPR_DEPTH {
            return None;
        }
        self.depth += 1;
        let res = self.parse_primary_inner();
        self.depth -= 1;
        res
    }

    fn parse_primary_inner(&mut self) -> Option<f64> {
        self.skip_ws();
        let ch = *self.bytes.get(self.pos)?;
        if ch == b'(' {
            self.pos += 1;
            let v = self.parse_or()?;
            if self.peek() != Some(b')') {
                return None;
            }
            self.pos += 1;
            return Some(v);
        }
        if ch.is_ascii_digit() || ch == b'.' {
            let start = self.pos;
            while self.pos < self.bytes.len()
                && (self.bytes[self.pos].is_ascii_digit() || self.bytes[self.pos] == b'.')
            {
                self.pos += 1;
            }
            let s = std::str::from_utf8(&self.bytes[start..self.pos]).ok()?;
            return s.parse::<f64>().ok();
        }
        if ch.is_ascii_alphabetic() || ch == b'_' {
            let start = self.pos;
            while self.pos < self.bytes.len()
                && (self.bytes[self.pos].is_ascii_alphanumeric() || self.bytes[self.pos] == b'_')
            {
                self.pos += 1;
            }
            let ident = std::str::from_utf8(&self.bytes[start..self.pos]).ok()?;
            if ident == "current" || ident == "x" || ident == "val" {
                return Some(self.current);
            }
            if self.peek() == Some(b'(') {
                self.pos += 1;
                let mut args = Vec::new();
                if self.peek() != Some(b')') {
                    loop {
                        args.push(self.parse_or()?);
                        if self.peek() == Some(b',') {
                            self.pos += 1;
                        } else {
                            break;
                        }
                    }
                }
                if self.peek() != Some(b')') {
                    return None;
                }
                self.pos += 1;
                return match (ident, args.as_slice()) {
                    ("abs", [a]) => Some(a.abs()),
                    ("floor", [a]) => Some(a.floor()),
                    ("ceil", [a]) => Some(a.ceil()),
                    ("min", [a, b]) => Some(a.min(*b)),
                    ("max", [a, b]) => Some(a.max(*b)),
                    ("clamp", [v, lo, hi]) => Some(v.clamp(*lo, *hi)),
                    _ => None,
                };
            }
        }
        None
    }
}

#[no_mangle]
pub unsafe extern "C" fn aero_memedit_eval_formula(expr: *const c_char, current: f64) -> f64 {
    let s = cstr_to_str(expr);
    let mut p = ExprParser::new(s, current);
    p.parse_or()
        .filter(|v| v.is_finite())
        .unwrap_or(current)
}

#[no_mangle]
pub unsafe extern "C" fn aero_memedit_eval_condition(expr: *const c_char, current: f64) -> bool {
    let s = cstr_to_str(expr);
    let mut p = ExprParser::new(s, current);
    p.parse_or().map(|v| v.is_finite() && v != 0.0).unwrap_or(false)
}

// ============================================================================
// PART 3: FULL TYPED SCANNER (BYTE/WORD/INT/INT64/FLOAT/DOUBLE/STRING/UTF16/
//         AOB/POINTER/ALL), APPLY ALL, FREEZE ENGINE & "WHO WRITES" WATCHPOINTS
// ============================================================================

#[no_mangle]
pub extern "C" fn aero_memedit_read_u16(buf_id: i64, off: i64) -> i64 {
    if off < 0 || !check_mem_perm("mem:read", "memedit.read_u16") {
        return 0;
    }
    let o = off as usize;
    let store = mem_store().lock().unwrap();
    let Some(b) = store.buffers.get(&buf_id) else {
        return 0;
    };
    let Some(sl) = b.data.get(o..o.saturating_add(2)) else {
        return 0;
    };
    u16::from_le_bytes([sl[0], sl[1]]) as i64
}

#[no_mangle]
pub extern "C" fn aero_memedit_write_u16(buf_id: i64, off: i64, val: i64) -> bool {
    if off < 0 || !check_mem_perm("mem:write", "memedit.write_u16") {
        return false;
    }
    let mut store = mem_store().lock().unwrap();
    store.write_tracked(buf_id, off as usize, &(val as u16).to_le_bytes(), "write_u16", None)
}

#[no_mangle]
pub extern "C" fn aero_memedit_read_utf16(buf_id: i64, off: i64, max_chars: i64) -> *mut c_char {
    if off < 0 || max_chars <= 0 || !check_mem_perm("mem:read", "memedit.read_utf16") {
        return alloc_cstr("");
    }
    let o = off as usize;
    let store = mem_store().lock().unwrap();
    let Some(b) = store.buffers.get(&buf_id) else {
        return alloc_cstr("");
    };
    if o + 2 > b.data.len() {
        return alloc_cstr("");
    }
    let max_bytes = ((max_chars as usize).min(4096)) * 2;
    let end = (o + max_bytes).min(b.data.len());
    let mut units = Vec::new();
    let mut pos = o;
    while pos + 2 <= end {
        let u = u16::from_le_bytes([b.data[pos], b.data[pos + 1]]);
        if u == 0 {
            break;
        }
        units.push(u);
        pos += 2;
    }
    alloc_cstr(&String::from_utf16_lossy(&units))
}

#[no_mangle]
pub unsafe extern "C" fn aero_memedit_write_utf16(
    buf_id: i64,
    off: i64,
    text: *const c_char,
) -> bool {
    if off < 0 || !check_mem_perm("mem:write", "memedit.write_utf16") {
        return false;
    }
    let s = cstr_to_str(text);
    let mut bytes = Vec::with_capacity(s.len() * 2);
    for u in s.encode_utf16() {
        bytes.extend_from_slice(&u.to_le_bytes());
    }
    if bytes.is_empty() {
        return false;
    }
    let mut store = mem_store().lock().unwrap();
    store.write_tracked(buf_id, off as usize, &bytes, "write_utf16", None)
}

#[no_mangle]
pub extern "C" fn aero_memedit_scan_u16(buf_id: i64, target: i64) -> i64 {
    if !check_mem_perm("mem:read", "memedit.scan_u16") {
        return -1;
    }
    let needle = (target as u16).to_le_bytes();
    let mut store = mem_store().lock().unwrap();
    let Some(b) = store.buffers.get(&buf_id) else {
        return -1;
    };
    let mut offsets = Vec::new();
    let mut prev_bytes = Vec::new();
    if b.data.len() >= 2 {
        for i in 0..=(b.data.len() - 2) {
            if b.data[i..i + 2] == needle {
                offsets.push(i);
                prev_bytes.push(needle.to_vec());
                if offsets.len() >= 500_000 {
                    break;
                }
            }
        }
    }
    let sid = fresh_id();
    store.scans.insert(
        sid,
        ScanSession {
            buf_id,
            kind: ScanValueKind::U16,
            offsets,
            prev_bytes,
            hit_kinds: Vec::new(),
        },
    );
    sid
}

#[no_mangle]
pub extern "C" fn aero_memedit_scan_i64_parallel(
    buf_id: i64,
    target: i64,
    threads: i64,
) -> i64 {
    if !check_mem_perm("mem:read", "memedit.scan_i64_parallel") {
        return -1;
    }
    let needle = target.to_le_bytes();
    let worker_count = if threads <= 0 {
        std::thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(4)
    } else {
        (threads as usize).clamp(1, 32)
    };
    let mut store = mem_store().lock().unwrap();
    let Some(b) = store.buffers.get(&buf_id) else {
        return -1;
    };
    let data = b.data.as_slice();
    let len = data.len();
    if len < 8 {
        let sid = fresh_id();
        store.scans.insert(
            sid,
            ScanSession {
                buf_id,
                kind: ScanValueKind::I64,
                offsets: Vec::new(),
                prev_bytes: Vec::new(),
                hit_kinds: Vec::new(),
            },
        );
        return sid;
    }
    let total_positions = len - 7;
    let chunk = (total_positions + worker_count - 1) / worker_count;
    let mut merged: Vec<usize> = std::thread::scope(|sc| {
        let mut handles = Vec::with_capacity(worker_count);
        for w in 0..worker_count {
            let start = w * chunk;
            if start >= total_positions {
                break;
            }
            let end = (start + chunk).min(total_positions);
            handles.push(sc.spawn(move || {
                let mut local = Vec::new();
                for i in start..end {
                    if data[i..i + 8] == needle {
                        local.push(i);
                    }
                }
                local
            }));
        }
        let mut all = Vec::new();
        for h in handles {
            if let Ok(part) = h.join() {
                all.extend(part);
            }
        }
        all
    });
    merged.truncate(500_000);
    let prev_bytes = vec![needle.to_vec(); merged.len()];
    let sid = fresh_id();
    store.scans.insert(
        sid,
        ScanSession {
            buf_id,
            kind: ScanValueKind::I64,
            offsets: merged,
            prev_bytes,
            hit_kinds: Vec::new(),
        },
    );
    sid
}

/// Scans simultaneously for ALL numeric representations of `val_str`:
/// BYTE (u8), WORD (u16/i16), INT (i32), INT64 (i64), FLOAT (f32), DOUBLE (f64)!
#[no_mangle]
pub unsafe extern "C" fn aero_memedit_scan_all_values(
    buf_id: i64,
    val_str: *const c_char,
) -> i64 {
    if !check_mem_perm("mem:read", "memedit.scan_all_values") {
        return -1;
    }
    let raw = cstr_to_str(val_str).trim();
    if raw.is_empty() {
        return -1;
    }
    let as_i64 = parse_int_or_hex(raw);
    let as_f64 = raw.parse::<f64>().ok().filter(|v| v.is_finite());
    if as_i64.is_none() && as_f64.is_none() {
        return -1;
    }

    let mut store = mem_store().lock().unwrap();
    let Some(b) = store.buffers.get(&buf_id) else {
        return -1;
    };
    let data = b.data.as_slice();
    let len = data.len();
    let mut offsets = Vec::new();
    let mut prev_bytes = Vec::new();
    let mut hit_kinds = Vec::new();

    if let Some(iv) = as_i64 {
        // INT (i32) — 4-byte aligned & unaligned
        if iv >= i32::MIN as i64 && iv <= u32::MAX as i64 && len >= 4 {
            let n = (iv as i32).to_le_bytes();
            for i in 0..=(len - 4) {
                if data[i..i + 4] == n {
                    offsets.push(i);
                    prev_bytes.push(n.to_vec());
                    hit_kinds.push(ScanValueKind::I32);
                    if offsets.len() >= 250_000 { break; }
                }
            }
        }
        // INT64 (i64)
        if len >= 8 && offsets.len() < 250_000 {
            let n = iv.to_le_bytes();
            for i in 0..=(len - 8) {
                if data[i..i + 8] == n {
                    offsets.push(i);
                    prev_bytes.push(n.to_vec());
                    hit_kinds.push(ScanValueKind::I64);
                    if offsets.len() >= 250_000 { break; }
                }
            }
        }
        // WORD (u16 / i16)
        if iv >= i16::MIN as i64 && iv <= u16::MAX as i64 && len >= 2 && offsets.len() < 250_000 {
            let n = (iv as u16).to_le_bytes();
            for i in 0..=(len - 2) {
                if data[i..i + 2] == n {
                    offsets.push(i);
                    prev_bytes.push(n.to_vec());
                    hit_kinds.push(ScanValueKind::U16);
                    if offsets.len() >= 250_000 { break; }
                }
            }
        }
        // BYTE (u8)
        if (0..=255).contains(&iv) && offsets.len() < 250_000 {
            let nb = iv as u8;
            for (i, &byte) in data.iter().enumerate() {
                if byte == nb {
                    offsets.push(i);
                    prev_bytes.push(vec![nb]);
                    hit_kinds.push(ScanValueKind::U8);
                    if offsets.len() >= 250_000 { break; }
                }
            }
        }
    }

    if let Some(fv) = as_f64 {
        // FLOAT (f32)
        if len >= 4 && offsets.len() < 250_000 {
            let tol = 0.05f64;
            for i in 0..=(len - 4) {
                let sl = &data[i..i + 4];
                let v = f32::from_le_bytes([sl[0], sl[1], sl[2], sl[3]]) as f64;
                if v.is_finite() && (v - fv).abs() <= tol {
                    offsets.push(i);
                    prev_bytes.push(sl.to_vec());
                    hit_kinds.push(ScanValueKind::F32);
                    if offsets.len() >= 250_000 { break; }
                }
            }
        }
        // DOUBLE (f64)
        if len >= 8 && offsets.len() < 250_000 {
            let tol = 0.05f64;
            for i in 0..=(len - 8) {
                let sl = &data[i..i + 8];
                let v = f64::from_le_bytes([
                    sl[0], sl[1], sl[2], sl[3], sl[4], sl[5], sl[6], sl[7],
                ]);
                if v.is_finite() && (v - fv).abs() <= tol {
                    offsets.push(i);
                    prev_bytes.push(sl.to_vec());
                    hit_kinds.push(ScanValueKind::F64);
                    if offsets.len() >= 250_000 { break; }
                }
            }
        }
    }

    let sid = fresh_id();
    store.scans.insert(
        sid,
        ScanSession {
            buf_id,
            kind: ScanValueKind::Mixed,
            offsets,
            prev_bytes,
            hit_kinds,
        },
    );
    sid
}

#[no_mangle]
pub extern "C" fn aero_memedit_next_scan_u8(scan_id: i64, target: i64) -> i64 {
    let b = (target & 0xFF) as u8;
    narrow_scan(scan_id, |_prev, cur, _k| cur.len() == 1 && cur[0] == b)
}

#[no_mangle]
pub extern "C" fn aero_memedit_next_scan_i16(scan_id: i64, target: i64) -> i64 {
    let needle = (target as i16).to_le_bytes();
    narrow_scan(scan_id, |_prev, cur, _k| cur.len() == 2 && cur == needle)
}

#[no_mangle]
pub extern "C" fn aero_memedit_next_scan_u16(scan_id: i64, target: i64) -> i64 {
    let needle = (target as u16).to_le_bytes();
    narrow_scan(scan_id, |_prev, cur, _k| cur.len() == 2 && cur == needle)
}

#[no_mangle]
pub extern "C" fn aero_memedit_next_scan_i64(scan_id: i64, target: i64) -> i64 {
    let needle = target.to_le_bytes();
    narrow_scan(scan_id, |_prev, cur, _k| cur.len() == 8 && cur == needle)
}

#[no_mangle]
pub extern "C" fn aero_memedit_scan_get_type(scan_id: i64, idx: i64) -> *mut c_char {
    if idx < 0 {
        return alloc_cstr("");
    }
    let store = mem_store().lock().unwrap();
    let Some(s) = store.scans.get(&scan_id) else {
        return alloc_cstr("");
    };
    let i = idx as usize;
    if i >= s.offsets.len() {
        return alloc_cstr("");
    }
    let k = s.hit_kinds.get(i).copied().unwrap_or(s.kind);
    alloc_cstr(k.label())
}

fn normalize_type_key(t: &str) -> String {
    t.trim().to_ascii_uppercase().replace([' ', '-'], "_")
}

fn read_typed_internal(data: &[u8], off: usize, type_name: &str) -> String {
    match normalize_type_key(type_name).as_str() {
        "BYTE" | "U8" | "UINT8" | "INT8" => data
            .get(off)
            .map(|b| format!("{}", b))
            .unwrap_or_default(),
        "WORD" | "U16" | "UINT16" => data
            .get(off..off.saturating_add(2))
            .map(|s| format!("{}", u16::from_le_bytes([s[0], s[1]])))
            .unwrap_or_default(),
        "I16" | "INT16" | "SHORT" => data
            .get(off..off.saturating_add(2))
            .map(|s| format!("{}", i16::from_le_bytes([s[0], s[1]])))
            .unwrap_or_default(),
        "INT" | "I32" | "INT32" | "DWORD" => data
            .get(off..off.saturating_add(4))
            .map(|s| format!("{}", i32::from_le_bytes([s[0], s[1], s[2], s[3]])))
            .unwrap_or_default(),
        "UINT32" | "U32" => data
            .get(off..off.saturating_add(4))
            .map(|s| format!("{}", u32::from_le_bytes([s[0], s[1], s[2], s[3]])))
            .unwrap_or_default(),
        "INT64" | "I64" | "QWORD" | "LONG" => data
            .get(off..off.saturating_add(8))
            .map(|s| {
                format!(
                    "{}",
                    i64::from_le_bytes([s[0], s[1], s[2], s[3], s[4], s[5], s[6], s[7]])
                )
            })
            .unwrap_or_default(),
        "POINTER" | "PTR" => data
            .get(off..off.saturating_add(8))
            .map(|s| {
                format!(
                    "0x{:08X}",
                    u64::from_le_bytes([s[0], s[1], s[2], s[3], s[4], s[5], s[6], s[7]])
                )
            })
            .unwrap_or_default(),
        "FLOAT" | "F32" | "FLOAT32" => data
            .get(off..off.saturating_add(4))
            .map(|s| format!("{}", f32::from_le_bytes([s[0], s[1], s[2], s[3]])))
            .unwrap_or_default(),
        "DOUBLE" | "F64" | "FLOAT64" => data
            .get(off..off.saturating_add(8))
            .map(|s| {
                format!(
                    "{}",
                    f64::from_le_bytes([s[0], s[1], s[2], s[3], s[4], s[5], s[6], s[7]])
                )
            })
            .unwrap_or_default(),
        "STRING" | "UTF8" | "UTF_8" | "STR" => {
            if off >= data.len() {
                return String::new();
            }
            let end = (off + 64).min(data.len());
            let sl = &data[off..end];
            let nul = sl.iter().position(|&c| c == 0).unwrap_or(sl.len());
            String::from_utf8_lossy(&sl[..nul]).to_string()
        }
        "UTF16" | "UTF_16" | "WIDE" | "WSTRING" => {
            let end = (off + 128).min(data.len());
            let mut units = Vec::new();
            let mut p = off;
            while p + 2 <= end {
                let u = u16::from_le_bytes([data[p], data[p + 1]]);
                if u == 0 {
                    break;
                }
                units.push(u);
                p += 2;
            }
            String::from_utf16_lossy(&units)
        }
        "AOB" | "BYTES" | "PATTERN" | "HEX" => {
            let end = (off + 8).min(data.len());
            if off >= end {
                String::new()
            } else {
                bytes_to_hex_spaced(&data[off..end])
            }
        }
        _ => data
            .get(off..off.saturating_add(4))
            .map(|s| format!("{}", i32::from_le_bytes([s[0], s[1], s[2], s[3]])))
            .unwrap_or_default(),
    }
}

fn encode_typed_bytes(type_name: &str, val_str: &str) -> Option<(Vec<u8>, &'static str)> {
    let v = val_str.trim();
    match normalize_type_key(type_name).as_str() {
        "BYTE" | "U8" | "UINT8" | "INT8" => {
            let n = parse_int_or_hex(v)?;
            Some((vec![(n & 0xFF) as u8], "write_u8"))
        }
        "WORD" | "U16" | "UINT16" => {
            let n = parse_int_or_hex(v)?;
            Some(((n as u16).to_le_bytes().to_vec(), "write_u16"))
        }
        "I16" | "INT16" | "SHORT" => {
            let n = parse_int_or_hex(v)?;
            Some(((n as i16).to_le_bytes().to_vec(), "write_i16"))
        }
        "INT" | "I32" | "INT32" | "DWORD" => {
            let n = parse_int_or_hex(v)?;
            Some(((n as i32).to_le_bytes().to_vec(), "write_i32"))
        }
        "UINT32" | "U32" => {
            let n = parse_int_or_hex(v)?;
            Some(((n as u32).to_le_bytes().to_vec(), "write_u32"))
        }
        "INT64" | "I64" | "QWORD" | "LONG" | "POINTER" | "PTR" => {
            let n = parse_int_or_hex(v)?;
            Some((n.to_le_bytes().to_vec(), "write_i64"))
        }
        "FLOAT" | "F32" | "FLOAT32" => {
            let f = v.parse::<f32>().ok()?;
            if !f.is_finite() {
                return None;
            }
            Some((f.to_le_bytes().to_vec(), "write_f32"))
        }
        "DOUBLE" | "F64" | "FLOAT64" => {
            let f = v.parse::<f64>().ok()?;
            if !f.is_finite() {
                return None;
            }
            Some((f.to_le_bytes().to_vec(), "write_f64"))
        }
        "STRING" | "UTF8" | "UTF_8" | "STR" => {
            if val_str.is_empty() {
                return None;
            }
            Some((val_str.as_bytes().to_vec(), "write_str"))
        }
        "UTF16" | "UTF_16" | "WIDE" | "WSTRING" => {
            if val_str.is_empty() {
                return None;
            }
            let mut out = Vec::with_capacity(val_str.len() * 2);
            for u in val_str.encode_utf16() {
                out.extend_from_slice(&u.to_le_bytes());
            }
            Some((out, "write_utf16"))
        }
        "AOB" | "BYTES" | "PATTERN" | "HEX" => {
            let mut out = Vec::new();
            for tok in v.split_whitespace() {
                let clean = tok.trim_start_matches("0x").trim_start_matches("0X");
                out.push(u8::from_str_radix(clean, 16).ok()?);
            }
            if out.is_empty() {
                return None;
            }
            Some((out, "patch_bytes"))
        }
        _ => None,
    }
}

#[no_mangle]
pub extern "C" fn aero_memedit_scan_format_row(scan_id: i64, idx: i64) -> *mut c_char {
    if idx < 0 {
        return alloc_cstr("");
    }
    let store = mem_store().lock().unwrap();
    let Some(s) = store.scans.get(&scan_id) else {
        return alloc_cstr("");
    };
    let i = idx as usize;
    let Some(&off) = s.offsets.get(i) else {
        return alloc_cstr("");
    };
    let Some(b) = store.buffers.get(&s.buf_id) else {
        return alloc_cstr("");
    };
    let k = s.hit_kinds.get(i).copied().unwrap_or(s.kind);
    let tlbl = k.label();
    let val = read_typed_internal(&b.data, off, tlbl);
    alloc_cstr(&format!("0x{:08X} | {:<7} | {}", off, tlbl, val))
}

/// Unified typed scan: BYTE, WORD, INT, INT64, FLOAT, DOUBLE, STRING, UTF16, AOB, POINTER, ALL
#[no_mangle]
pub unsafe extern "C" fn aero_memedit_scan_typed(
    buf_id: i64,
    type_name: *const c_char,
    val_str: *const c_char,
) -> i64 {
    let tn = normalize_type_key(cstr_to_str(type_name));
    let vs = cstr_to_str(val_str).trim();
    match tn.as_str() {
        "BYTE" | "U8" | "UINT8" | "INT8" => {
            let Some(v) = parse_int_or_hex(vs) else { return -1 };
            aero_memedit_scan_u8(buf_id, v)
        }
        "WORD" | "U16" | "UINT16" => {
            let Some(v) = parse_int_or_hex(vs) else { return -1 };
            aero_memedit_scan_u16(buf_id, v)
        }
        "I16" | "INT16" | "SHORT" => {
            let Some(v) = parse_int_or_hex(vs) else { return -1 };
            aero_memedit_scan_i16(buf_id, v)
        }
        "INT" | "I32" | "INT32" | "DWORD" | "UINT32" | "U32" => {
            let Some(v) = parse_int_or_hex(vs) else { return -1 };
            aero_memedit_scan_i32_parallel(buf_id, v, 0)
        }
        "INT64" | "I64" | "QWORD" | "LONG" => {
            let Some(v) = parse_int_or_hex(vs) else { return -1 };
            aero_memedit_scan_i64_parallel(buf_id, v, 0)
        }
        "FLOAT" | "F32" | "FLOAT32" => {
            let Ok(v) = vs.parse::<f64>() else { return -1 };
            aero_memedit_scan_f32(buf_id, v, 0.05)
        }
        "DOUBLE" | "F64" | "FLOAT64" => {
            let Ok(v) = vs.parse::<f64>() else { return -1 };
            aero_memedit_scan_f64(buf_id, v, 0.05)
        }
        "STRING" | "UTF8" | "UTF_8" | "STR" => aero_memedit_scan_str(buf_id, val_str),
        "UTF16" | "UTF_16" | "WIDE" | "WSTRING" => aero_memedit_scan_utf16(buf_id, val_str),
        "AOB" | "BYTES" | "PATTERN" | "HEX" => aero_memedit_scan_pattern_parallel(buf_id, val_str, 0),
        "POINTER" | "PTR" => {
            if let Some((addr_s, delta_s)) = vs.split_once(':') {
                let Some(v) = parse_int_or_hex(addr_s) else { return -1 };
                let delta = parse_int_or_hex(delta_s).unwrap_or(0).max(0);
                aero_memedit_scan_pointer(buf_id, v, delta, 8)
            } else {
                let Some(v) = parse_int_or_hex(vs) else { return -1 };
                aero_memedit_scan_pointer(buf_id, v, 0, 8)
            }
        }
        "ALL" | "ALL_VALUES" | "ANY" => aero_memedit_scan_all_values(buf_id, val_str),
        "UNKNOWN" | "UNKNOWN_INITIAL" => aero_memedit_scan_unknown_init(buf_id, 4),
        _ => -1,
    }
}

#[no_mangle]
pub unsafe extern "C" fn aero_memedit_next_scan_typed(
    scan_id: i64,
    type_name: *const c_char,
    val_str: *const c_char,
) -> i64 {
    let tn = normalize_type_key(cstr_to_str(type_name));
    let vs = cstr_to_str(val_str).trim();
    match tn.as_str() {
        "BYTE" | "U8" | "UINT8" | "INT8" => parse_int_or_hex(vs)
            .map(|v| aero_memedit_next_scan_u8(scan_id, v))
            .unwrap_or(-1),
        "WORD" | "U16" | "UINT16" => parse_int_or_hex(vs)
            .map(|v| aero_memedit_next_scan_u16(scan_id, v))
            .unwrap_or(-1),
        "I16" | "INT16" | "SHORT" => parse_int_or_hex(vs)
            .map(|v| aero_memedit_next_scan_i16(scan_id, v))
            .unwrap_or(-1),
        "INT" | "I32" | "INT32" | "DWORD" | "UINT32" | "U32" => parse_int_or_hex(vs)
            .map(|v| aero_memedit_next_scan_i32(scan_id, v))
            .unwrap_or(-1),
        "INT64" | "I64" | "QWORD" | "LONG" | "POINTER" | "PTR" => parse_int_or_hex(vs)
            .map(|v| aero_memedit_next_scan_i64(scan_id, v))
            .unwrap_or(-1),
        "FLOAT" | "F32" | "FLOAT32" => vs
            .parse::<f64>()
            .map(|v| aero_memedit_next_scan_f32(scan_id, v, 0.05))
            .unwrap_or(-1),
        "DOUBLE" | "F64" | "FLOAT64" => vs
            .parse::<f64>()
            .map(|v| aero_memedit_next_scan_f64(scan_id, v, 0.05))
            .unwrap_or(-1),
        "ALL" | "ALL_VALUES" | "ANY" => {
            let iv = parse_int_or_hex(vs);
            let fv = vs.parse::<f64>().ok().filter(|v| v.is_finite());
            narrow_scan(scan_id, |_prev, cur, kind| match kind {
                ScanValueKind::U8 if cur.len() == 1 => iv.map(|n| cur[0] == (n & 0xFF) as u8).unwrap_or(false),
                ScanValueKind::I16 if cur.len() == 2 => iv.map(|n| cur == (n as i16).to_le_bytes()).unwrap_or(false),
                ScanValueKind::U16 if cur.len() == 2 => iv.map(|n| cur == (n as u16).to_le_bytes()).unwrap_or(false),
                ScanValueKind::I32 if cur.len() == 4 => iv.map(|n| cur == (n as i32).to_le_bytes()).unwrap_or(false),
                ScanValueKind::I64 | ScanValueKind::Pointer if cur.len() == 8 => iv.map(|n| cur == n.to_le_bytes()).unwrap_or(false),
                ScanValueKind::F32 if cur.len() == 4 => fv.map(|f| {
                    let c = f32::from_le_bytes([cur[0], cur[1], cur[2], cur[3]]) as f64;
                    c.is_finite() && (c - f).abs() <= 0.05
                }).unwrap_or(false),
                ScanValueKind::F64 if cur.len() == 8 => fv.map(|f| {
                    let c = f64::from_le_bytes([cur[0], cur[1], cur[2], cur[3], cur[4], cur[5], cur[6], cur[7]]);
                    c.is_finite() && (c - f).abs() <= 0.05
                }).unwrap_or(false),
                _ => false,
            })
        }
        _ => -1,
    }
}

#[no_mangle]
pub unsafe extern "C" fn aero_memedit_read_typed(
    buf_id: i64,
    off: i64,
    type_name: *const c_char,
) -> *mut c_char {
    if off < 0 || !check_mem_perm("mem:read", "memedit.read_typed") {
        return alloc_cstr("");
    }
    let tn = cstr_to_str(type_name);
    let store = mem_store().lock().unwrap();
    let Some(b) = store.buffers.get(&buf_id) else {
        return alloc_cstr("");
    };
    alloc_cstr(&read_typed_internal(&b.data, off as usize, tn))
}

#[no_mangle]
pub unsafe extern "C" fn aero_memedit_write_typed(
    buf_id: i64,
    off: i64,
    type_name: *const c_char,
    val_str: *const c_char,
) -> bool {
    if off < 0 || !check_mem_perm("mem:write", "memedit.write_typed") {
        return false;
    }
    let tn = cstr_to_str(type_name);
    let vs = cstr_to_str(val_str);
    let Some((bytes, op)) = encode_typed_bytes(tn, vs) else {
        return false;
    };
    let mut store = mem_store().lock().unwrap();
    store.write_tracked(buf_id, off as usize, &bytes, op, None)
}

/// Applies `val_str` to EVERY matched address in `scan_id` (APPLY ALL!).
/// When `type_name` is empty or "AUTO", uses each hit's detected scan type!
#[no_mangle]
pub unsafe extern "C" fn aero_memedit_apply_all(
    buf_id: i64,
    scan_id: i64,
    type_name: *const c_char,
    val_str: *const c_char,
) -> i64 {
    if !check_mem_perm("mem:write", "memedit.apply_all") {
        return 0;
    }
    let tn_raw = cstr_to_str(type_name).trim().to_string();
    let vs = cstr_to_str(val_str).to_string();
    let mut store = mem_store().lock().unwrap();
    let Some(sess) = store.scans.get(&scan_id) else {
        return 0;
    };
    if sess.buf_id != buf_id {
        return 0;
    }
    let targets: Vec<(usize, String)> = sess
        .offsets
        .iter()
        .enumerate()
        .map(|(i, &off)| {
            let t = if tn_raw.is_empty() || tn_raw.eq_ignore_ascii_case("AUTO") || tn_raw.eq_ignore_ascii_case("ALL") {
                sess.hit_kinds.get(i).copied().unwrap_or(sess.kind).label().to_string()
            } else {
                tn_raw.clone()
            };
            (off, t)
        })
        .collect();

    let mut applied = 0i64;
    for (off, tname) in targets {
        if let Some((bytes, op)) = encode_typed_bytes(&tname, &vs) {
            if store.write_tracked(buf_id, off, &bytes, op, None) {
                applied += 1;
            }
        }
    }
    applied
}

// --- Native Freeze / Unfreeze Manager ---

#[no_mangle]
pub unsafe extern "C" fn aero_memedit_freeze_add(
    buf_id: i64,
    off: i64,
    type_name: *const c_char,
    val_str: *const c_char,
    label: *const c_char,
) -> i64 {
    if off < 0 || !check_mem_perm("mem:write", "memedit.freeze_add") {
        return -1;
    }
    let tn = cstr_to_str(type_name).trim().to_string();
    let vs = cstr_to_str(val_str).trim().to_string();
    let lbl = cstr_to_str(label).trim().to_string();
    if encode_typed_bytes(&tn, &vs).is_none() {
        return -1;
    }
    let fid = fresh_id();
    let mut store = mem_store().lock().unwrap();
    if !store.buffers.contains_key(&buf_id) {
        return -1;
    }
    store.freezes.push(FreezeEntry {
        id: fid,
        buf_id,
        offset: off as usize,
        type_name: tn,
        val_str: vs,
        label: if lbl.is_empty() { format!("0x{:08X}", off) } else { lbl },
        enabled: true,
    });
    fid
}

#[no_mangle]
pub extern "C" fn aero_memedit_freeze_remove(freeze_id: i64) -> bool {
    if !check_mem_perm("mem:write", "memedit.freeze_remove") {
        return false;
    }
    let mut store = mem_store().lock().unwrap_or_else(|e| e.into_inner());
    let before = store.freezes.len();
    store.freezes.retain(|f| f.id != freeze_id);
    store.freezes.len() < before
}

#[no_mangle]
pub extern "C" fn aero_memedit_freeze_set_enabled(freeze_id: i64, enabled: bool) -> bool {
    if !check_mem_perm("mem:write", "memedit.freeze_set_enabled") {
        return false;
    }
    let mut store = mem_store().lock().unwrap_or_else(|e| e.into_inner());
    if let Some(f) = store.freezes.iter_mut().find(|x| x.id == freeze_id) {
        f.enabled = enabled;
        true
    } else {
        false
    }
}

#[no_mangle]
pub extern "C" fn aero_memedit_freeze_tick() -> i64 {
    if !check_mem_perm("mem:write", "memedit.freeze_tick") {
        return 0;
    }
    let mut store = mem_store().lock().unwrap();
    let active: Vec<FreezeEntry> = store
        .freezes
        .iter()
        .filter(|f| f.enabled)
        .cloned()
        .collect();
    let mut applied = 0i64;
    for f in active {
        if let Some((bytes, _)) = encode_typed_bytes(&f.type_name, &f.val_str) {
            if store.write_tracked(f.buf_id, f.offset, &bytes, "freeze_tick", Some("freeze_engine")) {
                applied += 1;
            }
        }
    }
    applied
}

#[no_mangle]
pub extern "C" fn aero_memedit_freeze_count() -> i64 {
    mem_store().lock().unwrap().freezes.len() as i64
}

#[no_mangle]
pub extern "C" fn aero_memedit_freeze_list() -> *mut c_char {
    if !check_mem_perm("mem:read", "memedit.freeze_list") {
        return alloc_cstr("");
    }
    let store = mem_store().lock().unwrap_or_else(|e| e.into_inner());
    let lines: Vec<String> = store
        .freezes
        .iter()
        .map(|f| {
            format!(
                "[#{}] {} | 0x{:08X} | {} = {} | {}",
                f.id,
                if f.enabled { "FROZEN" } else { "PAUSED" },
                f.offset,
                f.type_name,
                f.val_str,
                f.label
            )
        })
        .collect();
    alloc_cstr(&lines.join("\n"))
}

#[no_mangle]
pub extern "C" fn aero_memedit_freeze_clear() {
    if !check_mem_perm("mem:write", "memedit.freeze_clear") {
        return;
    }
    mem_store().lock().unwrap_or_else(|e| e.into_inner()).freezes.clear();
}

// --- Safe In-Process "WHO WRITES" Write-Watchpoint & Access Telemetry Engine ---

#[no_mangle]
pub unsafe extern "C" fn aero_memedit_watch_add(
    buf_id: i64,
    off: i64,
    size: i64,
    label: *const c_char,
) -> i64 {
    if off < 0 || size <= 0 || !check_mem_perm("mem:read", "memedit.watch_add") {
        return -1;
    }
    let lbl = cstr_to_str(label).trim().to_string();
    let wid = fresh_id();
    let mut store = mem_store().lock().unwrap_or_else(|e| e.into_inner());
    let Some(b) = store.buffers.get(&buf_id) else {
        return -1;
    };
    let Some(end) = (off as usize).checked_add(size as usize) else {
        return -1;
    };
    if end > b.data.len() {
        return -1;
    }
    store.watchpoints.insert(
        wid,
        WriteWatchpoint {
            id: wid,
            buf_id,
            start: off as usize,
            size: size as usize,
            label: if lbl.is_empty() { format!("watch@0x{:08X}", off) } else { lbl },
            hits: Vec::new(),
        },
    );
    wid
}

#[no_mangle]
pub extern "C" fn aero_memedit_watch_remove(watch_id: i64) -> bool {
    if !check_mem_perm("mem:write", "memedit.watch_remove") {
        return false;
    }
    mem_store().lock().unwrap_or_else(|e| e.into_inner()).watchpoints.remove(&watch_id).is_some()
}

#[no_mangle]
pub unsafe extern "C" fn aero_memedit_watch_set_tag(tag: *const c_char) {
    if !check_mem_perm("mem:write", "memedit.watch_set_tag") {
        return;
    }
    let t = cstr_to_str(tag).trim().to_string();
    let mut store = mem_store().lock().unwrap_or_else(|e| e.into_inner());
    store.writer_tag = if t.is_empty() { None } else { Some(t) };
}

#[no_mangle]
pub extern "C" fn aero_memedit_watch_clear_tag() {
    if !check_mem_perm("mem:write", "memedit.watch_clear_tag") {
        return;
    }
    mem_store().lock().unwrap_or_else(|e| e.into_inner()).writer_tag = None;
}

#[no_mangle]
pub extern "C" fn aero_memedit_watch_hit_count(watch_id: i64) -> i64 {
    if !check_mem_perm("mem:read", "memedit.watch_hit_count") {
        return 0;
    }
    mem_store()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .watchpoints
        .get(&watch_id)
        .map(|w| w.hits.len() as i64)
        .unwrap_or(0)
}

#[no_mangle]
pub extern "C" fn aero_memedit_watch_summary(watch_id: i64) -> *mut c_char {
    if !check_mem_perm("mem:read", "memedit.watch_summary") {
        return alloc_cstr("");
    }
    let store = mem_store().lock().unwrap_or_else(|e| e.into_inner());
    let Some(wp) = store.watchpoints.get(&watch_id) else {
        return alloc_cstr("");
    };
    let mut out = format!(
        "=== WHO WRITES TO 0x{:08X}..0x{:08X} ({}) | Total Writes: {} ===\n",
        wp.start,
        wp.start.saturating_add(wp.size),
        wp.label,
        wp.hits.len()
    );
    if wp.hits.is_empty() {
        out.push_str("(No writes recorded yet)");
        return alloc_cstr(&out);
    }
    let mut groups: HashMap<(String, String, usize), (usize, String, String)> = HashMap::new();
    for h in &wp.hits {
        let key = (h.writer.clone(), h.op.clone(), h.offset);
        let entry = groups.entry(key).or_insert((0, String::new(), String::new()));
        entry.0 += 1;
        entry.1 = format_bytes_decoded(&h.old_bytes);
        entry.2 = format_bytes_decoded(&h.new_bytes);
    }
    let mut rows: Vec<_> = groups.into_iter().collect();
    rows.sort_by(|a, b| b.1 .0.cmp(&a.1 .0).then_with(|| a.0.cmp(&b.0)));
    out.push_str("  Hits | Address    | Writer / Subsystem         | Op           | Last Change\n");
    out.push_str("  -----+------------+----------------------------+--------------+-----------------------------\n");
    for ((writer, op, off), (cnt, old_s, new_s)) in rows {
        out.push_str(&format!(
            "  {:>4} | 0x{:08X} | {:<26} | {:<12} | {} -> {}\n",
            cnt, off, writer, op, old_s, new_s
        ));
    }
    alloc_cstr(out.trim_end())
}

#[no_mangle]
pub extern "C" fn aero_memedit_watch_log(watch_id: i64) -> *mut c_char {
    if !check_mem_perm("mem:read", "memedit.watch_log") {
        return alloc_cstr("");
    }
    let store = mem_store().lock().unwrap_or_else(|e| e.into_inner());
    let Some(wp) = store.watchpoints.get(&watch_id) else {
        return alloc_cstr("");
    };
    let lines: Vec<String> = wp
        .hits
        .iter()
        .enumerate()
        .map(|(i, h)| {
            format!(
                "[#{}] t={}ms | writer={} | {} @ 0x{:08X} | [{}] -> [{}] ({} -> {})",
                i + 1,
                h.timestamp_ms,
                h.writer,
                h.op,
                h.offset,
                bytes_to_hex_spaced(&h.old_bytes),
                bytes_to_hex_spaced(&h.new_bytes),
                format_bytes_decoded(&h.old_bytes),
                format_bytes_decoded(&h.new_bytes)
            )
        })
        .collect();
    alloc_cstr(&lines.join("\n"))
}

#[no_mangle]
pub extern "C" fn aero_memedit_watch_reset(watch_id: i64) {
    if !check_mem_perm("mem:write", "memedit.watch_reset") {
        return;
    }
    if let Some(wp) = mem_store().lock().unwrap_or_else(|e| e.into_inner()).watchpoints.get_mut(&watch_id) {
        wp.hits.clear();
    }
}

#[no_mangle]
pub extern "C" fn aero_memedit_watch_list() -> *mut c_char {
    if !check_mem_perm("mem:read", "memedit.watch_list") {
        return alloc_cstr("");
    }
    let store = mem_store().lock().unwrap_or_else(|e| e.into_inner());
    let mut wps: Vec<_> = store.watchpoints.values().collect();
    wps.sort_by_key(|w| w.id);
    let lines: Vec<String> = wps
        .iter()
        .map(|w| {
            format!(
                "[#{}] buf={} | 0x{:08X} ({} B) | hits={} | {}",
                w.id, w.buf_id, w.start, w.size, w.hits.len(), w.label
            )
        })
        .collect();
    alloc_cstr(&lines.join("\n"))
}

#[no_mangle]
pub extern "C" fn aero_memedit_watch_clear() {
    if !check_mem_perm("mem:write", "memedit.watch_clear") {
        return;
    }
    mem_store().lock().unwrap_or_else(|e| e.into_inner()).watchpoints.clear();
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::CString;

    static TEST_GUARD: Mutex<()> = Mutex::new(());

    extern "C" fn filter_add_10(v: i64) -> i64 {
        v + 10
    }
    extern "C" fn filter_mul_2(v: i64) -> i64 {
        v * 2
    }

    #[test]
    fn safe_modding_sandbox_clamping_hooks_and_strict_rollback() {
        let _g = TEST_GUARD.lock().unwrap();
        unsafe {
            aero_mod_reset();
            let k_hp = CString::new("player.hp").unwrap();
            let k_ro = CString::new("server.tick").unwrap();
            assert!(aero_mod_expose_int(k_hp.as_ptr(), 100, 1, 500, true));
            assert!(aero_mod_expose_int(k_ro.as_ptr(), 60, 30, 120, false));

            let m_id = CString::new("m1").unwrap();
            let m_name = CString::new("Test Mod").unwrap();
            let m_ver = CString::new("1.0").unwrap();
            let m_auth = CString::new("Tester").unwrap();
            let m_caps = CString::new("state:read,state:write,event:hook").unwrap();
            assert!(aero_mod_register(
                m_id.as_ptr(),
                m_name.as_ptr(),
                m_ver.as_ptr(),
                m_auth.as_ptr(),
                m_caps.as_ptr()
            ));

            // Enter mod sandbox
            assert!(aero_mod_begin(m_id.as_ptr()));
            // Clamping test (9999 -> 500)
            assert!(aero_mod_set_int(k_hp.as_ptr(), 9999));
            assert_eq!(aero_mod_get_int(k_hp.as_ptr()), 500);
            // Readonly slot protection
            assert!(!aero_mod_set_int(k_ro.as_ptr(), 120));
            assert_eq!(aero_mod_get_int(k_ro.as_ptr()), 60);
            assert!(aero_mod_violation_count() >= 1);

            // Priority filter hook chain
            let hk = CString::new("damage").unwrap();
            assert!(aero_mod_on_filter(hk.as_ptr(), 10, filter_add_10 as *const c_void) > 0);
            assert!(aero_mod_on_filter(hk.as_ptr(), 20, filter_mul_2 as *const c_void) > 0);
            aero_mod_end();

            // 15 -> +10 = 25 -> *2 = 50
            assert_eq!(aero_mod_emit_filter(hk.as_ptr(), 15), 50);

            // Disabling mod automatically bypasses its hooks
            assert!(aero_mod_enable(m_id.as_ptr(), false));
            assert_eq!(aero_mod_emit_filter(hk.as_ptr(), 15), 15);

            // Strict .amod patch rollback on readonly key violation
            let tmp = std::env::temp_dir().join("aero_strict_bad.amod");
            let bad_amod = "id = \"bad_mod\"\npermissions = \"state:write,patch:apply\"\nstrict = true\n[state]\nplayer.hp = 333\nserver.tick = 99\n";
            fs::write(&tmp, bad_amod).unwrap();
            let c_tmp = CString::new(tmp.to_string_lossy().as_ref()).unwrap();
            assert!(!aero_mod_load_patch_file(c_tmp.as_ptr()));
            // Atomic rollback preserved hp == 500!
            assert_eq!(aero_mod_get_int(k_hp.as_ptr()), 500);
            let _ = fs::remove_file(&tmp);
        }
    }

    #[test]
    fn safe_memedit_bounds_scanner_aob_undo_and_readonly() {
        let _g = TEST_GUARD.lock().unwrap();
        unsafe {
            aero_mod_reset();
            let buf = aero_memedit_alloc(128);
            assert!(buf > 0);
            assert!(aero_memedit_write_i32(buf, 8, 250));
            assert!(aero_memedit_write_i32(buf, 24, 250));
            let pat_bytes = CString::new("41 45 52 4F 99 77").unwrap();
            assert!(aero_memedit_patch_bytes(buf, 40, pat_bytes.as_ptr()));

            // Bounds check rejects out-of-range write
            assert!(!aero_memedit_write_i32(buf, 126, 1));

            // Multi-pass narrowing scan
            let s = aero_memedit_scan_i32(buf, 250);
            assert_eq!(aero_memedit_scan_count(s), 2);
            assert!(aero_memedit_write_i32(buf, 24, 300));
            assert_eq!(aero_memedit_next_scan_increased(s), 1);
            assert_eq!(aero_memedit_scan_get(s, 0), 24);

            // AOB wildcard pattern scan
            let pat = CString::new("41 ?? 52 4F ?? 77").unwrap();
            let ps = aero_memedit_scan_pattern(buf, pat.as_ptr());
            assert_eq!(aero_memedit_scan_count(ps), 1);
            assert_eq!(aero_memedit_scan_get(ps, 0), 40);

            // Undo reverts 300 -> 250
            assert!(aero_memedit_undo(buf));
            assert_eq!(aero_memedit_read_i32(buf, 24), 250);

            // Readonly lock blocks writes
            aero_memedit_set_readonly(buf, true);
            assert!(!aero_memedit_write_i32(buf, 24, 999));

            aero_memedit_scan_free(s);
            aero_memedit_scan_free(ps);
            aero_memedit_free(buf);
        }
    }

    #[test]
    fn typed_scans_all_values_freeze_and_who_writes_watchpoints() {
        let _g = TEST_GUARD.lock().unwrap();
        unsafe {
            aero_mod_reset();
            aero_memedit_freeze_clear();
            aero_memedit_watch_clear();
            let buf = aero_memedit_alloc(512);
            assert!(buf > 0);

            // Populate BYTE, WORD, INT, INT64, FLOAT, DOUBLE, STRING, UTF16, AOB, POINTER
            assert!(aero_memedit_write_u8(buf, 0, 77));
            assert!(aero_memedit_write_u16(buf, 4, 42000));
            assert!(aero_memedit_write_i32(buf, 16, 1337));
            assert!(aero_memedit_write_i64(buf, 32, 9_876_543_210));
            assert!(aero_memedit_write_f32(buf, 48, 99.5));
            assert!(aero_memedit_write_f64(buf, 64, 3.14159265));
            let s_utf8 = CString::new("AeroHero").unwrap();
            assert!(aero_memedit_write_str(buf, 80, s_utf8.as_ptr()));
            let s_utf16 = CString::new("WideText").unwrap();
            assert!(aero_memedit_write_utf16(buf, 112, s_utf16.as_ptr()));
            assert!(aero_memedit_write_i64(buf, 160, 16)); // POINTER -> 0x10

            // Verify unified scan_typed across types
            let t_word = CString::new("WORD").unwrap();
            let v_word = CString::new("42000").unwrap();
            let sw = aero_memedit_scan_typed(buf, t_word.as_ptr(), v_word.as_ptr());
            assert_eq!(aero_memedit_scan_count(sw), 1);
            assert_eq!(aero_memedit_scan_get(sw, 0), 4);

            let t_utf16 = CString::new("UTF16").unwrap();
            let su16 = aero_memedit_scan_typed(buf, t_utf16.as_ptr(), s_utf16.as_ptr());
            assert_eq!(aero_memedit_scan_count(su16), 1);
            assert_eq!(aero_memedit_scan_get(su16, 0), 112);

            let t_all = CString::new("ALL").unwrap();
            let v_1337 = CString::new("1337").unwrap();
            let sall = aero_memedit_scan_typed(buf, t_all.as_ptr(), v_1337.as_ptr());
            assert!(aero_memedit_scan_count(sall) >= 2); // WORD + INT both match 1337 at offset 16

            // Verify WHO WRITES watchpoint + FREEZE engine
            let w_lbl = CString::new("PlayerGold").unwrap();
            let wp = aero_memedit_watch_add(buf, 16, 4, w_lbl.as_ptr());
            assert!(wp > 0);
            let tag1 = CString::new("ShopSystem::BuySword").unwrap();
            aero_memedit_watch_set_tag(tag1.as_ptr());
            assert!(aero_memedit_write_i32(buf, 16, 1200));
            assert!(aero_memedit_write_i32(buf, 16, 950));
            aero_memedit_watch_clear_tag();

            let t_int = CString::new("INT").unwrap();
            let v_9999 = CString::new("9999").unwrap();
            let flbl = CString::new("InfiniteGold").unwrap();
            let fid = aero_memedit_freeze_add(buf, 16, t_int.as_ptr(), v_9999.as_ptr(), flbl.as_ptr());
            assert!(fid > 0);
            assert_eq!(aero_memedit_freeze_tick(), 1);
            assert_eq!(aero_memedit_read_i32(buf, 16), 9999);
            assert_eq!(aero_memedit_watch_hit_count(wp), 3); // 2 ShopSystem + 1 freeze_engine!

            let sum_ptr = aero_memedit_watch_summary(wp);
            let sum_str = cstr_to_str(sum_ptr).to_string();
            assert!(sum_str.contains("ShopSystem::BuySword"));
            assert!(sum_str.contains("freeze_engine"));

            aero_memedit_scan_free(sw);
            aero_memedit_scan_free(su16);
            aero_memedit_scan_free(sall);
            aero_memedit_freeze_clear();
            aero_memedit_watch_clear();
            aero_memedit_free(buf);
        }
    }
}
