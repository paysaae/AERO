use std::collections::{HashMap, HashSet};

use aero_ir::{BlockId, IrBinOp, IrFunction, IrInst, IrModule, IrUnOp, Terminator, VReg};
use aero_types::Type;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OptLevel {
    Debug,   // -O0
    Release, // -O3 + AERO IR passes + LLVM SIMD/LTO
    Size,    // -Oz + AERO IR passes
}

#[derive(Debug, Default, Clone)]
pub struct OptStats {
    pub folded_constants: usize,
    pub simplified_algebraic: usize,
    pub simplified_branches: usize,
    pub eliminated_dead_insts: usize,
    pub eliminated_blocks: usize,
}

#[derive(Debug, Clone)]
enum ConstVal {
    Int(i64, Type),
    Float(f64, Type),
    Bool(bool),
}

pub fn optimize_module(module: &mut IrModule, level: OptLevel) -> OptStats {
    let mut stats = OptStats::default();
    if level == OptLevel::Debug {
        return stats;
    }

    for func in &mut module.functions {
        // Run 2 fixed-point rounds of AERO IR optimization before handing off to LLVM's O3/Oz pass pipeline
        for _ in 0..2 {
            fold_constants(func, &mut stats);
            algebraic_and_strength_reduce(func, &mut stats);
            simplify_branches(func, &mut stats);
            eliminate_unreachable_blocks(func, &mut stats);
            eliminate_dead_instructions(func, &mut stats);
        }
    }

    stats
}

fn fold_constants(func: &mut IrFunction, stats: &mut OptStats) {
    let mut consts: HashMap<VReg, ConstVal> = HashMap::new();

    for bb in &mut func.blocks {
        for inst in &mut bb.insts {
            match inst {
                IrInst::ConstInt { dst, ty, value } => {
                    consts.insert(*dst, ConstVal::Int(*value, ty.clone()));
                }
                IrInst::ConstFloat { dst, ty, value } => {
                    consts.insert(*dst, ConstVal::Float(*value, ty.clone()));
                }
                IrInst::ConstBool { dst, value } => {
                    consts.insert(*dst, ConstVal::Bool(*value));
                }
                IrInst::UnOp { dst, op, src, ty } => {
                    let d = *dst;
                    let op_val = *op;
                    let ty_c = ty.clone();
                    if let Some(cv) = consts.get(src).cloned() {
                        match (op_val, cv) {
                            (IrUnOp::Neg, ConstVal::Int(v, _)) => {
                                let nv = v.wrapping_neg();
                                *inst = IrInst::ConstInt { dst: d, ty: ty_c.clone(), value: nv };
                                consts.insert(d, ConstVal::Int(nv, ty_c));
                                stats.folded_constants += 1;
                            }
                            (IrUnOp::Neg, ConstVal::Float(v, _)) => {
                                let nv = -v;
                                *inst = IrInst::ConstFloat { dst: d, ty: ty_c.clone(), value: nv };
                                consts.insert(d, ConstVal::Float(nv, ty_c));
                                stats.folded_constants += 1;
                            }
                            (IrUnOp::Not, ConstVal::Bool(b)) => {
                                *inst = IrInst::ConstBool { dst: d, value: !b };
                                consts.insert(d, ConstVal::Bool(!b));
                                stats.folded_constants += 1;
                            }
                            (IrUnOp::BitNot, ConstVal::Int(v, _)) => {
                                let nv = !v;
                                *inst = IrInst::ConstInt { dst: d, ty: ty_c.clone(), value: nv };
                                consts.insert(d, ConstVal::Int(nv, ty_c));
                                stats.folded_constants += 1;
                            }
                            _ => {}
                        }
                    }
                }
                IrInst::BinOp { dst, op, lhs, rhs, ty, cmp_operand_ty } => {
                    let d = *dst;
                    let op_val = *op;
                    let ty_c = ty.clone();
                    let op_ty = cmp_operand_ty.clone();
                    if let (Some(lv), Some(rv)) = (consts.get(lhs).cloned(), consts.get(rhs).cloned()) {
                        match (lv, rv) {
                            (ConstVal::Int(a, _), ConstVal::Int(b, _)) => {
                                if let Some(folded) = fold_int_binop(op_val, a, b, &ty_c, &op_ty) {
                                    match folded {
                                        ConstVal::Int(v, t) => {
                                            *inst = IrInst::ConstInt { dst: d, ty: t.clone(), value: v };
                                            consts.insert(d, ConstVal::Int(v, t));
                                        }
                                        ConstVal::Bool(bv) => {
                                            *inst = IrInst::ConstBool { dst: d, value: bv };
                                            consts.insert(d, ConstVal::Bool(bv));
                                        }
                                        _ => {}
                                    }
                                    stats.folded_constants += 1;
                                }
                            }
                            (ConstVal::Float(a, _), ConstVal::Float(b, _)) => {
                                if let Some(folded) = fold_float_binop(op_val, a, b, &ty_c, &op_ty) {
                                    match folded {
                                        ConstVal::Float(v, t) => {
                                            *inst = IrInst::ConstFloat { dst: d, ty: t.clone(), value: v };
                                            consts.insert(d, ConstVal::Float(v, t));
                                        }
                                        ConstVal::Bool(bv) => {
                                            *inst = IrInst::ConstBool { dst: d, value: bv };
                                            consts.insert(d, ConstVal::Bool(bv));
                                        }
                                        _ => {}
                                    }
                                    stats.folded_constants += 1;
                                }
                            }
                            (ConstVal::Bool(a), ConstVal::Bool(b)) => {
                                let res = match op_val {
                                    IrBinOp::And => Some(a && b),
                                    IrBinOp::Or => Some(a || b),
                                    IrBinOp::Eq => Some(a == b),
                                    IrBinOp::Neq => Some(a != b),
                                    _ => None,
                                };
                                if let Some(bv) = res {
                                    *inst = IrInst::ConstBool { dst: d, value: bv };
                                    consts.insert(d, ConstVal::Bool(bv));
                                    stats.folded_constants += 1;
                                }
                            }
                            _ => {}
                        }
                    }
                }
                _ => {}
            }
        }
    }
}

