use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

use aero_ast::*;
use aero_diagnostics::{AeroError, DiagnosticBag, ErrorCategory, Span};
use aero_lexer::Lexer;
use aero_parser::Parser;
use aero_types::Type;

#[derive(Debug, Clone)]
pub struct StructInfo {
    pub name: String,
    pub fields: Vec<(String, Type)>,
    pub is_export: bool,
    pub is_packed: bool,
}

#[derive(Debug, Clone)]
pub struct EnumInfo {
    pub name: String,
    pub variants: Vec<String>,
    pub is_export: bool,
}

#[derive(Debug, Clone)]
pub struct FunctionSig {
    pub qualified_name: String,
    pub link_name: String,
    pub is_export: bool,
    pub is_extern: bool,
    pub is_kernel: bool,
    pub is_driver: bool,
    pub is_interrupt: bool,
    pub params: Vec<(String, Type)>,
    pub defaults: Vec<Option<Expr>>,
    pub return_type: Type,
}

#[derive(Debug, Clone)]
pub struct LoadedModule {
    pub id: String,
    pub path: PathBuf,
    pub program: Program,
    pub aliases: HashMap<String, String>,
    pub uses: HashSet<String>,
}

#[derive(Debug, Clone)]
pub struct AnalyzedProject {
    pub entry_module_id: String,
    pub modules: Vec<LoadedModule>,
    pub structs: HashMap<String, StructInfo>,
    pub enums: HashMap<String, EnumInfo>,
    pub type_aliases: HashMap<String, Type>,
    pub functions: HashMap<String, FunctionSig>,
    pub has_explicit_main: bool,
    pub uses_ui: bool,
}

pub struct SemanticAnalyzer {
    diagnostics: DiagnosticBag,
    structs: HashMap<String, StructInfo>,
    enums: HashMap<String, EnumInfo>,
    type_aliases: HashMap<String, Type>,
    functions: HashMap<String, FunctionSig>,
    modules: Vec<LoadedModule>,
    loaded_paths: HashMap<PathBuf, String>,
    visiting: Vec<PathBuf>,
    include_dirs: Vec<PathBuf>,
    const_scopes: Vec<HashSet<String>>,
    uses_ui: bool,
}

impl SemanticAnalyzer {
    pub fn new() -> Self {
        Self {
            diagnostics: DiagnosticBag::new(),
            structs: HashMap::new(),
            enums: HashMap::new(),
            type_aliases: HashMap::new(),
            functions: HashMap::new(),
            modules: Vec::new(),
            loaded_paths: HashMap::new(),
            visiting: Vec::new(),
            include_dirs: Vec::new(),
            const_scopes: vec![HashSet::new()],
            uses_ui: false,
        }
    }

    fn is_const_var(&self, name: &str) -> bool {
        self.const_scopes.iter().rev().any(|s| s.contains(name))
    }

    pub fn analyze_file(entry_path: &Path) -> Result<AnalyzedProject, DiagnosticBag> {
        Self::analyze_file_with_includes(entry_path, &[])
    }

    pub fn analyze_file_with_includes(
        entry_path: &Path,
        include_dirs: &[PathBuf],
    ) -> Result<AnalyzedProject, DiagnosticBag> {
        let mut analyzer = Self::new();
        analyzer.include_dirs = include_dirs.to_vec();
        let canonical = fs::canonicalize(entry_path).unwrap_or_else(|_| entry_path.to_path_buf());
        let entry_id = analyzer.load_module_recursive(&canonical, true, None);
        if analyzer.diagnostics.has_errors() {
            return Err(analyzer.diagnostics);
        }

        analyzer.monomorphize_all_modules();
        analyzer.collect_declarations();
        if analyzer.diagnostics.has_errors() {
            return Err(analyzer.diagnostics);
        }

        analyzer.type_check_all_modules();
        if analyzer.diagnostics.has_errors() {
            return Err(analyzer.diagnostics);
        }

        let has_explicit_main = analyzer.functions.contains_key("main");
        Ok(AnalyzedProject {
            entry_module_id: entry_id,
            modules: analyzer.modules,
            structs: analyzer.structs,
            enums: analyzer.enums,
            type_aliases: analyzer.type_aliases,
            functions: analyzer.functions,
            has_explicit_main,
            uses_ui: analyzer.uses_ui,
        })
    }

    pub fn analyze_source(file_name: &str, src: &str) -> Result<AnalyzedProject, DiagnosticBag> {
        let mut analyzer = Self::new();
        let toks = match Lexer::new(file_name, src).tokenize() {
            Ok(t) => t,
            Err(errs) => {
                for e in errs {
                    analyzer.diagnostics.push(e);
                }
                return Err(analyzer.diagnostics);
            }
        };
        let prog = match Parser::new(file_name, toks).parse_program() {
            Ok(p) => p,
            Err(errs) => {
                for e in errs {
                    analyzer.diagnostics.push(e);
                }
                return Err(analyzer.diagnostics);
            }
        };

        let mut uses = HashSet::new();
        for item in &prog.items {
            if let Item::Use(u) = item {
                uses.insert(u.namespace.clone());
                if u.namespace == "ui" {
                    analyzer.uses_ui = true;
                }
            }
        }

        analyzer.modules.push(LoadedModule {
            id: "root".to_string(),
            path: PathBuf::from(file_name),
            program: prog,
            aliases: HashMap::new(),
            uses,
        });

        analyzer.monomorphize_all_modules();
        analyzer.collect_declarations();
        if analyzer.diagnostics.has_errors() {
            return Err(analyzer.diagnostics);
        }
        analyzer.type_check_all_modules();
        if analyzer.diagnostics.has_errors() {
            return Err(analyzer.diagnostics);
        }

        let has_explicit_main = analyzer.functions.contains_key("main");
        Ok(AnalyzedProject {
            entry_module_id: "root".to_string(),
            modules: analyzer.modules,
            structs: analyzer.structs,
            enums: analyzer.enums,
            type_aliases: analyzer.type_aliases,
            functions: analyzer.functions,
            has_explicit_main,
            uses_ui: analyzer.uses_ui,
        })
    }

    /// Zero-cost compile-time monomorphization of generic functions (`fn<T>`) and generic structs (`Box<T>`).
    fn monomorphize_all_modules(&mut self) {
        for m in &mut self.modules {
            let mut fn_templates: HashMap<String, FunctionDecl> = HashMap::new();
            let mut struct_templates: HashMap<String, StructDecl> = HashMap::new();

            for item in &m.program.items {
                match item {
                    Item::Function(f) if !f.type_params.is_empty() => {
                        fn_templates.insert(f.name.clone(), f.clone());
                    }
                    Item::Struct(s) if !s.type_params.is_empty() => {
                        struct_templates.insert(s.name.clone(), s.clone());
                    }
                    _ => {}
                }
            }

            if fn_templates.is_empty() && struct_templates.is_empty() {
                continue;
            }

            let mut instantiated_fns: HashMap<String, FunctionDecl> = HashMap::new();
            let mut instantiated_structs: HashMap<String, StructDecl> = HashMap::new();

            // Rewrite non-template items & collect instantiations
            let mut concrete_items = Vec::new();
            for item in std::mem::take(&mut m.program.items) {
                match item {
                    Item::Function(ref f) if !f.type_params.is_empty() => continue,
                    Item::Struct(ref s) if !s.type_params.is_empty() => continue,
                    mut other => {
                        rewrite_item_generics(
                            &mut other,
                            &fn_templates,
                            &struct_templates,
                            &mut instantiated_fns,
                            &mut instantiated_structs,
                        );
                        concrete_items.push(other);
                    }
                }
            }

            // Prepend monomorphized structs & functions so declarations exist before use
            let mut final_items = Vec::new();
            for (_, s) in instantiated_structs {
                final_items.push(Item::Struct(s));
            }
            for (_, f) in instantiated_fns {
                final_items.push(Item::Function(f));
            }
            final_items.extend(concrete_items);
            m.program.items = final_items;
        }
    }

    fn resolve_module_path(&self, base_dir: &Path, raw: &str) -> Option<PathBuf> {
        use std::path::Component;
        if raw.is_empty() || raw.starts_with("\\\\") || raw.contains('\0') {
            return None;
        }
        let p = Path::new(raw);
        if p.is_absolute() {
            return None;
        }
        let mut depth: i32 = 0;
        for comp in p.components() {
            match comp {
                Component::Prefix(_) | Component::RootDir => return None,
                Component::CurDir => {}
                Component::ParentDir => {
                    depth -= 1;
                    if depth < 0 {
                        return None;
                    }
                }
                Component::Normal(_) => depth += 1,
            }
        }
        if p.extension()
            .and_then(|e| e.to_str())
            .map(|e| e.eq_ignore_ascii_case("ar"))
            != Some(true)
        {
            return None;
        }
        let direct = base_dir.join(p);
        if direct.is_file() {
            return Some(direct);
        }
        for inc in &self.include_dirs {
            let cand = inc.join(p);
            if cand.is_file() {
                return Some(cand);
            }
        }
        Some(direct)
    }

    fn load_module_recursive(
        &mut self,
        path: &Path,
        is_entry: bool,
        import_span: Option<Span>,
    ) -> String {
        let canon = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());

        if self.visiting.contains(&canon) {
            self.diagnostics.push(AeroError::new(
                "E305",
                ErrorCategory::Semantic,
                import_span.unwrap_or_else(|| Span::synthetic(canon.display().to_string())),
                format!("Circular module dependency detected involving '{}'.", canon.display()),
                "Break the circular connect(...) reference by extracting shared definitions into a separate module.",
            ));
            return String::new();
        }

        if let Some(existing_id) = self.loaded_paths.get(&canon) {
            return existing_id.clone();
        }

        let src = match fs::read_to_string(&canon) {
            Ok(s) => s,
            Err(e) => {
                self.diagnostics.push(AeroError::new(
                    "E306",
                    ErrorCategory::Semantic,
                    import_span.unwrap_or_else(|| Span::synthetic(path.display().to_string())),
                    format!("Could not read AERO source file '{}': {}", path.display(), e),
                    "Verify the file path exists (or configure 'include' in your .arc file).",
                ));
                return String::new();
            }
        };

        self.visiting.push(canon.clone());
        let mod_id = if is_entry {
            "root".to_string()
        } else {
            let stem = canon
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("mod")
                .replace(|c: char| !c.is_ascii_alphanumeric(), "_");
            format!("m{}_{}", self.loaded_paths.len(), stem)
        };
        self.loaded_paths.insert(canon.clone(), mod_id.clone());

