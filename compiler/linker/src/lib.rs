pub mod os_iso;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use aero_diagnostics::{AeroError, ErrorCategory, Span};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LinkOutputKind {
    ConsoleExe,
    GuiExe,
    Dll,
    SysDriver,
}

#[derive(Debug, Clone)]
pub struct LinkOptions {
    pub objects: Vec<PathBuf>,
    pub output_path: PathBuf,
    pub kind: LinkOutputKind,
    pub runtime_lib: Option<PathBuf>,
    pub icon_path: Option<PathBuf>,
    pub extra_libs: Vec<String>,
    pub release_optimize: bool,
    pub debug_info: bool,
    pub enable_lto: bool,
}

#[derive(Debug, Clone)]
pub struct PeInspection {
    pub is_valid_pe: bool,
    pub is_x64: bool,
    pub is_dll: bool,
    pub is_sys_driver: bool,
    pub is_iso: bool,
    pub is_obj: bool,
    pub subsystem: u16, // 1 = Native Driver (.sys), 2 = Windows GUI, 3 = Windows Console
    pub file_size: u64,
}

pub enum DiscoveredLinker {
    LldLink(PathBuf),
    RustLld(PathBuf),
    MsvcLink(PathBuf),
}

pub fn discover_linker() -> Option<DiscoveredLinker> {
    let llvm_lld = PathBuf::from(r"C:\Program Files\LLVM\bin\lld-link.exe");
    if llvm_lld.exists() {
        return Some(DiscoveredLinker::LldLink(llvm_lld));
    }
    if let Some(rust_lld) = discover_rust_lld() {
        return Some(DiscoveredLinker::RustLld(rust_lld));
    }
    if let Some(msvc_link) = discover_msvc_tool("link.exe") {
        return Some(DiscoveredLinker::MsvcLink(msvc_link));
    }
    None
}

fn find_in_path(names: &[&str]) -> Option<PathBuf> {
    let path_var = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path_var) {
        for name in names {
            let cand = dir.join(name);
            if cand.is_file() {
                return Some(cand);
            }
        }
    }
    None
}

fn version_sort_key(p: &Path) -> Vec<u64> {
    p.file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .split('.')
        .map(|part| part.parse::<u64>().unwrap_or(0))
        .collect()
}

fn discover_rust_lld() -> Option<PathBuf> {
    let rustc = find_in_path(&["rustc.exe", "rustc"])?;
    let out = Command::new(rustc).args(["--print", "sysroot"]).output().ok()?;
    if !out.status.success() {
        return None;
    }
    let sysroot = String::from_utf8_lossy(&out.stdout).trim().to_string();
    let candidate = PathBuf::from(sysroot)
        .join("lib")
        .join("rustlib")
        .join("x86_64-pc-windows-msvc")
        .join("bin")
        .join("rust-lld.exe");
    candidate.exists().then_some(candidate)
}

fn discover_msvc_lib_dir() -> Option<PathBuf> {
    let roots = [
        PathBuf::from(r"C:\Program Files\Microsoft Visual Studio"),
        PathBuf::from(r"C:\Program Files (x86)\Microsoft Visual Studio"),
    ];
    let mut candidates: Vec<(Vec<u64>, PathBuf)> = Vec::new();
    for root in roots {
        if let Ok(years) = fs::read_dir(&root) {
            for y in years.flatten() {
                if let Ok(editions) = fs::read_dir(y.path()) {
                    for ed in editions.flatten() {
                        let msvc = ed.path().join("VC").join("Tools").join("MSVC");
                        if let Ok(vers) = fs::read_dir(&msvc) {
                            for v in vers.flatten() {
                                let lib_x64 = v.path().join("lib").join("x64");
                                if lib_x64.join("libcmt.lib").exists() {
                                    candidates.push((version_sort_key(&v.path()), lib_x64));
                                }
                            }
                        }
                    }
                }
            }
        }
    }
    candidates.sort_by(|a, b| a.0.cmp(&b.0));
    candidates.pop().map(|(_, p)| p)
}