fn mask_int(v: i64, ty: &Type) -> i64 {
    match ty {
        Type::Int8 => (v as i8) as i64,
        Type::UInt8 | Type::Byte => (v as u8) as i64,
        Type::Int16 => (v as i16) as i64,
        Type::UInt16 => (v as u16) as i64,
        Type::Int32 => (v as i32) as i64,
        Type::UInt32 | Type::Char => (v as u32) as i64,
        _ => v,
    }
}

fn fold_int_binop(op: IrBinOp, a_raw: i64, b_raw: i64, ty: &Type, op_ty: &Type) -> Option<ConstVal> {
    let a = mask_int(a_raw, op_ty);
    let b = mask_int(b_raw, op_ty);
    let signed = op_ty.is_signed();
    let width = op_ty.bit_width().max(1);
    let shift_amt = (b as u32) & (width - 1);
    let ua = a as u64;
    let ub = b as u64;
    match op {
        IrBinOp::Add => Some(ConstVal::Int(mask_int(a.wrapping_add(b), ty), ty.clone())),
        IrBinOp::Sub => Some(ConstVal::Int(mask_int(a.wrapping_sub(b), ty), ty.clone())),
        IrBinOp::Mul => Some(ConstVal::Int(mask_int(a.wrapping_mul(b), ty), ty.clone())),
        IrBinOp::Div if b != 0 => {
            if signed {
                if a == i64::MIN && b == -1 { return None; }
                Some(ConstVal::Int(mask_int(a.wrapping_div(b), ty), ty.clone()))
            } else {
                Some(ConstVal::Int(mask_int(ua.wrapping_div(ub) as i64, ty), ty.clone()))
            }
        }
        IrBinOp::Mod if b != 0 => {
            if signed {
                if a == i64::MIN && b == -1 { return None; }
                Some(ConstVal::Int(mask_int(a.wrapping_rem(b), ty), ty.clone()))
            } else {
                Some(ConstVal::Int(mask_int(ua.wrapping_rem(ub) as i64, ty), ty.clone()))
            }
        }
        IrBinOp::BitAnd => Some(ConstVal::Int(mask_int(a & b, ty), ty.clone())),
        IrBinOp::BitOr => Some(ConstVal::Int(mask_int(a | b, ty), ty.clone())),
        IrBinOp::BitXor => Some(ConstVal::Int(mask_int(a ^ b, ty), ty.clone())),
        IrBinOp::Shl => Some(ConstVal::Int(mask_int(a.wrapping_shl(shift_amt), ty), ty.clone())),
        IrBinOp::Shr => {
            if signed {
                Some(ConstVal::Int(mask_int(a.wrapping_shr(shift_amt), ty), ty.clone()))
            } else {
                Some(ConstVal::Int(mask_int((ua.wrapping_shr(shift_amt)) as i64, ty), ty.clone()))
            }
        }
        IrBinOp::Eq => Some(ConstVal::Bool(if signed { a == b } else { ua == ub })),
        IrBinOp::Neq => Some(ConstVal::Bool(if signed { a != b } else { ua != ub })),
        IrBinOp::Lt => Some(ConstVal::Bool(if signed { a < b } else { ua < ub })),
        IrBinOp::LtEq => Some(ConstVal::Bool(if signed { a <= b } else { ua <= ub })),
        IrBinOp::Gt => Some(ConstVal::Bool(if signed { a > b } else { ua > ub })),
        IrBinOp::GtEq => Some(ConstVal::Bool(if signed { a >= b } else { ua >= ub })),
        _ => None,
    }
}