        let file_label = canon
            .display()
            .to_string()
            .trim_start_matches(r"\\?\")
            .to_string();
        let toks = match Lexer::new(&file_label, &src).tokenize() {
            Ok(t) => t,
            Err(errs) => {
                for err in errs {
                    self.diagnostics.push(err);
                }
                self.visiting.pop();
                return mod_id;
            }
        };

        let program = match Parser::new(&file_label, toks).parse_program() {
            Ok(p) => p,
            Err(errs) => {
                for err in errs {
                    self.diagnostics.push(err);
                }
                self.visiting.pop();
                return mod_id;
            }
        };

        let base_dir = canon.parent().unwrap_or_else(|| Path::new("."));
        let mut aliases = HashMap::new();
        let mut uses = HashSet::new();

        for item in &program.items {
            match item {
                Item::ModuleConnect(mc) => {
                    let Some(target_path) = self.resolve_module_path(base_dir, &mc.path) else {
                        self.diagnostics.push(AeroError::new(
                            "E306",
                            ErrorCategory::Semantic,
                            mc.span.clone(),
                            format!("Invalid or unsafe module path '{}': absolute, UNC, parent-escaping, or non-.ar paths are forbidden.", mc.path),
                            "Use a relative '.ar' path inside the project or configured ARC 'include' directories.",
                        ));
                        continue;
                    };
                    let target_id =
                        self.load_module_recursive(&target_path, false, Some(mc.span.clone()));
                    aliases.insert(mc.alias.clone(), target_id);
                }
                Item::Use(u) => {
                    if !is_known_std_namespace(&u.namespace) {
                        self.diagnostics.push(AeroError::new(
                            "E308",
                            ErrorCategory::Semantic,
                            u.span.clone(),
                            format!("Unknown standard library namespace '{}'.", u.namespace),
                            "Valid namespaces: math, time, random, string, filesystem, system, ui, graphics, keyboard, mouse, network, audio, json, database, process, memory, hardware, thread, collections, debug, ai, crypto, modding, memedit, pe, cpu, vga, serial, ps2.",
                        ));
                    }
                    if u.namespace == "ui" {
                        self.uses_ui = true;
                    }
                    uses.insert(u.namespace.clone());
                }
                _ => {}
            }
        }

        self.visiting.pop();
        self.modules.push(LoadedModule {
            id: mod_id.clone(),
            path: canon,
            program,
            aliases,
            uses,
        });
        mod_id
    }

    fn collect_declarations(&mut self) {
        let modules_snapshot = self.modules.clone();
        // Pre-pass: register type aliases (`type Meter = float64`)
        for m in &modules_snapshot {
            for item in &m.program.items {
                if let Item::TypeAlias(ta) = item {
                    let resolved = self.resolve_type_expr(&ta.target, &m.id, &ta.span);
                    let qname = qualify_name(&m.id, &ta.name);
                    self.type_aliases.insert(qname, resolved);
                }
            }
        }
        for m in &modules_snapshot {
            for item in &m.program.items {
                match item {
                    Item::Struct(s) => {
                        let qname = qualify_name(&m.id, &s.name);
                        let fields = s
                            .fields
                            .iter()
                            .map(|f| (f.name.clone(), self.resolve_type_expr(&f.ty, &m.id, &f.span)))
                            .collect();
                        self.structs.insert(
                            qname.clone(),
                            StructInfo {
                                name: qname,
                                fields,
                                is_export: s.is_export,
                                is_packed: s.is_packed,
                            },
                        );
                    }
                    Item::Enum(e) => {
                        let qname = qualify_name(&m.id, &e.name);
                        self.enums.insert(
                            qname.clone(),
                            EnumInfo {
                                name: qname,
                                variants: e.variants.clone(),
                                is_export: e.is_export,
                            },
                        );
                    }
                    _ => {}
                }
            }
        }

        for m in &modules_snapshot {
            for item in &m.program.items {
                if let Item::Function(f) = item {
                    let qname = qualify_name(&m.id, &f.name);
                    if self.functions.contains_key(&qname) {
                        self.diagnostics.push(AeroError::new(
                            "E304",
                            ErrorCategory::Semantic,
                            f.span.clone(),
                            format!("Duplicate function definition '{}'.", f.name),
                            "Rename one of the functions so each function has a unique name.",
                        ));
                        continue;
                    }
                    let params = f
                        .params
                        .iter()
                        .map(|p| (p.name.clone(), self.resolve_type_expr(&p.ty, &m.id, &p.span)))
                        .collect();
                    let defaults = f.params.iter().map(|p| p.default.clone()).collect();
                    let ret = match &f.return_type {
                        Some(t) => self.resolve_type_expr(t, &m.id, &f.span),
                        None => Type::Void,
                    };
                    let link_name = if f.is_kernel {
                        "aero_kernel_main".to_string()
                    } else if f.is_driver {
                        if f.name == "main" {
                            "DriverEntry".to_string()
                        } else {
                            f.name.clone()
                        }
                    } else if f.is_export || f.is_extern || (m.id == "root" && f.name == "main") {
                        if m.id == "root" && f.name == "main" {
                            "aero_user_main".to_string()
                        } else {
                            f.name.clone()
                        }
                    } else {
                        format!("aero_fn_{}", qname.replace("::", "__"))
                    };
                    self.functions.insert(
                        qname.clone(),
                        FunctionSig {
                            qualified_name: qname,
                            link_name,
                            is_export: f.is_export || f.is_kernel || f.is_driver,
                            is_extern: f.is_extern,
                            is_kernel: f.is_kernel,
                            is_driver: f.is_driver,
                            is_interrupt: f.is_interrupt,
                            params,
                            defaults,
                            return_type: ret,
                        },
                    );
                }
            }
        }
    }

    fn resolve_type_expr(&mut self, te: &TypeExpr, mod_id: &str, span: &Span) -> Type {
        match te {
            TypeExpr::Named(name) => {
                if let Some(prim) = Type::from_name(name) {
                    return prim;
                }
                let q = qualify_name(mod_id, name);
                if let Some(alias_ty) = self.type_aliases.get(&q).or_else(|| self.type_aliases.get(name)) {
                    return alias_ty.clone();
                }
                if self.structs.contains_key(&q) {
                    return Type::Struct(q);
                }
                if self.structs.contains_key(name) {
                    return Type::Struct(name.clone());
                }
                if self.enums.contains_key(&q) {
                    return Type::Enum(q);
                }
                if self.enums.contains_key(name) {
                    return Type::Enum(name.clone());
                }
                for m in &self.modules {
                    if m.id == mod_id {
                        for it in &m.program.items {
                            if let Item::Struct(sd) = it {
                                if &sd.name == name {
                                    return Type::Struct(qualify_name(mod_id, name));
                                }
                            }
                            if let Item::Enum(ed) = it {
                                if &ed.name == name {
                                    return Type::Enum(qualify_name(mod_id, name));
                                }
                            }
                        }
                    }
                }
                self.diagnostics.push(AeroError::new(
                    "E309",
                    ErrorCategory::Type,
                    span.clone(),
                    format!("Unknown type '{}'.", name),
                    "Use a built-in type or a declared struct/enum.",
                ));
                Type::Unknown
            }
            TypeExpr::Array(inner) => Type::Array(Box::new(self.resolve_type_expr(inner, mod_id, span))),
            TypeExpr::Pointer(inner) => Type::Pointer(Box::new(self.resolve_type_expr(inner, mod_id, span))),
            TypeExpr::Reference(inner) => Type::Reference(Box::new(self.resolve_type_expr(inner, mod_id, span))),
            TypeExpr::Optional(inner) => Type::Optional(Box::new(self.resolve_type_expr(inner, mod_id, span))),
            TypeExpr::Function { params, ret } => Type::Function {
                params: params.iter().map(|p| self.resolve_type_expr(p, mod_id, span)).collect(),
                ret: Box::new(self.resolve_type_expr(ret, mod_id, span)),
            },
            TypeExpr::Generic(name, args) => {
                if name == "Vector" && args.len() == 1 {
                    Type::Array(Box::new(self.resolve_type_expr(&args[0], mod_id, span)))
                } else {
                    let mangled = mangle_generic(name, args);
                    let q = qualify_name(mod_id, &mangled);
                    if self.structs.contains_key(&q) {
                        Type::Struct(q)
                    } else {
                        Type::Struct(mangled)
                    }
                }
            }
        }
    }

    fn type_check_all_modules(&mut self) {
        let modules_snapshot = self.modules.clone();
        // Pre-pass: register type aliases (`type Meter = float64`)
        for m in &modules_snapshot {
            for item in &m.program.items {
                if let Item::TypeAlias(ta) = item {
                    let resolved = self.resolve_type_expr(&ta.target, &m.id, &ta.span);
                    let qname = qualify_name(&m.id, &ta.name);
                    self.type_aliases.insert(qname, resolved);
                }
            }
        }
        let has_freestanding_entry = modules_snapshot.iter().any(|m| {
            m.program.items.iter().any(|it| {
                matches!(
                    it,
                    Item::Function(f) if f.is_kernel || f.is_driver || f.is_interrupt
                )
            })
        });
        for m in &modules_snapshot {
            self.const_scopes.clear();
            self.const_scopes.push(HashSet::new());
            let mut top_scopes: Vec<HashMap<String, Type>> = vec![HashMap::new()];
            for (alias, target_id) in &m.aliases {
                top_scopes[0].insert(alias.clone(), Type::Module(target_id.clone()));
            }
            for ns in &m.uses {
                top_scopes[0].insert(ns.clone(), Type::StdNamespace(ns.clone()));
            }
            // Pre-register top-level `const` declarations so functions can reference them anywhere
            for item in &m.program.items {
                if let Item::TopLevelStmt(Stmt::SetDecl { name, is_const: true, ty, value, span }) = item {
                    let vt = self.check_expr(value, &m.id, &top_scopes, has_freestanding_entry);
                    let ft = match ty {
                        Some(t) => self.resolve_type_expr(t, &m.id, span),
                        None => vt,
                    };
                    top_scopes[0].insert(name.clone(), ft);
                    if let Some(cs) = self.const_scopes.first_mut() {
                        cs.insert(name.clone());
                    }
                }
            }

            for item in &m.program.items {
                match item {
                    Item::Function(f) => {
                        if f.is_extern {
                            continue;
                        }
                        let qname = qualify_name(&m.id, &f.name);
                        if let Some(sig) = self.functions.get(&qname).cloned() {
                            let mut scopes = top_scopes.clone();
                            scopes.push(HashMap::new());
                            self.const_scopes.push(HashSet::new());
                            for (pname, pty) in &sig.params {
                                scopes.last_mut().unwrap().insert(pname.clone(), pty.clone());
                            }
                            let mut in_loop = false;
                            let mut in_unsafe = has_freestanding_entry || f.is_kernel || f.is_driver || f.is_interrupt;
                            for stmt in &f.body {
                                self.check_stmt(stmt, &m.id, &mut scopes, &sig.return_type, &mut in_loop, &mut in_unsafe);
                            }
                            self.const_scopes.pop();
                        }
                    }
                    Item::TopLevelStmt(Stmt::SetDecl { is_const: true, .. }) => {}
                    Item::TopLevelStmt(stmt) => {
                        let mut in_loop = false;
                        let mut in_unsafe = has_freestanding_entry;
                        self.check_stmt(stmt, &m.id, &mut top_scopes, &Type::Void, &mut in_loop, &mut in_unsafe);
                    }
                    _ => {}
                }
            }
        }
    }

