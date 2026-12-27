use std::collections::HashMap;

use aero_ast::*;
use aero_diagnostics::{AeroError, ErrorCategory, Span};
use aero_semantic::{qualify_name, AnalyzedProject, FunctionSig};
use aero_types::Type;

pub type VReg = usize;
pub type BlockId = usize;

#[derive(Debug, Clone)]
pub struct IrStructDef {
    pub name: String,
    pub fields: Vec<(String, Type)>,
    pub is_packed: bool,
}

#[derive(Debug, Clone)]
pub struct IrExternFn {
    pub link_name: String,
    pub params: Vec<Type>,
    pub ret_type: Type,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IrBinOp {
    Add,
    Sub,
    Mul,
    Div,
    Mod,
    Eq,
    Neq,
    Lt,
    LtEq,
    Gt,
    GtEq,
    And,
    Or,
    BitAnd,
    BitOr,
    BitXor,
    Shl,
    Shr,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IrUnOp {
    Neg,
    Not,
    BitNot,
}

#[derive(Debug, Clone)]
pub enum IrInst {
    ConstInt { dst: VReg, ty: Type, value: i64 },
    ConstFloat { dst: VReg, ty: Type, value: f64 },
    ConstBool { dst: VReg, value: bool },
    ConstString { dst: VReg, string_id: usize },
    ConstNull { dst: VReg },
    FnAddr { dst: VReg, link_name: String },

    Alloca { dst: VReg, ty: Type },
    Load { dst: VReg, ptr: VReg, ty: Type },
    Store { ptr: VReg, val: VReg, ty: Type },

    BinOp { dst: VReg, op: IrBinOp, lhs: VReg, rhs: VReg, ty: Type, cmp_operand_ty: Type },
    UnOp { dst: VReg, op: IrUnOp, src: VReg, ty: Type },
    Cast { dst: VReg, src: VReg, from_ty: Type, to_ty: Type },

    Call {
        dst: Option<VReg>,
        callee: String,
        args: Vec<(VReg, Type)>,
        ret_ty: Type,
    },
    IndirectCall {
        dst: Option<VReg>,
        callee_ptr: VReg,
        args: Vec<(VReg, Type)>,
        ret_ty: Type,
    },

    OptionalAlloc { dst: VReg, inner_ty: Type },
    OptionalSetSome { opt_ptr: VReg, val: VReg, inner_ty: Type },
    OptionalSetNone { opt_ptr: VReg, inner_ty: Type },
    OptionalHasValue { dst: VReg, opt_ptr: VReg, inner_ty: Type },
    OptionalGetValue { dst: VReg, opt_ptr: VReg, inner_ty: Type },

    StructAlloca { dst: VReg, struct_name: String },
    StructHeapCopy { dst: VReg, src_ptr: VReg, struct_name: String },
    StructFieldPtr { dst: VReg, struct_ptr: VReg, struct_name: String, field_index: usize },

    ArrayNew { dst: VReg, elem_ty: Type, len: VReg },
    ArrayGet { dst: VReg, arr: VReg, index: VReg, elem_ty: Type },
    ArraySet { arr: VReg, index: VReg, val: VReg, elem_ty: Type },
    ArrayLen { dst: VReg, arr: VReg },
    ArrayPush { arr: VReg, val: VReg, elem_ty: Type },

    // OS-Dev & Bare-Metal Hardware Instructions
    InlineAsm { template: String },
    VolatileStore { addr: VReg, val: VReg, ty: Type },
    VolatileLoad { dst: VReg, addr: VReg, ty: Type },
    PortOut { port: VReg, val: VReg, width_bits: u8 },
    PortIn { dst: VReg, port: VReg, width_bits: u8 },
    ReadCr { dst: VReg, cr_num: u8 },
    WriteCr3 { val: VReg },
    Rdtsc { dst: VReg },
}

#[derive(Debug, Clone)]
pub enum Terminator {
    Br(BlockId),
    CondBr { cond: VReg, then_bb: BlockId, else_bb: BlockId },
    Ret(Option<(VReg, Type)>),
    Unreachable,
}

#[derive(Debug, Clone)]
pub struct BasicBlock {
    pub id: BlockId,
    pub label: String,
    pub insts: Vec<IrInst>,
    pub term: Terminator,
}

#[derive(Debug, Clone)]
pub struct IrFunction {
    pub name: String,
    pub link_name: String,
    pub is_export: bool,
    pub is_kernel: bool,
    pub is_driver: bool,
    pub is_interrupt: bool,
    pub params: Vec<(String, VReg, Type)>,
    pub ret_type: Type,
    pub blocks: Vec<BasicBlock>,
    pub next_vreg: VReg,
}

#[derive(Debug, Clone)]
pub struct IrModule {
    pub structs: Vec<IrStructDef>,
    pub string_constants: Vec<String>,
    pub extern_fns: Vec<IrExternFn>,
    pub functions: Vec<IrFunction>,
    pub has_entry_main: bool,
    pub uses_ui: bool,
}

pub struct IrLowerer {
    project: AnalyzedProject,
    structs: HashMap<String, IrStructDef>,
    struct_order: Vec<String>,
    strings: Vec<String>,
    string_map: HashMap<String, usize>,
    externs: HashMap<String, IrExternFn>,
    extra_functions: Vec<IrFunction>,
    anon_struct_counter: usize,
    ui_cb_counter: usize,
    top_consts: HashMap<String, (Expr, Option<TypeExpr>)>,
}

struct FnBuilder {
    name: String,
    link_name: String,
    is_export: bool,
    is_kernel: bool,
    is_driver: bool,
    is_interrupt: bool,
    params: Vec<(String, VReg, Type)>,
    ret_type: Type,
    blocks: Vec<BasicBlock>,
    current_bb: BlockId,
    next_vreg: VReg,
    scopes: Vec<HashMap<String, (VReg, Type)>>,
    loop_stack: Vec<(BlockId, BlockId)>, // (continue_bb, break_bb)
    defer_stack: Vec<Vec<Stmt>>,
    in_defer: bool,
}

impl FnBuilder {
    fn new(name: String, link_name: String, is_export: bool, params: Vec<(String, Type)>, ret_type: Type) -> Self {
        let mut next_vreg = 0;
        let mut ir_params = Vec::new();
        for (pname, pty) in params {
            ir_params.push((pname, next_vreg, pty));
            next_vreg += 1;
        }
        let entry = BasicBlock {
            id: 0,
            label: "entry".to_string(),
            insts: Vec::new(),
            term: Terminator::Unreachable,
        };
        let mut fb = Self {
            name,
            link_name,
            is_export,
            is_kernel: false,
            is_driver: false,
            is_interrupt: false,
            params: ir_params.clone(),
            ret_type,
            blocks: vec![entry],
            current_bb: 0,
            next_vreg,
            scopes: vec![HashMap::new()],
            loop_stack: Vec::new(),
            defer_stack: Vec::new(),
            in_defer: false,
        };
        // Spill parameters into stack allocas so they are mutable and SSA-promoted cleanly by LLVM mem2reg!
        for (pname, preg, pty) in ir_params {
            let slot = fb.fresh_vreg();
            fb.emit(IrInst::Alloca { dst: slot, ty: pty.clone() });
            fb.emit(IrInst::Store { ptr: slot, val: preg, ty: pty.clone() });
            fb.scopes[0].insert(pname, (slot, pty));
        }
        fb
    }

    fn fresh_vreg(&mut self) -> VReg {
        let r = self.next_vreg;
        self.next_vreg += 1;
        r
    }

    fn new_block(&mut self, label: impl Into<String>) -> BlockId {
        let id = self.blocks.len();
        self.blocks.push(BasicBlock {
            id,
            label: format!("{}_{}", label.into(), id),
            insts: Vec::new(),
            term: Terminator::Unreachable,
        });
        id
    }

    fn switch_to(&mut self, bb: BlockId) {
        self.current_bb = bb;
    }

    fn is_terminated(&self) -> bool {
        !matches!(self.blocks[self.current_bb].term, Terminator::Unreachable)
    }

    fn emit(&mut self, inst: IrInst) {
        if !self.is_terminated() {
            self.blocks[self.current_bb].insts.push(inst);
        }
    }

    fn terminate(&mut self, term: Terminator) {
        if !self.is_terminated() {
            self.blocks[self.current_bb].term = term;
        }
    }

    fn lookup_var(&self, name: &str) -> Option<(VReg, Type)> {
        for s in self.scopes.iter().rev() {
            if let Some(v) = s.get(name) {
                return Some(v.clone());
            }
        }
        None
    }

    fn declare_var(&mut self, name: String, ty: Type) -> VReg {
        // Place alloca at entry block so LLVM mem2reg always promotes it to registers!
        let slot = self.fresh_vreg();
        self.blocks[0].insts.insert(0, IrInst::Alloca { dst: slot, ty: ty.clone() });
        self.scopes.last_mut().unwrap().insert(name, (slot, ty));
        slot
    }

    fn finish(mut self) -> IrFunction {
        // Ensure final block has a valid terminator
        if !self.is_terminated() {
            if self.ret_type == Type::Void {
                self.terminate(Terminator::Ret(None));
            } else if self.ret_type.is_integer() {
                let z = self.fresh_vreg();
                let t = self.ret_type.clone();
                self.emit(IrInst::ConstInt { dst: z, ty: t.clone(), value: 0 });
                self.terminate(Terminator::Ret(Some((z, t))));
            } else if self.ret_type.is_float() {
                let z = self.fresh_vreg();
                let t = self.ret_type.clone();
                self.emit(IrInst::ConstFloat { dst: z, ty: t.clone(), value: 0.0 });
                self.terminate(Terminator::Ret(Some((z, t))));
            } else if self.ret_type == Type::Bool {
                let z = self.fresh_vreg();
                self.emit(IrInst::ConstBool { dst: z, value: false });
                self.terminate(Terminator::Ret(Some((z, Type::Bool))));
            } else {
                let z = self.fresh_vreg();
                let t = self.ret_type.clone();
                self.emit(IrInst::ConstNull { dst: z });
                self.terminate(Terminator::Ret(Some((z, t))));
            }
        }
        IrFunction {
            name: self.name,
            link_name: self.link_name,
            is_export: self.is_export,
            is_kernel: self.is_kernel,
            is_driver: self.is_driver,
            is_interrupt: self.is_interrupt,
            params: self.params,
            ret_type: self.ret_type,
            blocks: self.blocks,
            next_vreg: self.next_vreg,
        }
    }
}

impl IrLowerer {
    pub fn lower(project: AnalyzedProject) -> Result<IrModule, AeroError> {
        let lowerer = Self {
            project,
            structs: HashMap::new(),
            struct_order: Vec::new(),
            strings: Vec::new(),
            string_map: HashMap::new(),
            externs: HashMap::new(),
            extra_functions: Vec::new(),
            anon_struct_counter: 0,
            ui_cb_counter: 0,
            top_consts: HashMap::new(),
        };
        lowerer.run()
    }

    fn run(mut self) -> Result<IrModule, AeroError> {
        // Register declared structs
        let structs_snapshot: Vec<_> = self.project.structs.values().cloned().collect();
        for s in structs_snapshot {
            let clean = sanitize_llvm_ident(&s.name);
            self.structs.insert(
                s.name.clone(),
                IrStructDef {
                    name: clean,
                    fields: s.fields.clone(),
                    is_packed: s.is_packed,
                },
            );
            self.struct_order.push(s.name.clone());
        }

        let mut functions = Vec::new();
        let mut root_top_stmts = Vec::new();

        // Pre-register top-level `const` definitions so every function can inline them cleanly!
        let mods_pre = self.project.modules.clone();
        for m in &mods_pre {
            for item in &m.program.items {
                if let Item::TopLevelStmt(Stmt::SetDecl { name, is_const: true, ty, value, .. }) = item {
                    self.top_consts.insert(qualify_name(&m.id, name), (value.clone(), ty.clone()));
                }
            }
        }
        let modules_snapshot = self.project.modules.clone();

        for m in &modules_snapshot {
            for item in &m.program.items {
                match item {
                    Item::Function(f) => {
                        let qname = qualify_name(&m.id, &f.name);
                        let sig = self.project.functions.get(&qname).cloned().unwrap();
                        if f.is_extern {
                            self.register_extern(
                                &sig.link_name,
                                sig.params.iter().map(|(_, t)| t.clone()).collect(),
                                sig.return_type.clone(),
                            );
                            continue;
                        }
                        let mut fb = FnBuilder::new(
                            qname,
                            sig.link_name.clone(),
                            sig.is_export,
                            sig.params.clone(),
                            sig.return_type.clone(),
                        );
                        fb.is_kernel = sig.is_kernel;
                        fb.is_driver = sig.is_driver;
                        fb.is_interrupt = sig.is_interrupt;
                        for stmt in &f.body {
                            self.lower_stmt(stmt, &m.id, &m.aliases, &mut fb)?;
                        }
                        if !fb.is_terminated() {
                            self.emit_deferred(&m.id, &m.aliases, &mut fb)?;
                        }
                        functions.push(fb.finish());
                    }
                    Item::TopLevelStmt(stmt) if m.id == self.project.entry_module_id => {
                        root_top_stmts.push(stmt.clone());
                    }
                    _ => {}
                }
            }
        }

        let has_entry_main = self.project.has_explicit_main || !root_top_stmts.is_empty();
        if !self.project.has_explicit_main && !root_top_stmts.is_empty() {
            let root_aliases = self
                .project
                .modules
                .iter()
                .find(|m| m.id == self.project.entry_module_id)
                .map(|m| m.aliases.clone())
                .unwrap_or_default();
            let mut fb = FnBuilder::new(
                "main".to_string(),
                "aero_user_main".to_string(),
                false,
                Vec::new(),
                Type::Void,
            );
            let root_mod = self.project.entry_module_id.clone();
            for stmt in &root_top_stmts {
                self.lower_stmt(stmt, &root_mod, &root_aliases, &mut fb)?;
            }
            if !fb.is_terminated() {
                self.emit_deferred(&root_mod, &root_aliases, &mut fb)?;
            }
            functions.push(fb.finish());
        }

        functions.extend(self.extra_functions);

        let ordered_structs = self
            .struct_order
            .into_iter()
            .filter_map(|k| self.structs.remove(&k))
            .collect();
        let mut extern_fns: Vec<IrExternFn> = self.externs.into_values().collect();
        extern_fns.sort_by(|a, b| a.link_name.cmp(&b.link_name));

        Ok(IrModule {
            structs: ordered_structs,
            string_constants: self.strings,
            extern_fns,
            functions,
            has_entry_main,
            uses_ui: self.project.uses_ui,
        })
    }

    fn intern_string(&mut self, s: &str) -> usize {
        if let Some(&id) = self.string_map.get(s) {
            return id;
        }
        let id = self.strings.len();
        self.strings.push(s.to_string());
        self.string_map.insert(s.to_string(), id);
        id
    }

    fn register_extern(&mut self, link_name: &str, params: Vec<Type>, ret_type: Type) {
        self.externs.entry(link_name.to_string()).or_insert(IrExternFn {
            link_name: link_name.to_string(),
            params,
            ret_type,
        });
    }

    fn lower_stmt(
        &mut self,
        stmt: &Stmt,
        mod_id: &str,
        aliases: &HashMap<String, String>,
        fb: &mut FnBuilder,
    ) -> Result<(), AeroError> {
        match stmt {
            Stmt::SetDecl { name, ty, value, .. } => {
                let explicit_ty = ty.as_ref().map(|te| self.resolve_type_expr_simple(te, mod_id));
                let (mut val_reg, val_ty) = if let (Some(Type::Array(ref elem_ty)), Expr::ArrayLit { elements, .. }) = (&explicit_ty, value) {
                    let mut lowered = Vec::with_capacity(elements.len());
                    for e in elements {
                        lowered.push(self.lower_expr(e, mod_id, aliases, fb)?);
                    }
                    let len_reg = fb.fresh_vreg();
                    fb.emit(IrInst::ConstInt { dst: len_reg, ty: Type::Int64, value: lowered.len() as i64 });
                    let arr_reg = fb.fresh_vreg();
                    fb.emit(IrInst::ArrayNew { dst: arr_reg, elem_ty: (**elem_ty).clone(), len: len_reg });
                    for (i, (vreg, vty)) in lowered.into_iter().enumerate() {
                        let idx_reg = fb.fresh_vreg();
                        fb.emit(IrInst::ConstInt { dst: idx_reg, ty: Type::Int64, value: i as i64 });
                        let vc = self.emit_cast_if_needed(vreg, &vty, elem_ty, fb);
                        fb.emit(IrInst::ArraySet { arr: arr_reg, index: idx_reg, val: vc, elem_ty: (**elem_ty).clone() });
                    }
                    (arr_reg, Type::Array(elem_ty.clone()))
                } else {
                    self.lower_expr(value, mod_id, aliases, fb)?
                };
                let target_ty = explicit_ty.unwrap_or_else(|| val_ty.clone());
                if let Type::Optional(ref inner_ty) = target_ty {
                    if !matches!(val_ty, Type::Optional(_)) {
                        let opt_ptr = fb.fresh_vreg();
                        fb.emit(IrInst::OptionalAlloc { dst: opt_ptr, inner_ty: (**inner_ty).clone() });
                        if val_ty == Type::Null {
                            fb.emit(IrInst::OptionalSetNone { opt_ptr, inner_ty: (**inner_ty).clone() });
                        } else {
                            let cv = self.emit_cast_if_needed(val_reg, &val_ty, inner_ty, fb);
                            fb.emit(IrInst::OptionalSetSome { opt_ptr, val: cv, inner_ty: (**inner_ty).clone() });
                        }
                        val_reg = opt_ptr;
                    }
                } else if target_ty != val_ty {
                    val_reg = self.emit_cast_if_needed(val_reg, &val_ty, &target_ty, fb);
                }
                if let Some((slot, existing_ty)) = fb.lookup_var(name) {
                    if let Type::Optional(ref inner_ty) = existing_ty {
                        if !matches!(val_ty, Type::Optional(_)) && !matches!(target_ty, Type::Optional(_)) {
                            let opt_ptr = fb.fresh_vreg();
                            fb.emit(IrInst::OptionalAlloc { dst: opt_ptr, inner_ty: (**inner_ty).clone() });
                            if val_ty == Type::Null {
                                fb.emit(IrInst::OptionalSetNone { opt_ptr, inner_ty: (**inner_ty).clone() });
                            } else {
                                let cv = self.emit_cast_if_needed(val_reg, &target_ty, inner_ty, fb);
                                fb.emit(IrInst::OptionalSetSome { opt_ptr, val: cv, inner_ty: (**inner_ty).clone() });
                            }
                            fb.emit(IrInst::Store { ptr: slot, val: opt_ptr, ty: existing_ty });
                            return Ok(());
                        }
                    }
                    let cast_reg = self.emit_cast_if_needed(val_reg, &target_ty, &existing_ty, fb);
                    fb.emit(IrInst::Store { ptr: slot, val: cast_reg, ty: existing_ty });
                } else {
                    let slot = fb.declare_var(name.clone(), target_ty.clone());
                    fb.emit(IrInst::Store { ptr: slot, val: val_reg, ty: target_ty });
                }
            }
            Stmt::Assign { target, op, value, span } => {
                let (rhs_reg, rhs_ty) = self.lower_expr(value, mod_id, aliases, fb)?;
                match target {
                    Expr::Ident(name, _) => {
                        let Some((slot, var_ty)) = fb.lookup_var(name) else {
                            return Err(AeroError::new(
                                "E001",
                                ErrorCategory::Semantic,
                                span.clone(),
                                format!("Undefined variable '{}'.", name),
                                "Declare the variable first with 'set'.",
                            ));
                        };
                        if let Type::Optional(ref inner_ty) = var_ty {
                            if *op == AssignOp::Assign && !matches!(rhs_ty, Type::Optional(_)) {
                                let opt_ptr = fb.fresh_vreg();
                                fb.emit(IrInst::OptionalAlloc { dst: opt_ptr, inner_ty: (**inner_ty).clone() });
                                if rhs_ty == Type::Null {
                                    fb.emit(IrInst::OptionalSetNone { opt_ptr, inner_ty: (**inner_ty).clone() });
                                } else {
                                    let cv = self.emit_cast_if_needed(rhs_reg, &rhs_ty, inner_ty, fb);
                                    fb.emit(IrInst::OptionalSetSome { opt_ptr, val: cv, inner_ty: (**inner_ty).clone() });
                                }
                                fb.emit(IrInst::Store { ptr: slot, val: opt_ptr, ty: var_ty });
                                return Ok(());
                            }
                        }
                        let final_val = self.apply_assign_op(slot, &var_ty, *op, rhs_reg, &rhs_ty, fb);
                        fb.emit(IrInst::Store { ptr: slot, val: final_val, ty: var_ty });
                    }
                    Expr::Index { object, index, .. } => {
                        let (arr_reg, arr_ty) = self.lower_expr(object, mod_id, aliases, fb)?;
                        let (idx_reg, idx_ty) = self.lower_expr(index, mod_id, aliases, fb)?;
                        let idx_i64 = self.emit_cast_if_needed(idx_reg, &idx_ty, &Type::Int64, fb);
                        let elem_ty = match arr_ty {
                            Type::Array(inner) => *inner,
                            _ => Type::Int64,
                        };
                        let val_cast = if *op == AssignOp::Assign {
                            self.emit_cast_if_needed(rhs_reg, &rhs_ty, &elem_ty, fb)
                        } else {
                            let cur = fb.fresh_vreg();
                            fb.emit(IrInst::ArrayGet { dst: cur, arr: arr_reg, index: idx_i64, elem_ty: elem_ty.clone() });
                            let rc = self.emit_cast_if_needed(rhs_reg, &rhs_ty, &elem_ty, fb);
                            let res = fb.fresh_vreg();
                            fb.emit(IrInst::BinOp {
                                dst: res,
                                op: assign_to_binop(*op),
                                lhs: cur,
                                rhs: rc,
                                ty: elem_ty.clone(),
                                cmp_operand_ty: elem_ty.clone(),
                            });
                            res
                        };
                        fb.emit(IrInst::ArraySet { arr: arr_reg, index: idx_i64, val: val_cast, elem_ty });
                    }
                    Expr::FieldAccess { object, field, .. } => {
                        let (obj_reg, obj_ty) = self.lower_expr(object, mod_id, aliases, fb)?;
                        if let Type::Struct(sname) = obj_ty {
                            if let Some(sdef) = self.structs.get(&sname).cloned() {
                                if let Some((fidx, (_, fty))) = sdef.fields.iter().enumerate().find(|(_, (n, _))| n == field) {
                                    let fptr = fb.fresh_vreg();
                                    fb.emit(IrInst::StructFieldPtr {
                                        dst: fptr,
                                        struct_ptr: obj_reg,
                                        struct_name: sdef.name.clone(),
                                        field_index: fidx,
                                    });
                                    let final_val = self.apply_assign_op(fptr, fty, *op, rhs_reg, &rhs_ty, fb);
                                    fb.emit(IrInst::Store { ptr: fptr, val: final_val, ty: fty.clone() });
                                }
                            }
                        }
                    }
                    Expr::Unary { op: UnaryOp::Deref, expr: ptr_expr, .. } => {
                        let (ptr_reg, ptr_ty) = self.lower_expr(ptr_expr, mod_id, aliases, fb)?;
                        let inner_ty = match ptr_ty {
                            Type::Pointer(t) | Type::Reference(t) => *t,
                            _ => Type::Int64,
                        };
                        let val_cast = self.emit_cast_if_needed(rhs_reg, &rhs_ty, &inner_ty, fb);
                        fb.emit(IrInst::Store { ptr: ptr_reg, val: val_cast, ty: inner_ty });
                    }
                    _ => {}
                }
            }
            Stmt::If { cond, then_body, else_ifs, else_body, .. } => {
                let merge_bb = fb.new_block("if_merge");
                let mut cur_cond = cond;
                let mut cur_then = then_body;

                let mut remaining_elifs = else_ifs.iter();
                loop {
                    let (creg, cty) = self.lower_expr(cur_cond, mod_id, aliases, fb)?;
                    let cbool = self.to_bool(creg, &cty, fb);
                    let then_bb = fb.new_block("if_then");
                    let next_bb = fb.new_block("if_next");
                    fb.terminate(Terminator::CondBr { cond: cbool, then_bb, else_bb: next_bb });

                    fb.switch_to(then_bb);
                    fb.scopes.push(HashMap::new());
                    for s in cur_then {
                        self.lower_stmt(s, mod_id, aliases, fb)?;
                    }
                    fb.scopes.pop();
                    if !fb.is_terminated() {
                        fb.terminate(Terminator::Br(merge_bb));
                    }

                    fb.switch_to(next_bb);
                    if let Some((ec, eb)) = remaining_elifs.next() {
                        cur_cond = ec;
                        cur_then = eb;
                    } else {
                        if let Some(eb) = else_body {
                            fb.scopes.push(HashMap::new());
                            for s in eb {
                                self.lower_stmt(s, mod_id, aliases, fb)?;
                            }
                            fb.scopes.pop();
                        }
                        if !fb.is_terminated() {
                            fb.terminate(Terminator::Br(merge_bb));
                        }
                        break;
                    }
                }
                fb.switch_to(merge_bb);
            }
            Stmt::Loop { count, var_name, body, .. } => {
                let (cnt_reg, cnt_ty) = self.lower_expr(count, mod_id, aliases, fb)?;
                let limit_reg = self.emit_cast_if_needed(cnt_reg, &cnt_ty, &Type::Int64, fb);

                fb.scopes.push(HashMap::new());
                let idx_name = var_name.clone().unwrap_or_else(|| format!("__loop_i_{}", fb.next_vreg));
                let idx_slot = fb.declare_var(idx_name, Type::Int64);
                let zero = fb.fresh_vreg();
                fb.emit(IrInst::ConstInt { dst: zero, ty: Type::Int64, value: 0 });
                fb.emit(IrInst::Store { ptr: idx_slot, val: zero, ty: Type::Int64 });

                let cond_bb = fb.new_block("loop_cond");
                let body_bb = fb.new_block("loop_body");
                let step_bb = fb.new_block("loop_step");
                let exit_bb = fb.new_block("loop_exit");

                fb.terminate(Terminator::Br(cond_bb));

                fb.switch_to(cond_bb);
                let cur_i = fb.fresh_vreg();
                fb.emit(IrInst::Load { dst: cur_i, ptr: idx_slot, ty: Type::Int64 });
                let cmp = fb.fresh_vreg();
                fb.emit(IrInst::BinOp {
                    dst: cmp,
                    op: IrBinOp::Lt,
                    lhs: cur_i,
                    rhs: limit_reg,
                    ty: Type::Bool,
                    cmp_operand_ty: Type::Int64,
                });
                fb.terminate(Terminator::CondBr { cond: cmp, then_bb: body_bb, else_bb: exit_bb });

                fb.switch_to(body_bb);
                fb.loop_stack.push((step_bb, exit_bb));
                for s in body {
                    self.lower_stmt(s, mod_id, aliases, fb)?;
                }
                fb.loop_stack.pop();
                if !fb.is_terminated() {
                    fb.terminate(Terminator::Br(step_bb));
                }

                fb.switch_to(step_bb);
                let i_val = fb.fresh_vreg();
                fb.emit(IrInst::Load { dst: i_val, ptr: idx_slot, ty: Type::Int64 });
                let one = fb.fresh_vreg();
                fb.emit(IrInst::ConstInt { dst: one, ty: Type::Int64, value: 1 });
                let next_i = fb.fresh_vreg();
                fb.emit(IrInst::BinOp {
                    dst: next_i,
                    op: IrBinOp::Add,
                    lhs: i_val,
                    rhs: one,
                    ty: Type::Int64,
                    cmp_operand_ty: Type::Int64,
                });
                fb.emit(IrInst::Store { ptr: idx_slot, val: next_i, ty: Type::Int64 });
                fb.terminate(Terminator::Br(cond_bb));

                fb.scopes.pop();
                fb.switch_to(exit_bb);
            }
            Stmt::While { cond, body, .. } => {
                let cond_bb = fb.new_block("while_cond");
                let body_bb = fb.new_block("while_body");
                let exit_bb = fb.new_block("while_exit");

                fb.terminate(Terminator::Br(cond_bb));

                fb.switch_to(cond_bb);
                let (creg, cty) = self.lower_expr(cond, mod_id, aliases, fb)?;
                let cbool = self.to_bool(creg, &cty, fb);
                fb.terminate(Terminator::CondBr { cond: cbool, then_bb: body_bb, else_bb: exit_bb });

                fb.switch_to(body_bb);
                fb.scopes.push(HashMap::new());
                fb.loop_stack.push((cond_bb, exit_bb));
                for s in body {
                    self.lower_stmt(s, mod_id, aliases, fb)?;
                }
                fb.loop_stack.pop();
                fb.scopes.pop();
                if !fb.is_terminated() {
                    fb.terminate(Terminator::Br(cond_bb));
                }

                fb.switch_to(exit_bb);
            }
            Stmt::ForRange { var_name, start, end, inclusive, step, body, .. } => {
                let (sreg, sty) = self.lower_expr(start, mod_id, aliases, fb)?;
                let (ereg, ety) = self.lower_expr(end, mod_id, aliases, fb)?;
                let start_i64 = self.emit_cast_if_needed(sreg, &sty, &Type::Int64, fb);
                let end_i64 = self.emit_cast_if_needed(ereg, &ety, &Type::Int64, fb);
                let step_i64 = if let Some(st_expr) = step {
                    let (strg, stty) = self.lower_expr(st_expr, mod_id, aliases, fb)?;
                    self.emit_cast_if_needed(strg, &stty, &Type::Int64, fb)
                } else {
                    let one = fb.fresh_vreg();
                    fb.emit(IrInst::ConstInt { dst: one, ty: Type::Int64, value: 1 });
                    one
                };
                let zero_cmp = fb.fresh_vreg();
                fb.emit(IrInst::ConstInt { dst: zero_cmp, ty: Type::Int64, value: 0 });
                let step_is_pos = fb.fresh_vreg();
                fb.emit(IrInst::BinOp {
                    dst: step_is_pos,
                    op: IrBinOp::GtEq,
                    lhs: step_i64,
                    rhs: zero_cmp,
                    ty: Type::Bool,
                    cmp_operand_ty: Type::Int64,
                });

                fb.scopes.push(HashMap::new());
                let idx_slot = fb.declare_var(var_name.clone(), Type::Int64);
                fb.emit(IrInst::Store { ptr: idx_slot, val: start_i64, ty: Type::Int64 });

                let cond_bb = fb.new_block("for_cond");
                let body_bb = fb.new_block("for_body");
                let step_bb = fb.new_block("for_step");
                let exit_bb = fb.new_block("for_exit");

                fb.terminate(Terminator::Br(cond_bb));
                fb.switch_to(cond_bb);
                let cur = fb.fresh_vreg();
                fb.emit(IrInst::Load { dst: cur, ptr: idx_slot, ty: Type::Int64 });
                let cmp_pos = fb.fresh_vreg();
                fb.emit(IrInst::BinOp {
                    dst: cmp_pos,
                    op: if *inclusive { IrBinOp::LtEq } else { IrBinOp::Lt },
                    lhs: cur,
                    rhs: end_i64,
                    ty: Type::Bool,
                    cmp_operand_ty: Type::Int64,
                });
                let cmp = if step.is_none() {
                    cmp_pos
                } else {
                    let cmp_neg = fb.fresh_vreg();
                    fb.emit(IrInst::BinOp {
                        dst: cmp_neg,
                        op: if *inclusive { IrBinOp::GtEq } else { IrBinOp::Gt },
                        lhs: cur,
                        rhs: end_i64,
                        ty: Type::Bool,
                        cmp_operand_ty: Type::Int64,
                    });
                    let pos_and = fb.fresh_vreg();
                    fb.emit(IrInst::BinOp {
                        dst: pos_and,
                        op: IrBinOp::And,
                        lhs: step_is_pos,
                        rhs: cmp_pos,
                        ty: Type::Bool,
                        cmp_operand_ty: Type::Bool,
                    });
                    let not_pos = fb.fresh_vreg();
                    fb.emit(IrInst::UnOp { dst: not_pos, op: IrUnOp::Not, src: step_is_pos, ty: Type::Bool });
                    let neg_and = fb.fresh_vreg();
                    fb.emit(IrInst::BinOp {
                        dst: neg_and,
                        op: IrBinOp::And,
                        lhs: not_pos,
                        rhs: cmp_neg,
                        ty: Type::Bool,
                        cmp_operand_ty: Type::Bool,
                    });
                    let combined = fb.fresh_vreg();
                    fb.emit(IrInst::BinOp {
                        dst: combined,
                        op: IrBinOp::Or,
                        lhs: pos_and,
                        rhs: neg_and,
                        ty: Type::Bool,
                        cmp_operand_ty: Type::Bool,
                    });
                    combined
                };
                fb.terminate(Terminator::CondBr { cond: cmp, then_bb: body_bb, else_bb: exit_bb });

                fb.switch_to(body_bb);
                fb.loop_stack.push((step_bb, exit_bb));
                for s in body {
                    self.lower_stmt(s, mod_id, aliases, fb)?;
                }
                fb.loop_stack.pop();
                if !fb.is_terminated() {
                    fb.terminate(Terminator::Br(step_bb));
                }

                fb.switch_to(step_bb);
                let iv = fb.fresh_vreg();
                fb.emit(IrInst::Load { dst: iv, ptr: idx_slot, ty: Type::Int64 });
                let next = fb.fresh_vreg();
                fb.emit(IrInst::BinOp {
                    dst: next,
                    op: IrBinOp::Add,
                    lhs: iv,
                    rhs: step_i64,
                    ty: Type::Int64,
                    cmp_operand_ty: Type::Int64,
                });
                fb.emit(IrInst::Store { ptr: idx_slot, val: next, ty: Type::Int64 });
                fb.terminate(Terminator::Br(cond_bb));

                fb.scopes.pop();
                fb.switch_to(exit_bb);
            }
            Stmt::Defer { body, .. } => {
                fb.defer_stack.push(body.clone());
            }
            Stmt::ForEach { var_name, iterable, body, .. } => {
                let (arr_reg, arr_ty) = self.lower_expr(iterable, mod_id, aliases, fb)?;
                let elem_ty = match arr_ty {
                    Type::Array(inner) => *inner,
                    _ => Type::Int64,
                };
                let len_reg = fb.fresh_vreg();
                fb.emit(IrInst::ArrayLen { dst: len_reg, arr: arr_reg });

                fb.scopes.push(HashMap::new());
                let idx_slot = fb.declare_var(format!("__fe_idx_{}", fb.next_vreg), Type::Int64);
                let item_slot = fb.declare_var(var_name.clone(), elem_ty.clone());
                let zero = fb.fresh_vreg();
                fb.emit(IrInst::ConstInt { dst: zero, ty: Type::Int64, value: 0 });
                fb.emit(IrInst::Store { ptr: idx_slot, val: zero, ty: Type::Int64 });

                let cond_bb = fb.new_block("foreach_cond");
                let body_bb = fb.new_block("foreach_body");
                let step_bb = fb.new_block("foreach_step");
                let exit_bb = fb.new_block("foreach_exit");

                fb.terminate(Terminator::Br(cond_bb));
                fb.switch_to(cond_bb);
                let cur_i = fb.fresh_vreg();
                fb.emit(IrInst::Load { dst: cur_i, ptr: idx_slot, ty: Type::Int64 });
                let cmp = fb.fresh_vreg();
                fb.emit(IrInst::BinOp {
                    dst: cmp,
                    op: IrBinOp::Lt,
                    lhs: cur_i,
                    rhs: len_reg,
                    ty: Type::Bool,
                    cmp_operand_ty: Type::Int64,
                });
                fb.terminate(Terminator::CondBr { cond: cmp, then_bb: body_bb, else_bb: exit_bb });

                fb.switch_to(body_bb);
                let elem_val = fb.fresh_vreg();
                fb.emit(IrInst::ArrayGet { dst: elem_val, arr: arr_reg, index: cur_i, elem_ty: elem_ty.clone() });
                fb.emit(IrInst::Store { ptr: item_slot, val: elem_val, ty: elem_ty });
                fb.loop_stack.push((step_bb, exit_bb));
                for s in body {
                    self.lower_stmt(s, mod_id, aliases, fb)?;
                }
                fb.loop_stack.pop();
                if !fb.is_terminated() {
                    fb.terminate(Terminator::Br(step_bb));
                }

                fb.switch_to(step_bb);
                let iv = fb.fresh_vreg();
                fb.emit(IrInst::Load { dst: iv, ptr: idx_slot, ty: Type::Int64 });
                let one = fb.fresh_vreg();
                fb.emit(IrInst::ConstInt { dst: one, ty: Type::Int64, value: 1 });
                let next = fb.fresh_vreg();
                fb.emit(IrInst::BinOp {
                    dst: next,
                    op: IrBinOp::Add,
                    lhs: iv,
                    rhs: one,
                    ty: Type::Int64,
                    cmp_operand_ty: Type::Int64,
                });
                fb.emit(IrInst::Store { ptr: idx_slot, val: next, ty: Type::Int64 });
                fb.terminate(Terminator::Br(cond_bb));

                fb.scopes.pop();
                fb.switch_to(exit_bb);
            }
            Stmt::Match { expr, arms, .. } => {
                let (val_reg, val_ty) = self.lower_expr(expr, mod_id, aliases, fb)?;
                let merge_bb = fb.new_block("match_merge");

                for arm in arms {
                    match &arm.pattern {
                        MatchPattern::Wildcard => {
                            fb.scopes.push(HashMap::new());
                            for s in &arm.body {
                                self.lower_stmt(s, mod_id, aliases, fb)?;
                            }
                            fb.scopes.pop();
                            if !fb.is_terminated() {
                                fb.terminate(Terminator::Br(merge_bb));
                            }
                            break;
                        }
                        pat => {
                            let cond_reg = self.lower_match_pattern(pat, val_reg, &val_ty, mod_id, fb);

                            let arm_bb = fb.new_block("match_arm");
                            let next_bb = fb.new_block("match_next");
                            fb.terminate(Terminator::CondBr { cond: cond_reg, then_bb: arm_bb, else_bb: next_bb });

                            fb.switch_to(arm_bb);
                            fb.scopes.push(HashMap::new());
                            for s in &arm.body {
                                self.lower_stmt(s, mod_id, aliases, fb)?;
                            }
                            fb.scopes.pop();
                            if !fb.is_terminated() {
                                fb.terminate(Terminator::Br(merge_bb));
                            }
                            fb.switch_to(next_bb);
                        }
                    }
                }
                if !fb.is_terminated() {
                    fb.terminate(Terminator::Br(merge_bb));
                }
                fb.switch_to(merge_bb);
            }
            Stmt::Return { value, .. } => {
                if let Some(expr) = value {
                    let (r, t) = self.lower_expr(expr, mod_id, aliases, fb)?;
                    let ret_ty = fb.ret_type.clone();
                    let mut cast_r = self.emit_cast_if_needed(r, &t, &ret_ty, fb);
                    // Escape-safe struct return: copy stack struct into heap allocation before returning
                    if let Type::Struct(ref sname) = ret_ty {
                        if let Some(sdef) = self.structs.get(sname).cloned() {
                            let heap_ptr = fb.fresh_vreg();
                            fb.emit(IrInst::StructHeapCopy {
                                dst: heap_ptr,
                                src_ptr: cast_r,
                                struct_name: sdef.name,
                            });
                            cast_r = heap_ptr;
                        }
                    }
                    self.emit_deferred(mod_id, aliases, fb)?;
                    fb.terminate(Terminator::Ret(Some((cast_r, ret_ty))));
                } else {
                    self.emit_deferred(mod_id, aliases, fb)?;
                    fb.terminate(Terminator::Ret(None));
                }
            }
            Stmt::Break(_) => {
                if let Some(&(_, break_bb)) = fb.loop_stack.last() {
                    fb.terminate(Terminator::Br(break_bb));
                }
            }
            Stmt::Continue(_) => {
                if let Some(&(cont_bb, _)) = fb.loop_stack.last() {
                    fb.terminate(Terminator::Br(cont_bb));
                }
            }
            Stmt::UnsafeBlock { body, .. } => {
                fb.scopes.push(HashMap::new());
                for s in body {
                    self.lower_stmt(s, mod_id, aliases, fb)?;
                }
                fb.scopes.pop();
            }
            Stmt::InlineAsm { template, .. } => {
                fb.emit(IrInst::InlineAsm { template: template.clone() });
            }
            Stmt::AddFile { path, .. } => {
                let (preg, _) = self.lower_expr(path, mod_id, aliases, fb)?;
                self.register_extern("aero_fs_add_file", vec![Type::String], Type::Bool);
                let dst = fb.fresh_vreg();
                fb.emit(IrInst::Call {
                    dst: Some(dst),
                    callee: "aero_fs_add_file".to_string(),
                    args: vec![(preg, Type::String)],
                    ret_ty: Type::Bool,
                });
            }
            Stmt::UiWindow { title, body, .. } => {
                let (treg, _) = self.lower_expr(title, mod_id, aliases, fb)?;
                self.register_extern("aero_ui_window_begin", vec![Type::String], Type::Void);
                self.register_extern("aero_ui_window_run", vec![], Type::Void);
                fb.emit(IrInst::Call {
                    dst: None,
                    callee: "aero_ui_window_begin".to_string(),
                    args: vec![(treg, Type::String)],
                    ret_ty: Type::Void,
                });
                fb.scopes.push(HashMap::new());
                for s in body {
                    self.lower_stmt(s, mod_id, aliases, fb)?;
                }
                fb.scopes.pop();
                fb.emit(IrInst::Call {
                    dst: None,
                    callee: "aero_ui_window_run".to_string(),
                    args: vec![],
                    ret_ty: Type::Void,
                });
            }
            Stmt::UiButton { label, on_click, .. } => {
                let (lreg, _) = self.lower_expr(label, mod_id, aliases, fb)?;
                let cb_id = self.ui_cb_counter;
                self.ui_cb_counter += 1;
                let cb_name = format!("aero_ui_cb_{}", cb_id);

                let mut cb_fb = FnBuilder::new(
                    cb_name.clone(),
                    cb_name.clone(),
                    false,
                    Vec::new(),
                    Type::Void,
                );
                for s in on_click {
                    self.lower_stmt(s, mod_id, aliases, &mut cb_fb)?;
                }
                self.extra_functions.push(cb_fb.finish());

                let fn_ptr = fb.fresh_vreg();
                fb.emit(IrInst::FnAddr { dst: fn_ptr, link_name: cb_name });
                self.register_extern("aero_ui_button", vec![Type::String, Type::Pointer(Box::new(Type::Void))], Type::Void);
                fb.emit(IrInst::Call {
                    dst: None,
                    callee: "aero_ui_button".to_string(),
                    args: vec![(lreg, Type::String), (fn_ptr, Type::Pointer(Box::new(Type::Void)))],
                    ret_ty: Type::Void,
                });
            }
            Stmt::ExprStmt(expr, _) => {
                if matches!(expr, Expr::IsQuery { .. }) {
                    // Standalone `is ...` statement prints `true` or `false` directly!
                    let (reg, ty) = self.lower_expr(expr, mod_id, aliases, fb)?;
                    self.emit_print_call(reg, &ty, true, fb);
                } else {
                    let _ = self.lower_expr(expr, mod_id, aliases, fb)?;
                }
            }
        }
        Ok(())
    }

    fn lower_expr(
        &mut self,
        expr: &Expr,
        mod_id: &str,
        aliases: &HashMap<String, String>,
        fb: &mut FnBuilder,
    ) -> Result<(VReg, Type), AeroError> {
        match expr {
            Expr::IntLit(v, _) => {
                let r = fb.fresh_vreg();
                fb.emit(IrInst::ConstInt { dst: r, ty: Type::Int64, value: *v });
                Ok((r, Type::Int64))
            }
            Expr::FloatLit(v, _) => {
                let r = fb.fresh_vreg();
                fb.emit(IrInst::ConstFloat { dst: r, ty: Type::Float64, value: *v });
                Ok((r, Type::Float64))
            }
            Expr::BoolLit(v, _) => {
                let r = fb.fresh_vreg();
                fb.emit(IrInst::ConstBool { dst: r, value: *v });
                Ok((r, Type::Bool))
            }
            Expr::CharLit(c, _) => {
                let r = fb.fresh_vreg();
                fb.emit(IrInst::ConstInt { dst: r, ty: Type::Char, value: *c as i64 });
                Ok((r, Type::Char))
            }
            Expr::StringLit(s, _) => {
                let sid = self.intern_string(s);
                let r = fb.fresh_vreg();
                fb.emit(IrInst::ConstString { dst: r, string_id: sid });
                Ok((r, Type::String))
            }
            Expr::NullLit(_) => {
                let r = fb.fresh_vreg();
                fb.emit(IrInst::ConstNull { dst: r });
                Ok((r, Type::Null))
            }
            Expr::InterpString { parts, .. } => {
                self.register_extern("aero_str_concat", vec![Type::String, Type::String], Type::String);
                let mut acc: Option<VReg> = None;
                for part in parts {
                    let (pr, pt) = self.lower_expr(part, mod_id, aliases, fb)?;
                    let sreg = self.convert_to_string(pr, &pt, fb);
                    acc = Some(if let Some(prev) = acc {
                        let d = fb.fresh_vreg();
                        fb.emit(IrInst::Call {
                            dst: Some(d),
                            callee: "aero_str_concat".to_string(),
                            args: vec![(prev, Type::String), (sreg, Type::String)],
                            ret_ty: Type::String,
                        });
                        d
                    } else {
                        sreg
                    });
                }
                let final_reg = acc.unwrap_or_else(|| {
                    let sid = self.intern_string("");
                    let r = fb.fresh_vreg();
                    fb.emit(IrInst::ConstString { dst: r, string_id: sid });
                    r
                });
                Ok((final_reg, Type::String))
            }
            Expr::NullCoalesce { expr, fallback, .. } => {
                let (ereg, ety) = self.lower_expr(expr, mod_id, aliases, fb)?;
                match ety {
                    Type::Optional(inner_ty) => {
                        let out_slot = fb.fresh_vreg();
                        fb.blocks[0].insts.insert(0, IrInst::Alloca { dst: out_slot, ty: (*inner_ty).clone() });

                        let has_val = fb.fresh_vreg();
                        fb.emit(IrInst::OptionalHasValue { dst: has_val, opt_ptr: ereg, inner_ty: (*inner_ty).clone() });

                        let some_bb = fb.new_block("opt_some");
                        let none_bb = fb.new_block("opt_none");
                        let merge_bb = fb.new_block("opt_merge");
                        fb.terminate(Terminator::CondBr { cond: has_val, then_bb: some_bb, else_bb: none_bb });

                        fb.switch_to(some_bb);
                        let v = fb.fresh_vreg();
                        fb.emit(IrInst::OptionalGetValue { dst: v, opt_ptr: ereg, inner_ty: (*inner_ty).clone() });
                        fb.emit(IrInst::Store { ptr: out_slot, val: v, ty: (*inner_ty).clone() });
                        fb.terminate(Terminator::Br(merge_bb));

                        fb.switch_to(none_bb);
                        let (freg, fty) = self.lower_expr(fallback, mod_id, aliases, fb)?;
                        let fcast = self.emit_cast_if_needed(freg, &fty, &inner_ty, fb);
                        fb.emit(IrInst::Store { ptr: out_slot, val: fcast, ty: (*inner_ty).clone() });
                        fb.terminate(Terminator::Br(merge_bb));

                        fb.switch_to(merge_bb);
                        let res = fb.fresh_vreg();
                        fb.emit(IrInst::Load { dst: res, ptr: out_slot, ty: (*inner_ty).clone() });
                        Ok((res, *inner_ty))
                    }
                    Type::Null => self.lower_expr(fallback, mod_id, aliases, fb),
                    other => Ok((ereg, other)),
                }
            }
            Expr::Ternary { cond, then_expr, else_expr, .. } => {
                let (creg, cty) = self.lower_expr(cond, mod_id, aliases, fb)?;
                let cbool = self.to_bool(creg, &cty, fb);
                let then_bb = fb.new_block("tern_then");
                let else_bb = fb.new_block("tern_else");
                let merge_bb = fb.new_block("tern_merge");
                fb.terminate(Terminator::CondBr { cond: cbool, then_bb, else_bb });

                fb.switch_to(then_bb);
                let (treg, tty) = self.lower_expr(then_expr, mod_id, aliases, fb)?;
                let then_end_bb = fb.current_bb;

                fb.switch_to(else_bb);
                let (ereg, ety) = self.lower_expr(else_expr, mod_id, aliases, fb)?;
                let res_ty = Type::common_numeric(&tty, &ety).unwrap_or_else(|| tty.clone());
                let out_slot = fb.fresh_vreg();
                fb.blocks[0].insts.insert(0, IrInst::Alloca { dst: out_slot, ty: res_ty.clone() });

                let ecast = self.emit_cast_if_needed(ereg, &ety, &res_ty, fb);
                fb.emit(IrInst::Store { ptr: out_slot, val: ecast, ty: res_ty.clone() });
                fb.terminate(Terminator::Br(merge_bb));

                fb.switch_to(then_end_bb);
                let tcast = self.emit_cast_if_needed(treg, &tty, &res_ty, fb);
                fb.emit(IrInst::Store { ptr: out_slot, val: tcast, ty: res_ty.clone() });
                fb.terminate(Terminator::Br(merge_bb));

                fb.switch_to(merge_bb);
                let res = fb.fresh_vreg();
                fb.emit(IrInst::Load { dst: res, ptr: out_slot, ty: res_ty.clone() });
                Ok((res, res_ty))
            }
            Expr::IsQuery { kind, negated, .. } => {
                let raw_bool = match kind {
                    IsQueryKind::Equal(lhs, rhs) => {
                        let (lreg, lty) = self.lower_expr(lhs, mod_id, aliases, fb)?;
                        let (rreg, rty) = self.lower_expr(rhs, mod_id, aliases, fb)?;
                        if lty == Type::String && rty == Type::String {
                            self.register_extern("aero_str_eq", vec![Type::String, Type::String], Type::Bool);
                            let d = fb.fresh_vreg();
                            fb.emit(IrInst::Call {
                                dst: Some(d),
                                callee: "aero_str_eq".to_string(),
                                args: vec![(lreg, Type::String), (rreg, Type::String)],
                                ret_ty: Type::Bool,
                            });
                            d
                        } else {
                            let common = Type::common_numeric(&lty, &rty).unwrap_or_else(|| lty.clone());
                            let lc = self.emit_cast_if_needed(lreg, &lty, &common, fb);
                            let rc = self.emit_cast_if_needed(rreg, &rty, &common, fb);
                            let d = fb.fresh_vreg();
                            fb.emit(IrInst::BinOp {
                                dst: d,
                                op: IrBinOp::Eq,
                                lhs: lc,
                                rhs: rc,
                                ty: Type::Bool,
                                cmp_operand_ty: common,
                            });
                            d
                        }
                    }
                    IsQueryKind::Truth(inner) => {
                        let (r, t) = self.lower_expr(inner, mod_id, aliases, fb)?;
                        self.to_bool(r, &t, fb)
                    }
                    IsQueryKind::Predicate { subject, predicate } => {
                        let (sreg, sty) = self.lower_expr(subject, mod_id, aliases, fb)?;
                        self.lower_is_predicate(sreg, &sty, predicate, fb)
                    }
                };
                if *negated {
                    let inv = fb.fresh_vreg();
                    fb.emit(IrInst::UnOp { dst: inv, op: IrUnOp::Not, src: raw_bool, ty: Type::Bool });
                    Ok((inv, Type::Bool))
                } else {
                    Ok((raw_bool, Type::Bool))
                }
            }
            Expr::Ident(name, span) => {
                if let Some((slot, ty)) = fb.lookup_var(name) {
                    let dst = fb.fresh_vreg();
                    fb.emit(IrInst::Load { dst, ptr: slot, ty: ty.clone() });
                    return Ok((dst, ty));
                }
                // Top-level `const` value inlined at zero runtime cost!
                let q_const = qualify_name(mod_id, name);
                if let Some((cexpr, cty_opt)) = self.top_consts.get(&q_const).cloned() {
                    let (cr, ct) = self.lower_expr(&cexpr, mod_id, aliases, fb)?;
                    if let Some(te) = cty_opt {
                        let target = self.resolve_type_expr_simple(&te, mod_id);
                        let cast = self.emit_cast_if_needed(cr, &ct, &target, fb);
                        return Ok((cast, target));
                    }
                    return Ok((cr, ct));
                }
                // First-class function reference (e.g. `set f = add` or `thread.spawn(worker)`)
                let q = qualify_name(mod_id, name);
                if let Some(sig) = self.project.functions.get(&q).cloned() {
                    let r = fb.fresh_vreg();
                    fb.emit(IrInst::FnAddr { dst: r, link_name: sig.link_name });
                    return Ok((
                        r,
                        Type::Function {
                            params: sig.params.into_iter().map(|(_, t)| t).collect(),
                            ret: Box::new(sig.return_type),
                        },
                    ));
                }
                if let Some(target_mod) = aliases.get(name) {
                    let r = fb.fresh_vreg();
                    fb.emit(IrInst::ConstNull { dst: r });
                    return Ok((r, Type::Module(target_mod.clone())));
                }
                if aero_semantic::is_known_std_namespace(name) {
                    let r = fb.fresh_vreg();
                    fb.emit(IrInst::ConstNull { dst: r });
                    return Ok((r, Type::StdNamespace(name.clone())));
                }
                Err(AeroError::new(
                    "E001",
                    ErrorCategory::Semantic,
                    span.clone(),
                    format!("Undefined identifier '{}'.", name),
                    "Check variable or module name.",
                ))
            }
            Expr::Binary { op, left, right, .. } => {
                // True short-circuit evaluation for logical `&&` and `||`
                if matches!(op, BinaryOp::And | BinaryOp::Or) {
                    let res_slot = fb.fresh_vreg();
                    fb.blocks[0].insts.insert(0, IrInst::Alloca { dst: res_slot, ty: Type::Bool });
                    let (lreg, lty) = self.lower_expr(left, mod_id, aliases, fb)?;
                    let lbool = self.to_bool(lreg, &lty, fb);
                    fb.emit(IrInst::Store { ptr: res_slot, val: lbool, ty: Type::Bool });
                    let rhs_bb = fb.new_block("sc_rhs");
                    let merge_bb = fb.new_block("sc_merge");
                    if *op == BinaryOp::And {
                        fb.terminate(Terminator::CondBr { cond: lbool, then_bb: rhs_bb, else_bb: merge_bb });
                    } else {
                        fb.terminate(Terminator::CondBr { cond: lbool, then_bb: merge_bb, else_bb: rhs_bb });
                    }
                    fb.switch_to(rhs_bb);
                    let (rreg, rty) = self.lower_expr(right, mod_id, aliases, fb)?;
                    let rbool = self.to_bool(rreg, &rty, fb);
                    fb.emit(IrInst::Store { ptr: res_slot, val: rbool, ty: Type::Bool });
                    if !fb.is_terminated() {
                        fb.terminate(Terminator::Br(merge_bb));
                    }
                    fb.switch_to(merge_bb);
                    let dst = fb.fresh_vreg();
                    fb.emit(IrInst::Load { dst, ptr: res_slot, ty: Type::Bool });
                    return Ok((dst, Type::Bool));
                }

                let (lreg, lty) = self.lower_expr(left, mod_id, aliases, fb)?;
                let (rreg, rty) = self.lower_expr(right, mod_id, aliases, fb)?;

                // Handle `opt == null` / `opt != null` via OptionalHasValue instead of pointer comparison!
                if matches!(op, BinaryOp::Eq | BinaryOp::Neq) {
                    let opt_pair = match (&lty, &rty) {
                        (Type::Optional(inner), Type::Null) => Some((lreg, inner.as_ref().clone())),
                        (Type::Null, Type::Optional(inner)) => Some((rreg, inner.as_ref().clone())),
                        _ => None,
                    };
                    if let Some((opt_ptr, inner_ty)) = opt_pair {
                        let has_v = fb.fresh_vreg();
                        fb.emit(IrInst::OptionalHasValue { dst: has_v, opt_ptr, inner_ty });
                        if *op == BinaryOp::Eq {
                            let inv = fb.fresh_vreg();
                            fb.emit(IrInst::UnOp { dst: inv, op: IrUnOp::Not, src: has_v, ty: Type::Bool });
                            return Ok((inv, Type::Bool));
                        }
                        return Ok((has_v, Type::Bool));
                    }
                }

                if *op == BinaryOp::Add && lty == Type::String && rty == Type::String {
                    self.register_extern("aero_str_concat", vec![Type::String, Type::String], Type::String);
                    let dst = fb.fresh_vreg();
                    fb.emit(IrInst::Call {
                        dst: Some(dst),
                        callee: "aero_str_concat".to_string(),
                        args: vec![(lreg, Type::String), (rreg, Type::String)],
                        ret_ty: Type::String,
                    });
                    return Ok((dst, Type::String));
                }

                if matches!(op, BinaryOp::Eq | BinaryOp::Neq) && lty == Type::String && rty == Type::String {
                    self.register_extern("aero_str_eq", vec![Type::String, Type::String], Type::Bool);
                    let eq_res = fb.fresh_vreg();
                    fb.emit(IrInst::Call {
                        dst: Some(eq_res),
                        callee: "aero_str_eq".to_string(),
                        args: vec![(lreg, Type::String), (rreg, Type::String)],
                        ret_ty: Type::Bool,
                    });
                    if *op == BinaryOp::Neq {
                        let inv = fb.fresh_vreg();
                        fb.emit(IrInst::UnOp { dst: inv, op: IrUnOp::Not, src: eq_res, ty: Type::Bool });
                        return Ok((inv, Type::Bool));
                    }
                    return Ok((eq_res, Type::Bool));
                }

                if *op == BinaryOp::Pow {
                    let common = Type::common_numeric(&lty, &rty).unwrap_or(Type::Float64);
                    if common.is_float() {
                        let lc = self.emit_cast_if_needed(lreg, &lty, &Type::Float64, fb);
                        let rc = self.emit_cast_if_needed(rreg, &rty, &Type::Float64, fb);
                        self.register_extern("aero_math_pow", vec![Type::Float64, Type::Float64], Type::Float64);
                        let dst = fb.fresh_vreg();
                        fb.emit(IrInst::Call {
                            dst: Some(dst),
                            callee: "aero_math_pow".to_string(),
                            args: vec![(lc, Type::Float64), (rc, Type::Float64)],
                            ret_ty: Type::Float64,
                        });
                        return Ok((dst, Type::Float64));
                    } else {
                        let lc = self.emit_cast_if_needed(lreg, &lty, &Type::Int64, fb);
                        let rc = self.emit_cast_if_needed(rreg, &rty, &Type::Int64, fb);
                        self.register_extern("aero_math_pow_i64", vec![Type::Int64, Type::Int64], Type::Int64);
                        let dst = fb.fresh_vreg();
                        fb.emit(IrInst::Call {
                            dst: Some(dst),
                            callee: "aero_math_pow_i64".to_string(),
                            args: vec![(lc, Type::Int64), (rc, Type::Int64)],
                            ret_ty: Type::Int64,
                        });
                        return Ok((dst, Type::Int64));
                    }
                }

                let common = Type::common_numeric(&lty, &rty).unwrap_or_else(|| lty.clone());
                let lc = self.emit_cast_if_needed(lreg, &lty, &common, fb);
                let rc = self.emit_cast_if_needed(rreg, &rty, &common, fb);

                let (ir_op, res_ty) = match op {
                    BinaryOp::Add => (IrBinOp::Add, common.clone()),
                    BinaryOp::Sub => (IrBinOp::Sub, common.clone()),
                    BinaryOp::Mul => (IrBinOp::Mul, common.clone()),
                    BinaryOp::Div => (IrBinOp::Div, common.clone()),
                    BinaryOp::Mod => (IrBinOp::Mod, common.clone()),
                    BinaryOp::Pow => unreachable!(),
                    BinaryOp::Eq => (IrBinOp::Eq, Type::Bool),
                    BinaryOp::Neq => (IrBinOp::Neq, Type::Bool),
                    BinaryOp::Lt => (IrBinOp::Lt, Type::Bool),
                    BinaryOp::LtEq => (IrBinOp::LtEq, Type::Bool),
                    BinaryOp::Gt => (IrBinOp::Gt, Type::Bool),
                    BinaryOp::GtEq => (IrBinOp::GtEq, Type::Bool),
                    BinaryOp::And => (IrBinOp::And, Type::Bool),
                    BinaryOp::Or => (IrBinOp::Or, Type::Bool),
                    BinaryOp::BitAnd => (IrBinOp::BitAnd, common.clone()),
                    BinaryOp::BitOr => (IrBinOp::BitOr, common.clone()),
                    BinaryOp::BitXor => (IrBinOp::BitXor, common.clone()),
                    BinaryOp::Shl => (IrBinOp::Shl, common.clone()),
                    BinaryOp::Shr => (IrBinOp::Shr, common.clone()),
                };

                let (final_l, final_r, cmp_ty) = if matches!(ir_op, IrBinOp::And | IrBinOp::Or) {
                    (self.to_bool(lreg, &lty, fb), self.to_bool(rreg, &rty, fb), Type::Bool)
                } else {
                    (lc, rc, common)
                };

                let dst = fb.fresh_vreg();
                fb.emit(IrInst::BinOp {
                    dst,
                    op: ir_op,
                    lhs: final_l,
                    rhs: final_r,
                    ty: res_ty.clone(),
                    cmp_operand_ty: cmp_ty,
                });
                Ok((dst, res_ty))
            }
            Expr::Unary { op, expr, .. } => match op {
                UnaryOp::Neg => {
                    let (r, t) = self.lower_expr(expr, mod_id, aliases, fb)?;
                    let dst = fb.fresh_vreg();
                    fb.emit(IrInst::UnOp { dst, op: IrUnOp::Neg, src: r, ty: t.clone() });
                    Ok((dst, t))
                }
                UnaryOp::Not => {
                    let (r, t) = self.lower_expr(expr, mod_id, aliases, fb)?;
                    let b = self.to_bool(r, &t, fb);
                    let dst = fb.fresh_vreg();
                    fb.emit(IrInst::UnOp { dst, op: IrUnOp::Not, src: b, ty: Type::Bool });
                    Ok((dst, Type::Bool))
                }
                UnaryOp::BitNot => {
                    let (r, t) = self.lower_expr(expr, mod_id, aliases, fb)?;
                    let dst = fb.fresh_vreg();
                    fb.emit(IrInst::UnOp { dst, op: IrUnOp::BitNot, src: r, ty: t.clone() });
                    Ok((dst, t))
                }
                UnaryOp::AddrOf => {
                    if let Expr::Ident(name, _) = expr.as_ref() {
                        if let Some((slot, ty)) = fb.lookup_var(name) {
                            return Ok((slot, Type::Pointer(Box::new(ty))));
                        }
                    }
                    let (r, t) = self.lower_expr(expr, mod_id, aliases, fb)?;
                    let slot = fb.fresh_vreg();
                    fb.emit(IrInst::Alloca { dst: slot, ty: t.clone() });
                    fb.emit(IrInst::Store { ptr: slot, val: r, ty: t.clone() });
                    Ok((slot, Type::Pointer(Box::new(t))))
                }
                UnaryOp::Deref => {
                    let (r, t) = self.lower_expr(expr, mod_id, aliases, fb)?;
                    let inner = match t {
                        Type::Pointer(x) | Type::Reference(x) => *x,
                        _ => Type::Int64,
                    };
                    let dst = fb.fresh_vreg();
                    fb.emit(IrInst::Load { dst, ptr: r, ty: inner.clone() });
                    Ok((dst, inner))
                }
            },
            Expr::Call { callee, type_args: _, args, span } => {
                // Builtin `print(...)`, `len(...)`, `array_new(...)`, `is_null(...)`, `has_value(...)`
                if let Expr::Ident(name, _) = callee.as_ref() {
                    if name == "print" {
                        for (idx, a) in args.iter().enumerate() {
                            let (areg, aty) = self.lower_expr(a, mod_id, aliases, fb)?;
                            let is_last = idx + 1 == args.len();
                            self.emit_print_call(areg, &aty, is_last, fb);
                        }
                        if args.is_empty() {
                            let sid = self.intern_string("");
                            let sreg = fb.fresh_vreg();
                            fb.emit(IrInst::ConstString { dst: sreg, string_id: sid });
                            self.emit_print_call(sreg, &Type::String, true, fb);
                        }
                        let dummy = fb.fresh_vreg();
                        return Ok((dummy, Type::Void));
                    }
                    if name == "len" && args.len() == 1 {
                        let (areg, aty) = self.lower_expr(&args[0], mod_id, aliases, fb)?;
                        return self.emit_len(areg, &aty, fb);
                    }
                    if name == "array_new" && args.len() == 1 {
                        let (lreg, lty) = self.lower_expr(&args[0], mod_id, aliases, fb)?;
                        let len_i64 = self.emit_cast_if_needed(lreg, &lty, &Type::Int64, fb);
                        let dst = fb.fresh_vreg();
                        fb.emit(IrInst::ArrayNew { dst, elem_ty: Type::Int64, len: len_i64 });
                        return Ok((dst, Type::Array(Box::new(Type::Int64))));
                    }
                    if (name == "is_null" || name == "has_value") && args.len() == 1 {
                        let (areg, aty) = self.lower_expr(&args[0], mod_id, aliases, fb)?;
                        let has_v = match aty {
                            Type::Optional(inner) => {
                                let hv = fb.fresh_vreg();
                                fb.emit(IrInst::OptionalHasValue { dst: hv, opt_ptr: areg, inner_ty: *inner });
                                hv
                            }
                            Type::Null => {
                                let hv = fb.fresh_vreg();
                                fb.emit(IrInst::ConstBool { dst: hv, value: false });
                                hv
                            }
                            Type::Pointer(_) | Type::String => {
                                let np = fb.fresh_vreg();
                                fb.emit(IrInst::ConstNull { dst: np });
                                let hv = fb.fresh_vreg();
                                fb.emit(IrInst::BinOp {
                                    dst: hv,
                                    op: IrBinOp::Neq,
                                    lhs: areg,
                                    rhs: np,
                                    ty: Type::Bool,
                                    cmp_operand_ty: aty,
                                });
                                hv
                            }
                            _ => {
                                let hv = fb.fresh_vreg();
                                fb.emit(IrInst::ConstBool { dst: hv, value: true });
                                hv
                            }
                        };
                        if name == "is_null" {
                            let inv = fb.fresh_vreg();
                            fb.emit(IrInst::UnOp { dst: inv, op: IrUnOp::Not, src: has_v, ty: Type::Bool });
                            return Ok((inv, Type::Bool));
                        }
                        return Ok((has_v, Type::Bool));
                    }
                    if name == "input" && args.len() <= 1 {
                        let preg = if args.len() == 1 {
                            let (r, t) = self.lower_expr(&args[0], mod_id, aliases, fb)?;
                            self.convert_to_string(r, &t, fb)
                        } else {
                            let sid = self.intern_string("");
                            let r = fb.fresh_vreg();
                            fb.emit(IrInst::ConstString { dst: r, string_id: sid });
                            r
                        };
                        self.register_extern("aero_sys_read_line", vec![Type::String], Type::String);
                        let d = fb.fresh_vreg();
                        fb.emit(IrInst::Call {
                            dst: Some(d),
                            callee: "aero_sys_read_line".to_string(),
                            args: vec![(preg, Type::String)],
                            ret_ty: Type::String,
                        });
                        return Ok((d, Type::String));
                    }
                    if name == "typeof" && args.len() == 1 {
                        let (_, aty) = self.lower_expr(&args[0], mod_id, aliases, fb)?;
                        let sid = self.intern_string(&format!("{}", aty));
                        let r = fb.fresh_vreg();
                        fb.emit(IrInst::ConstString { dst: r, string_id: sid });
                        return Ok((r, Type::String));
                    }
                    if name == "assert" && (args.len() == 1 || args.len() == 2) {
                        let (cr, ct) = self.lower_expr(&args[0], mod_id, aliases, fb)?;
                        let cb = self.to_bool(cr, &ct, fb);
                        let mreg = if args.len() == 2 {
                            let (mr, mt) = self.lower_expr(&args[1], mod_id, aliases, fb)?;
                            self.convert_to_string(mr, &mt, fb)
                        } else {
                            let sid = self.intern_string("Assertion failed");
                            let r = fb.fresh_vreg();
                            fb.emit(IrInst::ConstString { dst: r, string_id: sid });
                            r
                        };
                        self.register_extern("aero_debug_assert", vec![Type::Bool, Type::String], Type::Void);
                        fb.emit(IrInst::Call {
                            dst: None,
                            callee: "aero_debug_assert".to_string(),
                            args: vec![(cb, Type::Bool), (mreg, Type::String)],
                            ret_ty: Type::Void,
                        });
                        let dummy = fb.fresh_vreg();
                        return Ok((dummy, Type::Void));
                    }
                    if (name == "min" || name == "max") && args.len() == 2 {
                        let (r0, t0) = self.lower_expr(&args[0], mod_id, aliases, fb)?;
                        let (r1, t1) = self.lower_expr(&args[1], mod_id, aliases, fb)?;
                        let common = Type::common_numeric(&t0, &t1).unwrap_or(Type::Int64);
                        if common.is_float() {
                            let a = self.emit_cast_if_needed(r0, &t0, &Type::Float64, fb);
                            let b = self.emit_cast_if_needed(r1, &t1, &Type::Float64, fb);
                            let callee = if name == "min" { "aero_math_min" } else { "aero_math_max" };
                            self.register_extern(callee, vec![Type::Float64, Type::Float64], Type::Float64);
                            let d = fb.fresh_vreg();
                            fb.emit(IrInst::Call { dst: Some(d), callee: callee.into(), args: vec![(a, Type::Float64), (b, Type::Float64)], ret_ty: Type::Float64 });
                            return Ok((d, Type::Float64));
                        } else {
                            let a = self.emit_cast_if_needed(r0, &t0, &Type::Int64, fb);
                            let b = self.emit_cast_if_needed(r1, &t1, &Type::Int64, fb);
                            let callee = if name == "min" { "aero_math_min_i64" } else { "aero_math_max_i64" };
                            self.register_extern(callee, vec![Type::Int64, Type::Int64], Type::Int64);
                            let d = fb.fresh_vreg();
                            fb.emit(IrInst::Call { dst: Some(d), callee: callee.into(), args: vec![(a, Type::Int64), (b, Type::Int64)], ret_ty: Type::Int64 });
                            return Ok((d, Type::Int64));
                        }
                    }
                    if name == "abs" && args.len() == 1 {
                        let (r0, t0) = self.lower_expr(&args[0], mod_id, aliases, fb)?;
                        if t0.is_float() {
                            let a = self.emit_cast_if_needed(r0, &t0, &Type::Float64, fb);
                            self.register_extern("aero_math_abs", vec![Type::Float64], Type::Float64);
                            let d = fb.fresh_vreg();
                            fb.emit(IrInst::Call { dst: Some(d), callee: "aero_math_abs".into(), args: vec![(a, Type::Float64)], ret_ty: Type::Float64 });
                            return Ok((d, Type::Float64));
                        } else {
                            let a = self.emit_cast_if_needed(r0, &t0, &Type::Int64, fb);
                            self.register_extern("aero_math_abs_i64", vec![Type::Int64], Type::Int64);
                            let d = fb.fresh_vreg();
                            fb.emit(IrInst::Call { dst: Some(d), callee: "aero_math_abs_i64".into(), args: vec![(a, Type::Int64)], ret_ty: Type::Int64 });
                            return Ok((d, Type::Int64));
                        }
                    }
                    // Bare-metal Volatile MMIO intrinsics (`poke8/16/32/64`, `peek8/16/32/64`)
                    if matches!(name.as_str(), "poke8" | "poke16" | "poke32" | "poke64") && args.len() == 2 {
                        let (ar, at) = self.lower_expr(&args[0], mod_id, aliases, fb)?;
                        let (vr, vt) = self.lower_expr(&args[1], mod_id, aliases, fb)?;
                        let addr = self.emit_cast_if_needed(ar, &at, &Type::UInt64, fb);
                        let target_ty = match name.as_str() {
                            "poke8" => Type::UInt8,
                            "poke16" => Type::UInt16,
                            "poke32" => Type::UInt32,
                            _ => Type::UInt64,
                        };
                        let val = self.emit_cast_if_needed(vr, &vt, &target_ty, fb);
                        fb.emit(IrInst::VolatileStore { addr, val, ty: target_ty });
                        let dummy = fb.fresh_vreg();
                        return Ok((dummy, Type::Void));
                    }
                    if matches!(name.as_str(), "peek8" | "peek16" | "peek32" | "peek64") && args.len() == 1 {
                        let (ar, at) = self.lower_expr(&args[0], mod_id, aliases, fb)?;
                        let addr = self.emit_cast_if_needed(ar, &at, &Type::UInt64, fb);
                        let target_ty = match name.as_str() {
                            "peek8" => Type::UInt8,
                            "peek16" => Type::UInt16,
                            "peek32" => Type::UInt32,
                            _ => Type::UInt64,
                        };
                        let dst = fb.fresh_vreg();
                        fb.emit(IrInst::VolatileLoad { dst, addr, ty: target_ty.clone() });
                        return Ok((dst, target_ty));
                    }
                }

                // Module, stdlib, or method call: `obj.method(...)`
                if let Expr::FieldAccess { object, field, .. } = callee.as_ref() {
                    if let Expr::Ident(obj_name, _) = object.as_ref() {
                        if let Some(target_mod) = aliases.get(obj_name).cloned() {
                            let q = qualify_name(&target_mod, field);
                            if let Some(sig) = self.project.functions.get(&q).cloned() {
                                return self.emit_user_call(&sig, args, mod_id, aliases, fb);
                            }
                        }
                        if aero_semantic::is_known_std_namespace(obj_name) && fb.lookup_var(obj_name).is_none() {
                            return self.lower_std_call(obj_name, field, args, mod_id, aliases, fb, span);
                        }
                    }

                    // Instance method on Array or String
                    let (oreg, oty) = self.lower_expr(object, mod_id, aliases, fb)?;
                    match oty {
                        Type::Array(elem_ty) => match field.as_str() {
                            "len" => {
                                let dst = fb.fresh_vreg();
                                fb.emit(IrInst::ArrayLen { dst, arr: oreg });
                                return Ok((dst, Type::Int64));
                            }
                            "is_empty" => {
                                let len_r = fb.fresh_vreg();
                                fb.emit(IrInst::ArrayLen { dst: len_r, arr: oreg });
                                let zero = fb.fresh_vreg();
                                fb.emit(IrInst::ConstInt { dst: zero, ty: Type::Int64, value: 0 });
                                let cmp = fb.fresh_vreg();
                                fb.emit(IrInst::BinOp { dst: cmp, op: IrBinOp::Eq, lhs: len_r, rhs: zero, ty: Type::Bool, cmp_operand_ty: Type::Int64 });
                                return Ok((cmp, Type::Bool));
                            }
                            "push" if args.len() == 1 => {
                                let (vreg, vty) = self.lower_expr(&args[0], mod_id, aliases, fb)?;
                                let vc = self.emit_cast_if_needed(vreg, &vty, &elem_ty, fb);
                                fb.emit(IrInst::ArrayPush { arr: oreg, val: vc, elem_ty: *elem_ty });
                                let dummy = fb.fresh_vreg();
                                return Ok((dummy, Type::Void));
                            }
                            "first" => {
                                let zero = fb.fresh_vreg();
                                fb.emit(IrInst::ConstInt { dst: zero, ty: Type::Int64, value: 0 });
                                let dst = fb.fresh_vreg();
                                fb.emit(IrInst::ArrayGet { dst, arr: oreg, index: zero, elem_ty: (*elem_ty).clone() });
                                return Ok((dst, *elem_ty));
                            }
                            "last" => {
                                let len_r = fb.fresh_vreg();
                                fb.emit(IrInst::ArrayLen { dst: len_r, arr: oreg });
                                let one = fb.fresh_vreg();
                                fb.emit(IrInst::ConstInt { dst: one, ty: Type::Int64, value: 1 });
                                let idx = fb.fresh_vreg();
                                fb.emit(IrInst::BinOp { dst: idx, op: IrBinOp::Sub, lhs: len_r, rhs: one, ty: Type::Int64, cmp_operand_ty: Type::Int64 });
                                let dst = fb.fresh_vreg();
                                fb.emit(IrInst::ArrayGet { dst, arr: oreg, index: idx, elem_ty: (*elem_ty).clone() });
                                return Ok((dst, *elem_ty));
                            }
                            "pop" => {
                                let ptr_ty = Type::Pointer(Box::new(Type::Void));
                                let (callee, ret_t) = match elem_ty.as_ref() {
                                    Type::Float64 | Type::Float32 => ("aero_arr_pop_f64", Type::Float64),
                                    Type::Int32 | Type::UInt32 => ("aero_arr_pop_i32", Type::Int32),
                                    Type::String | Type::Pointer(_) | Type::Struct(_) => ("aero_arr_pop_ptr", ptr_ty.clone()),
                                    _ => ("aero_arr_pop_i64", Type::Int64),
                                };
                                self.register_extern(callee, vec![ptr_ty.clone()], ret_t.clone());
                                let d = fb.fresh_vreg();
                                fb.emit(IrInst::Call { dst: Some(d), callee: callee.into(), args: vec![(oreg, ptr_ty)], ret_ty: ret_t.clone() });
                                let c = self.emit_cast_if_needed(d, &ret_t, &elem_ty, fb);
                                return Ok((c, *elem_ty));
                            }
                            "clear" => {
                                let ptr_ty = Type::Pointer(Box::new(Type::Void));
                                self.register_extern("aero_arr_clear", vec![ptr_ty.clone()], Type::Void);
                                fb.emit(IrInst::Call { dst: None, callee: "aero_arr_clear".into(), args: vec![(oreg, ptr_ty)], ret_ty: Type::Void });
                                let dummy = fb.fresh_vreg();
                                return Ok((dummy, Type::Void));
                            }
                            "reverse" => {
                                let ptr_ty = Type::Pointer(Box::new(Type::Void));
                                let esz = (elem_ty.bit_width() / 8).max(1) as i64;
                                let sz_r = fb.fresh_vreg();
                                fb.emit(IrInst::ConstInt { dst: sz_r, ty: Type::Int64, value: esz });
                                self.register_extern("aero_arr_reverse", vec![ptr_ty.clone(), Type::Int64], Type::Void);
                                fb.emit(IrInst::Call { dst: None, callee: "aero_arr_reverse".into(), args: vec![(oreg, ptr_ty), (sz_r, Type::Int64)], ret_ty: Type::Void });
                                let dummy = fb.fresh_vreg();
                                return Ok((dummy, Type::Void));
                            }
                            "contains" if args.len() == 1 => {
                                let (vreg, vty) = self.lower_expr(&args[0], mod_id, aliases, fb)?;
                                let ptr_ty = Type::Pointer(Box::new(Type::Void));
                                let (callee, arg_r, arg_t) = match elem_ty.as_ref() {
                                    Type::String => ("aero_arr_contains_str", vreg, Type::String),
                                    Type::Int32 | Type::UInt32 => {
                                        let vc = self.emit_cast_if_needed(vreg, &vty, &Type::Int32, fb);
                                        ("aero_arr_contains_i32", vc, Type::Int32)
                                    }
                                    Type::Float64 | Type::Float32 => {
                                        let vc = self.emit_cast_if_needed(vreg, &vty, &Type::Float64, fb);
                                        ("aero_arr_contains_f64", vc, Type::Float64)
                                    }
                                    _ => {
                                        let vc = self.emit_cast_if_needed(vreg, &vty, &Type::Int64, fb);
                                        ("aero_arr_contains_i64", vc, Type::Int64)
                                    }
                                };
                                self.register_extern(callee, vec![ptr_ty.clone(), arg_t.clone()], Type::Bool);
                                let d = fb.fresh_vreg();
                                fb.emit(IrInst::Call { dst: Some(d), callee: callee.into(), args: vec![(oreg, ptr_ty), (arg_r, arg_t)], ret_ty: Type::Bool });
                                return Ok((d, Type::Bool));
                            }
                            _ => {}
                        },
                        Type::String => match field.as_str() {
                            "len" => return self.emit_len(oreg, &Type::String, fb),
                            "is_empty" => {
                                let (lr, _) = self.emit_len(oreg, &Type::String, fb)?;
                                let z = fb.fresh_vreg();
                                fb.emit(IrInst::ConstInt { dst: z, ty: Type::Int64, value: 0 });
                                let c = fb.fresh_vreg();
                                fb.emit(IrInst::BinOp { dst: c, op: IrBinOp::Eq, lhs: lr, rhs: z, ty: Type::Bool, cmp_operand_ty: Type::Int64 });
                                return Ok((c, Type::Bool));
                            }
                            "upper" | "lower" | "trim" | "pop_char" | "reverse" => {
                                let callee = match field.as_str() {
                                    "upper" => "aero_str_upper",
                                    "lower" => "aero_str_lower",
                                    "trim" => "aero_str_trim",
                                    "pop_char" => "aero_str_pop_char",
                                    _ => "aero_str_reverse",
                                };
                                self.register_extern(callee, vec![Type::String], Type::String);
                                let d = fb.fresh_vreg();
                                fb.emit(IrInst::Call { dst: Some(d), callee: callee.into(), args: vec![(oreg, Type::String)], ret_ty: Type::String });
                                return Ok((d, Type::String));
                            }
                            "to_int" => {
                                self.register_extern("aero_str_to_i64", vec![Type::String], Type::Int64);
                                let d = fb.fresh_vreg();
                                fb.emit(IrInst::Call { dst: Some(d), callee: "aero_str_to_i64".into(), args: vec![(oreg, Type::String)], ret_ty: Type::Int64 });
                                return Ok((d, Type::Int64));
                            }
                            "to_float" => {
                                self.register_extern("aero_str_to_f64", vec![Type::String], Type::Float64);
                                let d = fb.fresh_vreg();
                                fb.emit(IrInst::Call { dst: Some(d), callee: "aero_str_to_f64".into(), args: vec![(oreg, Type::String)], ret_ty: Type::Float64 });
                                return Ok((d, Type::Float64));
                            }
                            "contains" | "starts_with" | "ends_with" if args.len() == 1 => {
                                let (ar, _) = self.lower_expr(&args[0], mod_id, aliases, fb)?;
                                let callee = match field.as_str() {
                                    "contains" => "aero_str_contains",
                                    "starts_with" => "aero_str_starts_with",
                                    _ => "aero_str_ends_with",
                                };
                                self.register_extern(callee, vec![Type::String, Type::String], Type::Bool);
                                let d = fb.fresh_vreg();
                                fb.emit(IrInst::Call { dst: Some(d), callee: callee.into(), args: vec![(oreg, Type::String), (ar, Type::String)], ret_ty: Type::Bool });
                                return Ok((d, Type::Bool));
                            }
                            "split_left" | "split_right" if args.len() == 1 => {
                                let (ar, _) = self.lower_expr(&args[0], mod_id, aliases, fb)?;
                                let callee = if field == "split_left" { "aero_str_split_left" } else { "aero_str_split_right" };
                                self.register_extern(callee, vec![Type::String, Type::String], Type::String);
                                let d = fb.fresh_vreg();
                                fb.emit(IrInst::Call { dst: Some(d), callee: callee.into(), args: vec![(oreg, Type::String), (ar, Type::String)], ret_ty: Type::String });
                                return Ok((d, Type::String));
                            }
                            "index_of" if args.len() == 1 => {
                                let (ar, _) = self.lower_expr(&args[0], mod_id, aliases, fb)?;
                                self.register_extern("aero_str_index_of", vec![Type::String, Type::String], Type::Int64);
                                let d = fb.fresh_vreg();
                                fb.emit(IrInst::Call { dst: Some(d), callee: "aero_str_index_of".into(), args: vec![(oreg, Type::String), (ar, Type::String)], ret_ty: Type::Int64 });
                                return Ok((d, Type::Int64));
                            }
                            "repeat" if args.len() == 1 => {
                                let (ar, at) = self.lower_expr(&args[0], mod_id, aliases, fb)?;
                                let ac = self.emit_cast_if_needed(ar, &at, &Type::Int64, fb);
                                self.register_extern("aero_str_repeat", vec![Type::String, Type::Int64], Type::String);
                                let d = fb.fresh_vreg();
                                fb.emit(IrInst::Call { dst: Some(d), callee: "aero_str_repeat".into(), args: vec![(oreg, Type::String), (ac, Type::Int64)], ret_ty: Type::String });
                                return Ok((d, Type::String));
                            }
                            "char_at" if args.len() == 1 => {
                                let (ar, at) = self.lower_expr(&args[0], mod_id, aliases, fb)?;
                                let ac = self.emit_cast_if_needed(ar, &at, &Type::Int64, fb);
                                self.register_extern("aero_str_char_at", vec![Type::String, Type::Int64], Type::String);
                                let d = fb.fresh_vreg();
                                fb.emit(IrInst::Call { dst: Some(d), callee: "aero_str_char_at".into(), args: vec![(oreg, Type::String), (ac, Type::Int64)], ret_ty: Type::String });
                                return Ok((d, Type::String));
                            }
                            "substring" if args.len() == 2 => {
                                let (a0, t0) = self.lower_expr(&args[0], mod_id, aliases, fb)?;
                                let (a1, t1) = self.lower_expr(&args[1], mod_id, aliases, fb)?;
                                let c0 = self.emit_cast_if_needed(a0, &t0, &Type::Int64, fb);
                                let c1 = self.emit_cast_if_needed(a1, &t1, &Type::Int64, fb);
                                self.register_extern("aero_str_substring", vec![Type::String, Type::Int64, Type::Int64], Type::String);
                                let d = fb.fresh_vreg();
                                fb.emit(IrInst::Call { dst: Some(d), callee: "aero_str_substring".into(), args: vec![(oreg, Type::String), (c0, Type::Int64), (c1, Type::Int64)], ret_ty: Type::String });
                                return Ok((d, Type::String));
                            }
                            "replace" if args.len() == 2 => {
                                let (a0, _) = self.lower_expr(&args[0], mod_id, aliases, fb)?;
                                let (a1, _) = self.lower_expr(&args[1], mod_id, aliases, fb)?;
                                self.register_extern("aero_str_replace", vec![Type::String, Type::String, Type::String], Type::String);
                                let d = fb.fresh_vreg();
                                fb.emit(IrInst::Call { dst: Some(d), callee: "aero_str_replace".into(), args: vec![(oreg, Type::String), (a0, Type::String), (a1, Type::String)], ret_ty: Type::String });
                                return Ok((d, Type::String));
                            }
                            _ => {}
                        },
                        Type::Struct(sname) => {
                            let method_key = format!("{}__{}", sname, field);
                            if let Some(sig) = self.project.functions.get(&method_key).cloned() {
                                let mut lowered_args = Vec::with_capacity(sig.params.len());
                                lowered_args.push((oreg, Type::Struct(sname)));
                                for (idx, (_, expected_ty)) in sig.params.iter().enumerate().skip(1) {
                                    let arg_idx = idx - 1;
                                    let (areg, aty) = if arg_idx < args.len() {
                                        self.lower_expr(&args[arg_idx], mod_id, aliases, fb)?
                                    } else if let Some(Some(def_expr)) = sig.defaults.get(idx) {
                                        self.lower_expr(def_expr, mod_id, aliases, fb)?
                                    } else {
                                        let z = fb.fresh_vreg();
                                        fb.emit(IrInst::ConstInt { dst: z, ty: expected_ty.clone(), value: 0 });
                                        (z, expected_ty.clone())
                                    };
                                    let cast = self.emit_cast_if_needed(areg, &aty, expected_ty, fb);
                                    lowered_args.push((cast, expected_ty.clone()));
                                }
                                let dst = if sig.return_type == Type::Void { None } else { Some(fb.fresh_vreg()) };
                                fb.emit(IrInst::Call {
                                    dst,
                                    callee: sig.link_name.clone(),
                                    args: lowered_args,
                                    ret_ty: sig.return_type.clone(),
                                });
                                return Ok((dst.unwrap_or_else(|| fb.fresh_vreg()), sig.return_type));
                            }
                        }
                        _ => {}
                    }
                }

                // First-class function variable indirect call OR direct user function call
                if let Expr::Ident(name, _) = callee.as_ref() {
                    if let Some((slot, Type::Function { params, ret })) = fb.lookup_var(name) {
                        let fn_ptr = fb.fresh_vreg();
                        fb.emit(IrInst::Load {
                            dst: fn_ptr,
                            ptr: slot,
                            ty: Type::Function { params: params.clone(), ret: ret.clone() },
                        });
                        let mut lowered_args = Vec::with_capacity(args.len());
                        for (a, expected_ty) in args.iter().zip(params.iter()) {
                            let (ar, at) = self.lower_expr(a, mod_id, aliases, fb)?;
                            let c = self.emit_cast_if_needed(ar, &at, expected_ty, fb);
                            lowered_args.push((c, expected_ty.clone()));
                        }
                        let dst = if *ret == Type::Void { None } else { Some(fb.fresh_vreg()) };
                        fb.emit(IrInst::IndirectCall {
                            dst,
                            callee_ptr: fn_ptr,
                            args: lowered_args,
                            ret_ty: (*ret).clone(),
                        });
                        return Ok((dst.unwrap_or_else(|| fb.fresh_vreg()), *ret));
                    }

                    let q = qualify_name(mod_id, name);
                    if let Some(sig) = self.project.functions.get(&q).cloned() {
                        return self.emit_user_call(&sig, args, mod_id, aliases, fb);
                    }
                }

                // Arbitrary callable expression: `get_op()(10, 20)`, `funcs[0](5)`, `obj.callback(x)`!
                if let Ok((callee_reg, Type::Function { params, ret })) = self.lower_expr(callee, mod_id, aliases, fb) {
                    let mut lowered_args = Vec::with_capacity(args.len());
                    for (a, expected_ty) in args.iter().zip(params.iter()) {
                        let (ar, at) = self.lower_expr(a, mod_id, aliases, fb)?;
                        let c = self.emit_cast_if_needed(ar, &at, expected_ty, fb);
                        lowered_args.push((c, expected_ty.clone()));
                    }
                    let dst = if *ret == Type::Void { None } else { Some(fb.fresh_vreg()) };
                    fb.emit(IrInst::IndirectCall {
                        dst,
                        callee_ptr: callee_reg,
                        args: lowered_args,
                        ret_ty: (*ret).clone(),
                    });
                    return Ok((dst.unwrap_or_else(|| fb.fresh_vreg()), *ret));
                }

                Err(AeroError::new(
                    "E401",
                    ErrorCategory::Codegen,
                    span.clone(),
                    "Unsupported or unresolved function call target.",
                    "Call a declared function, exported module function, or standard library function.",
                ))
            }
            Expr::FieldAccess { object, field, span } => {
                // Enum variant access: EnumName.Variant
                if let Expr::Ident(name, _) = object.as_ref() {
                    let q = qualify_name(mod_id, name);
                    if let Some(einfo) = self.project.enums.get(&q) {
                        if let Some(idx) = einfo.variants.iter().position(|v| v == field) {
                            let r = fb.fresh_vreg();
                            fb.emit(IrInst::ConstInt { dst: r, ty: Type::Int32, value: idx as i64 });
                            return Ok((r, Type::Enum(q)));
                        }
                    }
                }

                let (oreg, oty) = self.lower_expr(object, mod_id, aliases, fb)?;
                match oty {
                    Type::Struct(sname) => {
                        if let Some(sdef) = self.structs.get(&sname).cloned() {
                            if let Some((fidx, (_, fty))) = sdef.fields.iter().enumerate().find(|(_, (n, _))| n == field) {
                                let fptr = fb.fresh_vreg();
                                fb.emit(IrInst::StructFieldPtr {
                                    dst: fptr,
                                    struct_ptr: oreg,
                                    struct_name: sdef.name.clone(),
                                    field_index: fidx,
                                });
                                let val = fb.fresh_vreg();
                                fb.emit(IrInst::Load { dst: val, ptr: fptr, ty: fty.clone() });
                                return Ok((val, fty.clone()));
                            }
                        }
                        Err(AeroError::new(
                            "E402",
                            ErrorCategory::Codegen,
                            span.clone(),
                            format!("Unknown struct field '{}.{}'.", sname, field),
                            "Check the field name.",
                        ))
                    }
                    Type::Array(_) if field == "len" => {
                        let dst = fb.fresh_vreg();
                        fb.emit(IrInst::ArrayLen { dst, arr: oreg });
                        Ok((dst, Type::Int64))
                    }
                    Type::String if field == "len" => self.emit_len(oreg, &Type::String, fb),
                    _ => Err(AeroError::new(
                        "E402",
                        ErrorCategory::Codegen,
                        span.clone(),
                        format!("Cannot access field '{}' on type '{}'.", field, oty),
                        "Field access is valid on structs, maps, enums, strings, and arrays.",
                    )),
                }
            }
            Expr::Index { object, index, .. } => {
                let (oreg, oty) = self.lower_expr(object, mod_id, aliases, fb)?;
                let (ireg, ity) = self.lower_expr(index, mod_id, aliases, fb)?;
                let idx_i64 = self.emit_cast_if_needed(ireg, &ity, &Type::Int64, fb);
                match oty {
                    Type::Array(elem_ty) => {
                        let dst = fb.fresh_vreg();
                        fb.emit(IrInst::ArrayGet { dst, arr: oreg, index: idx_i64, elem_ty: (*elem_ty).clone() });
                        Ok((dst, *elem_ty))
                    }
                    Type::String => {
                        self.register_extern("aero_str_byte_at", vec![Type::String, Type::Int64], Type::Byte);
                        let dst = fb.fresh_vreg();
                        fb.emit(IrInst::Call {
                            dst: Some(dst),
                            callee: "aero_str_byte_at".to_string(),
                            args: vec![(oreg, Type::String), (idx_i64, Type::Int64)],
                            ret_ty: Type::Byte,
                        });
                        Ok((dst, Type::Byte))
                    }
                    _ => {
                        let dst = fb.fresh_vreg();
                        fb.emit(IrInst::ConstInt { dst, ty: Type::Int64, value: 0 });
                        Ok((dst, Type::Int64))
                    }
                }
            }
            Expr::ArrayLit { elements, .. } => {
                let mut lowered = Vec::with_capacity(elements.len());
                for e in elements {
                    lowered.push(self.lower_expr(e, mod_id, aliases, fb)?);
                }
                let elem_ty = lowered.first().map(|(_, t)| t.clone()).unwrap_or(Type::Int64);
                let len_reg = fb.fresh_vreg();
                fb.emit(IrInst::ConstInt { dst: len_reg, ty: Type::Int64, value: lowered.len() as i64 });
                let arr_reg = fb.fresh_vreg();
                fb.emit(IrInst::ArrayNew { dst: arr_reg, elem_ty: elem_ty.clone(), len: len_reg });

                for (i, (vreg, vty)) in lowered.into_iter().enumerate() {
                    let idx_reg = fb.fresh_vreg();
                    fb.emit(IrInst::ConstInt { dst: idx_reg, ty: Type::Int64, value: i as i64 });
                    let vc = self.emit_cast_if_needed(vreg, &vty, &elem_ty, fb);
                    fb.emit(IrInst::ArraySet { arr: arr_reg, index: idx_reg, val: vc, elem_ty: elem_ty.clone() });
                }
                Ok((arr_reg, Type::Array(Box::new(elem_ty))))
            }
            Expr::StructLit { name, type_args: _, fields, .. } => {
                let q = qualify_name(mod_id, name);
                let key = if self.structs.contains_key(&q) { q } else { name.clone() };
                let sdef = self.structs.get(&key).cloned().unwrap();
                let ptr = fb.fresh_vreg();
                fb.emit(IrInst::StructAlloca { dst: ptr, struct_name: sdef.name.clone() });

                for (fname, fexpr) in fields {
                    let (vreg, vty) = self.lower_expr(fexpr, mod_id, aliases, fb)?;
                    if let Some((fidx, (_, expected_ty))) = sdef.fields.iter().enumerate().find(|(_, (n, _))| n == fname) {
                        let vc = self.emit_cast_if_needed(vreg, &vty, expected_ty, fb);
                        let fptr = fb.fresh_vreg();
                        fb.emit(IrInst::StructFieldPtr {
                            dst: fptr,
                            struct_ptr: ptr,
                            struct_name: sdef.name.clone(),
                            field_index: fidx,
                        });
                        fb.emit(IrInst::Store { ptr: fptr, val: vc, ty: expected_ty.clone() });
                    }
                }
                Ok((ptr, Type::Struct(key)))
            }
            Expr::MapLit { entries, .. } => {
                // Zero-cost lowering: anonymous map literal compiles directly to a stack struct!
                let mut lowered = Vec::new();
                let mut fields = Vec::new();
                for (k, v) in entries {
                    let (vr, vt) = self.lower_expr(v, mod_id, aliases, fb)?;
                    fields.push((k.clone(), vt.clone()));
                    lowered.push((k.clone(), vr, vt));
                }
                let id = self.anon_struct_counter;
                self.anon_struct_counter += 1;
                let sname = format!("__map_{}", id);
                self.structs.insert(
                    sname.clone(),
                    IrStructDef {
                        name: sname.clone(),
                        fields,
                        is_packed: false,
                    },
                );
                self.struct_order.push(sname.clone());

                let ptr = fb.fresh_vreg();
                fb.emit(IrInst::StructAlloca { dst: ptr, struct_name: sname.clone() });
                for (fidx, (_, vr, vt)) in lowered.into_iter().enumerate() {
                    let fptr = fb.fresh_vreg();
                    fb.emit(IrInst::StructFieldPtr {
                        dst: fptr,
                        struct_ptr: ptr,
                        struct_name: sname.clone(),
                        field_index: fidx,
                    });
                    fb.emit(IrInst::Store { ptr: fptr, val: vr, ty: vt });
                }
                Ok((ptr, Type::Struct(sname)))
            }
            Expr::Cast { expr, target, .. } => {
                let (r, from_ty) = self.lower_expr(expr, mod_id, aliases, fb)?;
                let to_ty = self.resolve_type_expr_simple(target, mod_id);
                let out = self.emit_cast_if_needed(r, &from_ty, &to_ty, fb);
                Ok((out, to_ty))
            }
            Expr::SizeOf { ty, .. } => {
                let resolved = self.resolve_type_expr_simple(ty, mod_id);
                let bytes = self.compute_type_size(&resolved) as i64;
                let r = fb.fresh_vreg();
                fb.emit(IrInst::ConstInt { dst: r, ty: Type::Int64, value: bytes });
                Ok((r, Type::Int64))
            }
        }
    }

    fn emit_user_call(
        &mut self,
        sig: &FunctionSig,
        args: &[Expr],
        mod_id: &str,
        aliases: &HashMap<String, String>,
        fb: &mut FnBuilder,
    ) -> Result<(VReg, Type), AeroError> {
        let mut lowered_args = Vec::with_capacity(sig.params.len());
        for (idx, (_, expected_ty)) in sig.params.iter().enumerate() {
            let (areg, aty) = if idx < args.len() {
                self.lower_expr(&args[idx], mod_id, aliases, fb)?
            } else if let Some(Some(def_expr)) = sig.defaults.get(idx) {
                self.lower_expr(def_expr, mod_id, aliases, fb)?
            } else {
                let z = fb.fresh_vreg();
                fb.emit(IrInst::ConstInt { dst: z, ty: expected_ty.clone(), value: 0 });
                (z, expected_ty.clone())
            };
            let cast = self.emit_cast_if_needed(areg, &aty, expected_ty, fb);
            lowered_args.push((cast, expected_ty.clone()));
        }
        let dst = if sig.return_type == Type::Void {
            None
        } else {
            Some(fb.fresh_vreg())
        };
        fb.emit(IrInst::Call {
            dst,
            callee: sig.link_name.clone(),
            args: lowered_args,
            ret_ty: sig.return_type.clone(),
        });
        Ok((dst.unwrap_or_else(|| fb.fresh_vreg()), sig.return_type.clone()))
    }

    fn emit_print_call(&mut self, reg: VReg, ty: &Type, newline: bool, fb: &mut FnBuilder) {
        let nl = if newline { 1 } else { 0 };
        let nl_reg = fb.fresh_vreg();
        fb.emit(IrInst::ConstInt { dst: nl_reg, ty: Type::Int32, value: nl });

        if *ty == Type::String {
            self.register_extern("aero_print_str", vec![Type::String, Type::Int32], Type::Void);
            fb.emit(IrInst::Call {
                dst: None,
                callee: "aero_print_str".to_string(),
                args: vec![(reg, Type::String), (nl_reg, Type::Int32)],
                ret_ty: Type::Void,
            });
        } else if *ty == Type::Bool {
            let b32 = self.emit_cast_if_needed(reg, ty, &Type::Int32, fb);
            self.register_extern("aero_print_bool", vec![Type::Int32, Type::Int32], Type::Void);
            fb.emit(IrInst::Call {
                dst: None,
                callee: "aero_print_bool".to_string(),
                args: vec![(b32, Type::Int32), (nl_reg, Type::Int32)],
                ret_ty: Type::Void,
            });
        } else if ty.is_float() {
            let f64_reg = self.emit_cast_if_needed(reg, ty, &Type::Float64, fb);
            self.register_extern("aero_print_f64", vec![Type::Float64, Type::Int32], Type::Void);
            fb.emit(IrInst::Call {
                dst: None,
                callee: "aero_print_f64".to_string(),
                args: vec![(f64_reg, Type::Float64), (nl_reg, Type::Int32)],
                ret_ty: Type::Void,
            });
        } else if ty.is_integer() || matches!(ty, Type::Enum(_)) {
            let i64_reg = self.emit_cast_if_needed(reg, ty, &Type::Int64, fb);
            self.register_extern("aero_print_i64", vec![Type::Int64, Type::Int32], Type::Void);
            fb.emit(IrInst::Call {
                dst: None,
                callee: "aero_print_i64".to_string(),
                args: vec![(i64_reg, Type::Int64), (nl_reg, Type::Int32)],
                ret_ty: Type::Void,
            });
        } else {
            self.register_extern("aero_print_ptr", vec![Type::Pointer(Box::new(Type::Void)), Type::Int32], Type::Void);
            fb.emit(IrInst::Call {
                dst: None,
                callee: "aero_print_ptr".to_string(),
                args: vec![(reg, Type::Pointer(Box::new(Type::Void))), (nl_reg, Type::Int32)],
                ret_ty: Type::Void,
            });
        }
    }

    fn emit_len(&mut self, reg: VReg, ty: &Type, fb: &mut FnBuilder) -> Result<(VReg, Type), AeroError> {
        match ty {
            Type::Array(_) => {
                let dst = fb.fresh_vreg();
                fb.emit(IrInst::ArrayLen { dst, arr: reg });
                Ok((dst, Type::Int64))
            }
            Type::String => {
                self.register_extern("aero_str_len", vec![Type::String], Type::Int64);
                let dst = fb.fresh_vreg();
                fb.emit(IrInst::Call {
                    dst: Some(dst),
                    callee: "aero_str_len".to_string(),
                    args: vec![(reg, Type::String)],
                    ret_ty: Type::Int64,
                });
                Ok((dst, Type::Int64))
            }
            _ => {
                let dst = fb.fresh_vreg();
                fb.emit(IrInst::ConstInt { dst, ty: Type::Int64, value: 0 });
                Ok((dst, Type::Int64))
            }
        }
    }

    fn lower_std_call(
        &mut self,
        ns: &str,
        func: &str,
        args: &[Expr],
        mod_id: &str,
        aliases: &HashMap<String, String>,
        fb: &mut FnBuilder,
        span: &Span,
    ) -> Result<(VReg, Type), AeroError> {
        let mut eval = Vec::with_capacity(args.len());
        for a in args {
            eval.push(self.lower_expr(a, mod_id, aliases, fb)?);
        }

        // Inline Bare-Metal CPU intrinsics (`cpu.*`) — 100% freestanding, ZERO runtime library!
        if ns == "cpu" {
            match func {
                "hlt" | "cli" | "sti" | "nop" | "pause" => {
                    fb.emit(IrInst::InlineAsm { template: func.to_string() });
                    return Ok((fb.fresh_vreg(), Type::Void));
                }
                "io_wait" => {
                    let p = fb.fresh_vreg();
                    let z = fb.fresh_vreg();
                    fb.emit(IrInst::ConstInt { dst: p, ty: Type::UInt16, value: 0x80 });
                    fb.emit(IrInst::ConstInt { dst: z, ty: Type::UInt8, value: 0 });
                    fb.emit(IrInst::PortOut { port: p, val: z, width_bits: 8 });
                    return Ok((fb.fresh_vreg(), Type::Void));
                }
                "reboot" => {
                    let p = fb.fresh_vreg();
                    let cmd = fb.fresh_vreg();
                    fb.emit(IrInst::ConstInt { dst: p, ty: Type::UInt16, value: 0x64 });
                    fb.emit(IrInst::ConstInt { dst: cmd, ty: Type::UInt8, value: 0xFE });
                    fb.emit(IrInst::PortOut { port: p, val: cmd, width_bits: 8 });
                    fb.emit(IrInst::InlineAsm { template: "hlt".into() });
                    return Ok((fb.fresh_vreg(), Type::Void));
                }
                "rdtsc" => {
                    let d = fb.fresh_vreg();
                    fb.emit(IrInst::Rdtsc { dst: d });
                    return Ok((d, Type::UInt64));
                }
                "read_cr0" | "read_cr2" | "read_cr3" => {
                    let cr_num = match func { "read_cr0" => 0, "read_cr2" => 2, _ => 3 };
                    let d = fb.fresh_vreg();
                    fb.emit(IrInst::ReadCr { dst: d, cr_num });
                    return Ok((d, Type::UInt64));
                }
                "write_cr3" if eval.len() == 1 => {
                    let (r, t) = eval[0].clone();
                    let v = self.emit_cast_if_needed(r, &t, &Type::UInt64, fb);
                    fb.emit(IrInst::WriteCr3 { val: v });
                    return Ok((fb.fresh_vreg(), Type::Void));
                }
                "out8" | "out16" | "out32" if eval.len() == 2 => {
                    let (pr, pt) = eval[0].clone();
                    let (vr, vt) = eval[1].clone();
                    let port = self.emit_cast_if_needed(pr, &pt, &Type::UInt16, fb);
                    let (w, vty) = match func {
                        "out8" => (8u8, Type::UInt8),
                        "out16" => (16u8, Type::UInt16),
                        _ => (32u8, Type::UInt32),
                    };
                    let val = self.emit_cast_if_needed(vr, &vt, &vty, fb);
                    fb.emit(IrInst::PortOut { port, val, width_bits: w });
                    return Ok((fb.fresh_vreg(), Type::Void));
                }
                "in8" | "in16" | "in32" if eval.len() == 1 => {
                    let (pr, pt) = eval[0].clone();
                    let port = self.emit_cast_if_needed(pr, &pt, &Type::UInt16, fb);
                    let (w, rty) = match func {
                        "in8" => (8u8, Type::UInt8),
                        "in16" => (16u8, Type::UInt16),
                        _ => (32u8, Type::UInt32),
                    };
                    let dst = fb.fresh_vreg();
                    fb.emit(IrInst::PortIn { dst, port, width_bits: w });
                    return Ok((dst, rty));
                }
                _ => {}
            }
        }

        // Inline freestanding `vga.color(fg, bg)` helper: `(bg << 4) | (fg & 0x0F)`
        if ns == "vga" && func == "color" && eval.len() == 2 {
            let (fr, ft) = eval[0].clone();
            let (br, bt) = eval[1].clone();
            let fg = self.emit_cast_if_needed(fr, &ft, &Type::UInt8, fb);
            let bg = self.emit_cast_if_needed(br, &bt, &Type::UInt8, fb);
            let four = fb.fresh_vreg();
            fb.emit(IrInst::ConstInt { dst: four, ty: Type::UInt8, value: 4 });
            let bg_hi = fb.fresh_vreg();
            fb.emit(IrInst::BinOp { dst: bg_hi, op: IrBinOp::Shl, lhs: bg, rhs: four, ty: Type::UInt8, cmp_operand_ty: Type::UInt8 });
            let mask = fb.fresh_vreg();
            fb.emit(IrInst::ConstInt { dst: mask, ty: Type::UInt8, value: 0x0F });
            let fg_lo = fb.fresh_vreg();
            fb.emit(IrInst::BinOp { dst: fg_lo, op: IrBinOp::BitAnd, lhs: fg, rhs: mask, ty: Type::UInt8, cmp_operand_ty: Type::UInt8 });
            let res = fb.fresh_vreg();
            fb.emit(IrInst::BinOp { dst: res, op: IrBinOp::BitOr, lhs: bg_hi, rhs: fg_lo, ty: Type::UInt8, cmp_operand_ty: Type::UInt8 });
            return Ok((res, Type::UInt8));
        }

        let sig = aero_types::stdlib::lookup_std_fn(ns, func).ok_or_else(|| {
            AeroError::new(
                "E403",
                ErrorCategory::Codegen,
                span.clone(),
                format!("Standard library function '{}.{}' is not implemented in runtime.", ns, func),
                "Check AERO_FEATURE_STATUS.md for currently implemented runtime functions.",
            )
        })?;
        let (callee, param_tys, ret_ty) = (sig.callee, sig.params, sig.ret);

        self.register_extern(callee, param_tys.clone(), ret_ty.clone());
        let mut final_args = Vec::with_capacity(param_tys.len());
        for ((r, t), target) in eval.into_iter().zip(param_tys.iter()) {
            let c = self.emit_cast_if_needed(r, &t, target, fb);
            final_args.push((c, target.clone()));
        }

        let dst = if ret_ty == Type::Void { None } else { Some(fb.fresh_vreg()) };
        fb.emit(IrInst::Call {
            dst,
            callee: callee.to_string(),
            args: final_args,
            ret_ty: ret_ty.clone(),
        });
        Ok((dst.unwrap_or_else(|| fb.fresh_vreg()), ret_ty))
    }

    fn convert_to_string(&mut self, reg: VReg, ty: &Type, fb: &mut FnBuilder) -> VReg {
        if *ty == Type::String {
            return reg;
        }
        if ty.is_float() {
            let f64_r = self.emit_cast_if_needed(reg, ty, &Type::Float64, fb);
            self.register_extern("aero_str_from_f64", vec![Type::Float64], Type::String);
            let d = fb.fresh_vreg();
            fb.emit(IrInst::Call {
                dst: Some(d),
                callee: "aero_str_from_f64".to_string(),
                args: vec![(f64_r, Type::Float64)],
                ret_ty: Type::String,
            });
            return d;
        }
        if *ty == Type::Bool {
            let b32 = self.emit_cast_if_needed(reg, ty, &Type::Int32, fb);
            self.register_extern("aero_str_from_bool", vec![Type::Int32], Type::String);
            let d = fb.fresh_vreg();
            fb.emit(IrInst::Call {
                dst: Some(d),
                callee: "aero_str_from_bool".to_string(),
                args: vec![(b32, Type::Int32)],
                ret_ty: Type::String,
            });
            return d;
        }
        let i64_r = self.emit_cast_if_needed(reg, ty, &Type::Int64, fb);
        self.register_extern("aero_str_from_i64", vec![Type::Int64], Type::String);
        let d = fb.fresh_vreg();
        fb.emit(IrInst::Call {
            dst: Some(d),
            callee: "aero_str_from_i64".to_string(),
            args: vec![(i64_r, Type::Int64)],
            ret_ty: Type::String,
        });
        d
    }

    fn apply_assign_op(
        &self,
        slot: VReg,
        var_ty: &Type,
        op: AssignOp,
        rhs_reg: VReg,
        rhs_ty: &Type,
        fb: &mut FnBuilder,
    ) -> VReg {
        let rc = self.emit_cast_if_needed(rhs_reg, rhs_ty, var_ty, fb);
        if op == AssignOp::Assign {
            return rc;
        }
        let cur = fb.fresh_vreg();
        fb.emit(IrInst::Load { dst: cur, ptr: slot, ty: var_ty.clone() });
        let dst = fb.fresh_vreg();
        fb.emit(IrInst::BinOp {
            dst,
            op: assign_to_binop(op),
            lhs: cur,
            rhs: rc,
            ty: var_ty.clone(),
            cmp_operand_ty: var_ty.clone(),
        });
        dst
    }

    fn to_bool(&self, reg: VReg, ty: &Type, fb: &mut FnBuilder) -> VReg {
        if *ty == Type::Bool {
            return reg;
        }
        if let Type::Optional(inner) = ty {
            let hv = fb.fresh_vreg();
            fb.emit(IrInst::OptionalHasValue { dst: hv, opt_ptr: reg, inner_ty: (**inner).clone() });
            return hv;
        }
        if ty.is_float() {
            let z = fb.fresh_vreg();
            fb.emit(IrInst::ConstFloat { dst: z, ty: ty.clone(), value: 0.0 });
            let dst = fb.fresh_vreg();
            fb.emit(IrInst::BinOp {
                dst,
                op: IrBinOp::Neq,
                lhs: reg,
                rhs: z,
                ty: Type::Bool,
                cmp_operand_ty: ty.clone(),
            });
            return dst;
        }
        if ty.llvm_type() == "ptr" {
            let np = fb.fresh_vreg();
            fb.emit(IrInst::ConstNull { dst: np });
            let dst = fb.fresh_vreg();
            fb.emit(IrInst::BinOp {
                dst,
                op: IrBinOp::Neq,
                lhs: reg,
                rhs: np,
                ty: Type::Bool,
                cmp_operand_ty: ty.clone(),
            });
            return dst;
        }
        let z = fb.fresh_vreg();
        fb.emit(IrInst::ConstInt { dst: z, ty: ty.clone(), value: 0 });
        let dst = fb.fresh_vreg();
        fb.emit(IrInst::BinOp {
            dst,
            op: IrBinOp::Neq,
            lhs: reg,
            rhs: z,
            ty: Type::Bool,
            cmp_operand_ty: ty.clone(),
        });
        dst
    }

    fn emit_cast_if_needed(&self, reg: VReg, from: &Type, to: &Type, fb: &mut FnBuilder) -> VReg {
        if from == to || from.llvm_type() == to.llvm_type() {
            return reg;
        }
        let dst = fb.fresh_vreg();
        fb.emit(IrInst::Cast {
            dst,
            src: reg,
            from_ty: from.clone(),
            to_ty: to.clone(),
        });
        dst
    }

    fn lower_is_predicate(&mut self, sreg: VReg, sty: &Type, pred: &str, fb: &mut FnBuilder) -> VReg {
        // 1. User Structs: try `Struct.pred(self)` -> `Struct.is_pred(self)` -> `Struct.pred` field!
        if let Type::Struct(ref sname) = sty {
            for cand in [format!("{}__{}", sname, pred), format!("{}__is_{}", sname, pred)] {
                if let Some(sig) = self.project.functions.get(&cand).cloned() {
                    let d = fb.fresh_vreg();
                    fb.emit(IrInst::Call {
                        dst: Some(d),
                        callee: sig.link_name,
                        args: vec![(sreg, sty.clone())],
                        ret_ty: sig.return_type.clone(),
                    });
                    return self.to_bool(d, &sig.return_type, fb);
                }
            }
            if let Some(sdef) = self.structs.get(sname).cloned() {
                if let Some((fidx, (_, fty))) = sdef.fields.iter().enumerate().find(|(_, (n, _))| n == pred) {
                    let fptr = fb.fresh_vreg();
                    fb.emit(IrInst::StructFieldPtr {
                        dst: fptr,
                        struct_ptr: sreg,
                        struct_name: sdef.name,
                        field_index: fidx,
                    });
                    let fval = fb.fresh_vreg();
                    fb.emit(IrInst::Load { dst: fval, ptr: fptr, ty: fty.clone() });
                    return self.to_bool(fval, fty, fb);
                }
            }
            let b = matches!(pred, "valid" | "present" | "struct");
            let r = fb.fresh_vreg();
            fb.emit(IrInst::ConstBool { dst: r, value: b });
            return r;
        }

        // 2. Compile-time type predicates
        match pred {
            "int" => {
                let r = fb.fresh_vreg();
                fb.emit(IrInst::ConstBool { dst: r, value: sty.is_integer() });
                return r;
            }
            "float" => {
                let r = fb.fresh_vreg();
                fb.emit(IrInst::ConstBool { dst: r, value: sty.is_float() });
                return r;
            }
            "number" => {
                let r = fb.fresh_vreg();
                fb.emit(IrInst::ConstBool { dst: r, value: sty.is_integer() || sty.is_float() });
                return r;
            }
            "string" => {
                let r = fb.fresh_vreg();
                fb.emit(IrInst::ConstBool { dst: r, value: *sty == Type::String });
                return r;
            }
            "bool" => {
                let r = fb.fresh_vreg();
                fb.emit(IrInst::ConstBool { dst: r, value: *sty == Type::Bool });
                return r;
            }
            "array" => {
                let r = fb.fresh_vreg();
                fb.emit(IrInst::ConstBool { dst: r, value: matches!(sty, Type::Array(_)) });
                return r;
            }
            "struct" => {
                let r = fb.fresh_vreg();
                fb.emit(IrInst::ConstBool { dst: r, value: false });
                return r;
            }
            _ => {}
        }

        // 3. Type-specific runtime predicates
        match sty {
            Type::String => match pred {
                "alive" | "running" | "active" | "open" => {
                    self.register_extern("aero_proc_exists", vec![Type::String], Type::Bool);
                    let d = fb.fresh_vreg();
                    fb.emit(IrInst::Call { dst: Some(d), callee: "aero_proc_exists".into(), args: vec![(sreg, Type::String)], ret_ty: Type::Bool });
                    d
                }
                "dead" | "stopped" | "closed" => {
                    self.register_extern("aero_proc_exists", vec![Type::String], Type::Bool);
                    let p = fb.fresh_vreg();
                    fb.emit(IrInst::Call { dst: Some(p), callee: "aero_proc_exists".into(), args: vec![(sreg, Type::String)], ret_ty: Type::Bool });
                    let inv = fb.fresh_vreg();
                    fb.emit(IrInst::UnOp { dst: inv, op: IrUnOp::Not, src: p, ty: Type::Bool });
                    inv
                }
                "exists" | "file" => {
                    self.register_extern("aero_fs_exists", vec![Type::String], Type::Bool);
                    let d = fb.fresh_vreg();
                    fb.emit(IrInst::Call { dst: Some(d), callee: "aero_fs_exists".into(), args: vec![(sreg, Type::String)], ret_ty: Type::Bool });
                    d
                }
                "empty" | "blank" => {
                    let target = if pred == "blank" {
                        self.register_extern("aero_str_trim", vec![Type::String], Type::String);
                        let tr = fb.fresh_vreg();
                        fb.emit(IrInst::Call { dst: Some(tr), callee: "aero_str_trim".into(), args: vec![(sreg, Type::String)], ret_ty: Type::String });
                        tr
                    } else {
                        sreg
                    };
                    self.register_extern("aero_str_len", vec![Type::String], Type::Int64);
                    let lr = fb.fresh_vreg();
                    fb.emit(IrInst::Call { dst: Some(lr), callee: "aero_str_len".into(), args: vec![(target, Type::String)], ret_ty: Type::Int64 });
                    let z = fb.fresh_vreg();
                    fb.emit(IrInst::ConstInt { dst: z, ty: Type::Int64, value: 0 });
                    let cmp = fb.fresh_vreg();
                    fb.emit(IrInst::BinOp { dst: cmp, op: IrBinOp::Eq, lhs: lr, rhs: z, ty: Type::Bool, cmp_operand_ty: Type::Int64 });
                    cmp
                }
                "valid" | "present" => {
                    self.register_extern("aero_str_len", vec![Type::String], Type::Int64);
                    let lr = fb.fresh_vreg();
                    fb.emit(IrInst::Call { dst: Some(lr), callee: "aero_str_len".into(), args: vec![(sreg, Type::String)], ret_ty: Type::Int64 });
                    let z = fb.fresh_vreg();
                    fb.emit(IrInst::ConstInt { dst: z, ty: Type::Int64, value: 0 });
                    let cmp = fb.fresh_vreg();
                    fb.emit(IrInst::BinOp { dst: cmp, op: IrBinOp::Gt, lhs: lr, rhs: z, ty: Type::Bool, cmp_operand_ty: Type::Int64 });
                    cmp
                }
                _ => {
                    let r = fb.fresh_vreg();
                    fb.emit(IrInst::ConstBool { dst: r, value: false });
                    r
                }
            },
            Type::Array(_) => {
                let lr = fb.fresh_vreg();
                fb.emit(IrInst::ArrayLen { dst: lr, arr: sreg });
                let z = fb.fresh_vreg();
                fb.emit(IrInst::ConstInt { dst: z, ty: Type::Int64, value: 0 });
                let op = match pred {
                    "empty" | "blank" | "zero" | "dead" => IrBinOp::Eq,
                    _ => IrBinOp::Gt,
                };
                let cmp = fb.fresh_vreg();
                fb.emit(IrInst::BinOp { dst: cmp, op, lhs: lr, rhs: z, ty: Type::Bool, cmp_operand_ty: Type::Int64 });
                cmp
            }
            Type::Optional(inner) => {
                let hv = fb.fresh_vreg();
                fb.emit(IrInst::OptionalHasValue { dst: hv, opt_ptr: sreg, inner_ty: (**inner).clone() });
                if matches!(pred, "null" | "empty" | "dead" | "false") {
                    let inv = fb.fresh_vreg();
                    fb.emit(IrInst::UnOp { dst: inv, op: IrUnOp::Not, src: hv, ty: Type::Bool });
                    inv
                } else {
                    hv
                }
            }
            Type::Null => {
                let r = fb.fresh_vreg();
                fb.emit(IrInst::ConstBool { dst: r, value: matches!(pred, "null" | "empty" | "dead" | "false") });
                r
            }
            Type::Bool => match pred {
                "false" | "dead" | "stopped" | "closed" | "zero" => {
                    let inv = fb.fresh_vreg();
                    fb.emit(IrInst::UnOp { dst: inv, op: IrUnOp::Not, src: sreg, ty: Type::Bool });
                    inv
                }
                _ => sreg,
            },
            t if t.is_integer() => {
                let v = self.emit_cast_if_needed(sreg, t, &Type::Int64, fb);
                match pred {
                    "even" | "odd" => {
                        let two = fb.fresh_vreg();
                        fb.emit(IrInst::ConstInt { dst: two, ty: Type::Int64, value: 2 });
                        let rem = fb.fresh_vreg();
                        fb.emit(IrInst::BinOp { dst: rem, op: IrBinOp::Mod, lhs: v, rhs: two, ty: Type::Int64, cmp_operand_ty: Type::Int64 });
                        let z = fb.fresh_vreg();
                        fb.emit(IrInst::ConstInt { dst: z, ty: Type::Int64, value: 0 });
                        let cmp = fb.fresh_vreg();
                        fb.emit(IrInst::BinOp {
                            dst: cmp,
                            op: if pred == "even" { IrBinOp::Eq } else { IrBinOp::Neq },
                            lhs: rem,
                            rhs: z,
                            ty: Type::Bool,
                            cmp_operand_ty: Type::Int64,
                        });
                        cmp
                    }
                    "positive" | "alive" | "running" | "active" | "open" | "valid" => {
                        let z = fb.fresh_vreg();
                        fb.emit(IrInst::ConstInt { dst: z, ty: Type::Int64, value: 0 });
                        let cmp = fb.fresh_vreg();
                        fb.emit(IrInst::BinOp { dst: cmp, op: IrBinOp::Gt, lhs: v, rhs: z, ty: Type::Bool, cmp_operand_ty: Type::Int64 });
                        cmp
                    }
                    "negative" => {
                        let z = fb.fresh_vreg();
                        fb.emit(IrInst::ConstInt { dst: z, ty: Type::Int64, value: 0 });
                        let cmp = fb.fresh_vreg();
                        fb.emit(IrInst::BinOp { dst: cmp, op: IrBinOp::Lt, lhs: v, rhs: z, ty: Type::Bool, cmp_operand_ty: Type::Int64 });
                        cmp
                    }
                    "zero" | "dead" | "stopped" | "closed" | "empty" => {
                        let z = fb.fresh_vreg();
                        fb.emit(IrInst::ConstInt { dst: z, ty: Type::Int64, value: 0 });
                        let cmp = fb.fresh_vreg();
                        fb.emit(IrInst::BinOp { dst: cmp, op: IrBinOp::Eq, lhs: v, rhs: z, ty: Type::Bool, cmp_operand_ty: Type::Int64 });
                        cmp
                    }
                    _ => self.to_bool(v, &Type::Int64, fb),
                }
            }
            t if t.is_float() => {
                let v = self.emit_cast_if_needed(sreg, t, &Type::Float64, fb);
                let z = fb.fresh_vreg();
                fb.emit(IrInst::ConstFloat { dst: z, ty: Type::Float64, value: 0.0 });
                let op = match pred {
                    "positive" | "alive" | "valid" => IrBinOp::Gt,
                    "negative" => IrBinOp::Lt,
                    "zero" | "dead" | "empty" => IrBinOp::Eq,
                    _ => IrBinOp::Neq,
                };
                let cmp = fb.fresh_vreg();
                fb.emit(IrInst::BinOp { dst: cmp, op, lhs: v, rhs: z, ty: Type::Bool, cmp_operand_ty: Type::Float64 });
                cmp
            }
            _ => {
                let r = fb.fresh_vreg();
                fb.emit(IrInst::ConstBool { dst: r, value: false });
                r
            }
        }
    }

    fn emit_deferred(
        &mut self,
        mod_id: &str,
        aliases: &HashMap<String, String>,
        fb: &mut FnBuilder,
    ) -> Result<(), AeroError> {
        if fb.in_defer {
            return Ok(());
        }
        fb.in_defer = true;
        let deferred = fb.defer_stack.clone();
        for body in deferred.iter().rev() {
            fb.scopes.push(HashMap::new());
            for s in body {
                self.lower_stmt(s, mod_id, aliases, fb)?;
            }
            fb.scopes.pop();
        }
        fb.in_defer = false;
        Ok(())
    }

    fn lower_match_pattern(
        &mut self,
        pat: &MatchPattern,
        val_reg: VReg,
        val_ty: &Type,
        mod_id: &str,
        fb: &mut FnBuilder,
    ) -> VReg {
        match pat {
            MatchPattern::Int(v) => {
                let c = fb.fresh_vreg();
                fb.emit(IrInst::ConstInt { dst: c, ty: val_ty.clone(), value: *v });
                let cmp = fb.fresh_vreg();
                fb.emit(IrInst::BinOp {
                    dst: cmp,
                    op: IrBinOp::Eq,
                    lhs: val_reg,
                    rhs: c,
                    ty: Type::Bool,
                    cmp_operand_ty: val_ty.clone(),
                });
                cmp
            }
            MatchPattern::Bool(b) => {
                let c = fb.fresh_vreg();
                fb.emit(IrInst::ConstBool { dst: c, value: *b });
                let cmp = fb.fresh_vreg();
                fb.emit(IrInst::BinOp {
                    dst: cmp,
                    op: IrBinOp::Eq,
                    lhs: val_reg,
                    rhs: c,
                    ty: Type::Bool,
                    cmp_operand_ty: Type::Bool,
                });
                cmp
            }
            MatchPattern::String(s) => {
                let sid = self.intern_string(s);
                let sr = fb.fresh_vreg();
                fb.emit(IrInst::ConstString { dst: sr, string_id: sid });
                self.register_extern("aero_str_eq", vec![Type::String, Type::String], Type::Bool);
                let cmp = fb.fresh_vreg();
                fb.emit(IrInst::Call {
                    dst: Some(cmp),
                    callee: "aero_str_eq".to_string(),
                    args: vec![(val_reg, Type::String), (sr, Type::String)],
                    ret_ty: Type::Bool,
                });
                cmp
            }
            MatchPattern::EnumVariant(en, var) => {
                let q = qualify_name(mod_id, en);
                let idx = self
                    .project
                    .enums
                    .get(&q)
                    .and_then(|e| e.variants.iter().position(|x| x == var))
                    .unwrap_or(0) as i64;
                let c = fb.fresh_vreg();
                fb.emit(IrInst::ConstInt { dst: c, ty: Type::Int32, value: idx });
                let cmp = fb.fresh_vreg();
                fb.emit(IrInst::BinOp {
                    dst: cmp,
                    op: IrBinOp::Eq,
                    lhs: val_reg,
                    rhs: c,
                    ty: Type::Bool,
                    cmp_operand_ty: Type::Int32,
                });
                cmp
            }
            MatchPattern::Range(lo, hi, inclusive) => {
                let clo = fb.fresh_vreg();
                fb.emit(IrInst::ConstInt { dst: clo, ty: val_ty.clone(), value: *lo });
                let chi = fb.fresh_vreg();
                fb.emit(IrInst::ConstInt { dst: chi, ty: val_ty.clone(), value: *hi });
                let gte = fb.fresh_vreg();
                fb.emit(IrInst::BinOp {
                    dst: gte,
                    op: IrBinOp::GtEq,
                    lhs: val_reg,
                    rhs: clo,
                    ty: Type::Bool,
                    cmp_operand_ty: val_ty.clone(),
                });
                let lte = fb.fresh_vreg();
                fb.emit(IrInst::BinOp {
                    dst: lte,
                    op: if *inclusive { IrBinOp::LtEq } else { IrBinOp::Lt },
                    lhs: val_reg,
                    rhs: chi,
                    ty: Type::Bool,
                    cmp_operand_ty: val_ty.clone(),
                });
                let both = fb.fresh_vreg();
                fb.emit(IrInst::BinOp {
                    dst: both,
                    op: IrBinOp::And,
                    lhs: gte,
                    rhs: lte,
                    ty: Type::Bool,
                    cmp_operand_ty: Type::Bool,
                });
                both
            }
            MatchPattern::Or(pats) => {
                let mut acc = self.lower_match_pattern(&pats[0], val_reg, val_ty, mod_id, fb);
                for p in &pats[1..] {
                    let next = self.lower_match_pattern(p, val_reg, val_ty, mod_id, fb);
                    let or_r = fb.fresh_vreg();
                    fb.emit(IrInst::BinOp {
                        dst: or_r,
                        op: IrBinOp::Or,
                        lhs: acc,
                        rhs: next,
                        ty: Type::Bool,
                        cmp_operand_ty: Type::Bool,
                    });
                    acc = or_r;
                }
                acc
            }
            MatchPattern::Wildcard => {
                let t = fb.fresh_vreg();
                fb.emit(IrInst::ConstBool { dst: t, value: true });
                t
            }
        }
    }

    fn compute_type_size(&self, ty: &Type) -> usize {
        match ty {
            Type::Void => 0,
            Type::Bool | Type::Int8 | Type::UInt8 | Type::Byte => 1,
            Type::Int16 | Type::UInt16 => 2,
            Type::Int32 | Type::UInt32 | Type::Float32 | Type::Char | Type::Enum(_) => 4,
            Type::Int | Type::Int64 | Type::UInt64 | Type::Float64 | Type::String | Type::Pointer(_) | Type::Reference(_) | Type::Function { .. } | Type::Array(_) => 8,
            Type::Optional(inner) => {
                let inner_sz = self.compute_type_size(inner).max(1);
                let align = inner_sz.min(8);
                let payload_off = (1 + align - 1) & !(align - 1);
                (payload_off + inner_sz + align - 1) & !(align - 1)
            }
            Type::Struct(sname) => {
                if let Some(sdef) = self.structs.get(sname) {
                    let field_sz = |ft: &Type| -> usize {
                        if matches!(ft, Type::Struct(_) | Type::Optional(_)) { 8 } else { self.compute_type_size(ft) }
                    };
                    if sdef.is_packed {
                        sdef.fields.iter().map(|(_, ft)| field_sz(ft)).sum()
                    } else {
                        let mut offset = 0usize;
                        let mut max_align = 1usize;
                        for (_, ft) in &sdef.fields {
                            let sz = field_sz(ft).max(1);
                            let align = sz.min(8);
                            max_align = max_align.max(align);
                            offset = (offset + align - 1) & !(align - 1);
                            offset += sz;
                        }
                        (offset + max_align - 1) & !(max_align - 1)
                    }
                } else {
                    8
                }
            }
            _ => 8,
        }
    }

    fn resolve_type_expr_simple(&self, te: &TypeExpr, mod_id: &str) -> Type {
        match te {
            TypeExpr::Named(n) => {
                if let Some(p) = Type::from_name(n) {
                    return p;
                }
                let q = qualify_name(mod_id, n);
                if let Some(alias_ty) = self.project.type_aliases.get(&q).or_else(|| self.project.type_aliases.get(n)) {
                    return alias_ty.clone();
                }
                if self.structs.contains_key(&q) {
                    Type::Struct(q)
                } else if self.project.enums.contains_key(&q) {
                    Type::Enum(q)
                } else {
                    Type::Struct(n.clone())
                }
            }
            TypeExpr::Array(inner) => Type::Array(Box::new(self.resolve_type_expr_simple(inner, mod_id))),
            TypeExpr::Pointer(inner) => Type::Pointer(Box::new(self.resolve_type_expr_simple(inner, mod_id))),
            TypeExpr::Reference(inner) => Type::Reference(Box::new(self.resolve_type_expr_simple(inner, mod_id))),
            TypeExpr::Optional(inner) => Type::Optional(Box::new(self.resolve_type_expr_simple(inner, mod_id))),
            TypeExpr::Generic(name, args) if name == "Vector" && args.len() == 1 => {
                Type::Array(Box::new(self.resolve_type_expr_simple(&args[0], mod_id)))
            }
            TypeExpr::Generic(name, args) => {
                let mangled = aero_semantic::mangle_generic(name, args);
                Type::Struct(mangled)
            }
            TypeExpr::Function { params, ret } => Type::Function {
                params: params.iter().map(|p| self.resolve_type_expr_simple(p, mod_id)).collect(),
                ret: Box::new(self.resolve_type_expr_simple(ret, mod_id)),
            },
        }
    }
}

fn assign_to_binop(op: AssignOp) -> IrBinOp {
    match op {
        AssignOp::AddAssign => IrBinOp::Add,
        AssignOp::SubAssign => IrBinOp::Sub,
        AssignOp::MulAssign => IrBinOp::Mul,
        AssignOp::DivAssign => IrBinOp::Div,
        AssignOp::ModAssign => IrBinOp::Mod,
        AssignOp::BitAndAssign => IrBinOp::BitAnd,
        AssignOp::BitOrAssign => IrBinOp::BitOr,
        AssignOp::BitXorAssign => IrBinOp::BitXor,
        AssignOp::ShlAssign => IrBinOp::Shl,
        AssignOp::ShrAssign => IrBinOp::Shr,
        AssignOp::Assign => IrBinOp::Add,
    }
}

fn sanitize_llvm_ident(name: &str) -> String {
    name.replace("::", "__")
        .replace(|c: char| !c.is_ascii_alphanumeric() && c != '_', "_")
}