fn fold_float_binop(op: IrBinOp, a: f64, b: f64, ty: &Type, op_ty: &Type) -> Option<ConstVal> {
    if matches!(op_ty, Type::Float32) {
        let a32 = a as f32;
        let b32 = b as f32;
        return match op {
            IrBinOp::Add => Some(ConstVal::Float((a32 + b32) as f64, ty.clone())),
            IrBinOp::Sub => Some(ConstVal::Float((a32 - b32) as f64, ty.clone())),
            IrBinOp::Mul => Some(ConstVal::Float((a32 * b32) as f64, ty.clone())),
            IrBinOp::Div if b32 != 0.0 => Some(ConstVal::Float((a32 / b32) as f64, ty.clone())),
            IrBinOp::Eq => Some(ConstVal::Bool(a32 == b32)),
            IrBinOp::Neq => Some(ConstVal::Bool(a32 != b32)),
            IrBinOp::Lt => Some(ConstVal::Bool(a32 < b32)),
            IrBinOp::LtEq => Some(ConstVal::Bool(a32 <= b32)),
            IrBinOp::Gt => Some(ConstVal::Bool(a32 > b32)),
            IrBinOp::GtEq => Some(ConstVal::Bool(a32 >= b32)),
            _ => None,
        };
    }
    match op {
        IrBinOp::Add => Some(ConstVal::Float(a + b, ty.clone())),
        IrBinOp::Sub => Some(ConstVal::Float(a - b, ty.clone())),
        IrBinOp::Mul => Some(ConstVal::Float(a * b, ty.clone())),
        IrBinOp::Div if b != 0.0 => Some(ConstVal::Float(a / b, ty.clone())),
        IrBinOp::Eq => Some(ConstVal::Bool(a == b)),
        IrBinOp::Neq => Some(ConstVal::Bool(a != b)),
        IrBinOp::Lt => Some(ConstVal::Bool(a < b)),
        IrBinOp::LtEq => Some(ConstVal::Bool(a <= b)),
        IrBinOp::Gt => Some(ConstVal::Bool(a > b)),
        IrBinOp::GtEq => Some(ConstVal::Bool(a >= b)),
        _ => None,
    }
}

fn algebraic_and_strength_reduce(func: &mut IrFunction, stats: &mut OptStats) {
    let mut int_consts: HashMap<VReg, i64> = HashMap::new();
    for bb in &func.blocks {
        for inst in &bb.insts {
            if let IrInst::ConstInt { dst, value, .. } = inst {
                int_consts.insert(*dst, *value);
            }
        }
    }

    for bb in &mut func.blocks {
        let mut extra_insts: Vec<(usize, IrInst)> = Vec::new();
        for (idx, inst) in bb.insts.iter_mut().enumerate() {
            if let IrInst::BinOp { dst, op, lhs, rhs, ty, cmp_operand_ty } = inst {
                if !ty.is_integer() {
                    continue;
                }
                let d = *dst;
                let l = *lhs;
                let r = *rhs;
                let t = ty.clone();
                let ct = cmp_operand_ty.clone();
                let rc = int_consts.get(&r).copied();
                let lc = int_consts.get(&l).copied();

                match (*op, lc, rc) {
                    // x * 0 or 0 * x -> 0
                    (IrBinOp::Mul, Some(0), _) | (IrBinOp::Mul, _, Some(0)) => {
                        *inst = IrInst::ConstInt { dst: d, ty: t, value: 0 };
                        stats.simplified_algebraic += 1;
                    }
                    // Strength reduction: x * 2/4/8 -> x << 1/2/3
                    (IrBinOp::Mul, _, Some(k @ (2 | 4 | 8 | 16))) => {
                        let shift_amt = k.trailing_zeros() as i64;
                        let shift_reg = func.next_vreg;
                        func.next_vreg += 1;
                        extra_insts.push((idx, IrInst::ConstInt { dst: shift_reg, ty: t.clone(), value: shift_amt }));
                        *inst = IrInst::BinOp {
                            dst: d,
                            op: IrBinOp::Shl,
                            lhs: l,
                            rhs: shift_reg,
                            ty: t,
                            cmp_operand_ty: ct,
                        };
                        stats.simplified_algebraic += 1;
                    }
                    _ => {}
                }
            }
        }
        // Insert shift constants before their consumer in reverse index order
        for (idx, c_inst) in extra_insts.into_iter().rev() {
            bb.insts.insert(idx, c_inst);
        }
    }
}

