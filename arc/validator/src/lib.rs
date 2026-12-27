use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

use aero_diagnostics::{AeroError, DiagnosticBag, ErrorCategory, Span};
use arc_parser::{ArcDocument, ArcValue};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArcFileType {
    Exe,
    Dll,
    Sys,
    Obj,
    Iso,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArcMode {
    Console,
    Gui,
    Library,
    Driver,
    Kernel,
    KernelGui,
    Object,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArcOptimization {
    Debug,
    Release,
    Size,
}

#[derive(Debug, Clone)]
pub struct ValidatedArcConfig {
    pub arc_file: PathBuf,
    pub base_dir: PathBuf,
    pub source: PathBuf,
    pub output: PathBuf,
    pub icon: Option<PathBuf>,
    pub file_type: ArcFileType,
    pub mode: ArcMode,
    pub optimization: ArcOptimization,
    pub target: String,
    pub include_dirs: Vec<PathBuf>,
    pub link_libs: Vec<String>,
    pub debug_info: bool,
    pub static_runtime: bool,
    pub enable_lto: bool,
    pub volume_label: String,
}

pub fn validate_arc(doc: &ArcDocument, arc_file: &Path) -> Result<ValidatedArcConfig, DiagnosticBag> {
    let mut bag = DiagnosticBag::new();
    let base_dir = arc_file
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."))
        .to_path_buf();

    let mut seen = HashSet::new();
    let mut source: Option<(String, Span)> = None;
    let mut output: Option<(String, Span)> = None;
    let mut icon: Option<(String, Span)> = None;
    let mut file_type: Option<(String, Span)> = None;
    let mut mode: Option<(String, Span)> = None;
    let mut optimization: Option<(String, Span)> = None;
    let mut target: Option<(String, Span)> = None;
    let mut include_dirs: Vec<(String, Span)> = Vec::new();
    let mut link_libs: Vec<String> = Vec::new();
    let mut debug_info: Option<bool> = None;
    let mut static_runtime = true;
    let mut enable_lto = false;
    let mut volume_label = "AERO_OS".to_string();

    for entry in &doc.entries {
        if !seen.insert(entry.key.clone()) {
            bag.push(AeroError::new(
                "E808",
                ErrorCategory::Build,
                entry.key_span.clone(),
                format!("Duplicate ARC key '{}'.", entry.key),
                "Define each ARC setting only once.",
            ));
            continue;
        }

        match entry.key.as_str() {
            "source" => expect_str(&entry.value, &entry.value_span, "source", &mut bag, |s| {
                source = Some((s, entry.value_span.clone()))
            }),
            "output" => expect_str(&entry.value, &entry.value_span, "output", &mut bag, |s| {
                output = Some((s, entry.value_span.clone()))
            }),
            "icon" => expect_str(&entry.value, &entry.value_span, "icon", &mut bag, |s| {
                icon = Some((s, entry.value_span.clone()))
            }),
            "file_type" => expect_str(&entry.value, &entry.value_span, "file_type", &mut bag, |s| {
                file_type = Some((s, entry.value_span.clone()))
            }),
            "mode" => expect_str(&entry.value, &entry.value_span, "mode", &mut bag, |s| {
                mode = Some((s, entry.value_span.clone()))
            }),
            "optimization" => expect_str(&entry.value, &entry.value_span, "optimization", &mut bag, |s| {
                optimization = Some((s, entry.value_span.clone()))
            }),
            "target" => expect_str(&entry.value, &entry.value_span, "target", &mut bag, |s| {
                target = Some((s, entry.value_span.clone()))
            }),
            "include" => match &entry.value {
                ArcValue::Str(s) => include_dirs.push((s.clone(), entry.value_span.clone())),
                ArcValue::List(vs) => {
                    for s in vs {
                        include_dirs.push((s.clone(), entry.value_span.clone()));
                    }
                }
                _ => bag.push(AeroError::new(
                    "E809",
                    ErrorCategory::Build,
                    entry.value_span.clone(),
                    "'include' must be a directory string or list of directory strings.",
                    "Example: include = [\"modules\"]",
                )),
            },
            "link" => match &entry.value {
                ArcValue::Str(s) => {
                    if !is_safe_link_lib(s) {
                        bag.push(AeroError::new(
                            "E821",
                            ErrorCategory::Build,
                            entry.value_span.clone(),
                            format!("Unsafe or invalid linker library entry '{}'. Linker flags and response files are forbidden.", s),
                            "Specify only a plain library filename such as \"user32.lib\".",
                        ));
                    } else {
                        link_libs.push(s.clone());
                    }
                }
                ArcValue::List(vs) => {
                    for s in vs {
                        if !is_safe_link_lib(s) {
                            bag.push(AeroError::new(
                                "E821",
                                ErrorCategory::Build,
                                entry.value_span.clone(),
                                format!("Unsafe or invalid linker library entry '{}'. Linker flags and response files are forbidden.", s),
                                "Specify only plain library filenames such as [\"user32.lib\"].",
                            ));
                        } else {
                            link_libs.push(s.clone());
                        }
                    }
                }
                _ => bag.push(AeroError::new(
                    "E809",
                    ErrorCategory::Build,
                    entry.value_span.clone(),
                    "'link' must be a library name or list of library names.",
                    "Example: link = [\"user32.lib\"]",
                )),
            },
            "debug_info" => match &entry.value {
                ArcValue::Bool(b) => debug_info = Some(*b),
                _ => bag.push(AeroError::new(
                    "E809",
                    ErrorCategory::Build,
                    entry.value_span.clone(),
                    "'debug_info' must be true or false.",
                    "Example: debug_info = true",
                )),
            },
            "static_runtime" => match &entry.value {
                ArcValue::Bool(b) => static_runtime = *b,
                _ => bag.push(AeroError::new(
                    "E809",
                    ErrorCategory::Build,
                    entry.value_span.clone(),
                    "'static_runtime' must be true or false.",
                    "Example: static_runtime = true",
                )),
            },
            "lto" => match &entry.value {
                ArcValue::Bool(b) => enable_lto = *b,
                _ => bag.push(AeroError::new(
                    "E809",
                    ErrorCategory::Build,
                    entry.value_span.clone(),
                    "'lto' must be true or false.",
                    "Example: lto = true",
                )),
            },
            "volume_label" => expect_str(&entry.value, &entry.value_span, "volume_label", &mut bag, |s| {
                volume_label = s;
            }),
            unknown => {
                bag.push(AeroError::new(
                    "E810",
                    ErrorCategory::Build,
                    entry.key_span.clone(),
                    format!("Unknown ARC setting '{}'.", unknown),
                    "Valid ARC keys: source, icon, output, file_type, mode, optimization, target, include, link, debug_info, static_runtime, lto, volume_label.",
                ));
            }
        }
    }

    let file_span = Span::synthetic(doc.file.clone());

    // Required fields check
    if source.is_none() {
        bag.push(AeroError::new(
            "E811",
            ErrorCategory::Build,
            file_span.clone(),
            "Missing required ARC setting 'source'.",
            "Add: source = \"src/main.ar\"",
        ));
    }
    if output.is_none() {
        bag.push(AeroError::new(
            "E811",
            ErrorCategory::Build,
            file_span.clone(),
            "Missing required ARC setting 'output'.",
            "Add: output = \"build/App.exe\"",
        ));
    }
    if file_type.is_none() {
        bag.push(AeroError::new(
            "E811",
            ErrorCategory::Build,
            file_span.clone(),
            "Missing required ARC setting 'file_type'.",
            "Add: file_type = \"exe\" or file_type = \"dll\"",
        ));
    }

    // Validate file_type
    let parsed_ft = match &file_type {
        Some((s, sp)) => match s.as_str() {
            "exe" => Some(ArcFileType::Exe),
            "dll" => Some(ArcFileType::Dll),
            "sys" => Some(ArcFileType::Sys),
            "obj" => Some(ArcFileType::Obj),
            "iso" => Some(ArcFileType::Iso),
            other => {
                bag.push(AeroError::new(
                    "E812",
                    ErrorCategory::Build,
                    sp.clone(),
                    format!("Invalid file_type '{}'.", other),
                    "Valid values are \"exe\", \"dll\", \"sys\", \"obj\", and \"iso\".",
                ));
                None
            }
        },
        None => None,
    };

    // Validate mode
    let parsed_mode = match (&mode, parsed_ft) {
        (Some((s, sp)), ft) => match s.as_str() {
            "console" => {
                if ft == Some(ArcFileType::Dll) || ft == Some(ArcFileType::Sys) || ft == Some(ArcFileType::Iso) {
                    bag.push(AeroError::new(
                        "E813",
                        ErrorCategory::Build,
                        sp.clone(),
                        format!("mode \"console\" is incompatible with file_type {:?}.", ft.unwrap()),
                        "Use mode = \"library\" (dll), \"driver\" (sys), or \"kernel\"/\"os\" (iso).",
                    ));
                }
                ArcMode::Console
            }
            "gui" => {
                if ft != Some(ArcFileType::Exe) && ft.is_some() {
                    bag.push(AeroError::new(
                        "E813",
                        ErrorCategory::Build,
                        sp.clone(),
                        format!("mode \"gui\" is only valid for file_type \"exe\"."),
                        "Use file_type = \"exe\" for GUI applications.",
                    ));
                }
                ArcMode::Gui
            }
            "library" => {
                if ft == Some(ArcFileType::Exe) || ft == Some(ArcFileType::Sys) || ft == Some(ArcFileType::Iso) {
                    bag.push(AeroError::new(
                        "E813",
                        ErrorCategory::Build,
                        sp.clone(),
                        format!("mode \"library\" is incompatible with file_type {:?}.", ft.unwrap()),
                        "Use mode = \"console\" or \"gui\" (exe), \"driver\" (sys), or \"kernel\"/\"os\" (iso).",
                    ));
                }
                ArcMode::Library
            }
            "driver" => {
                if ft.is_some() && ft != Some(ArcFileType::Sys) {
                    bag.push(AeroError::new(
                        "E813",
                        ErrorCategory::Build,
                        sp.clone(),
                        "mode \"driver\" is only valid for file_type \"sys\".".to_string(),
                        "Set file_type = \"sys\" for kernel drivers.",
                    ));
                }
                ArcMode::Driver
            }
            "kernel" | "os" | "freestanding" => {
                if ft.is_some() && ft != Some(ArcFileType::Iso) && ft != Some(ArcFileType::Obj) {
                    bag.push(AeroError::new(
                        "E813",
                        ErrorCategory::Build,
                        sp.clone(),
                        "mode \"kernel\"/\"os\" is only valid for file_type \"iso\" or \"obj\".",
                        "Set file_type = \"iso\" (or \"obj\") for freestanding kernels.",
                    ));
                }
                ArcMode::Kernel
            }
            "kernel_gui" | "os_gui" => {
                if ft.is_some() && ft != Some(ArcFileType::Iso) {
                    bag.push(AeroError::new(
                        "E813",
                        ErrorCategory::Build,
                        sp.clone(),
                        "mode \"kernel_gui\"/\"os_gui\" is only valid for file_type \"iso\".",
                        "Set file_type = \"iso\" for bootable GUI OS images.",
                    ));
                }
                ArcMode::KernelGui
            }
            "object" => ArcMode::Object,
            other => {
                bag.push(AeroError::new(
                    "E813",
                    ErrorCategory::Build,
                    sp.clone(),
                    format!("Invalid mode '{}'.", other),
                    "Valid values are \"console\", \"gui\", \"library\", \"driver\", \"kernel\"/\"os\", \"kernel_gui\"/\"os_gui\", and \"object\".",
                ));
                ArcMode::Console
            }
        },
        (None, Some(ArcFileType::Dll)) => ArcMode::Library,
        (None, Some(ArcFileType::Sys)) => ArcMode::Driver,
        (None, Some(ArcFileType::Iso)) => ArcMode::Kernel,
        (None, Some(ArcFileType::Obj)) => ArcMode::Object,
        (None, _) => ArcMode::Console,
    };

    // Validate optimization
    let parsed_opt = match &optimization {
        Some((s, sp)) => match s.as_str() {
            "debug" => ArcOptimization::Debug,
            "release" => ArcOptimization::Release,
            "size" => ArcOptimization::Size,
            other => {
                bag.push(AeroError::new(
                    "E814",
                    ErrorCategory::Build,
                    sp.clone(),
                    format!("Invalid optimization level '{}'.", other),
                    "Valid values are \"debug\", \"release\", and \"size\".",
                ));
                ArcOptimization::Release
            }
        },
        None => ArcOptimization::Release,
    };

    // Validate target (Windows x64 MSVC OR bare-metal x86_64 ELF for OS/ISO!)
    let default_target = if parsed_ft == Some(ArcFileType::Iso) {
        "x86_64-unknown-none-elf"
    } else {
        "x86_64-pc-windows-msvc"
    };
    let parsed_target = match &target {
        Some((s, sp)) => {
            if s != "x86_64-pc-windows-msvc" && s != "x86_64-unknown-none-elf" {
                bag.push(AeroError::new(
                    "E815",
                    ErrorCategory::Build,
                    sp.clone(),
                    format!("Target '{}' is not currently supported.", s),
                    "Use \"x86_64-pc-windows-msvc\" (Windows EXE/DLL/SYS/OBJ) or \"x86_64-unknown-none-elf\" (Bootable OS ISO).",
                ));
            } else if parsed_ft == Some(ArcFileType::Iso) && s != "x86_64-unknown-none-elf" {
                bag.push(AeroError::new(
                    "E815",
                    ErrorCategory::Build,
                    sp.clone(),
                    "file_type \"iso\" requires target \"x86_64-unknown-none-elf\".",
                    "Set target = \"x86_64-unknown-none-elf\" for ISO targets.",
                ));
            } else if matches!(parsed_ft, Some(ArcFileType::Exe | ArcFileType::Dll | ArcFileType::Sys))
                && s != "x86_64-pc-windows-msvc"
            {
                bag.push(AeroError::new(
                    "E815",
                    ErrorCategory::Build,
                    sp.clone(),
                    format!("file_type {:?} requires target \"x86_64-pc-windows-msvc\".", parsed_ft.unwrap()),
                    "Set target = \"x86_64-pc-windows-msvc\" for Windows PE targets.",
                ));
            }
            s.clone()
        }
        None => default_target.to_string(),
    };

    // Validate source exists & stays within project tree
    let resolved_source = if let Some((s, sp)) = &source {
        match resolve_confined_rel(&base_dir, s) {
            Some(p) => {
                if !p.is_file() {
                    bag.push(AeroError::new(
                        "E816",
                        ErrorCategory::Build,
                        sp.clone(),
                        format!("Source file '{}' does not exist or is not a file.", p.display()),
                        "Check the 'source' path relative to the .arc file.",
                    ));
                }
                p
            }
            None => {
                bag.push(AeroError::new(
                    "E822",
                    ErrorCategory::Build,
                    sp.clone(),
                    format!("Source path '{}' escapes the project directory or uses an absolute/UNC path.", s),
                    "Use a relative path inside the project directory.",
                ));
                PathBuf::new()
            }
        }
    } else {
        PathBuf::new()
    };

    // Validate output extension matches file_type & stays within project tree
    let resolved_output = if let Some((s, sp)) = &output {
        match resolve_confined_rel(&base_dir, s) {
            Some(p) => {
                if let Some(ft) = parsed_ft {
                    let ext = p.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
                    let expected_ext = match ft {
                        ArcFileType::Exe => "exe",
                        ArcFileType::Dll => "dll",
                        ArcFileType::Sys => "sys",
                        ArcFileType::Obj => "obj",
                        ArcFileType::Iso => "iso",
                    };
                    if ext != expected_ext {
                        bag.push(AeroError::new(
                            "E817",
                            ErrorCategory::Build,
                            sp.clone(),
                            format!(
                                "Output file extension '.{}' does not match file_type '{}'.",
                                ext, expected_ext
                            ),
                            format!("Change output filename to end with '.{}'.", expected_ext),
                        ));
                    }
                }
                p
            }
            None => {
                bag.push(AeroError::new(
                    "E822",
                    ErrorCategory::Build,
                    sp.clone(),
                    format!("Output path '{}' escapes the project directory or uses an absolute/UNC path.", s),
                    "Use a relative output path inside the project directory (e.g. \"build/App.exe\").",
                ));
                PathBuf::new()
            }
        }
    } else {
        PathBuf::new()
    };

    // Validate icon exists & is genuinely a Windows ICO file (magic header 00 00 01 00)
    let resolved_icon = if let Some((s, sp)) = &icon {
        match resolve_confined_rel(&base_dir, s) {
            None => {
                bag.push(AeroError::new(
                    "E822",
                    ErrorCategory::Build,
                    sp.clone(),
                    format!("Icon path '{}' escapes the project directory or uses an absolute/UNC path.", s),
                    "Use a relative path inside the project directory.",
                ));
                None
            }
            Some(p) if !p.is_file() => {
                bag.push(AeroError::new(
                    "E818",
                    ErrorCategory::Build,
                    sp.clone(),
                    format!("Icon file '{}' does not exist.", p.display()),
                    "Provide a valid path to an existing .ico file.",
                ));
                None
            }
            Some(p) => {
                let ext = p.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
                let valid_magic = fs::read(&p)
                    .map(|b| b.len() >= 6 && b[0] == 0 && b[1] == 0 && b[2] == 1 && b[3] == 0)
                    .unwrap_or(false);
                if ext != "ico" || !valid_magic {
                    bag.push(AeroError::new(
                        "E819",
                        ErrorCategory::Build,
                        sp.clone(),
                        format!("File '{}' is not a valid Windows .ico icon.", p.display()),
                        "Convert your icon to genuine Windows ICO format (header 00 00 01 00).",
                    ));
                    None
                } else {
                    Some(p)
                }
            }
        }
    } else {
        None
    };

    // Validate include directories
    let mut resolved_includes = Vec::new();
    for (dir_s, sp) in &include_dirs {
        match resolve_confined_rel(&base_dir, dir_s) {
            Some(p) => {
                if !p.is_dir() {
                    bag.push(AeroError::new(
                        "E820",
                        ErrorCategory::Build,
                        sp.clone(),
                        format!("Include directory '{}' does not exist.", p.display()),
                        "Create the directory or fix the 'include' path in your .arc file.",
                    ));
                } else {
                    resolved_includes.push(p);
                }
            }
            None => {
                bag.push(AeroError::new(
                    "E822",
                    ErrorCategory::Build,
                    sp.clone(),
                    format!("Include path '{}' escapes the project directory or uses an absolute/UNC path.", dir_s),
                    "Use a relative directory inside the project directory.",
                ));
            }
        }
    }

    if bag.has_errors() {
        return Err(bag);
    }

    let final_debug = debug_info.unwrap_or(parsed_opt == ArcOptimization::Debug);

    Ok(ValidatedArcConfig {
        arc_file: arc_file.to_path_buf(),
        base_dir,
        source: resolved_source,
        output: resolved_output,
        icon: resolved_icon,
        file_type: parsed_ft.unwrap(),
        mode: parsed_mode,
        optimization: parsed_opt,
        target: parsed_target,
        include_dirs: resolved_includes,
        link_libs,
        debug_info: final_debug,
        static_runtime,
        enable_lto,
        volume_label,
    })
}

fn is_safe_link_lib(s: &str) -> bool {
    if s.is_empty() || s.len() > 128 {
        return false;
    }
    if s.starts_with('/') || s.starts_with('-') || s.starts_with('@') {
        return false;
    }
    if s.contains("..") || s.contains('\\') || s.contains('/') || s.contains(':') {
        return false;
    }
    s.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
}

fn resolve_confined_rel(base: &Path, raw: &str) -> Option<PathBuf> {
    use std::path::Component;
    if raw.is_empty() || raw.starts_with("\\\\") || raw.contains('\0') {
        return None;
    }
    let p = Path::new(raw);
    if p.is_absolute() {
        return None;
    }
    let mut depth: i32 = 0;
    let mut normalized = PathBuf::new();
    for comp in p.components() {
        match comp {
            Component::Prefix(_) | Component::RootDir => return None,
            Component::CurDir => {}
            Component::ParentDir => {
                depth -= 1;
                if depth < 0 {
                    return None;
                }
                normalized.pop();
            }
            Component::Normal(seg) => {
                depth += 1;
                normalized.push(seg);
            }
        }
    }
    if normalized.as_os_str().is_empty() {
        return None;
    }
    Some(base.join(normalized))
}

fn expect_str(
    val: &ArcValue,
    span: &Span,
    key: &str,
    bag: &mut DiagnosticBag,
    mut on_ok: impl FnMut(String),
) {
    match val {
        ArcValue::Str(s) => on_ok(s.clone()),
        _ => bag.push(AeroError::new(
            "E809",
            ErrorCategory::Build,
            span.clone(),
            format!("ARC setting '{}' expects a quoted string value.", key),
            format!("Example: {} = \"value\"", key),
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use arc_lexer::ArcLexer;
    use arc_parser::ArcParser;

    #[test]
    fn validates_missing_required_and_mismatched_extension() {
        let src = r#"
            source = "nonexistent.ar"
            output = "build/test.dll"
            file_type = "exe"
            mode = "library"
        "#;
        let toks = ArcLexer::new("build.arc", src).tokenize().unwrap();
        let doc = ArcParser::new("build.arc", toks).parse().unwrap();
        let err = validate_arc(&doc, Path::new("build.arc")).unwrap_err();
        let codes: Vec<&str> = err.errors.iter().map(|e| e.code.as_str()).collect();
        assert!(codes.contains(&"E813")); // mode mismatch
        assert!(codes.contains(&"E816")); // missing source
        assert!(codes.contains(&"E817")); // extension mismatch
    }

    #[test]
    fn rejects_linker_flag_injection_and_path_traversal() {
        let src = r#"
            source = "../outside.ar"
            output = "C:/Windows/Temp/evil.exe"
            file_type = "exe"
            link = ["/OUT:hijack.exe", "@resp.txt", "user32.lib"]
        "#;
        let toks = ArcLexer::new("build.arc", src).tokenize().unwrap();
        let doc = ArcParser::new("build.arc", toks).parse().unwrap();
        let err = validate_arc(&doc, Path::new("build.arc")).unwrap_err();
        let codes: Vec<&str> = err.errors.iter().map(|e| e.code.as_str()).collect();
        assert!(codes.contains(&"E821"));
        assert!(codes.contains(&"E822"));
    }
}
