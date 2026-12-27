// ============================================================================
// AERO STATIC PE32 / PE32+ BINARY ANALYZER (`use pe`)
// Pure Rust, zero external dependencies, 100% READ-ONLY static file inspection.
// Parses DOS Header, COFF Header, Optional Header (PE32/PE32+), Sections,
// Import Directory (IAT/INT DLLs & Functions), Export Directory (EAT), and
// .text relative CALL (0xE8) / JMP (0xE9) branch counts.
// ============================================================================

use std::collections::HashMap;
use std::fs;
use std::os::raw::c_char;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Mutex, OnceLock};

use crate::{alloc_cstr, cstr_to_str};

const MAX_PE_FILE_BYTES: usize = 256 * 1024 * 1024;
static NEXT_PE_ID: AtomicI64 = AtomicI64::new(1);

#[derive(Clone, Debug)]
struct PeSection {
    name: String,
    virtual_address: u32,
    virtual_size: u32,
    raw_offset: u32,
    raw_size: u32,
    characteristics: u32,
}

#[derive(Clone, Debug)]
struct PeImport {
    dll: String,
    func: String,
}

#[derive(Clone, Debug)]
struct PeExport {
    name: String,
    rva: u32,
    _ordinal: u32,
}

struct ParsedPe {
    path: String,
    valid: bool,
    is_64: bool,
    machine: u16,
    subsystem: u16,
    entry_rva: u32,
    image_base: u64,
    sections: Vec<PeSection>,
    imports: Vec<PeImport>,
    exports: Vec<PeExport>,
    branch_calls: i64,
    branch_jmps: i64,
}

static PE_STORE: OnceLock<Mutex<HashMap<i64, ParsedPe>>> = OnceLock::new();

fn pe_store() -> &'static Mutex<HashMap<i64, ParsedPe>> {
    PE_STORE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn rd_u16(b: &[u8], off: usize) -> Option<u16> {
    let s = b.get(off..off.checked_add(2)?)?;
    Some(u16::from_le_bytes([s[0], s[1]]))
}