    fn check_stmt(
        &mut self,
        stmt: &Stmt,
        mod_id: &str,
        scopes: &mut Vec<HashMap<String, Type>>,
        expected_ret: &Type,
        in_loop: &mut bool,
        in_unsafe: &mut bool,
    ) {
        match stmt {
            Stmt::SetDecl { name, is_const, ty, value, span } => {
                let explicit_ty = ty.as_ref().map(|t| self.resolve_type_expr(t, mod_id, span));
                let val_ty = if let (Some(Type::Array(expected_elem)), Expr::ArrayLit { elements, .. }) = (&explicit_ty, value) {
                    for el in elements {
                        let et = self.check_expr(el, mod_id, scopes, *in_unsafe);
                        if et != Type::Unknown && !expected_elem.is_assignable_from(&et) {
                            self.diagnostics.push(AeroError::new(
                                "E301",
                                ErrorCategory::Type,
                                el.span(),
                                format!("Array literal element type mismatch: expected '{}', found '{}'.", expected_elem, et),
                                format!("Ensure all elements are assignable to '{}'.", expected_elem),
                            ));
                        }
                    }
                    Type::Array(expected_elem.clone())
                } else {
                    self.check_expr(value, mod_id, scopes, *in_unsafe)
                };
                let final_ty = if let Some(resolved) = explicit_ty {
                    if !resolved.is_assignable_from(&val_ty) && val_ty != Type::Unknown {
                        self.diagnostics.push(AeroError::new(
                            "E301",
                            ErrorCategory::Type,
                            span.clone(),
                            format!("Type mismatch in '{} {}': expected '{}', found '{}'.", if *is_const { "const" } else { "set" }, name, resolved, val_ty),
                            format!("Change the assigned value to match '{}'.", resolved),
                        ));
                    }
                    resolved
                } else {
                    val_ty
                };
                for scope in scopes.iter_mut().rev() {
                    if let Some(existing) = scope.get_mut(name) {
                        if self.is_const_var(name) {
                            self.diagnostics.push(AeroError::new(
                                "E319",
                                ErrorCategory::Semantic,
                                span.clone(),
                                format!("Cannot reassign immutable 'const' variable '{}'.", name),
                                "Use 'set' instead of 'const' if this variable needs to change.",
                            ));
                            return;
                        }
                        if !existing.is_assignable_from(&final_ty) && final_ty != Type::Unknown {
                            self.diagnostics.push(AeroError::new(
                                "E301",
                                ErrorCategory::Type,
                                span.clone(),
                                format!("Cannot reassign '{}' of type '{}' to '{}'.", name, existing, final_ty),
                                "Use a compatible type.",
                            ));
                        }
                        return;
                    }
                }
                scopes.last_mut().unwrap().insert(name.clone(), final_ty);
                if *is_const {
                    if let Some(cs) = self.const_scopes.last_mut() {
                        cs.insert(name.clone());
                    }
                }
            }
            Stmt::Assign { target, op: _, value, span } => {
                let mut root = target;
                while let Expr::FieldAccess { object, .. } | Expr::Index { object, .. } = root {
                    root = object;
                }
                if let Expr::Ident(tname, _) = root {
                    if self.is_const_var(tname) {
                        self.diagnostics.push(AeroError::new(
                            "E319",
                            ErrorCategory::Semantic,
                            span.clone(),
                            format!("Cannot reassign immutable 'const' variable '{}'.", tname),
                            "Use 'set' instead of 'const' if this variable needs to change.",
                        ));
                    }
                }
                if !matches!(
                    target,
                    Expr::Ident(_, _)
                        | Expr::FieldAccess { .. }
                        | Expr::Index { .. }
                        | Expr::Unary { op: UnaryOp::Deref, .. }
                ) {
                    self.diagnostics.push(AeroError::new(
                        "E319",
                        ErrorCategory::Semantic,
                        span.clone(),
                        "Invalid assignment target (must be a variable, field, index, or dereference).".to_string(),
                        "Assign to a mutable variable, struct field, or array element.",
                    ));
                }
                let target_ty = self.check_expr(target, mod_id, scopes, *in_unsafe);
                let val_ty = self.check_expr(value, mod_id, scopes, *in_unsafe);
                if target_ty != Type::Unknown && val_ty != Type::Unknown && !target_ty.is_assignable_from(&val_ty) {
                    self.diagnostics.push(AeroError::new(
                        "E301",
                        ErrorCategory::Type,
                        span.clone(),
                        format!("Type mismatch in assignment: target '{}', value '{}'.", target_ty, val_ty),
                        "Ensure both sides have compatible types.",
                    ));
                }
            }
            Stmt::If { cond, then_body, else_ifs, else_body, span } => {
                let cty = self.check_expr(cond, mod_id, scopes, *in_unsafe);
                if cty != Type::Bool && cty != Type::Unknown && !cty.is_integer() {
                    self.diagnostics.push(AeroError::new(
                        "E310",
                        ErrorCategory::Type,
                        span.clone(),
                        format!("Condition in 'if' must be 'bool', found '{}'.", cty),
                        "Use a comparison or boolean expression.",
                    ));
                }
                scopes.push(HashMap::new());
                self.const_scopes.push(HashSet::new());
                for s in then_body {
                    self.check_stmt(s, mod_id, scopes, expected_ret, in_loop, in_unsafe);
                }
                self.const_scopes.pop();
                scopes.pop();
                for (ec, eb) in else_ifs {
                    let ecty = self.check_expr(ec, mod_id, scopes, *in_unsafe);
                    if ecty != Type::Bool && ecty != Type::Unknown && !ecty.is_integer() {
                        self.diagnostics.push(AeroError::new(
                            "E310",
                            ErrorCategory::Type,
                            ec.span(),
                            format!("Condition in 'elif' must be 'bool', found '{}'.", ecty),
                            "Use a comparison or boolean expression.",
                        ));
                    }
                    scopes.push(HashMap::new());
                    self.const_scopes.push(HashSet::new());
                    for s in eb {
                        self.check_stmt(s, mod_id, scopes, expected_ret, in_loop, in_unsafe);
                    }
                    self.const_scopes.pop();
                    scopes.pop();
                }
                if let Some(eb) = else_body {
                    scopes.push(HashMap::new());
                    self.const_scopes.push(HashSet::new());
                    for s in eb {
                        self.check_stmt(s, mod_id, scopes, expected_ret, in_loop, in_unsafe);
                    }
                    self.const_scopes.pop();
                    scopes.pop();
                }
            }
            Stmt::Loop { count, var_name, body, span } => {
                let cty = self.check_expr(count, mod_id, scopes, *in_unsafe);
                if !cty.is_integer() && cty != Type::Unknown {
                    self.diagnostics.push(AeroError::new(
                        "E311",
                        ErrorCategory::Type,
                        span.clone(),
                        format!("'loop (...)' count must be an integer, found '{}'.", cty),
                        "Pass an integer iteration count.",
                    ));
                }
                scopes.push(HashMap::new());
                if let Some(v) = var_name {
                    scopes.last_mut().unwrap().insert(v.clone(), Type::Int64);
                }
                let prev = *in_loop;
                *in_loop = true;
                for s in body {
                    self.check_stmt(s, mod_id, scopes, expected_ret, in_loop, in_unsafe);
                }
                *in_loop = prev;
                scopes.pop();
            }
            Stmt::While { cond, body, span } => {
                let cty = self.check_expr(cond, mod_id, scopes, *in_unsafe);
                if cty != Type::Bool && cty != Type::Unknown && !cty.is_integer() {
                    self.diagnostics.push(AeroError::new(
                        "E310",
                        ErrorCategory::Type,
                        span.clone(),
                        format!("Condition in 'while' must be 'bool', found '{}'.", cty),
                        "Use a boolean expression.",
                    ));
                }
                scopes.push(HashMap::new());
                let prev = *in_loop;
                *in_loop = true;
                for s in body {
                    self.check_stmt(s, mod_id, scopes, expected_ret, in_loop, in_unsafe);
                }
                *in_loop = prev;
                scopes.pop();
            }
            Stmt::ForRange { var_name, start, end, step, body, .. } => {
                let _ = self.check_expr(start, mod_id, scopes, *in_unsafe);
                let _ = self.check_expr(end, mod_id, scopes, *in_unsafe);
                if let Some(st) = step {
                    let _ = self.check_expr(st, mod_id, scopes, *in_unsafe);
                }
                scopes.push(HashMap::new());
                scopes.last_mut().unwrap().insert(var_name.clone(), Type::Int64);
                let prev = *in_loop;
                *in_loop = true;
                for s in body {
                    self.check_stmt(s, mod_id, scopes, expected_ret, in_loop, in_unsafe);
                }
                *in_loop = prev;
                scopes.pop();
            }
            Stmt::Defer { body, .. } => {
                scopes.push(HashMap::new());
                for s in body {
                    self.check_stmt(s, mod_id, scopes, &Type::Void, in_loop, in_unsafe);
                }
                scopes.pop();
            }
            Stmt::ForEach { var_name, iterable, body, span } => {
                let it_ty = self.check_expr(iterable, mod_id, scopes, *in_unsafe);
                let elem_ty = match it_ty {
                    Type::Array(inner) => *inner,
                    Type::String => Type::Byte,
                    Type::Unknown => Type::Unknown,
                    other => {
                        self.diagnostics.push(AeroError::new(
                            "E311",
                            ErrorCategory::Type,
                            span.clone(),
                            format!("Cannot iterate over type '{}' in 'for ... in'.", other),
                            "Iterate over an array or integer range (e.g. 0..10).",
                        ));
                        Type::Unknown
                    }
                };
                scopes.push(HashMap::new());
                scopes.last_mut().unwrap().insert(var_name.clone(), elem_ty);
                let prev = *in_loop;
                *in_loop = true;
                for s in body {
                    self.check_stmt(s, mod_id, scopes, expected_ret, in_loop, in_unsafe);
                }
                *in_loop = prev;
                scopes.pop();
            }
            Stmt::Match { expr, arms, .. } => {
                let _ = self.check_expr(expr, mod_id, scopes, *in_unsafe);
                for arm in arms {
                    scopes.push(HashMap::new());
                    for s in &arm.body {
                        self.check_stmt(s, mod_id, scopes, expected_ret, in_loop, in_unsafe);
                    }
                    scopes.pop();
                }
            }
            Stmt::Return { value, span } => match (value, expected_ret) {
                (None, Type::Void) => {}
                (None, other) => {
                    self.diagnostics.push(AeroError::new(
                        "E303",
                        ErrorCategory::Type,
                        span.clone(),
                        format!("Function expects return type '{}', but 'return' has no value.", other),
                        format!("Return a value of type '{}'.", other),
                    ));
                }
                (Some(expr), Type::Void) => {
                    let t = self.check_expr(expr, mod_id, scopes, *in_unsafe);
                    if t != Type::Void && t != Type::Unknown {
                        self.diagnostics.push(AeroError::new(
                            "E303",
                            ErrorCategory::Type,
                            span.clone(),
                            format!("Void function cannot return '{}'.", t),
                            "Add a return type '-> type' or remove the return value.",
                        ));
                    }
                }
                (Some(expr), expected) => {
                    let t = self.check_expr(expr, mod_id, scopes, *in_unsafe);
                    if t != Type::Unknown && !expected.is_assignable_from(&t) {
                        self.diagnostics.push(AeroError::new(
                            "E303",
                            ErrorCategory::Type,
                            span.clone(),
                            format!("Return type mismatch: expected '{}', found '{}'.", expected, t),
                            format!("Return a value of type '{}'.", expected),
                        ));
                    }
                }
            },
            Stmt::Break(span) | Stmt::Continue(span) => {
                if !*in_loop {
                    self.diagnostics.push(AeroError::new(
                        "E312",
                        ErrorCategory::Semantic,
                        span.clone(),
                        "'break' or 'continue' used outside of a loop.",
                        "Use only inside loop/while/for.",
                    ));
                }
            }
            Stmt::UnsafeBlock { body, .. } => {
                scopes.push(HashMap::new());
                let prev = *in_unsafe;
                *in_unsafe = true;
                for s in body {
                    self.check_stmt(s, mod_id, scopes, expected_ret, in_loop, in_unsafe);
                }
                *in_unsafe = prev;
                scopes.pop();
            }
            Stmt::InlineAsm { span, .. } => {
                if !*in_unsafe {
                    self.diagnostics.push(AeroError::new(
                        "E307",
                        ErrorCategory::Semantic,
                        span.clone(),
                        "Inline assembly 'asm(...)' requires an 'unsafe { ... }' block.",
                        "Wrap inline assembly in unsafe { ... }.",
                    ));
                }
            }
            Stmt::AddFile { path, span } => {
                let pt = self.check_expr(path, mod_id, scopes, *in_unsafe);
                if pt != Type::String && pt != Type::Unknown {
                    self.diagnostics.push(AeroError::new(
                        "E313",
                        ErrorCategory::Type,
                        span.clone(),
                        format!("'add file to: (...)' expects 'string', found '{}'.", pt),
                        "Pass a string path.",
                    ));
                }
            }
            Stmt::UiWindow { title, body, .. } => {
                self.uses_ui = true;
                let _ = self.check_expr(title, mod_id, scopes, *in_unsafe);
                scopes.push(HashMap::new());
                for s in body {
                    self.check_stmt(s, mod_id, scopes, expected_ret, in_loop, in_unsafe);
                }
                scopes.pop();
            }
            Stmt::UiButton { label, on_click, .. } => {
                self.uses_ui = true;
                let _ = self.check_expr(label, mod_id, scopes, *in_unsafe);
                scopes.push(HashMap::new());
                for s in on_click {
                    self.check_stmt(s, mod_id, scopes, &Type::Void, in_loop, in_unsafe);
                }
                scopes.pop();
            }
            Stmt::ExprStmt(e, _) => {
                self.check_expr(e, mod_id, scopes, *in_unsafe);
            }
        }
    }