fn discover_msvc_tool(tool: &str) -> Option<PathBuf> {
    let roots = [
        PathBuf::from(r"C:\Program Files\Microsoft Visual Studio"),
        PathBuf::from(r"C:\Program Files (x86)\Microsoft Visual Studio"),
    ];
    let mut candidates: Vec<(Vec<u64>, PathBuf)> = Vec::new();
    for root in roots {
        if let Ok(years) = fs::read_dir(&root) {
            for y in years.flatten() {
                if let Ok(editions) = fs::read_dir(y.path()) {
                    for ed in editions.flatten() {
                        let msvc = ed.path().join("VC").join("Tools").join("MSVC");
                        if let Ok(vers) = fs::read_dir(&msvc) {
                            for v in vers.flatten() {
                                let p = v.path().join("bin").join("Hostx64").join("x64").join(tool);
                                if p.exists() {
                                    candidates.push((version_sort_key(&v.path()), p));
                                }
                            }
                        }
                    }
                }
            }
        }
    }
    candidates.sort_by(|a, b| a.0.cmp(&b.0));
    candidates.pop().map(|(_, p)| p)
}

fn discover_win_sdk_lib_dirs() -> Vec<PathBuf> {
    let base = PathBuf::from(r"C:\Program Files (x86)\Windows Kits\10\Lib");
    let mut dirs = Vec::new();
    if let Ok(entries) = fs::read_dir(&base) {
        let mut versions: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
        versions.sort_by_key(|p| version_sort_key(p));
        if let Some(latest) = versions.pop() {
            let um = latest.join("um").join("x64");
            let ucrt = latest.join("ucrt").join("x64");
            if um.exists() {
                dirs.push(um);
            }
            if ucrt.exists() {
                dirs.push(ucrt);
            }
        }
    }
    dirs
}

fn discover_rc_tool() -> Option<PathBuf> {
    let llvm_rc = PathBuf::from(r"C:\Program Files\LLVM\bin\llvm-rc.exe");
    if llvm_rc.exists() {
        return Some(llvm_rc);
    }
    let base = PathBuf::from(r"C:\Program Files (x86)\Windows Kits\10\bin");
    if let Ok(entries) = fs::read_dir(&base) {
        let mut versions: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
        versions.sort_by_key(|p| version_sort_key(p));
        if let Some(latest) = versions.pop() {
            let rc = latest.join("x64").join("rc.exe");
            if rc.exists() {
                return Some(rc);
            }
        }
    }
    None
}