fn simplify_branches(func: &mut IrFunction, stats: &mut OptStats) {
    let mut bool_consts: HashMap<VReg, bool> = HashMap::new();
    for bb in &func.blocks {
        for inst in &bb.insts {
            if let IrInst::ConstBool { dst, value } = inst {
                bool_consts.insert(*dst, *value);
            }
        }
    }

    for bb in &mut func.blocks {
        if let Terminator::CondBr { cond, then_bb, else_bb } = bb.term {
            if let Some(&val) = bool_consts.get(&cond) {
                bb.term = Terminator::Br(if val { then_bb } else { else_bb });
                stats.simplified_branches += 1;
            }
        }
    }
}

fn eliminate_unreachable_blocks(func: &mut IrFunction, stats: &mut OptStats) {
    if func.blocks.is_empty() {
        return;
    }
    let mut reachable = HashSet::new();
    let mut stack = vec![func.blocks[0].id];
    let id_to_idx: HashMap<BlockId, usize> = func
        .blocks
        .iter()
        .enumerate()
        .map(|(idx, b)| (b.id, idx))
        .collect();

    while let Some(id) = stack.pop() {
        if !reachable.insert(id) {
            continue;
        }
        if let Some(&idx) = id_to_idx.get(&id) {
            match func.blocks[idx].term {
                Terminator::Br(t) => stack.push(t),
                Terminator::CondBr { then_bb, else_bb, .. } => {
                    stack.push(then_bb);
                    stack.push(else_bb);
                }
                Terminator::Ret(_) | Terminator::Unreachable => {}
            }
        }
    }

    let before = func.blocks.len();
    func.blocks.retain(|b| reachable.contains(&b.id));
    stats.eliminated_blocks += before - func.blocks.len();
}

fn eliminate_dead_instructions(func: &mut IrFunction, stats: &mut OptStats) {
    let mut used: HashSet<VReg> = HashSet::new();

    for bb in &func.blocks {
        for inst in &bb.insts {
            collect_uses(inst, &mut used);
        }
        match bb.term {
            Terminator::CondBr { cond, .. } => {
                used.insert(cond);
            }
            Terminator::Ret(Some((r, _))) => {
                used.insert(r);
            }
            _ => {}
        }
    }

    for bb in &mut func.blocks {
        let before = bb.insts.len();
        bb.insts.retain(|inst| match pure_def(inst) {
            Some(dst) => used.contains(&dst),
            None => true,
        });
        stats.eliminated_dead_insts += before - bb.insts.len();
    }
}

fn pure_def(inst: &IrInst) -> Option<VReg> {
    match inst {
        IrInst::ConstInt { dst, .. }
        | IrInst::ConstFloat { dst, .. }
        | IrInst::ConstBool { dst, .. }
        | IrInst::ConstString { dst, .. }
        | IrInst::ConstNull { dst }
        | IrInst::FnAddr { dst, .. }
        | IrInst::UnOp { dst, .. }
        | IrInst::Cast { dst, .. }
        | IrInst::StructFieldPtr { dst, .. } => Some(*dst),
        // Do not eliminate trapping integer division/modulo
        IrInst::BinOp { dst, op, .. }
            if !matches!(op, IrBinOp::Div | IrBinOp::Mod) =>
        {
            Some(*dst)
        }
        _ => None,
    }
}