    fn check_expr(
        &mut self,
        expr: &Expr,
        mod_id: &str,
        scopes: &[HashMap<String, Type>],
        in_unsafe: bool,
    ) -> Type {
        match expr {
            Expr::IntLit(_, _) => Type::Int64,
            Expr::FloatLit(_, _) => Type::Float64,
            Expr::BoolLit(_, _) => Type::Bool,
            Expr::CharLit(_, _) => Type::Char,
            Expr::StringLit(_, _) => Type::String,
            Expr::NullLit(_) => Type::Null,
            Expr::InterpString { parts, .. } => {
                for p in parts {
                    self.check_expr(p, mod_id, scopes, in_unsafe);
                }
                Type::String
            }
            Expr::NullCoalesce { expr, fallback, .. } => {
                let et = self.check_expr(expr, mod_id, scopes, in_unsafe);
                let ft = self.check_expr(fallback, mod_id, scopes, in_unsafe);
                match et {
                    Type::Optional(inner) => *inner,
                    Type::Null => ft,
                    other => other,
                }
            }
            Expr::Ternary { cond, then_expr, else_expr, .. } => {
                let _ = self.check_expr(cond, mod_id, scopes, in_unsafe);
                let tt = self.check_expr(then_expr, mod_id, scopes, in_unsafe);
                let et = self.check_expr(else_expr, mod_id, scopes, in_unsafe);
                if tt == Type::Unknown {
                    et
                } else if et == Type::Unknown {
                    tt
                } else {
                    Type::common_numeric(&tt, &et).unwrap_or(tt)
                }
            }
            Expr::IsQuery { kind, .. } => {
                match kind {
                    IsQueryKind::Equal(l, r) => {
                        let _ = self.check_expr(l, mod_id, scopes, in_unsafe);
                        let _ = self.check_expr(r, mod_id, scopes, in_unsafe);
                    }
                    IsQueryKind::Truth(e) => {
                        let _ = self.check_expr(e, mod_id, scopes, in_unsafe);
                    }
                    IsQueryKind::Predicate { subject, predicate } => {
                        let st = self.check_expr(subject, mod_id, scopes, in_unsafe);
                        let known_builtin = matches!(
                            predicate.as_str(),
                            "alive" | "running" | "active" | "open" | "dead" | "stopped" | "closed"
                                | "exists" | "file" | "empty" | "blank" | "null" | "valid" | "present"
                                | "even" | "odd" | "positive" | "negative" | "zero"
                                | "true" | "false" | "int" | "float" | "number" | "string" | "bool" | "array" | "struct"
                        );
                        if !known_builtin {
                            if let Type::Struct(ref sname) = st {
                                let m1 = format!("{}__{}", sname, predicate);
                                let m2 = format!("{}__is_{}", sname, predicate);
                                let has_method = self.functions.contains_key(&m1) || self.functions.contains_key(&m2);
                                let has_field = self.structs.get(sname).is_some_and(|info| {
                                    info.fields.iter().any(|(n, _)| n == predicate)
                                });
                                if !has_method && !has_field {
                                    self.diagnostics.push(AeroError::new(
                                        "E320",
                                        ErrorCategory::Semantic,
                                        subject.span(),
                                        format!("Unknown 'is' query predicate '{}' for struct '{}'.", predicate, sname),
                                        format!("Define 'fn {}.is_{}(self) -> bool' or a field '{}' on '{}', or use a built-in predicate (alive, exists, empty, even, odd, positive, negative, zero, null).", sname, predicate, predicate, sname),
                                    ));
                                }
                            } else if st != Type::Unknown {
                                self.diagnostics.push(AeroError::new(
                                    "E320",
                                    ErrorCategory::Semantic,
                                    subject.span(),
                                    format!("Unknown 'is' query predicate '{}' for type '{}'.", predicate, st),
                                    "Built-in predicates: alive, running, dead, exists, empty, blank, null, valid, even, odd, positive, negative, zero, int, float, string, bool, array.",
                                ));
                            }
                        }
                    }
                }
                Type::Bool
            }
            Expr::Ident(name, span) => {
                if name == "show" {
                    self.diagnostics.push(AeroError::new(
                        "E002",
                        ErrorCategory::Semantic,
                        span.clone(),
                        "'show' is not a valid AERO statement or function.",
                        "Use 'print(...)' instead.",
                    ));
                    return Type::Unknown;
                }
                for scope in scopes.iter().rev() {
                    if let Some(t) = scope.get(name) {
                        return t.clone();
                    }
                }
                let q = qualify_name(mod_id, name);
                if let Some(sig) = self.functions.get(&q) {
                    return Type::Function {
                        params: sig.params.iter().map(|(_, t)| t.clone()).collect(),
                        ret: Box::new(sig.return_type.clone()),
                    };
                }
                if is_known_std_namespace(name) {
                    return Type::StdNamespace(name.clone());
                }
                if self.enums.contains_key(&q) {
                    return Type::Enum(q);
                }
                self.diagnostics.push(AeroError::new(
                    "E001",
                    ErrorCategory::Semantic,
                    span.clone(),
                    format!("Undefined variable or symbol '{}'.", name),
                    "Check the variable name or declare it with 'set'.",
                ));
                Type::Unknown
            }
            Expr::Binary { op, left, right, span } => {
                let lt = self.check_expr(left, mod_id, scopes, in_unsafe);
                let rt = self.check_expr(right, mod_id, scopes, in_unsafe);
                if lt == Type::Unknown || rt == Type::Unknown {
                    return Type::Unknown;
                }
                match op {
                    BinaryOp::Add if lt == Type::String && rt == Type::String => Type::String,
                    BinaryOp::Add | BinaryOp::Sub | BinaryOp::Mul | BinaryOp::Div | BinaryOp::Mod | BinaryOp::Pow => {
                        Type::common_numeric(&lt, &rt).unwrap_or_else(|| {
                            self.diagnostics.push(AeroError::new(
                                "E314",
                                ErrorCategory::Type,
                                span.clone(),
                                format!("Cannot apply {:?} to '{}' and '{}'.", op, lt, rt),
                                "Ensure operands are numeric.",
                            ));
                            Type::Unknown
                        })
                    }
                    BinaryOp::BitAnd | BinaryOp::BitOr | BinaryOp::BitXor | BinaryOp::Shl | BinaryOp::Shr => {
                        if lt.is_integer() && rt.is_integer() {
                            Type::common_numeric(&lt, &rt).unwrap_or(Type::Int64)
                        } else {
                            self.diagnostics.push(AeroError::new(
                                "E314",
                                ErrorCategory::Type,
                                span.clone(),
                                format!("Bitwise {:?} requires integers, found '{}' and '{}'.", op, lt, rt),
                                "Use integer operands.",
                            ));
                            Type::Unknown
                        }
                    }
                    BinaryOp::Eq | BinaryOp::Neq | BinaryOp::Lt | BinaryOp::LtEq | BinaryOp::Gt | BinaryOp::GtEq | BinaryOp::And | BinaryOp::Or => {
                        Type::Bool
                    }
                }
            }
            Expr::Unary { op, expr, span } => {
                let t = self.check_expr(expr, mod_id, scopes, in_unsafe);
                match op {
                    UnaryOp::Neg | UnaryOp::BitNot => t,
                    UnaryOp::Not => Type::Bool,
                    UnaryOp::AddrOf => Type::Pointer(Box::new(t)),
                    UnaryOp::Deref => {
                        if !in_unsafe {
                            self.diagnostics.push(AeroError::new(
                                "E307",
                                ErrorCategory::Semantic,
                                span.clone(),
                                "Raw pointer dereference requires an 'unsafe { ... }' block.",
                                "Wrap pointer dereferencing in unsafe { ... }.",
                            ));
                        }
                        match t {
                            Type::Pointer(inner) | Type::Reference(inner) => *inner,
                            _ => Type::Unknown,
                        }
                    }
                }
            }
            Expr::Call { callee, type_args: _, args, span } => {
                if let Expr::Ident(name, _) = callee.as_ref() {
                    if name == "print" {
                        for a in args {
                            self.check_expr(a, mod_id, scopes, in_unsafe);
                        }
                        return Type::Void;
                    }
                    if name == "show" {
                        self.diagnostics.push(AeroError::new(
                            "E002",
                            ErrorCategory::Semantic,
                            span.clone(),
                            "'show' is forbidden in AERO.",
                            "Use 'print(...)' instead.",
                        ));
                        return Type::Unknown;
                    }
                    if name == "len" && args.len() == 1 {
                        let _ = self.check_expr(&args[0], mod_id, scopes, in_unsafe);
                        return Type::Int64;
                    }
                    if name == "array_new" && args.len() == 1 {
                        let _ = self.check_expr(&args[0], mod_id, scopes, in_unsafe);
                        return Type::Array(Box::new(Type::Int64));
                    }
                    if (name == "is_null" || name == "has_value") && args.len() == 1 {
                        let _ = self.check_expr(&args[0], mod_id, scopes, in_unsafe);
                        return Type::Bool;
                    }
                    if name == "input" && args.len() <= 1 {
                        for a in args {
                            let _ = self.check_expr(a, mod_id, scopes, in_unsafe);
                        }
                        return Type::String;
                    }
                    if name == "typeof" && args.len() == 1 {
                        let _ = self.check_expr(&args[0], mod_id, scopes, in_unsafe);
                        return Type::String;
                    }
                    if name == "assert" && (args.len() == 1 || args.len() == 2) {
                        for a in args {
                            let _ = self.check_expr(a, mod_id, scopes, in_unsafe);
                        }
                        return Type::Void;
                    }
                    if (name == "min" || name == "max") && args.len() == 2 {
                        let t0 = self.check_expr(&args[0], mod_id, scopes, in_unsafe);
                        let t1 = self.check_expr(&args[1], mod_id, scopes, in_unsafe);
                        let common = Type::common_numeric(&t0, &t1).unwrap_or(Type::Int64);
                        return if common.is_float() { Type::Float64 } else { Type::Int64 };
                    }
                    if name == "abs" && args.len() == 1 {
                        let t0 = self.check_expr(&args[0], mod_id, scopes, in_unsafe);
                        return if t0.is_float() { Type::Float64 } else { Type::Int64 };
                    }
                    // Bare-metal Volatile MMIO intrinsics
                    if matches!(name.as_str(), "poke8" | "poke16" | "poke32" | "poke64") && args.len() == 2 {
                        if !in_unsafe {
                            self.diagnostics.push(AeroError::new(
                                "E307",
                                ErrorCategory::Semantic,
                                span.clone(),
                                format!("Volatile MMIO write '{}' requires an 'unsafe {{ ... }}' block.", name),
                                "Wrap raw memory writes in unsafe { ... }.",
                            ));
                        }
                        let _ = self.check_expr(&args[0], mod_id, scopes, in_unsafe);
                        let _ = self.check_expr(&args[1], mod_id, scopes, in_unsafe);
                        return Type::Void;
                    }
                    if matches!(name.as_str(), "peek8" | "peek16" | "peek32" | "peek64") && args.len() == 1 {
                        if !in_unsafe {
                            self.diagnostics.push(AeroError::new(
                                "E307",
                                ErrorCategory::Semantic,
                                span.clone(),
                                format!("Volatile MMIO read '{}' requires an 'unsafe {{ ... }}' block.", name),
                                "Wrap raw memory reads in unsafe { ... }.",
                            ));
                        }
                        let _ = self.check_expr(&args[0], mod_id, scopes, in_unsafe);
                        return match name.as_str() {
                            "peek8" => Type::UInt8,
                            "peek16" => Type::UInt16,
                            "peek32" => Type::UInt32,
                            _ => Type::UInt64,
                        };
                    }
                }

                if let Expr::FieldAccess { object, field, .. } = callee.as_ref() {
                    let obj_ty = self.check_expr(object, mod_id, scopes, in_unsafe);
                    let arg_types: Vec<Type> = args.iter().map(|a| self.check_expr(a, mod_id, scopes, in_unsafe)).collect();

                    match obj_ty {
                        Type::Module(target_mod) => {
                            let q = qualify_name(&target_mod, field);
                            if let Some(sig) = self.functions.get(&q).cloned() {
                                if !sig.is_export {
                                    self.diagnostics.push(AeroError::new(
                                        "E306",
                                        ErrorCategory::Semantic,
                                        span.clone(),
                                        format!("Function '{}' is not exported from its module.", field),
                                        format!("Mark it with 'export function {}(...)'.", field),
                                    ));
                                }
                                self.check_call_args(&sig, &arg_types, span);
                                return sig.return_type;
                            }
                            self.diagnostics.push(AeroError::new(
                                "E315",
                                ErrorCategory::Semantic,
                                span.clone(),
                                format!("Module does not export function '{}'.", field),
                                "Check the exported function name.",
                            ));
                            return Type::Unknown;
                        }
                        Type::StdNamespace(ns) => return self.check_std_call(&ns, field, &arg_types, span, in_unsafe),
                        Type::Array(elem_ty) => {
                            return match field.as_str() {
                                "len" => Type::Int64,
                                "is_empty" | "contains" => Type::Bool,
                                "push" | "clear" | "reverse" => Type::Void,
                                "pop" | "first" | "last" => *elem_ty,
                                _ => Type::Unknown,
                            };
                        }
                        Type::String => {
                            return match field.as_str() {
                                "len" | "index_of" | "to_int" => Type::Int64,
                                "to_float" => Type::Float64,
                                "is_empty" | "contains" | "starts_with" | "ends_with" => Type::Bool,
                                "upper" | "lower" | "trim" | "replace" | "split_left" | "split_right" | "pop_char" | "repeat" | "reverse" | "substring" | "char_at" => Type::String,
                                _ => Type::Unknown,
                            };
                        }
                        Type::Struct(sname) => {
                            let method_key = format!("{}__{}", sname, field);
                            if let Some(sig) = self.functions.get(&method_key).cloned() {
                                let mut full_args = Vec::with_capacity(arg_types.len() + 1);
                                full_args.push(Type::Struct(sname));
                                full_args.extend(arg_types);
                                self.check_call_args(&sig, &full_args, span);
                                return sig.return_type;
                            }
                            if let Some(info) = self.structs.get(&sname) {
                                if let Some((_, Type::Function { params, ret })) = info.fields.iter().find(|(n, _)| n == field).cloned() {
                                    if params.len() != arg_types.len() {
                                        self.diagnostics.push(AeroError::new(
                                            "E302",
                                            ErrorCategory::Type,
                                            span.clone(),
                                            format!("Function field '{}.{}' expects {} argument(s), found {}.", sname, field, params.len(), arg_types.len()),
                                            "Match the number of arguments.",
                                        ));
                                    }
                                    return *ret;
                                }
                            }
                        }
                        _ => {}
                    }
                }

                if let Expr::Ident(name, _) = callee.as_ref() {
                    // Check local function-typed variable first (first-class function call!)
                    for scope in scopes.iter().rev() {
                        if let Some(Type::Function { params, ret }) = scope.get(name).cloned() {
                            let arg_types: Vec<Type> = args.iter().map(|a| self.check_expr(a, mod_id, scopes, in_unsafe)).collect();
                            if params.len() != arg_types.len() {
                                self.diagnostics.push(AeroError::new(
                                    "E302",
                                    ErrorCategory::Type,
                                    span.clone(),
                                    format!("Function pointer '{}' expects {} args, found {}.", name, params.len(), arg_types.len()),
                                    "Match the argument count.",
                                ));
                            }
                            return *ret;
                        }
                    }

                    let q = qualify_name(mod_id, name);
                    if let Some(sig) = self.functions.get(&q).cloned() {
                        let arg_types: Vec<Type> = args.iter().map(|a| self.check_expr(a, mod_id, scopes, in_unsafe)).collect();
                        self.check_call_args(&sig, &arg_types, span);
                        return sig.return_type;
                    }
                }

                let cty = self.check_expr(callee, mod_id, scopes, in_unsafe);
                let arg_types: Vec<Type> = args.iter().map(|a| self.check_expr(a, mod_id, scopes, in_unsafe)).collect();
                match cty {
                    Type::Function { params, ret } => {
                        if params.len() != arg_types.len() {
                            self.diagnostics.push(AeroError::new(
                                "E302",
                                ErrorCategory::Type,
                                span.clone(),
                                format!("Callable expression expects {} argument(s), found {}.", params.len(), arg_types.len()),
                                "Match the number of arguments.",
                            ));
                        }
                        *ret
                    }
                    _ => Type::Unknown,
                }
            }
            Expr::FieldAccess { object, field, span } => {
                let ot = self.check_expr(object, mod_id, scopes, in_unsafe);
                match ot {
                    Type::Struct(sname) => {
                        if let Some(info) = self.structs.get(&sname) {
                            if let Some((_, fty)) = info.fields.iter().find(|(n, _)| n == field) {
                                return fty.clone();
                            }
                            self.diagnostics.push(AeroError::new(
                                "E316",
                                ErrorCategory::Type,
                                span.clone(),
                                format!("Struct '{}' has no field '{}'.", sname, field),
                                "Check the struct definition.",
                            ));
                        }
                        Type::Unknown
                    }
                    Type::Map(entries) => {
                        if let Some((_, vty)) = entries.iter().find(|(k, _)| k == field) {
                            return vty.clone();
                        }
                        Type::Unknown
                    }
                    Type::Enum(ename) => {
                        if let Some(info) = self.enums.get(&ename) {
                            if !info.variants.iter().any(|v| v == field) {
                                self.diagnostics.push(AeroError::new(
                                    "E316",
                                    ErrorCategory::Type,
                                    span.clone(),
                                    format!("Enum '{}' has no variant '{}'.", ename, field),
                                    "Check the enum definition.",
                                ));
                            }
                        }
                        Type::Enum(ename)
                    }
                    Type::Array(_) | Type::String if field == "len" => Type::Int64,
                    _ => Type::Unknown,
                }
            }
            Expr::Index { object, index, span } => {
                let ot = self.check_expr(object, mod_id, scopes, in_unsafe);
                let it = self.check_expr(index, mod_id, scopes, in_unsafe);
                if !it.is_integer() && it != Type::Unknown {
                    self.diagnostics.push(AeroError::new(
                        "E317",
                        ErrorCategory::Type,
                        span.clone(),
                        format!("Array index must be integer, found '{}'.", it),
                        "Use an integer index.",
                    ));
                }
                match ot {
                    Type::Array(elem) => *elem,
                    Type::Pointer(elem) => {
                        if !in_unsafe {
                            self.diagnostics.push(AeroError::new(
                                "E307",
                                ErrorCategory::Semantic,
                                span.clone(),
                                "Raw pointer indexing requires an 'unsafe { ... }' block.",
                                "Wrap pointer indexing in unsafe { ... }.",
                            ));
                        }
                        *elem
                    }
                    Type::String => Type::Byte,
                    _ => Type::Unknown,
                }
            }
            Expr::ArrayLit { elements, .. } => {
                if elements.is_empty() {
                    Type::Array(Box::new(Type::Unknown))
                } else {
                    let first = self.check_expr(&elements[0], mod_id, scopes, in_unsafe);
                    for e in &elements[1..] {
                        let _ = self.check_expr(e, mod_id, scopes, in_unsafe);
                    }
                    Type::Array(Box::new(first))
                }
            }
            Expr::StructLit { name, type_args: _, fields, span } => {
                let q = qualify_name(mod_id, name);
                let key = if self.structs.contains_key(&q) { q } else { name.clone() };
                if let Some(info) = self.structs.get(&key).cloned() {
                    for (fname, fexpr) in fields {
                        let ft = self.check_expr(fexpr, mod_id, scopes, in_unsafe);
                        if let Some((_, expected)) = info.fields.iter().find(|(n, _)| n == fname) {
                            if ft != Type::Unknown && !expected.is_assignable_from(&ft) {
                                self.diagnostics.push(AeroError::new(
                                    "E301",
                                    ErrorCategory::Type,
                                    fexpr.span(),
                                    format!("Field '{}' of '{}' expects '{}', found '{}'.", fname, name, expected, ft),
                                    "Match the struct field type.",
                                ));
                            }
                        } else {
                            self.diagnostics.push(AeroError::new(
                                "E316",
                                ErrorCategory::Type,
                                fexpr.span(),
                                format!("Struct '{}' has no field '{}'.", name, fname),
                                "Remove or rename the unknown field.",
                            ));
                        }
                    }
                    Type::Struct(key)
                } else {
                    self.diagnostics.push(AeroError::new(
                        "E309",
                        ErrorCategory::Type,
                        span.clone(),
                        format!("Unknown struct '{}'.", name),
                        "Declare the struct before constructing it.",
                    ));
                    Type::Unknown
                }
            }
            Expr::MapLit { entries, .. } => {
                let mut typed = Vec::new();
                for (k, v) in entries {
                    let vt = self.check_expr(v, mod_id, scopes, in_unsafe);
                    typed.push((k.clone(), vt));
                }
                Type::Map(typed)
            }
            Expr::Cast { expr, target, span } => {
                let _ = self.check_expr(expr, mod_id, scopes, in_unsafe);
                self.resolve_type_expr(target, mod_id, span)
            }
            Expr::SizeOf { ty, span } => {
                let _ = self.resolve_type_expr(ty, mod_id, span);
                Type::Int64
            }
        }
    }

