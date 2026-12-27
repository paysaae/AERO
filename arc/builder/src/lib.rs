use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use aero_codegen::{compile_llvm_ir_to_object, CodegenOpt, CodegenOptions, LlvmEmitter, OutputKind};
use aero_diagnostics::{AeroError, DiagnosticBag, ErrorCategory, Span};
use aero_ir::IrLowerer;
use aero_linker::{link_pe_binary, LinkOptions, LinkOutputKind, PeInspection};
use aero_optimizer::{optimize_module, OptLevel, OptStats};
use aero_semantic::SemanticAnalyzer;
use arc_lexer::ArcLexer;
use arc_parser::ArcParser;
use arc_validator::{validate_arc, ArcFileType, ArcMode, ArcOptimization, ValidatedArcConfig};

#[derive(Debug, Clone)]
pub struct BuildReport {
    pub output_path: PathBuf,
    pub ll_path: PathBuf,
    pub obj_path: PathBuf,
    pub pe: PeInspection,
    pub opt_stats: OptStats,
    pub compile_time: Duration,
    pub module_count: usize,
    pub function_count: usize,
    pub from_cache: bool,
}

pub fn load_and_validate_arc(arc_path: &Path) -> Result<ValidatedArcConfig, DiagnosticBag> {
    let src = fs::read_to_string(arc_path).map_err(|e| {
        let mut bag = DiagnosticBag::new();
        bag.push(AeroError::new(
            "E800",
            ErrorCategory::Build,
            Span::synthetic(arc_path.display().to_string()),
            format!("Could not read ARC file '{}': {}", arc_path.display(), e),
            "Verify the .arc file path exists.",
        ));
        bag
    })?;

    let file_label = arc_path.display().to_string();
    let tokens = ArcLexer::new(&file_label, &src).tokenize().map_err(|errs| {
        let mut bag = DiagnosticBag::new();
        for e in errs {
            bag.push(e);
        }
        bag
    })?;

    let doc = ArcParser::new(&file_label, tokens).parse().map_err(|errs| {
        let mut bag = DiagnosticBag::new();
        for e in errs {
            bag.push(e);
        }
        bag
    })?;

    validate_arc(&doc, arc_path)
}

pub fn build_from_arc(arc_path: &Path) -> Result<BuildReport, DiagnosticBag> {
    let cfg = load_and_validate_arc(arc_path)?;
    build_config(&cfg)
}

pub fn build_single_source(
    source_path: &Path,
    output_path: &Path,
    mode: ArcMode,
    opt: ArcOptimization,
) -> Result<BuildReport, DiagnosticBag> {
    let base_dir = source_path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."))
        .to_path_buf();
    let file_type = match mode {
        ArcMode::Library => ArcFileType::Dll,
        ArcMode::Driver => ArcFileType::Sys,
        ArcMode::Kernel | ArcMode::KernelGui => ArcFileType::Iso,
        ArcMode::Object => ArcFileType::Obj,
        _ => ArcFileType::Exe,
    };
    let target = if file_type == ArcFileType::Iso {
        "x86_64-unknown-none-elf".to_string()
    } else {
        "x86_64-pc-windows-msvc".to_string()
    };
    let cfg = ValidatedArcConfig {
        arc_file: source_path.to_path_buf(),
        base_dir,
        source: source_path.to_path_buf(),
        output: output_path.to_path_buf(),
        icon: None,
        file_type,
        mode,
        optimization: opt,
        target,
        include_dirs: Vec::new(),
        link_libs: Vec::new(),
        debug_info: opt == ArcOptimization::Debug,
        static_runtime: true,
        enable_lto: false,
        volume_label: "AERO_OS".to_string(),
    };
    build_config_with_force(&cfg, false)
}

pub fn build_config(cfg: &ValidatedArcConfig) -> Result<BuildReport, DiagnosticBag> {
    build_config_with_force(cfg, false)
}

fn fnv1a_hash(data: &[u8], seed: u64) -> u64 {
    let mut h = seed;
    for &b in data {
        h ^= b as u64;
        h = h.wrapping_mul(0x100000001B3);
    }
    h
}

