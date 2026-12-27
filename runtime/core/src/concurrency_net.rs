use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream, ToSocketAddrs};
use std::os::raw::{c_char, c_void};
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use crate::{alloc_cstr, cstr_to_str};

const MAX_HTTP_RESPONSE_BYTES: u64 = 16 * 1024 * 1024;
const HTTP_CONNECT_TIMEOUT: Duration = Duration::from_secs(10);

static NEXT_ID: AtomicI64 = AtomicI64::new(1);

fn fresh_id() -> i64 {
    NEXT_ID.fetch_add(1, Ordering::Relaxed)
}

// ============================================================================
// 1. NATIVE OS MULTITHREADING & LOCK-FREE ATOMICS
// ============================================================================

static THREADS: OnceLock<Mutex<HashMap<i64, JoinHandle<()>>>> = OnceLock::new();
static ATOMICS: OnceLock<Mutex<HashMap<i64, Arc<AtomicI64>>>> = OnceLock::new();

fn threads() -> &'static Mutex<HashMap<i64, JoinHandle<()>>> {
    THREADS.get_or_init(|| Mutex::new(HashMap::new()))
}
fn atomics() -> &'static Mutex<HashMap<i64, Arc<AtomicI64>>> {
    ATOMICS.get_or_init(|| Mutex::new(HashMap::new()))
}

#[no_mangle]
pub unsafe extern "C" fn aero_thread_spawn(fn_ptr: *const c_void) -> i64 {
    if fn_ptr.is_null() {
        return -1;
    }
    let addr = fn_ptr as usize;
    let handle = thread::spawn(move || {
        let f: extern "C" fn() = std::mem::transmute(addr);
        f();
    });
    let id = fresh_id();
    threads().lock().unwrap().insert(id, handle);
    id
}

#[no_mangle]
pub extern "C" fn aero_thread_join(id: i64) {
    let h = threads().lock().unwrap().remove(&id);
    if let Some(handle) = h {
        let _ = handle.join();
    }
}

#[no_mangle]
pub extern "C" fn aero_thread_current_id() -> i64 {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    thread::current().id().hash(&mut hasher);
    (hasher.finish() & 0x7FFF_FFFF_FFFF_FFFF) as i64
}

#[no_mangle]
pub extern "C" fn aero_atomic_new(initial: i64) -> i64 {
    let id = fresh_id();
    atomics().lock().unwrap().insert(id, Arc::new(AtomicI64::new(initial)));
    id
}

#[no_mangle]
pub extern "C" fn aero_atomic_add(id: i64, delta: i64) -> i64 {
    let atom = atomics().lock().unwrap_or_else(|e| e.into_inner()).get(&id).cloned();
    if let Some(a) = atom {
        a.fetch_add(delta, Ordering::SeqCst).wrapping_add(delta)
    } else {
        0
    }
}

#[no_mangle]
pub extern "C" fn aero_atomic_free(id: i64) {
    atomics().lock().unwrap_or_else(|e| e.into_inner()).remove(&id);
}

#[no_mangle]
pub extern "C" fn aero_atomic_load(id: i64) -> i64 {
    let atom = atomics().lock().unwrap().get(&id).cloned();
    atom.map(|a| a.load(Ordering::SeqCst)).unwrap_or(0)
}

#[no_mangle]
pub extern "C" fn aero_atomic_store(id: i64, val: i64) {
    let atom = atomics().lock().unwrap().get(&id).cloned();
    if let Some(a) = atom {
        a.store(val, Ordering::SeqCst);
    }
}

// ============================================================================
// 2. NATIVE TCP NETWORKING
// ============================================================================

static LISTENERS: OnceLock<Mutex<HashMap<i64, TcpListener>>> = OnceLock::new();
static STREAMS: OnceLock<Mutex<HashMap<i64, TcpStream>>> = OnceLock::new();

fn listeners() -> &'static Mutex<HashMap<i64, TcpListener>> {
    LISTENERS.get_or_init(|| Mutex::new(HashMap::new()))
}
fn streams() -> &'static Mutex<HashMap<i64, TcpStream>> {
    STREAMS.get_or_init(|| Mutex::new(HashMap::new()))
}

#[no_mangle]
pub unsafe extern "C" fn aero_net_tcp_listen(addr: *const c_char) -> i64 {
    let a = cstr_to_str(addr);
    match TcpListener::bind(a) {
        Ok(l) => {
            let id = fresh_id();
            listeners().lock().unwrap().insert(id, l);
            id
        }
        Err(_) => -1,
    }
}

#[no_mangle]
pub extern "C" fn aero_net_tcp_accept(listener_id: i64) -> i64 {
    let cloned = {
        listeners()
            .lock()
            .unwrap()
            .get(&listener_id)
            .and_then(|l| l.try_clone().ok())
    };
    let Some(listener) = cloned else {
        return -1;
    };
    match listener.accept() {
        Ok((stream, _)) => {
            let id = fresh_id();
            streams().lock().unwrap().insert(id, stream);
            id
        }
        Err(_) => -1,
    }
}