    fn check_call_args(&mut self, sig: &FunctionSig, arg_types: &[Type], span: &Span) {
        let mut required = sig.params.len();
        while required > 0 && sig.defaults.get(required - 1).is_some_and(|d| d.is_some()) {
            required -= 1;
        }
        if arg_types.len() < required || arg_types.len() > sig.params.len() {
            let expected_msg = if required == sig.params.len() {
                format!("{}", sig.params.len())
            } else {
                format!("{}..={}", required, sig.params.len())
            };
            self.diagnostics.push(AeroError::new(
                "E302",
                ErrorCategory::Type,
                span.clone(),
                format!("Function '{}' expects {} argument(s), found {}.", sig.qualified_name, expected_msg, arg_types.len()),
                "Match the number of arguments.",
            ));
            return;
        }
        for ((pname, expected), actual) in sig.params.iter().zip(arg_types.iter()) {
            if *actual != Type::Unknown && !expected.is_assignable_from(actual) {
                self.diagnostics.push(AeroError::new(
                    "E301",
                    ErrorCategory::Type,
                    span.clone(),
                    format!("Argument '{}' of '{}' expects '{}', found '{}'.", pname, sig.qualified_name, expected, actual),
                    format!("Pass a value of type '{}'.", expected),
                ));
            }
        }
    }