pub fn build_config_with_force(cfg: &ValidatedArcConfig, force_rebuild: bool) -> Result<BuildReport, DiagnosticBag> {
    let start = Instant::now();

    // 1. Lex -> Parse -> Multi-module Load (using ARC include_dirs!) -> Monomorphize -> Type Check
    let project = SemanticAnalyzer::analyze_file_with_includes(&cfg.source, &cfg.include_dirs)?;
    let module_count = project.modules.len();

    let out_dir = cfg
        .output
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let work_dir = out_dir.join(".aero_intermediate");
    let stem = cfg
        .output
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("module");
    let ft_tag = match cfg.file_type {
        ArcFileType::Exe => "exe",
        ArcFileType::Dll => "dll",
        ArcFileType::Sys => "sys",
        ArcFileType::Obj => "obj",
        ArcFileType::Iso => "iso",
    };
    let ll_path = work_dir.join(format!("{}_{}.ll", stem, ft_tag));
    let obj_path = if cfg.file_type == ArcFileType::Obj {
        cfg.output.clone()
    } else if cfg.file_type == ArcFileType::Iso {
        work_dir.join(format!("{}_{}.o", stem, ft_tag))
    } else {
        work_dir.join(format!("{}_{}.obj", stem, ft_tag))
    };
    let cache_path = work_dir.join(format!("{}_{}.cache", stem, ft_tag));

    // Incremental build fingerprint across all connected module sources + build settings + assets
    let mut hash: u64 = 0xCBF29CE484222325;
    hash = fnv1a_hash(
        format!(
            "v0.5.0|{:?}|{:?}|{:?}|{}|{}|{}|{}|{:?}",
            cfg.file_type,
            cfg.mode,
            cfg.optimization,
            cfg.target,
            cfg.debug_info,
            cfg.enable_lto,
            cfg.volume_label,
            cfg.link_libs
        )
        .as_bytes(),
        hash,
    );
    if let Some(ref ico) = cfg.icon {
        hash = fnv1a_hash(ico.to_string_lossy().as_bytes(), hash);
        if let Ok(ib) = fs::read(ico) {
            hash = fnv1a_hash(&ib, hash);
        }
    }
    if cfg.mode == ArcMode::KernelGui {
        let wp_cand = cfg.base_dir.join("assets").join("wallpapers.bin");
        if let Ok(meta) = fs::metadata(&wp_cand) {
            hash = fnv1a_hash(&meta.len().to_le_bytes(), hash);
        }
    }
    for m in &project.modules {
        let pstr = m.path.to_string_lossy();
        hash = fnv1a_hash(pstr.as_bytes(), hash);
        hash = fnv1a_hash(&[0xFF], hash);
        if let Ok(bytes) = fs::read(&m.path) {
            hash = fnv1a_hash(&(bytes.len() as u64).to_le_bytes(), hash);
            hash = fnv1a_hash(&bytes, hash);
        }
    }
    let fingerprint = format!("{:016x}", hash);

    if !force_rebuild && cfg.output.exists() && cache_path.exists() {
        if let Ok(prev) = fs::read_to_string(&cache_path) {
            if prev.trim() == fingerprint {
                let verified = match cfg.file_type {
                    ArcFileType::Iso => aero_linker::os_iso::verify_iso_binary(&cfg.output),
                    ArcFileType::Obj => aero_linker::verify_obj_binary(&cfg.output),
                    _ => aero_linker::verify_pe_binary(&cfg.output),
                };
                if let Ok(pe) = verified {
                    return Ok(BuildReport {
                        output_path: cfg.output.clone(),
                        ll_path,
                        obj_path,
                        pe,
                        opt_stats: OptStats::default(),
                        compile_time: start.elapsed(),
                        module_count,
                        function_count: project.functions.len(),
                        from_cache: true,
                    });
                }
            }
        }
    }

    // 2. Lower AST -> Typed SSA AERO IR
    let mut ir_module = IrLowerer::lower(project).map_err(single_err)?;
    let function_count = ir_module.functions.len();

    // 3. AERO IR Optimization Passes (Constant Folding, Algebraic/Strength Reduction, Branch Simplification, DCE)
    let ir_opt = match cfg.optimization {
        ArcOptimization::Debug => OptLevel::Debug,
        ArcOptimization::Release => OptLevel::Release,
        ArcOptimization::Size => OptLevel::Size,
    };
    let opt_stats = optimize_module(&mut ir_module, ir_opt);

    // 4. Emit Verified LLVM IR (.ll)
    let out_kind = match (cfg.file_type, cfg.mode) {
        (ArcFileType::Dll, _) => OutputKind::Dll,
        (ArcFileType::Sys, _) => OutputKind::SysDriver,
        (ArcFileType::Iso, _) => OutputKind::KernelIso,
        (ArcFileType::Obj, _) => OutputKind::ObjectOnly,
        (ArcFileType::Exe, ArcMode::Gui) => OutputKind::GuiExe,
        (ArcFileType::Exe, _) => OutputKind::ConsoleExe,
    };
    let cg_opt = match cfg.optimization {
        ArcOptimization::Debug => CodegenOpt::Debug,
        ArcOptimization::Release => CodegenOpt::Release,
        ArcOptimization::Size => CodegenOpt::Size,
    };

    let cg_opts = CodegenOptions {
        target_triple: cfg.target.clone(),
        output_kind: out_kind,
        opt: cg_opt,
        emit_debug_info: cfg.debug_info,
        enable_lto: cfg.enable_lto
            && cfg.optimization == ArcOptimization::Release
            && cfg.file_type != ArcFileType::Iso
            && cfg.file_type != ArcFileType::Obj,
    };

    let llvm_ir = LlvmEmitter::emit(&ir_module, &cg_opts);

    // 5. Compile LLVM IR -> Genuine Native x86_64 COFF/ELF Object File via LLVM Backend
    if let Some(p) = obj_path.parent() {
        let _ = fs::create_dir_all(p);
    }
    compile_llvm_ir_to_object(&llvm_ir, &ll_path, &obj_path, &cg_opts).map_err(single_err)?;

    // 6 & 7. Target-Specific Native Linker / Packager (.exe / .dll / .sys / .obj / .iso)
    let pe = match out_kind {
        OutputKind::ObjectOnly => aero_linker::verify_obj_binary(&obj_path).map_err(single_err)?,
        OutputKind::KernelIso => {
            let vbe_gui = cfg.mode == ArcMode::KernelGui;
            let wp_candidate = cfg.base_dir.join("assets").join("wallpapers.bin");
            let wp_opt = if wp_candidate.exists() { Some(wp_candidate.as_path()) } else { None };
            aero_linker::os_iso::build_bootable_iso(&obj_path, &cfg.output, &cfg.volume_label, vbe_gui, wp_opt)
                .map_err(single_err)?
        }
        OutputKind::ConsoleExe | OutputKind::GuiExe | OutputKind::Dll | OutputKind::SysDriver => {
            let runtime_lib = if out_kind == OutputKind::SysDriver {
                None
            } else {
                locate_runtime_lib()
            };
            let link_kind = match out_kind {
                OutputKind::ConsoleExe => LinkOutputKind::ConsoleExe,
                OutputKind::GuiExe => LinkOutputKind::GuiExe,
                OutputKind::Dll => LinkOutputKind::Dll,
                OutputKind::SysDriver => LinkOutputKind::SysDriver,
                _ => unreachable!(),
            };
            link_pe_binary(&LinkOptions {
                objects: vec![obj_path.clone()],
                output_path: cfg.output.clone(),
                kind: link_kind,
                runtime_lib,
                icon_path: cfg.icon.clone(),
                extra_libs: cfg.link_libs.clone(),
                release_optimize: cfg.optimization != ArcOptimization::Debug,
                debug_info: cfg.debug_info,
                enable_lto: cg_opts.enable_lto,
            })
            .map_err(single_err)?
        }
    };

    let _ = fs::write(&cache_path, fingerprint);

    Ok(BuildReport {
        output_path: cfg.output.clone(),
        ll_path,
        obj_path,
        pe,
        opt_stats,
        compile_time: start.elapsed(),
        module_count,
        function_count,
        from_cache: false,
    })
}

pub fn locate_runtime_lib() -> Option<PathBuf> {
    if let Ok(env_p) = std::env::var("AERO_RUNTIME_LIB") {
        let p = PathBuf::from(env_p);
        if p.exists() {
            return Some(p);
        }
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            let direct = dir.join("aero_runtime.lib");
            if direct.exists() {
                return Some(direct);
            }
            // When running via cargo test/deps
            if let Some(parent) = dir.parent() {
                let up = parent.join("aero_runtime.lib");
                if up.exists() {
                    return Some(up);
                }
            }
        }
    }
    // Check workspace target dirs relative to cwd
    for candidate in [
        "target/release/aero_runtime.lib",
        "target/debug/aero_runtime.lib",
        "../target/release/aero_runtime.lib",
        "../target/debug/aero_runtime.lib",
    ] {
        let p = PathBuf::from(candidate);
        if p.exists() {
            return Some(p);
        }
    }
    None
}

fn single_err(e: AeroError) -> DiagnosticBag {
    let mut bag = DiagnosticBag::new();
    bag.push(e);
    bag
}