#[no_mangle]
pub unsafe extern "C" fn aero_net_tcp_connect(addr: *const c_char) -> i64 {
    let a = cstr_to_str(addr);
    match TcpStream::connect(a) {
        Ok(stream) => {
            let id = fresh_id();
            streams().lock().unwrap().insert(id, stream);
            id
        }
        Err(_) => -1,
    }
}

#[no_mangle]
pub unsafe extern "C" fn aero_net_tcp_send(sock_id: i64, data: *const c_char) -> i64 {
    let bytes = cstr_to_str(data).as_bytes();
    let cloned = {
        streams()
            .lock()
            .unwrap()
            .get(&sock_id)
            .and_then(|s| s.try_clone().ok())
    };
    let Some(mut stream) = cloned else {
        return -1;
    };
    match stream.write_all(bytes) {
        Ok(()) => {
            let _ = stream.flush();
            bytes.len() as i64
        }
        Err(_) => -1,
    }
}

#[no_mangle]
pub extern "C" fn aero_net_tcp_recv(sock_id: i64, max_bytes: i64) -> *mut c_char {
    let cloned = {
        streams()
            .lock()
            .unwrap()
            .get(&sock_id)
            .and_then(|s| s.try_clone().ok())
    };
    let Some(mut stream) = cloned else {
        return alloc_cstr("");
    };
    let cap = max_bytes.clamp(1, 1_048_576) as usize;
    let mut buf = vec![0u8; cap];
    match stream.read(&mut buf) {
        Ok(n) => {
            let s = String::from_utf8_lossy(&buf[..n]);
            alloc_cstr(&s)
        }
        Err(_) => alloc_cstr(""),
    }
}

#[no_mangle]
pub extern "C" fn aero_net_tcp_close(handle_id: i64) {
    streams().lock().unwrap().remove(&handle_id);
    listeners().lock().unwrap().remove(&handle_id);
}

fn parse_http_url(url: &str) -> Option<(String, String, String)> {
    // Prevent HTTP header / CRLF injection and reject unsupported https:// cleanly
    if url.is_empty() || url.bytes().any(|b| b == b'\r' || b == b'\n' || b == 0) {
        return None;
    }
    if url.starts_with("https://") {
        return None;
    }
    let rest = url.strip_prefix("http://").unwrap_or(url);
    let (host_port, path) = match rest.find('/') {
        Some(idx) => (&rest[..idx], &rest[idx..]),
        None => (rest, "/"),
    };
    if host_port.is_empty() || host_port.bytes().any(|b| b.is_ascii_whitespace()) {
        return None;
    }
    let addr = if host_port.contains(':') {
        host_port.to_string()
    } else {
        format!("{}:80", host_port)
    };
    Some((addr, host_port.to_string(), path.to_string()))
}

fn http_request(method: &str, url: &str, body: &str) -> String {
    let Some((addr, host, path)) = parse_http_url(url) else {
        return String::new();
    };
    let Ok(mut addrs) = addr.to_socket_addrs() else {
        return String::new();
    };
    let Some(sock_addr) = addrs.next() else {
        return String::new();
    };
    let Ok(mut stream) = TcpStream::connect_timeout(&sock_addr, HTTP_CONNECT_TIMEOUT) else {
        return String::new();
    };
    let _ = stream.set_read_timeout(Some(Duration::from_secs(10)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(10)));
    let req = if method == "POST" {
        format!(
            "POST {} HTTP/1.1\r\nHost: {}\r\nContent-Type: text/plain; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            path,
            host,
            body.len(),
            body
        )
    } else {
        format!(
            "GET {} HTTP/1.1\r\nHost: {}\r\nConnection: close\r\n\r\n",
            path, host
        )
    };
    if stream.write_all(req.as_bytes()).is_err() {
        return String::new();
    }
    let _ = stream.flush();
    let mut raw = Vec::new();
    let _ = stream.take(MAX_HTTP_RESPONSE_BYTES).read_to_end(&mut raw);
    let text = String::from_utf8_lossy(&raw);
    if let Some((_, b)) = text.split_once("\r\n\r\n") {
        b.to_string()
    } else {
        text.into_owned()
    }
}

#[no_mangle]
pub unsafe extern "C" fn aero_net_http_get(url: *const c_char) -> *mut c_char {
    alloc_cstr(&http_request("GET", cstr_to_str(url), ""))
}

#[no_mangle]
pub unsafe extern "C" fn aero_net_http_post(url: *const c_char, body: *const c_char) -> *mut c_char {
    alloc_cstr(&http_request("POST", cstr_to_str(url), cstr_to_str(body)))
}