    fn check_std_call(&mut self, ns: &str, func: &str, args: &[Type], span: &Span, in_unsafe: bool) -> Type {
        // Strict compile-time ABI verification for native mod hook callbacks
        if ns == "modding" {
            let is_i64 = |t: &Type| matches!(t, Type::Int | Type::Int64);
            match func {
                "on" => {
                    if args.len() != 2 {
                        self.diagnostics.push(AeroError::new(
                            "E302",
                            ErrorCategory::Type,
                            span.clone(),
                            format!("'modding.on' expects 2 arguments (event: string, cb: fn(int64) -> void), found {}.", args.len()),
                            "Pass an event name and a callback function taking (val: int) or (val: int64).",
                        ));
                    } else if let Type::Function { params, ret } = &args[1] {
                        if params.len() != 1 || !is_i64(&params[0]) || **ret != Type::Void {
                            self.diagnostics.push(AeroError::new(
                                "E301",
                                ErrorCategory::Type,
                                span.clone(),
                                "Callback for 'modding.on' must have signature 'function(val: int) -> void' (or int64).".to_string(),
                                "Change the callback parameter to 'int' / 'int64' and return type to 'void'.",
                            ));
                        }
                    } else if args[1] != Type::Unknown {
                        self.diagnostics.push(AeroError::new(
                            "E301",
                            ErrorCategory::Type,
                            span.clone(),
                            format!("Second argument of 'modding.on' must be a function, found '{}'.", args[1]),
                            "Pass a function name such as 'modding.on(\"on_damage\", handle_damage)'.",
                        ));
                    }
                }
                "on_notify" => {
                    if args.len() != 2 {
                        self.diagnostics.push(AeroError::new(
                            "E302",
                            ErrorCategory::Type,
                            span.clone(),
                            format!("'modding.on_notify' expects 2 arguments (event: string, cb: fn() -> void), found {}.", args.len()),
                            "Pass an event name and a zero-argument callback function.",
                        ));
                    } else if let Type::Function { params, ret } = &args[1] {
                        if !params.is_empty() || **ret != Type::Void {
                            self.diagnostics.push(AeroError::new(
                                "E301",
                                ErrorCategory::Type,
                                span.clone(),
                                "Callback for 'modding.on_notify' must have signature 'function() -> void'.".to_string(),
                                "Remove parameters and return value from the callback function.",
                            ));
                        }
                    } else if args[1] != Type::Unknown {
                        self.diagnostics.push(AeroError::new(
                            "E301",
                            ErrorCategory::Type,
                            span.clone(),
                            format!("Second argument of 'modding.on_notify' must be a function, found '{}'.", args[1]),
                            "Pass a zero-argument function name.",
                        ));
                    }
                }
                "on_filter" => {
                    if args.len() != 3 {
                        self.diagnostics.push(AeroError::new(
                            "E302",
                            ErrorCategory::Type,
                            span.clone(),
                            format!("'modding.on_filter' expects 3 arguments (hook: string, priority: int, cb: fn(int64) -> int64), found {}.", args.len()),
                            "Pass a hook name, integer priority, and a transform function 'fn(val: int) -> int'.",
                        ));
                    } else if let Type::Function { params, ret } = &args[2] {
                        if params.len() != 1 || !is_i64(&params[0]) || !is_i64(ret) {
                            self.diagnostics.push(AeroError::new(
                                "E301",
                                ErrorCategory::Type,
                                span.clone(),
                                "Callback for 'modding.on_filter' must have signature 'function(val: int) -> int' (or int64).".to_string(),
                                "Accept an 'int' / 'int64' and return the transformed 'int' / 'int64'.",
                            ));
                        }
                    } else if args[2] != Type::Unknown {
                        self.diagnostics.push(AeroError::new(
                            "E301",
                            ErrorCategory::Type,
                            span.clone(),
                            format!("Third argument of 'modding.on_filter' must be a function, found '{}'.", args[2]),
                            "Pass a filter function name such as 'modding.on_filter(\"calc_damage\", 10, fire_bonus)'.",
                        ));
                    }
                }
                _ => {}
            }
        }

        let Some(sig) = aero_types::stdlib::lookup_std_fn(ns, func) else {
            self.diagnostics.push(AeroError::new(
                "E318",
                ErrorCategory::Semantic,
                span.clone(),
                format!("Unknown standard library function '{}.{}'.", ns, func),
                "Check AERO_STANDARD_LIBRARY.md for available functions.",
            ));
            return Type::Unknown;
        };

        if sig.requires_unsafe && !in_unsafe {
            self.diagnostics.push(AeroError::new(
                "E307",
                ErrorCategory::Semantic,
                span.clone(),
                format!("Low-level intrinsic '{}.{}' requires an 'unsafe {{ ... }}' block.", ns, func),
                "Wrap low-level CPU/MMIO calls in unsafe { ... }.",
            ));
        }

        if args.len() != sig.params.len() {
            self.diagnostics.push(AeroError::new(
                "E302",
                ErrorCategory::Type,
                span.clone(),
                format!("Standard library function '{}.{}' expects {} argument(s), found {}.", ns, func, sig.params.len(), args.len()),
                "Check the argument count against AERO_STANDARD_LIBRARY.md.",
            ));
        } else {
            for (idx, (expected, actual)) in sig.params.iter().zip(args.iter()).enumerate() {
                if *actual == Type::Unknown {
                    continue;
                }
                let callback_ok = matches!(expected, Type::Pointer(inner) if **inner == Type::Void)
                    && matches!(actual, Type::Function { .. } | Type::Pointer(_));
                if !callback_ok && !expected.is_assignable_from(actual) {
                    self.diagnostics.push(AeroError::new(
                        "E301",
                        ErrorCategory::Type,
                        span.clone(),
                        format!(
                            "Type mismatch for argument {} of '{}.{}': expected '{}', found '{}'.",
                            idx + 1, ns, func, expected, actual
                        ),
                        format!("Pass a value of type '{}'.", expected),
                    ));
                }
            }
        }
        sig.ret
    }
}

// ============================================================================
// GENERIC MONOMORPHIZATION HELPERS
// ============================================================================

fn mangle_type_expr(te: &TypeExpr) -> String {
    match te {
        TypeExpr::Named(n) => n.clone(),
        TypeExpr::Array(i) => format!("arr_{}", mangle_type_expr(i)),
        TypeExpr::Pointer(i) => format!("ptr_{}", mangle_type_expr(i)),
        TypeExpr::Reference(i) => format!("ref_{}", mangle_type_expr(i)),
        TypeExpr::Optional(i) => format!("opt_{}", mangle_type_expr(i)),
        TypeExpr::Generic(n, args) => mangle_generic(n, args),
        TypeExpr::Function { .. } => "fn".to_string(),
    }
}

pub fn mangle_generic(base: &str, args: &[TypeExpr]) -> String {
    let suffix = args.iter().map(mangle_type_expr).collect::<Vec<_>>().join("_");
    format!("{}__{}", base, suffix)
}