fn rd_u32(b: &[u8], off: usize) -> Option<u32> {
    let s = b.get(off..off.checked_add(4)?)?;
    Some(u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
}

fn rd_u64(b: &[u8], off: usize) -> Option<u64> {
    let s = b.get(off..off.checked_add(8)?)?;
    Some(u64::from_le_bytes([
        s[0], s[1], s[2], s[3], s[4], s[5], s[6], s[7],
    ]))
}

fn rd_cstr(b: &[u8], off: usize) -> String {
    if off >= b.len() {
        return String::new();
    }
    let slice = &b[off..(off + 256).min(b.len())];
    let end = slice.iter().position(|&c| c == 0).unwrap_or(slice.len());
    String::from_utf8_lossy(&slice[..end]).into_owned()
}

fn rva_to_off(rva: u32, sections: &[PeSection]) -> Option<usize> {
    for s in sections {
        let span = s.virtual_size.max(s.raw_size);
        if rva >= s.virtual_address && rva < s.virtual_address.saturating_add(span) {
            let delta = rva - s.virtual_address;
            if delta < s.raw_size {
                return s.raw_offset.checked_add(delta).map(|v| v as usize);
            }
        }
    }
    None
}

fn parse_pe_bytes(path: String, data: &[u8]) -> ParsedPe {
    let mut out = ParsedPe {
        path,
        valid: false,
        is_64: false,
        machine: 0,
        subsystem: 0,
        entry_rva: 0,
        image_base: 0,
        sections: Vec::new(),
        imports: Vec::new(),
        exports: Vec::new(),
        branch_calls: 0,
        branch_jmps: 0,
    };

    if data.len() < 64 || rd_u16(data, 0) != Some(0x5A4D) {
        return out;
    }
    let Some(pe_off_u32) = rd_u32(data, 0x3C) else {
        return out;
    };
    let pe_off = pe_off_u32 as usize;
    if rd_u32(data, pe_off) != Some(0x0000_4550) {
        return out;
    }
    let coff = pe_off + 4;
    let Some(machine) = rd_u16(data, coff) else {
        return out;
    };
    let Some(num_sections) = rd_u16(data, coff + 2) else {
        return out;
    };
    let Some(opt_size) = rd_u16(data, coff + 16) else {
        return out;
    };

    let opt = coff + 20;
    let Some(opt_magic) = rd_u16(data, opt) else {
        return out;
    };
    let is_64 = match opt_magic {
        0x20B => true,
        0x10B => false,
        _ => return out,
    };
    let min_opt_size = if is_64 { 112 } else { 96 };
    if (opt_size as usize) < min_opt_size || opt.saturating_add(opt_size as usize) > data.len() {
        return out;
    }

    out.valid = true;
    out.is_64 = is_64;
    out.machine = machine;
    out.entry_rva = rd_u32(data, opt + 16).unwrap_or(0);
    out.image_base = if is_64 {
        rd_u64(data, opt + 24).unwrap_or(0)
    } else {
        rd_u32(data, opt + 28).unwrap_or(0) as u64
    };
    out.subsystem = rd_u16(data, opt + 68).unwrap_or(0);

    let (dd_off, num_dd) = if is_64 {
        (opt + 112, rd_u32(data, opt + 108).unwrap_or(0).min(16) as usize)
    } else {
        (opt + 96, rd_u32(data, opt + 92).unwrap_or(0).min(16) as usize)
    };

    let mut data_dirs = Vec::with_capacity(num_dd);
    for i in 0..num_dd {
        let va = rd_u32(data, dd_off + i * 8).unwrap_or(0);
        let sz = rd_u32(data, dd_off + i * 8 + 4).unwrap_or(0);
        data_dirs.push((va, sz));
    }

    // Parse Section Headers
    let sec_base = opt + opt_size as usize;
    for i in 0..(num_sections as usize).min(96) {
        let sh = sec_base + i * 40;
        let Some(slice) = data.get(sh..sh + 40) else {
            break;
        };
        let nul = slice[0..8].iter().position(|&c| c == 0).unwrap_or(8);
        let name = String::from_utf8_lossy(&slice[..nul]).into_owned();
        let virtual_size = u32::from_le_bytes([slice[8], slice[9], slice[10], slice[11]]);
        let virtual_address = u32::from_le_bytes([slice[12], slice[13], slice[14], slice[15]]);
        let raw_size = u32::from_le_bytes([slice[16], slice[17], slice[18], slice[19]]);
        let raw_offset = u32::from_le_bytes([slice[20], slice[21], slice[22], slice[23]]);
        let characteristics = u32::from_le_bytes([slice[36], slice[37], slice[38], slice[39]]);
        out.sections.push(PeSection {
            name,
            virtual_address,
            virtual_size,
            raw_offset,
            raw_size,
            characteristics,
        });
    }

    // Export Directory (DataDirectory[0])
    if let Some(&(exp_rva, _exp_sz)) = data_dirs.first() {
        if exp_rva != 0 {
            if let Some(exp_off) = rva_to_off(exp_rva, &out.sections) {
                let ord_base = rd_u32(data, exp_off + 16).unwrap_or(1);
                let num_names = rd_u32(data, exp_off + 24).unwrap_or(0).min(8192);
                let addr_funcs_rva = rd_u32(data, exp_off + 28).unwrap_or(0);
                let addr_names_rva = rd_u32(data, exp_off + 32).unwrap_or(0);
                let addr_ords_rva = rd_u32(data, exp_off + 36).unwrap_or(0);
                if let (Some(fn_off), Some(nm_off), Some(or_off)) = (
                    rva_to_off(addr_funcs_rva, &out.sections),
                    rva_to_off(addr_names_rva, &out.sections),
                    rva_to_off(addr_ords_rva, &out.sections),
                ) {
                    for i in 0..num_names as usize {
                        let name_rva = rd_u32(data, nm_off + i * 4).unwrap_or(0);
                        let ord_idx = rd_u16(data, or_off + i * 2).unwrap_or(0) as usize;
                        let func_rva = rd_u32(data, fn_off + ord_idx * 4).unwrap_or(0);
                        let name = rva_to_off(name_rva, &out.sections)
                            .map(|o| rd_cstr(data, o))
                            .unwrap_or_default();
                        if !name.is_empty() {
                            out.exports.push(PeExport {
                                name,
                                rva: func_rva,
                                _ordinal: ord_base + ord_idx as u32,
                            });
                        }
                    }
                }
            }
        }
    }

    // Import Directory (DataDirectory[1])
    if let Some(&(imp_rva, _imp_sz)) = data_dirs.get(1) {
        if imp_rva != 0 {
            if let Some(mut desc_off) = rva_to_off(imp_rva, &out.sections) {
                for _ in 0..512 {
                    let orig_first = rd_u32(data, desc_off).unwrap_or(0);
                    let name_rva = rd_u32(data, desc_off + 12).unwrap_or(0);
                    let first_thunk = rd_u32(data, desc_off + 16).unwrap_or(0);
                    if orig_first == 0 && name_rva == 0 && first_thunk == 0 {
                        break;
                    }
                    let dll = rva_to_off(name_rva, &out.sections)
                        .map(|o| rd_cstr(data, o))
                        .unwrap_or_default();
                    let thunk_rva = if orig_first != 0 { orig_first } else { first_thunk };
                    if let Some(mut t_off) = rva_to_off(thunk_rva, &out.sections) {
                        for _ in 0..4096 {
                            if is_64 {
                                let val = rd_u64(data, t_off).unwrap_or(0);
                                if val == 0 {
                                    break;
                                }
                                let func = if (val & (1u64 << 63)) != 0 {
                                    format!("Ordinal_{}", val & 0xFFFF)
                                } else {
                                    rva_to_off(val as u32, &out.sections)
                                        .map(|o| rd_cstr(data, o + 2))
                                        .unwrap_or_default()
                                };
                                out.imports.push(PeImport {
                                    dll: dll.clone(),
                                    func,
                                });
                                t_off += 8;
                            } else {
                                let val = rd_u32(data, t_off).unwrap_or(0);
                                if val == 0 {
                                    break;
                                }
                                let func = if (val & (1u32 << 31)) != 0 {
                                    format!("Ordinal_{}", val & 0xFFFF)
                                } else {
                                    rva_to_off(val, &out.sections)
                                        .map(|o| rd_cstr(data, o + 2))
                                        .unwrap_or_default()
                                };
                                out.imports.push(PeImport {
                                    dll: dll.clone(),
                                    func,
                                });
                                t_off += 4;
                            }
                        }
                    }
                    desc_off += 20;
                }
            }
        }
    }

    // Static Executable Section Branch Inspection (0xE8 CALL / 0xE9 JMP)
    for sec in &out.sections {
        if (sec.characteristics & 0x2000_0000) != 0 || sec.name.eq_ignore_ascii_case(".text") {
            let start = sec.raw_offset as usize;
            let len = (sec.raw_size as usize).min(4 * 1024 * 1024);
            if let Some(code) = data.get(start..start.saturating_add(len)) {
                let mut calls = 0i64;
                let mut jmps = 0i64;
                let limit = code.len().saturating_sub(5);
                for i in 0..limit {
                    match code[i] {
                        0xE8 => calls += 1,
                        0xE9 => jmps += 1,
                        _ => {}
                    }
                }
                out.branch_calls += calls;
                out.branch_jmps += jmps;
            }
        }
    }

    out
}

#[no_mangle]
pub unsafe extern "C" fn aero_pe_open(path: *const c_char) -> i64 {
    let p = cstr_to_str(path).to_string();
    let Ok(meta) = fs::metadata(&p) else {
        return -1;
    };
    if meta.len() as usize > MAX_PE_FILE_BYTES {
        return -1;
    }
    let Ok(data) = fs::read(&p) else {
        return -1;
    };
    let parsed = parse_pe_bytes(p, &data);
    let id = NEXT_PE_ID.fetch_add(1, Ordering::Relaxed);
    pe_store().lock().unwrap().insert(id, parsed);
    id
}

#[no_mangle]
pub extern "C" fn aero_pe_is_valid(id: i64) -> bool {
    pe_store().lock().unwrap().get(&id).map(|p| p.valid).unwrap_or(false)
}

#[no_mangle]
pub extern "C" fn aero_pe_is_64(id: i64) -> bool {
    pe_store().lock().unwrap().get(&id).map(|p| p.is_64).unwrap_or(false)
}

#[no_mangle]
pub extern "C" fn aero_pe_machine(id: i64) -> i64 {
    pe_store().lock().unwrap().get(&id).map(|p| p.machine as i64).unwrap_or(0)
}

#[no_mangle]
pub extern "C" fn aero_pe_subsystem(id: i64) -> i64 {
    pe_store().lock().unwrap().get(&id).map(|p| p.subsystem as i64).unwrap_or(0)
}

#[no_mangle]
pub extern "C" fn aero_pe_entry_rva(id: i64) -> i64 {
    pe_store().lock().unwrap().get(&id).map(|p| p.entry_rva as i64).unwrap_or(0)
}

#[no_mangle]
pub extern "C" fn aero_pe_image_base(id: i64) -> i64 {
    pe_store().lock().unwrap().get(&id).map(|p| p.image_base as i64).unwrap_or(0)
}

#[no_mangle]
pub extern "C" fn aero_pe_section_count(id: i64) -> i64 {
    pe_store().lock().unwrap().get(&id).map(|p| p.sections.len() as i64).unwrap_or(0)
}

#[no_mangle]
pub extern "C" fn aero_pe_section_name(id: i64, idx: i64) -> *mut c_char {
    let s = pe_store()
        .lock()
        .unwrap()
        .get(&id)
        .and_then(|p| p.sections.get(idx as usize))
        .map(|sec| sec.name.clone())
        .unwrap_or_default();
    alloc_cstr(&s)
}

#[no_mangle]
pub extern "C" fn aero_pe_section_va(id: i64, idx: i64) -> i64 {
    pe_store()
        .lock()
        .unwrap()
        .get(&id)
        .and_then(|p| p.sections.get(idx as usize))
        .map(|sec| sec.virtual_address as i64)
        .unwrap_or(0)
}

#[no_mangle]
pub extern "C" fn aero_pe_section_size(id: i64, idx: i64) -> i64 {
    pe_store()
        .lock()
        .unwrap()
        .get(&id)
        .and_then(|p| p.sections.get(idx as usize))
        .map(|sec| sec.raw_size as i64)
        .unwrap_or(0)
}

#[no_mangle]
pub extern "C" fn aero_pe_import_count(id: i64) -> i64 {
    pe_store().lock().unwrap().get(&id).map(|p| p.imports.len() as i64).unwrap_or(0)
}

#[no_mangle]
pub extern "C" fn aero_pe_import_dll(id: i64, idx: i64) -> *mut c_char {
    let s = pe_store()
        .lock()
        .unwrap()
        .get(&id)
        .and_then(|p| p.imports.get(idx as usize))
        .map(|im| im.dll.clone())
        .unwrap_or_default();
    alloc_cstr(&s)
}

#[no_mangle]
pub extern "C" fn aero_pe_import_func(id: i64, idx: i64) -> *mut c_char {
    let s = pe_store()
        .lock()
        .unwrap()
        .get(&id)
        .and_then(|p| p.imports.get(idx as usize))
        .map(|im| im.func.clone())
        .unwrap_or_default();
    alloc_cstr(&s)
}

#[no_mangle]
pub extern "C" fn aero_pe_export_count(id: i64) -> i64 {
    pe_store().lock().unwrap().get(&id).map(|p| p.exports.len() as i64).unwrap_or(0)
}

#[no_mangle]
pub extern "C" fn aero_pe_export_name(id: i64, idx: i64) -> *mut c_char {
    let s = pe_store()
        .lock()
        .unwrap()
        .get(&id)
        .and_then(|p| p.exports.get(idx as usize))
        .map(|ex| ex.name.clone())
        .unwrap_or_default();
    alloc_cstr(&s)
}

#[no_mangle]
pub extern "C" fn aero_pe_export_rva(id: i64, idx: i64) -> i64 {
    pe_store()
        .lock()
        .unwrap()
        .get(&id)
        .and_then(|p| p.exports.get(idx as usize))
        .map(|ex| ex.rva as i64)
        .unwrap_or(0)
}

#[no_mangle]
pub extern "C" fn aero_pe_branch_calls(id: i64) -> i64 {
    pe_store().lock().unwrap().get(&id).map(|p| p.branch_calls).unwrap_or(0)
}

#[no_mangle]
pub extern "C" fn aero_pe_branch_jmps(id: i64) -> i64 {
    pe_store().lock().unwrap().get(&id).map(|p| p.branch_jmps).unwrap_or(0)
}

#[no_mangle]
pub extern "C" fn aero_pe_summary(id: i64) -> *mut c_char {
    let store = pe_store().lock().unwrap();
    let Some(p) = store.get(&id) else {
        return alloc_cstr("PE handle not found");
    };
    if !p.valid {
        return alloc_cstr(&format!("Invalid PE file: {}", p.path));
    }
    let arch = if p.is_64 { "PE32+ (x86_64)" } else { "PE32 (x86)" };
    let sub = match p.subsystem {
        1 => "Native Driver (.sys)",
        2 => "Windows GUI",
        3 => "Windows Console",
        other => {
            let _ = other;
            "Other"
        }
    };
    let mut lines = vec![
        format!("File       : {}", p.path),
        format!("Format     : {} (machine=0x{:04X})", arch, p.machine),
        format!("Subsystem  : {} ({})", sub, p.subsystem),
        format!("ImageBase  : 0x{:016X}", p.image_base),
        format!("EntryRVA   : 0x{:08X}", p.entry_rva),
        format!("Sections   : {}", p.sections.len()),
        format!("Imports    : {}", p.imports.len()),
        format!("Exports    : {}", p.exports.len()),
        format!(
            "Branches   : {} CALL (0xE8), {} JMP (0xE9)",
            p.branch_calls, p.branch_jmps
        ),
    ];
    for sec in &p.sections {
        lines.push(format!(
            "  [{:<8}] VA=0x{:08X} RawSize={} Flags=0x{:08X}",
            sec.name, sec.virtual_address, sec.raw_size, sec.characteristics
        ));
    }
    alloc_cstr(&lines.join("\n"))
}

#[no_mangle]
pub extern "C" fn aero_pe_close(id: i64) {
    pe_store().lock().unwrap().remove(&id);
}