fn compile_icon_resource(ico_path: &Path, work_dir: &Path) -> Result<PathBuf, AeroError> {
    let rc_tool = discover_rc_tool().ok_or_else(|| {
        AeroError::new(
            "E601",
            ErrorCategory::Linker,
            Span::synthetic(ico_path.display().to_string()),
            "Resource compiler ('llvm-rc.exe' or Windows SDK 'rc.exe') not found for icon embedding.",
            "Install LLVM or Windows 10/11 SDK to embed .ico icons into Windows EXE files.",
        )
    })?;

    let abs_ico = fs::canonicalize(ico_path).unwrap_or_else(|_| ico_path.to_path_buf());
    // Strip Windows verbatim prefix \\?\ because rc.exe rejects it
    let ico_clean = abs_ico
        .display()
        .to_string()
        .trim_start_matches(r"\\?\")
        .replace('\\', "/");
    if ico_clean.contains('"') || ico_clean.contains('\n') || ico_clean.contains('\r') {
        return Err(AeroError::new(
            "E602",
            ErrorCategory::Linker,
            Span::synthetic(ico_path.display().to_string()),
            "Icon path contains illegal characters for .rc resource script.",
            "Move the icon to a path without quotes or newlines.",
        ));
    }

    let pid = std::process::id();
    let rc_path = work_dir.join(format!("aero_icon_{}.rc", pid));
    let res_path = work_dir.join(format!("aero_icon_{}.res", pid));
    fs::write(&rc_path, format!("1 ICON \"{}\"\n", ico_clean)).map_err(|e| {
        AeroError::new(
            "E602",
            ErrorCategory::Linker,
            Span::synthetic(rc_path.display().to_string()),
            format!("Failed to write .rc resource script: {}", e),
            "Ensure build directory is writable.",
        )
    })?;

    let mut cmd = Command::new(&rc_tool);
    if rc_tool
        .file_name()
        .and_then(|s| s.to_str())
        .is_some_and(|n| n.eq_ignore_ascii_case("llvm-rc.exe"))
    {
        cmd.arg("/FO").arg(&res_path).arg(&rc_path);
    } else {
        cmd.arg("/nologo").arg("/fo").arg(&res_path).arg(&rc_path);
    }

    let out = cmd.output().map_err(|e| {
        AeroError::new(
            "E603",
            ErrorCategory::Linker,
            Span::synthetic(rc_path.display().to_string()),
            format!("Failed to invoke resource compiler: {}", e),
            "Verify llvm-rc or Windows SDK rc.exe is functional.",
        )
    })?;

    if !out.status.success() {
        return Err(AeroError::new(
            "E604",
            ErrorCategory::Linker,
            Span::synthetic(ico_path.display().to_string()),
            format!(
                "Icon resource compilation failed:\n{}",
                String::from_utf8_lossy(&out.stderr)
            ),
            "Ensure the icon file is a valid Windows .ico file.",
        ));
    }

    Ok(res_path)
}

pub fn link_pe_binary(opts: &LinkOptions) -> Result<PeInspection, AeroError> {
    if let Some(parent) = opts.output_path.parent() {
        fs::create_dir_all(parent).map_err(|e| {
            AeroError::new(
                "E605",
                ErrorCategory::Linker,
                Span::synthetic(opts.output_path.display().to_string()),
                format!("Failed to create output directory '{}': {}", parent.display(), e),
                "Check directory path and permissions.",
            )
        })?;
    }

    let linker = discover_linker().ok_or_else(|| {
        AeroError::new(
            "E606",
            ErrorCategory::Linker,
            Span::synthetic(opts.output_path.display().to_string()),
            "No native Windows linker found (tried lld-link, rust-lld, MSVC link.exe).",
            "Install LLVM or Visual Studio C++ Build Tools.",
        )
    })?;

    let mut cmd = match &linker {
        DiscoveredLinker::LldLink(p) => Command::new(p),
        DiscoveredLinker::RustLld(p) => {
            let mut c = Command::new(p);
            c.arg("-flavor").arg("link");
            c
        }
        DiscoveredLinker::MsvcLink(p) => Command::new(p),
    };

    cmd.arg("/NOLOGO")
        .arg("/MACHINE:X64")
        .arg(format!("/OUT:{}", opts.output_path.display()));

    match opts.kind {
        LinkOutputKind::ConsoleExe => {
            cmd.arg("/SUBSYSTEM:CONSOLE");
        }
        LinkOutputKind::GuiExe => {
            cmd.arg("/SUBSYSTEM:WINDOWS");
        }
        LinkOutputKind::Dll => {
            cmd.arg("/DLL");
            let implib = opts.output_path.with_extension("lib");
            cmd.arg(format!("/IMPLIB:{}", implib.display()));
        }
        LinkOutputKind::SysDriver => {
            // Real Native Windows Kernel Driver PE32+ (.sys) — zero user-mode CRT/DLLs!
            cmd.arg("/DRIVER")
                .arg("/SUBSYSTEM:NATIVE")
                .arg("/NODEFAULTLIB")
                .arg("/ENTRY:DriverEntry");
        }
    }

    if opts.release_optimize {
        cmd.arg("/OPT:REF").arg("/OPT:ICF");
        if opts.enable_lto && !matches!(linker, DiscoveredLinker::MsvcLink(_)) {
            cmd.arg("/OPT:LLDLTO=3");
        }
    }
    if opts.debug_info {
        cmd.arg("/DEBUG");
    }

    // Add MSVC & Windows SDK x64 library search paths automatically
    if let Some(msvc_lib) = discover_msvc_lib_dir() {
        cmd.arg(format!("/LIBPATH:{}", msvc_lib.display()));
    }
    for sdk_dir in discover_win_sdk_lib_dirs() {
        cmd.arg(format!("/LIBPATH:{}", sdk_dir.display()));
    }

    // Input object files
    for obj in &opts.objects {
        cmd.arg(obj);
    }

    // Optional .ico Windows resource
    if let Some(ref ico) = opts.icon_path {
        let work_dir = opts
            .objects
            .first()
            .and_then(|p| p.parent())
            .unwrap_or_else(|| Path::new("."));
        let res_file = compile_icon_resource(ico, work_dir)?;
        cmd.arg(res_file);
    }

    // AERO native static runtime library & Windows CRT/Win32 libs (skipped for freestanding .sys kernel drivers!)
    if opts.kind != LinkOutputKind::SysDriver {
        if let Some(ref rt) = opts.runtime_lib {
            cmd.arg(rt);
        }

        // Standard Windows CRT & Win32 system libraries (static CRT for standalone zero-dependency EXEs/DLLs!)
        let default_libs = [
            "libcmt.lib",
            "libvcruntime.lib",
            "libucrt.lib",
            "legacy_stdio_definitions.lib",
            "kernel32.lib",
            "user32.lib",
            "gdi32.lib",
            "comctl32.lib",
            "dwmapi.lib",
            "advapi32.lib",
            "ws2_32.lib",
            "bcrypt.lib",
            "synchronization.lib",
            "userenv.lib",
            "ntdll.lib",
        ];
        for lib in default_libs {
            cmd.arg(lib);
        }
    }
    for extra in &opts.extra_libs {
        cmd.arg(extra);
    }

    let output = cmd.output().map_err(|e| {
        AeroError::new(
            "E607",
            ErrorCategory::Linker,
            Span::synthetic(opts.output_path.display().to_string()),
            format!("Failed to launch native linker: {}", e),
            "Verify linker binary is executable.",
        )
    })?;

    if !output.status.success() {
        let stdout = String::from_utf8_lossy(&output.stdout);
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(AeroError::new(
            "E608",
            ErrorCategory::Linker,
            Span::synthetic(opts.output_path.display().to_string()),
            format!("Native linker failed:\n{}\n{}", stdout, stderr),
            "Check unresolved symbols, library paths, and runtime library availability.",
        ));
    }

    let inspection = verify_pe_binary(&opts.output_path)?;
    let kind_ok = match opts.kind {
        LinkOutputKind::ConsoleExe => !inspection.is_dll && inspection.subsystem == 3,
        LinkOutputKind::GuiExe => !inspection.is_dll && inspection.subsystem == 2,
        LinkOutputKind::Dll => inspection.is_dll,
        LinkOutputKind::SysDriver => inspection.is_sys_driver,
    };
    if !inspection.is_valid_pe || !inspection.is_x64 || !kind_ok {
        return Err(AeroError::new(
            "E609",
            ErrorCategory::Linker,
            Span::synthetic(opts.output_path.display().to_string()),
            "Linker output failed PE x86_64 binary/kind verification.",
            "Inspect linker configuration.",
        ));
    }

    Ok(inspection)
}

/// Parses raw PE/COFF headers directly from disk to verify the generated binary is a genuine Windows x86_64 EXE or DLL.
pub fn verify_pe_binary(path: &Path) -> Result<PeInspection, AeroError> {
    let bytes = fs::read(path).map_err(|e| {
        AeroError::new(
            "E610",
            ErrorCategory::Linker,
            Span::synthetic(path.display().to_string()),
            format!("Cannot read output binary '{}': {}", path.display(), e),
            "Check that linking succeeded.",
        )
    })?;
    let file_size = bytes.len() as u64;
    if bytes.len() < 0x100 || &bytes[0..2] != b"MZ" {
        return Ok(PeInspection {
            is_valid_pe: false,
            is_x64: false,
            is_dll: false,
            is_sys_driver: false,
            is_iso: false,
            is_obj: false,
            subsystem: 0,
            file_size,
        });
    }

    let pe_offset = u32::from_le_bytes([bytes[0x3C], bytes[0x3D], bytes[0x3E], bytes[0x3F]]) as usize;
    if pe_offset + 24 + 96 > bytes.len() || &bytes[pe_offset..pe_offset + 4] != b"PE\0\0" {
        return Ok(PeInspection {
            is_valid_pe: false,
            is_x64: false,
            is_dll: false,
            is_sys_driver: false,
            is_iso: false,
            is_obj: false,
            subsystem: 0,
            file_size,
        });
    }

    let coff = pe_offset + 4;
    let machine = u16::from_le_bytes([bytes[coff], bytes[coff + 1]]);
    let size_of_opt = u16::from_le_bytes([bytes[coff + 16], bytes[coff + 17]]) as usize;
    let characteristics = u16::from_le_bytes([bytes[coff + 18], bytes[coff + 19]]);
    let opt_hdr = coff + 20;
    if size_of_opt < 70 || opt_hdr + 70 > bytes.len() {
        return Ok(PeInspection {
            is_valid_pe: false,
            is_x64: false,
            is_dll: false,
            is_sys_driver: false,
            is_iso: false,
            is_obj: false,
            subsystem: 0,
            file_size,
        });
    }
    let magic = u16::from_le_bytes([bytes[opt_hdr], bytes[opt_hdr + 1]]);
    let subsystem = u16::from_le_bytes([bytes[opt_hdr + 68], bytes[opt_hdr + 69]]);

    Ok(PeInspection {
        is_valid_pe: magic == 0x020B, // PE32+ (64-bit)
        is_x64: machine == 0x8664,    // IMAGE_FILE_MACHINE_AMD64
        is_dll: (characteristics & 0x2000) != 0,
        is_sys_driver: subsystem == 1, // IMAGE_SUBSYSTEM_NATIVE
        is_iso: false,
        is_obj: false,
        subsystem,
        file_size,
    })
}

/// Verifies a native x86_64 COFF (`.obj`) or ELF (`.o`) relocatable object file.
pub fn verify_obj_binary(path: &Path) -> Result<PeInspection, AeroError> {
    let bytes = fs::read(path).map_err(|e| {
        AeroError::new(
            "E610",
            ErrorCategory::Linker,
            Span::synthetic(path.display().to_string()),
            format!("Cannot read object file '{}': {}", path.display(), e),
            "Check that object compilation succeeded.",
        )
    })?;
    let file_size = bytes.len() as u64;
    let is_coff_x64 = bytes.len() >= 20 && u16::from_le_bytes([bytes[0], bytes[1]]) == 0x8664;
    let is_elf_x64 = bytes.len() >= 20
        && &bytes[0..4] == b"\x7FELF"
        && bytes[4] == 2
        && u16::from_le_bytes([bytes[16], bytes[17]]) == 1  // ET_REL
        && u16::from_le_bytes([bytes[18], bytes[19]]) == 62; // EM_X86_64
    if !is_coff_x64 && !is_elf_x64 {
        return Err(AeroError::new(
            "E609",
            ErrorCategory::Linker,
            Span::synthetic(path.display().to_string()),
            "Compiled object file failed x86_64 COFF/ELF verification (note: LTO bitcode is not a valid standalone .obj).",
            "Disable lto = true when building file_type = \"obj\".",
        ));
    }
    Ok(PeInspection {
        is_valid_pe: true,
        is_x64: true,
        is_dll: false,
        is_sys_driver: false,
        is_iso: false,
        is_obj: true,
        subsystem: 0,
        file_size,
    })
}