fn collect_uses(inst: &IrInst, used: &mut HashSet<VReg>) {
    match inst {
        IrInst::Load { ptr, .. } => {
            used.insert(*ptr);
        }
        IrInst::Store { ptr, val, .. } => {
            used.insert(*ptr);
            used.insert(*val);
        }
        IrInst::BinOp { lhs, rhs, .. } => {
            used.insert(*lhs);
            used.insert(*rhs);
        }
        IrInst::UnOp { src, .. } | IrInst::Cast { src, .. } => {
            used.insert(*src);
        }
        IrInst::Call { args, .. } => {
            for (r, _) in args {
                used.insert(*r);
            }
        }
        IrInst::IndirectCall { callee_ptr, args, .. } => {
            used.insert(*callee_ptr);
            for (r, _) in args {
                used.insert(*r);
            }
        }
        IrInst::OptionalSetSome { opt_ptr, val, .. } => {
            used.insert(*opt_ptr);
            used.insert(*val);
        }
        IrInst::OptionalSetNone { opt_ptr, .. }
        | IrInst::OptionalHasValue { opt_ptr, .. }
        | IrInst::OptionalGetValue { opt_ptr, .. } => {
            used.insert(*opt_ptr);
        }
        IrInst::StructFieldPtr { struct_ptr, .. } => {
            used.insert(*struct_ptr);
        }
        IrInst::StructHeapCopy { src_ptr, .. } => {
            used.insert(*src_ptr);
        }
        IrInst::ArrayNew { len, .. } => {
            used.insert(*len);
        }
        IrInst::ArrayGet { arr, index, .. } => {
            used.insert(*arr);
            used.insert(*index);
        }
        IrInst::ArraySet { arr, index, val, .. } => {
            used.insert(*arr);
            used.insert(*index);
            used.insert(*val);
        }
        IrInst::ArrayLen { arr, .. } => {
            used.insert(*arr);
        }
        IrInst::ArrayPush { arr, val, .. } => {
            used.insert(*arr);
            used.insert(*val);
        }
        IrInst::VolatileStore { addr, val, .. } => {
            used.insert(*addr);
            used.insert(*val);
        }
        IrInst::VolatileLoad { addr, .. } => {
            used.insert(*addr);
        }
        IrInst::PortOut { port, val, .. } => {
            used.insert(*port);
            used.insert(*val);
        }
        IrInst::PortIn { port, .. } => {
            used.insert(*port);
        }
        IrInst::WriteCr3 { val } => {
            used.insert(*val);
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use aero_ir::{BasicBlock, IrFunction, IrModule, Terminator};

    #[test]
    fn folds_constants_simplifies_branch_and_eliminates_dead_code() {
        let mut module = IrModule {
            structs: vec![],
            string_constants: vec![],
            extern_fns: vec![],
            has_entry_main: false,
            uses_ui: false,
            functions: vec![IrFunction {
                name: "f".into(),
                link_name: "f".into(),
                is_export: true,
                is_kernel: false,
                is_driver: false,
                is_interrupt: false,
                params: vec![],
                ret_type: Type::Int64,
                next_vreg: 6,
                blocks: vec![
                    BasicBlock {
                        id: 0,
                        label: "entry".into(),
                        insts: vec![
                            IrInst::ConstInt { dst: 0, ty: Type::Int64, value: 10 },
                            IrInst::ConstInt { dst: 1, ty: Type::Int64, value: 32 },
                            IrInst::BinOp {
                                dst: 2,
                                op: IrBinOp::Add,
                                lhs: 0,
                                rhs: 1,
                                ty: Type::Int64,
                                cmp_operand_ty: Type::Int64,
                            },
                            IrInst::ConstInt { dst: 3, ty: Type::Int64, value: 999 }, // dead
                            IrInst::ConstBool { dst: 4, value: true },
                        ],
                        term: Terminator::CondBr { cond: 4, then_bb: 1, else_bb: 2 },
                    },
                    BasicBlock {
                        id: 1,
                        label: "then_1".into(),
                        insts: vec![],
                        term: Terminator::Ret(Some((2, Type::Int64))),
                    },
                    BasicBlock {
                        id: 2,
                        label: "else_2".into(),
                        insts: vec![],
                        term: Terminator::Ret(Some((0, Type::Int64))),
                    },
                ],
            }],
        };

        let stats = optimize_module(&mut module, OptLevel::Release);
        assert!(stats.folded_constants >= 1);
        assert_eq!(stats.simplified_branches, 1);
        assert_eq!(stats.eliminated_blocks, 1);
        assert!(stats.eliminated_dead_insts >= 1);
        assert_eq!(module.functions[0].blocks.len(), 2);
    }
}