fn subst_type(te: &TypeExpr, map: &HashMap<String, TypeExpr>) -> TypeExpr {
    match te {
        TypeExpr::Named(n) => map.get(n).cloned().unwrap_or_else(|| te.clone()),
        TypeExpr::Array(i) => TypeExpr::Array(Box::new(subst_type(i, map))),
        TypeExpr::Pointer(i) => TypeExpr::Pointer(Box::new(subst_type(i, map))),
        TypeExpr::Reference(i) => TypeExpr::Reference(Box::new(subst_type(i, map))),
        TypeExpr::Optional(i) => TypeExpr::Optional(Box::new(subst_type(i, map))),
        TypeExpr::Generic(n, args) => {
            TypeExpr::Generic(n.clone(), args.iter().map(|a| subst_type(a, map)).collect())
        }
        TypeExpr::Function { params, ret } => TypeExpr::Function {
            params: params.iter().map(|p| subst_type(p, map)).collect(),
            ret: Box::new(subst_type(ret, map)),
        },
    }
}

fn subst_stmt(stmt: &mut Stmt, map: &HashMap<String, TypeExpr>) {
    match stmt {
        Stmt::SetDecl { ty, value, .. } => {
            if let Some(t) = ty {
                *t = subst_type(t, map);
            }
            subst_expr(value, map);
        }
        Stmt::Assign { target, value, .. } => {
            subst_expr(target, map);
            subst_expr(value, map);
        }
        Stmt::If { cond, then_body, else_ifs, else_body, .. } => {
            subst_expr(cond, map);
            for s in then_body { subst_stmt(s, map); }
            for (c, b) in else_ifs {
                subst_expr(c, map);
                for s in b { subst_stmt(s, map); }
            }
            if let Some(eb) = else_body {
                for s in eb { subst_stmt(s, map); }
            }
        }
        Stmt::Loop { count, body, .. } => {
            subst_expr(count, map);
            for s in body { subst_stmt(s, map); }
        }
        Stmt::While { cond, body, .. } => {
            subst_expr(cond, map);
            for s in body { subst_stmt(s, map); }
        }
        Stmt::ForRange { start, end, step, body, .. } => {
            subst_expr(start, map);
            subst_expr(end, map);
            if let Some(st) = step { subst_expr(st, map); }
            for s in body { subst_stmt(s, map); }
        }
        Stmt::Defer { body, .. } => {
            for s in body { subst_stmt(s, map); }
        }
        Stmt::ForEach { iterable, body, .. } => {
            subst_expr(iterable, map);
            for s in body { subst_stmt(s, map); }
        }
        Stmt::Match { expr, arms, .. } => {
            subst_expr(expr, map);
            for arm in arms {
                for s in &mut arm.body { subst_stmt(s, map); }
            }
        }
        Stmt::Return { value, .. } => {
            if let Some(e) = value { subst_expr(e, map); }
        }
        Stmt::UnsafeBlock { body, .. } => {
            for s in body { subst_stmt(s, map); }
        }
        Stmt::AddFile { path, .. } => subst_expr(path, map),
        Stmt::UiWindow { title, body, .. } => {
            subst_expr(title, map);
            for s in body { subst_stmt(s, map); }
        }
        Stmt::UiButton { label, on_click, .. } => {
            subst_expr(label, map);
            for s in on_click { subst_stmt(s, map); }
        }
        Stmt::ExprStmt(e, _) => subst_expr(e, map),
        Stmt::Break(_) | Stmt::Continue(_) | Stmt::InlineAsm { .. } => {}
    }
}

fn subst_expr(expr: &mut Expr, map: &HashMap<String, TypeExpr>) {
    match expr {
        Expr::Binary { left, right, .. } => {
            subst_expr(left, map);
            subst_expr(right, map);
        }
        Expr::Unary { expr: inner, .. } => subst_expr(inner, map),
        Expr::Call { callee, type_args, args, .. } => {
            subst_expr(callee, map);
            for ta in type_args { *ta = subst_type(ta, map); }
            for a in args { subst_expr(a, map); }
        }
        Expr::FieldAccess { object, .. } => subst_expr(object, map),
        Expr::Index { object, index, .. } => {
            subst_expr(object, map);
            subst_expr(index, map);
        }
        Expr::ArrayLit { elements, .. } => {
            for e in elements { subst_expr(e, map); }
        }
        Expr::StructLit { type_args, fields, .. } => {
            for ta in type_args { *ta = subst_type(ta, map); }
            for (_, v) in fields { subst_expr(v, map); }
        }
        Expr::MapLit { entries, .. } => {
            for (_, v) in entries { subst_expr(v, map); }
        }
        Expr::Cast { expr: inner, target, .. } => {
            subst_expr(inner, map);
            *target = subst_type(target, map);
        }
        Expr::NullCoalesce { expr: e, fallback, .. } => {
            subst_expr(e, map);
            subst_expr(fallback, map);
        }
        Expr::Ternary { cond, then_expr, else_expr, .. } => {
            subst_expr(cond, map);
            subst_expr(then_expr, map);
            subst_expr(else_expr, map);
        }
        Expr::IsQuery { kind, .. } => match kind {
            IsQueryKind::Equal(l, r) => {
                subst_expr(l, map);
                subst_expr(r, map);
            }
            IsQueryKind::Predicate { subject, .. } => subst_expr(subject, map),
            IsQueryKind::Truth(e) => subst_expr(e, map),
        },
        Expr::InterpString { parts, .. } => {
            for p in parts { subst_expr(p, map); }
        }
        _ => {}
    }
}

fn instantiate_struct(
    base: &str,
    type_args: &[TypeExpr],
    templates: &HashMap<String, StructDecl>,
    out_structs: &mut HashMap<String, StructDecl>,
) -> Option<String> {
    let tpl = templates.get(base)?;
    if tpl.type_params.len() != type_args.len() {
        return None;
    }
    let mangled = mangle_generic(base, type_args);
    if !out_structs.contains_key(&mangled) {
        let map: HashMap<String, TypeExpr> = tpl
            .type_params
            .iter()
            .cloned()
            .zip(type_args.iter().cloned())
            .collect();
        let mut cloned = tpl.clone();
        cloned.name = mangled.clone();
        cloned.type_params.clear();
        for f in &mut cloned.fields {
            f.ty = subst_type(&f.ty, &map);
        }
        out_structs.insert(mangled.clone(), cloned);
    }
    Some(mangled)
}

fn rewrite_type_generics(
    te: &mut TypeExpr,
    struct_tpls: &HashMap<String, StructDecl>,
    out_structs: &mut HashMap<String, StructDecl>,
) {
    match te {
        TypeExpr::Generic(name, args) => {
            for a in args.iter_mut() {
                rewrite_type_generics(a, struct_tpls, out_structs);
            }
            if let Some(mangled) = instantiate_struct(name, args, struct_tpls, out_structs) {
                *te = TypeExpr::Named(mangled);
            }
        }
        TypeExpr::Array(i) | TypeExpr::Pointer(i) | TypeExpr::Reference(i) | TypeExpr::Optional(i) => {
            rewrite_type_generics(i, struct_tpls, out_structs);
        }
        TypeExpr::Function { params, ret } => {
            for p in params { rewrite_type_generics(p, struct_tpls, out_structs); }
            rewrite_type_generics(ret, struct_tpls, out_structs);
        }
        TypeExpr::Named(_) => {}
    }
}

fn rewrite_item_generics(
    item: &mut Item,
    fn_tpls: &HashMap<String, FunctionDecl>,
    struct_tpls: &HashMap<String, StructDecl>,
    out_fns: &mut HashMap<String, FunctionDecl>,
    out_structs: &mut HashMap<String, StructDecl>,
) {
    match item {
        Item::Function(f) => {
            for p in &mut f.params {
                rewrite_type_generics(&mut p.ty, struct_tpls, out_structs);
            }
            if let Some(rt) = &mut f.return_type {
                rewrite_type_generics(rt, struct_tpls, out_structs);
            }
            for s in &mut f.body {
                rewrite_stmt_generics(s, fn_tpls, struct_tpls, out_fns, out_structs);
            }
        }
        Item::Struct(s) => {
            for f in &mut s.fields {
                rewrite_type_generics(&mut f.ty, struct_tpls, out_structs);
            }
        }
        Item::TopLevelStmt(s) => rewrite_stmt_generics(s, fn_tpls, struct_tpls, out_fns, out_structs),
        _ => {}
    }
}

fn rewrite_stmt_generics(
    stmt: &mut Stmt,
    fn_tpls: &HashMap<String, FunctionDecl>,
    struct_tpls: &HashMap<String, StructDecl>,
    out_fns: &mut HashMap<String, FunctionDecl>,
    out_structs: &mut HashMap<String, StructDecl>,
) {
    match stmt {
        Stmt::SetDecl { ty, value, .. } => {
            if let Some(t) = ty {
                rewrite_type_generics(t, struct_tpls, out_structs);
            }
            rewrite_expr_generics(value, fn_tpls, struct_tpls, out_fns, out_structs);
        }
        Stmt::Assign { target, value, .. } => {
            rewrite_expr_generics(target, fn_tpls, struct_tpls, out_fns, out_structs);
            rewrite_expr_generics(value, fn_tpls, struct_tpls, out_fns, out_structs);
        }
        Stmt::If { cond, then_body, else_ifs, else_body, .. } => {
            rewrite_expr_generics(cond, fn_tpls, struct_tpls, out_fns, out_structs);
            for s in then_body { rewrite_stmt_generics(s, fn_tpls, struct_tpls, out_fns, out_structs); }
            for (c, b) in else_ifs {
                rewrite_expr_generics(c, fn_tpls, struct_tpls, out_fns, out_structs);
                for s in b { rewrite_stmt_generics(s, fn_tpls, struct_tpls, out_fns, out_structs); }
            }
            if let Some(eb) = else_body {
                for s in eb { rewrite_stmt_generics(s, fn_tpls, struct_tpls, out_fns, out_structs); }
            }
        }
        Stmt::Loop { count, body, .. } => {
            rewrite_expr_generics(count, fn_tpls, struct_tpls, out_fns, out_structs);
            for s in body { rewrite_stmt_generics(s, fn_tpls, struct_tpls, out_fns, out_structs); }
        }
        Stmt::While { cond, body, .. } => {
            rewrite_expr_generics(cond, fn_tpls, struct_tpls, out_fns, out_structs);
            for s in body { rewrite_stmt_generics(s, fn_tpls, struct_tpls, out_fns, out_structs); }
        }
        Stmt::ForRange { start, end, step, body, .. } => {
            rewrite_expr_generics(start, fn_tpls, struct_tpls, out_fns, out_structs);
            rewrite_expr_generics(end, fn_tpls, struct_tpls, out_fns, out_structs);
            if let Some(st) = step {
                rewrite_expr_generics(st, fn_tpls, struct_tpls, out_fns, out_structs);
            }
            for s in body { rewrite_stmt_generics(s, fn_tpls, struct_tpls, out_fns, out_structs); }
        }
        Stmt::Defer { body, .. } => {
            for s in body { rewrite_stmt_generics(s, fn_tpls, struct_tpls, out_fns, out_structs); }
        }
        Stmt::ForEach { iterable, body, .. } => {
            rewrite_expr_generics(iterable, fn_tpls, struct_tpls, out_fns, out_structs);
            for s in body { rewrite_stmt_generics(s, fn_tpls, struct_tpls, out_fns, out_structs); }
        }
        Stmt::Match { expr, arms, .. } => {
            rewrite_expr_generics(expr, fn_tpls, struct_tpls, out_fns, out_structs);
            for arm in arms {
                for s in &mut arm.body { rewrite_stmt_generics(s, fn_tpls, struct_tpls, out_fns, out_structs); }
            }
        }
        Stmt::Return { value, .. } => {
            if let Some(e) = value { rewrite_expr_generics(e, fn_tpls, struct_tpls, out_fns, out_structs); }
        }
        Stmt::UnsafeBlock { body, .. } => {
            for s in body { rewrite_stmt_generics(s, fn_tpls, struct_tpls, out_fns, out_structs); }
        }
        Stmt::AddFile { path, .. } => rewrite_expr_generics(path, fn_tpls, struct_tpls, out_fns, out_structs),
        Stmt::UiWindow { title, body, .. } => {
            rewrite_expr_generics(title, fn_tpls, struct_tpls, out_fns, out_structs);
            for s in body { rewrite_stmt_generics(s, fn_tpls, struct_tpls, out_fns, out_structs); }
        }
        Stmt::UiButton { label, on_click, .. } => {
            rewrite_expr_generics(label, fn_tpls, struct_tpls, out_fns, out_structs);
            for s in on_click { rewrite_stmt_generics(s, fn_tpls, struct_tpls, out_fns, out_structs); }
        }
        Stmt::ExprStmt(e, _) => rewrite_expr_generics(e, fn_tpls, struct_tpls, out_fns, out_structs),
        Stmt::Break(_) | Stmt::Continue(_) | Stmt::InlineAsm { .. } => {}
    }
}

fn rewrite_expr_generics(
    expr: &mut Expr,
    fn_tpls: &HashMap<String, FunctionDecl>,
    struct_tpls: &HashMap<String, StructDecl>,
    out_fns: &mut HashMap<String, FunctionDecl>,
    out_structs: &mut HashMap<String, StructDecl>,
) {
    match expr {
        Expr::Call { callee, type_args, args, .. } => {
            for a in args.iter_mut() {
                rewrite_expr_generics(a, fn_tpls, struct_tpls, out_fns, out_structs);
            }
            if !type_args.is_empty() {
                for ta in type_args.iter_mut() {
                    rewrite_type_generics(ta, struct_tpls, out_structs);
                }
                if let Expr::Ident(fn_name, _) = callee.as_mut() {
                    if let Some(tpl) = fn_tpls.get(fn_name).cloned() {
                        if tpl.type_params.len() == type_args.len() {
                            let mangled = mangle_generic(fn_name, type_args);
                            if !out_fns.contains_key(&mangled) && out_fns.len() < 1024 {
                                let map: HashMap<String, TypeExpr> = tpl
                                    .type_params
                                    .iter()
                                    .cloned()
                                    .zip(type_args.iter().cloned())
                                    .collect();
                                let mut cloned = tpl.clone();
                                cloned.name = mangled.clone();
                                cloned.type_params.clear();
                                for p in &mut cloned.params {
                                    p.ty = subst_type(&p.ty, &map);
                                }
                                if let Some(rt) = &mut cloned.return_type {
                                    *rt = subst_type(rt, &map);
                                }
                                // Insert placeholder BEFORE recursing to prevent stack overflow on recursive generics!
                                out_fns.insert(mangled.clone(), cloned.clone());
                                for s in &mut cloned.body {
                                    subst_stmt(s, &map);
                                    rewrite_stmt_generics(s, fn_tpls, struct_tpls, out_fns, out_structs);
                                }
                                out_fns.insert(mangled.clone(), cloned);
                            }
                            *fn_name = mangled;
                            type_args.clear();
                        }
                    }
                }
            } else {
                rewrite_expr_generics(callee, fn_tpls, struct_tpls, out_fns, out_structs);
            }
        }
        Expr::StructLit { name, type_args, fields, .. } => {
            for (_, v) in fields.iter_mut() {
                rewrite_expr_generics(v, fn_tpls, struct_tpls, out_fns, out_structs);
            }
            if !type_args.is_empty() {
                for ta in type_args.iter_mut() {
                    rewrite_type_generics(ta, struct_tpls, out_structs);
                }
                if let Some(mangled) = instantiate_struct(name, type_args, struct_tpls, out_structs) {
                    *name = mangled;
                    type_args.clear();
                }
            }
        }
        Expr::Binary { left, right, .. } => {
            rewrite_expr_generics(left, fn_tpls, struct_tpls, out_fns, out_structs);
            rewrite_expr_generics(right, fn_tpls, struct_tpls, out_fns, out_structs);
        }
        Expr::Unary { expr: inner, .. } => rewrite_expr_generics(inner, fn_tpls, struct_tpls, out_fns, out_structs),
        Expr::FieldAccess { object, .. } => rewrite_expr_generics(object, fn_tpls, struct_tpls, out_fns, out_structs),
        Expr::Index { object, index, .. } => {
            rewrite_expr_generics(object, fn_tpls, struct_tpls, out_fns, out_structs);
            rewrite_expr_generics(index, fn_tpls, struct_tpls, out_fns, out_structs);
        }
        Expr::ArrayLit { elements, .. } => {
            for e in elements { rewrite_expr_generics(e, fn_tpls, struct_tpls, out_fns, out_structs); }
        }
        Expr::MapLit { entries, .. } => {
            for (_, v) in entries { rewrite_expr_generics(v, fn_tpls, struct_tpls, out_fns, out_structs); }
        }
        Expr::Cast { expr: inner, target, .. } => {
            rewrite_expr_generics(inner, fn_tpls, struct_tpls, out_fns, out_structs);
            rewrite_type_generics(target, struct_tpls, out_structs);
        }
        Expr::NullCoalesce { expr: e, fallback, .. } => {
            rewrite_expr_generics(e, fn_tpls, struct_tpls, out_fns, out_structs);
            rewrite_expr_generics(fallback, fn_tpls, struct_tpls, out_fns, out_structs);
        }
        Expr::Ternary { cond, then_expr, else_expr, .. } => {
            rewrite_expr_generics(cond, fn_tpls, struct_tpls, out_fns, out_structs);
            rewrite_expr_generics(then_expr, fn_tpls, struct_tpls, out_fns, out_structs);
            rewrite_expr_generics(else_expr, fn_tpls, struct_tpls, out_fns, out_structs);
        }
        Expr::IsQuery { kind, .. } => match kind {
            IsQueryKind::Equal(l, r) => {
                rewrite_expr_generics(l, fn_tpls, struct_tpls, out_fns, out_structs);
                rewrite_expr_generics(r, fn_tpls, struct_tpls, out_fns, out_structs);
            }
            IsQueryKind::Predicate { subject, .. } => {
                rewrite_expr_generics(subject, fn_tpls, struct_tpls, out_fns, out_structs);
            }
            IsQueryKind::Truth(e) => {
                rewrite_expr_generics(e, fn_tpls, struct_tpls, out_fns, out_structs);
            }
        },
        Expr::InterpString { parts, .. } => {
            for p in parts { rewrite_expr_generics(p, fn_tpls, struct_tpls, out_fns, out_structs); }
        }
        _ => {}
    }
}

pub fn qualify_name(mod_id: &str, name: &str) -> String {
    if mod_id == "root" {
        name.to_string()
    } else {
        format!("{}::{}", mod_id, name)
    }
}

pub fn is_known_std_namespace(name: &str) -> bool {
    matches!(
        name,
        "math"
            | "time"
            | "random"
            | "string"
            | "filesystem"
            | "system"
            | "ui"
            | "graphics"
            | "keyboard"
            | "mouse"
            | "network"
            | "audio"
            | "json"
            | "database"
            | "process"
            | "memory"
            | "hardware"
            | "thread"
            | "collections"
            | "debug"
            | "ai"
            | "crypto"
            | "modding"
            | "memedit"
            | "pe"
            | "cpu"
            | "vga"
            | "serial"
            | "ps2"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_show_and_undefined_variable_and_type_mismatch() {
        let err1 = SemanticAnalyzer::analyze_source("t.ar", "function main() { show(\"hi\") }").unwrap_err();
        assert!(err1.errors.iter().any(|e| e.code == "E002"));

        let err2 = SemanticAnalyzer::analyze_source("t.ar", "function main() { print(unknown_var) }").unwrap_err();
        assert!(err2.errors.iter().any(|e| e.code == "E001"));

        let err3 = SemanticAnalyzer::analyze_source("t.ar", "function main() { set x: int32 = \"text\" }").unwrap_err();
        assert!(err3.errors.iter().any(|e| e.code == "E301"));

        let err4 = SemanticAnalyzer::analyze_source("t.ar", "function main() { set x: int32 = 1; set p = &x; set y = *p }").unwrap_err();
        assert!(err4.errors.iter().any(|e| e.code == "E307"));
    }

    #[test]
    fn monomorphizes_generic_functions_and_structs() {
        let src = r#"
            struct Box<T> {
                value: T
            }
            function identity<T>(x: T) -> T {
                return x
            }
            function main() {
                set b = Box<int64> { value: 42 }
                set r = identity<int64>(b.value)
                print(r)
            }
        "#;
        let proj = SemanticAnalyzer::analyze_source("gen.ar", src).expect("monomorphize ok");
        assert!(proj.structs.contains_key("Box__int64"));
        assert!(proj.functions.contains_key("identity__int64"));
    }

    #[test]
    fn enforces_safe_modding_hook_callback_signatures() {
        let valid = r#"
            use modding
            use memedit
            function dmg_boost(v: int) -> int { return v + 10 }
            function on_ev(v: int) { print(v) }
            function on_ping() { print("ping") }
            function main() {
                modding.on_filter("calc_damage", 10, dmg_boost)
                modding.on("on_hit", on_ev)
                modding.on_notify("on_start", on_ping)
                set b = memedit.alloc(64)
                memedit.write_i32(b, 0, 42)
                memedit.free(b)
            }
        "#;
        SemanticAnalyzer::analyze_source("mod_ok.ar", valid).expect("valid modding program should pass");

        let bad_filter = r#"
            use modding
            function bad_cb(v: string) -> void { print(v) }
            function main() {
                modding.on_filter("calc_damage", 10, bad_cb)
            }
        "#;
        let err = SemanticAnalyzer::analyze_source("mod_bad.ar", bad_filter).unwrap_err();
        assert!(err.errors.iter().any(|e| e.code == "E301"));
    }
}
