//! V8 Ignition-style Register + Accumulator Bytecode ISA and AST-to-Bytecode Compiler.

use crate::ast::*;
use crate::bigint::JsBigInt;
use crate::value::V8Error;
use std::collections::HashMap;
use std::rc::Rc;

/// Sentinel register index addressing the current frame's `this` value without copying.
pub const REG_THIS: u16 = u16::MAX;

#[derive(Debug, Clone, Copy)]
pub enum MathUnaryOp {
    Abs,
    Sqrt,
    Floor,
    Ceil,
    Round,
    Sin,
    Cos,
}

/// Ignition register + accumulator bytecode instruction.
#[derive(Debug, Clone, Copy)]
pub enum Op {
    LdaUndefined,
    LdaNull,
    LdaTrue,
    LdaFalse,
    LdaSmi(i32),
    LdaConst(u16),
    LdaBigInt(u16),
    LdaThis,
    Star(u16),
    Ldar(u16),

    LdaGlobal { name: u16, ic_slot: u16 },
    StaGlobal(u16),
    DefGlobal(u16),
    LdaUpvalue(u16),
    StaUpvalue(u16),

    // Binary ops: acc = reg OP acc
    Add(u16),
    Sub(u16),
    Mul(u16),
    Div(u16),
    Mod(u16),
    Pow(u16),
    BitAnd(u16),
    BitOr(u16),
    BitXor(u16),
    Shl(u16),
    Shr(u16),
    Ushr(u16),
    Eq(u16),
    Neq(u16),
    StrictEq(u16),
    StrictNeq(u16),
    Lt(u16),
    Le(u16),
    Gt(u16),
    Ge(u16),
    In(u16),
    Instanceof(u16),

    // Unary ops on accumulator
    Neg,
    Pos,
    LogicalNot,
    BitNot,
    Typeof,
    MathUnary(MathUnaryOp),

    // Control flow
    Jump(u32),
    JumpIfFalse(u32),
    JumpIfTrue(u32),
    JumpIfNullish(u32),
    JumpIfNotNullish(u32),

    // Objects, Arrays, Properties (with V8 Inline Cache feedback slots)
    CreateEmptyObject,
    CreateArray(u16, u16),
    ArrayPush(u16),
    ArraySpread(u16),
    ObjectSpread(u16),
    SetPrototype(u16),
    GetNamedProp { obj: u16, name: u16, ic_slot: u16 },
    SetNamedProp { obj: u16, name: u16, ic_slot: u16 },
    DefineAccessor { obj: u16, name: u16, is_setter: bool },
    GetKeyedProp { obj: u16, key: u16 },
    SetKeyedProp { obj: u16, key: u16 },
    DeleteProp { obj: u16, key: u16 },
    OwnKeys,
    CreateRegex(u16, u16),

    // Functions & Closures
    CreateClosure(u16),
    CallDirect {
        func_const: u16,
        first_arg: u16,
        arg_count: u16,
    },
    Call {
        callee: u16,
        receiver: u16,
        first_arg: u16,
        arg_count: u16,
        method_name: Option<u16>,
    },
    CallSpread {
        callee: u16,
        receiver: u16,
        args_arr: u16,
        method_name: Option<u16>,
    },
    Construct {
        callee: u16,
        first_arg: u16,
        arg_count: u16,
    },
    ConstructSpread {
        callee: u16,
        args_arr: u16,
    },
    Return,

    // Exceptions
    PushTry { catch_pc: u32, catch_reg: u16 },
    PopTry,
    Throw,
    Await,
}

/// Upvalue descriptor for closure capture.
#[derive(Debug, Clone, Copy)]
pub struct UpvalueDesc {
    pub is_local: bool,
    pub index: u16,
}

/// Constant pool entry inside a [`BytecodeChunk`].
#[derive(Debug, Clone)]
pub enum ConstVal {
    Number(f64),
    BigInt(JsBigInt),
    Str(String),
    Function(Rc<BytecodeChunk>),
}

/// Monomorphic / 2-way Polymorphic Inline Cache entry for own or prototype-chain property lookups.
#[derive(Debug, Clone, Copy)]
pub enum IcEntry {
    Empty,
    Own {
        map: crate::value::MapId,
        slot: usize,
    },
    Own2 {
        map1: crate::value::MapId,
        slot1: usize,
        map2: crate::value::MapId,
        slot2: usize,
    },
    Proto {
        recv_map: crate::value::MapId,
        recv_proto: Option<crate::value::ObjId>,
        holder: crate::value::ObjId,
        holder_map: crate::value::MapId,
        slot: usize,
    },
    Proto2 {
        recv_map1: crate::value::MapId,
        recv_proto1: Option<crate::value::ObjId>,
        recv_map2: crate::value::MapId,
        recv_proto2: Option<crate::value::ObjId>,
        holder: crate::value::ObjId,
        holder_map: crate::value::MapId,
        slot: usize,
    },
    Missing {
        recv_map: crate::value::MapId,
        recv_proto: Option<crate::value::ObjId>,
        proto_map: crate::value::MapId,
    },
}

/// Compiled Ignition bytecode chunk for a top-level script or JS function.
#[derive(Debug, Clone)]
pub struct BytecodeChunk {
    pub name: String,
    pub code: Vec<Op>,
    pub constants: Vec<ConstVal>,
    pub param_count: u16,
    pub has_rest_param: bool,
    pub register_count: u16,
    pub feedback_slots: u16,
    pub upvalues: Vec<UpvalueDesc>,
    pub is_arrow: bool,
    pub is_async: bool,
    pub has_closures: bool,
    pub self_reg: Option<u16>,
    pub arguments_reg: Option<u16>,
    /// Persistent V8 Monomorphic Inline Cache slots (own & prototype-holder) shared across calls.
    pub feedback: Vec<std::cell::Cell<IcEntry>>,
    /// Invocation counter for hot-function tier-up to the native ARM64 JIT.
    pub call_count: std::cell::Cell<u32>,
    /// JIT compilation state: 0 = uncompiled, 1 = compiled (`jit_fn` valid), 2 = ineligible.
    pub jit_state: std::cell::Cell<u8>,
    /// Executable native code entry point (`JitFnPtr` as `usize`) when `jit_state == 1`.
    pub jit_fn: std::cell::Cell<usize>,
}

pub fn compile_program(program: &Program, filename: &str) -> Result<Rc<BytecodeChunk>, V8Error> {
    let mut c = Compiler::new(filename.to_string(), None, false, false);
    c.is_script = true;
    // Hoist top-level function declarations
    for stmt in &program.body {
        if let Stmt::FunctionDecl { name, params, body, is_async } = stmt {
            c.compile_func_decl(name, params, body, *is_async)?;
        }
    }
    let last_val = c.alloc_reg();
    c.emit(Op::LdaUndefined);
    c.emit(Op::Star(last_val));
    for stmt in &program.body {
        match stmt {
            Stmt::FunctionDecl { .. } => {}
            Stmt::Expr(e) => {
                c.compile_expr(e)?;
                c.emit(Op::Star(last_val));
            }
            _ => c.compile_stmt(stmt)?,
        }
    }
    c.emit(Op::Ldar(last_val));
    c.emit(Op::Return);
    Ok(Rc::new(c.finish()))
}

struct Scope {
    locals: HashMap<String, u16>,
}

struct LoopCtx {
    label: Option<String>,
    is_loop: bool,
    continue_target: Option<u32>,
    continue_jumps: Vec<usize>,
    break_jumps: Vec<usize>,
}

#[derive(Clone)]
struct TryCtx {
    loop_depth: usize,
    in_try_body: bool,
    finally_body: Option<Vec<Stmt>>,
}

trait UpvalueParent {
    fn capture_for_child(&mut self, name: &str) -> Option<UpvalueDesc>;
}

struct Compiler<'p> {
    name: String,
    code: Vec<Op>,
    constants: Vec<ConstVal>,
    param_count: u16,
    has_rest_param: bool,
    next_reg: u16,
    max_reg: u16,
    feedback_slots: u16,
    scopes: Vec<Scope>,
    upvalues: Vec<(String, UpvalueDesc)>,
    parent: Option<&'p mut dyn UpvalueParent>,
    loops: Vec<LoopCtx>,
    try_stack: Vec<TryCtx>,
    pending_label: Option<String>,
    is_script: bool,
    is_arrow: bool,
    is_async: bool,
    self_reg: Option<u16>,
    arguments_reg: Option<u16>,
}

impl UpvalueParent for Compiler<'_> {
    fn capture_for_child(&mut self, name: &str) -> Option<UpvalueDesc> {
        if let Some(r) = self.resolve_local(name) {
            return Some(UpvalueDesc {
                is_local: true,
                index: r,
            });
        }
        if let Some(u) = self.resolve_upvalue(name) {
            return Some(UpvalueDesc {
                is_local: false,
                index: u,
            });
        }
        None
    }
}

impl<'p> Compiler<'p> {
    fn new(name: String, parent: Option<&'p mut dyn UpvalueParent>, is_arrow: bool, is_async: bool) -> Self {
        Self {
            name,
            code: Vec::new(),
            constants: Vec::new(),
            param_count: 0,
            has_rest_param: false,
            next_reg: 0,
            max_reg: 0,
            feedback_slots: 0,
            scopes: vec![Scope {
                locals: HashMap::new(),
            }],
            upvalues: Vec::new(),
            parent,
            loops: Vec::new(),
            try_stack: Vec::new(),
            pending_label: None,
            is_script: false,
            is_arrow,
            is_async,
            self_reg: None,
            arguments_reg: None,
        }
    }

    fn finish(self) -> BytecodeChunk {
        let has_closures = self.constants.iter().any(|c| match c {
            ConstVal::Function(f) => f.upvalues.iter().any(|uv| uv.is_local),
            _ => false,
        });
        let fb_len = self.feedback_slots as usize;
        BytecodeChunk {
            name: self.name,
            code: self.code,
            constants: self.constants,
            param_count: self.param_count,
            has_rest_param: self.has_rest_param,
            register_count: self.max_reg.max(self.next_reg) + 1,
            feedback_slots: self.feedback_slots,
            upvalues: self.upvalues.into_iter().map(|(_, d)| d).collect(),
            is_arrow: self.is_arrow,
            is_async: self.is_async,
            has_closures,
            self_reg: self.self_reg,
            arguments_reg: self.arguments_reg,
            feedback: (0..fb_len).map(|_| std::cell::Cell::new(IcEntry::Empty)).collect(),
            call_count: std::cell::Cell::new(0),
            jit_state: std::cell::Cell::new(0),
            jit_fn: std::cell::Cell::new(0),
        }
    }

    fn alloc_reg(&mut self) -> u16 {
        let r = self.next_reg;
        self.next_reg += 1;
        if self.next_reg > self.max_reg {
            self.max_reg = self.next_reg;
        }
        r
    }

    fn alloc_regs(&mut self, count: u16) -> u16 {
        let base = self.next_reg;
        self.next_reg += count;
        if self.next_reg > self.max_reg {
            self.max_reg = self.next_reg;
        }
        base
    }

    fn alloc_ic(&mut self) -> u16 {
        let s = self.feedback_slots;
        self.feedback_slots = self.feedback_slots.saturating_add(1);
        s
    }

    fn emit(&mut self, op: Op) -> usize {
        let idx = self.code.len();
        self.code.push(op);
        idx
    }

    fn patch_jump(&mut self, idx: usize, target: u32) {
        match &mut self.code[idx] {
            Op::Jump(t)
            | Op::JumpIfFalse(t)
            | Op::JumpIfTrue(t)
            | Op::JumpIfNullish(t)
            | Op::JumpIfNotNullish(t) => *t = target,
            Op::PushTry { catch_pc, .. } => *catch_pc = target,
            _ => {}
        }
    }

    fn add_str_const(&mut self, s: &str) -> u16 {
        for (i, c) in self.constants.iter().enumerate() {
            if let ConstVal::Str(existing) = c {
                if existing == s {
                    return i as u16;
                }
            }
        }
        let idx = self.constants.len() as u16;
        self.constants.push(ConstVal::Str(s.to_string()));
        idx
    }

    fn add_num_const(&mut self, n: f64) -> u16 {
        let idx = self.constants.len() as u16;
        self.constants.push(ConstVal::Number(n));
        idx
    }

    fn add_fn_const(&mut self, chunk: Rc<BytecodeChunk>) -> u16 {
        let idx = self.constants.len() as u16;
        self.constants.push(ConstVal::Function(chunk));
        idx
    }

    fn push_scope(&mut self) {
        self.scopes.push(Scope {
            locals: HashMap::new(),
        });
    }

    fn pop_scope(&mut self) {
        self.scopes.pop();
    }

    fn define_local(&mut self, name: &str) -> u16 {
        if let Some(&r) = self.scopes.last().unwrap().locals.get(name) {
            return r;
        }
        let r = self.alloc_reg();
        self.scopes
            .last_mut()
            .unwrap()
            .locals
            .insert(name.to_string(), r);
        r
    }

    fn resolve_local(&mut self, name: &str) -> Option<u16> {
        for scope in self.scopes.iter().rev() {
            if let Some(&r) = scope.locals.get(name) {
                return Some(r);
            }
        }
        if name == "arguments" && !self.is_arrow && !self.is_script {
            if let Some(r) = self.arguments_reg {
                return Some(r);
            }
            // Pick a fresh register strictly above every previously allocated register so
            // earlier temp recycling can never have overwritten the `arguments` slot!
            let r = self.max_reg.max(self.next_reg);
            self.max_reg = r + 1;
            self.next_reg = r + 1;
            self.arguments_reg = Some(r);
            return Some(r);
        }
        None
    }

    fn resolve_upvalue(&mut self, name: &str) -> Option<u16> {
        for (i, (n, _)) in self.upvalues.iter().enumerate() {
            if n == name {
                return Some(i as u16);
            }
        }
        let desc = self.parent.as_deref_mut()?.capture_for_child(name)?;
        let idx = self.upvalues.len() as u16;
        self.upvalues.push((name.to_string(), desc));
        Some(idx)
    }

    fn add_bigint_const(&mut self, bi: JsBigInt) -> u16 {
        let idx = self.constants.len() as u16;
        self.constants.push(ConstVal::BigInt(bi));
        idx
    }

    fn reset_temp_reg(&mut self, saved: u16) {
        let min_safe = self.arguments_reg.map(|r| r + 1).unwrap_or(0);
        self.next_reg = saved.max(min_safe);
    }

    fn expr_local_or_this(&mut self, expr: &Expr) -> Option<u16> {
        match expr {
            Expr::This => Some(REG_THIS),
            Expr::Ident(name) => self.resolve_local(name),
            _ => None,
        }
    }

    fn is_pure_for_reg(expr: &Expr) -> bool {
        match expr {
            Expr::Undefined
            | Expr::Null
            | Expr::Bool(_)
            | Expr::Number(_)
            | Expr::BigInt(_)
            | Expr::String(_)
            | Expr::This
            | Expr::Ident(_) => true,
            Expr::Unary { expr, .. } => Self::is_pure_for_reg(expr),
            Expr::Binary { left, right, .. } => {
                Self::is_pure_for_reg(left) && Self::is_pure_for_reg(right)
            }
            Expr::Member { object, optional: false, .. } => Self::is_pure_for_reg(object),
            Expr::Index { object, index, optional: false } => {
                Self::is_pure_for_reg(object) && Self::is_pure_for_reg(index)
            }
            _ => false,
        }
    }

    fn emit_load_var(&mut self, name: &str) {
        if let Some(r) = self.resolve_local(name) {
            self.emit(Op::Ldar(r));
        } else if let Some(u) = self.resolve_upvalue(name) {
            self.emit(Op::LdaUpvalue(u));
        } else {
            let c = self.add_str_const(name);
            let ic = self.alloc_ic();
            self.emit(Op::LdaGlobal { name: c, ic_slot: ic });
        }
    }

    fn emit_store_var(&mut self, name: &str) {
        if let Some(r) = self.resolve_local(name) {
            self.emit(Op::Star(r));
        } else if let Some(u) = self.resolve_upvalue(name) {
            self.emit(Op::StaUpvalue(u));
        } else {
            let c = self.add_str_const(name);
            self.emit(Op::StaGlobal(c));
        }
    }

    fn define_var_local(&mut self, name: &str) -> u16 {
        if let Some(&r) = self.scopes[0].locals.get(name) {
            return r;
        }
        let r = self.alloc_reg();
        self.scopes[0].locals.insert(name.to_string(), r);
        r
    }

    fn emit_bind_var(&mut self, name: &str) {
        self.emit_bind_var_kind(name, false);
    }

    fn emit_bind_var_kind(&mut self, name: &str, is_var: bool) {
        if is_var {
            if self.is_script {
                let c = self.add_str_const(name);
                self.emit(Op::DefGlobal(c));
            } else {
                let r = self.define_var_local(name);
                self.emit(Op::Star(r));
            }
        } else if self.is_script && self.scopes.len() == 1 {
            let c = self.add_str_const(name);
            self.emit(Op::DefGlobal(c));
        } else {
            let r = self.define_local(name);
            self.emit(Op::Star(r));
        }
    }

    fn compile_func_chunk(
        &mut self,
        name: &str,
        params: &[Param],
        body: &[Stmt],
        is_arrow: bool,
        is_async: bool,
    ) -> Result<Rc<BytecodeChunk>, V8Error> {
        self.compile_func_chunk_named(name, None, params, body, is_arrow, is_async)
    }

    fn compile_func_chunk_named(
        &mut self,
        name: &str,
        self_bind: Option<&str>,
        params: &[Param],
        body: &[Stmt],
        is_arrow: bool,
        is_async: bool,
    ) -> Result<Rc<BytecodeChunk>, V8Error> {
        let mut child = Compiler::new(name.to_string(), Some(self), is_arrow, is_async);
        child.param_count = params.len() as u16;
        child.has_rest_param = params.last().map(|p| p.rest).unwrap_or(false);
        // First reserve parameter registers 0..params.len() contiguously so `make_frame`
        // maps `args[i] -> regs[i]` even when earlier default expressions allocate temps!
        let param_regs: Vec<u16> = params.iter().map(|p| child.define_local(&p.name)).collect();
        for (p, &r) in params.iter().zip(param_regs.iter()) {
            if let Some(def) = &p.default {
                let tmp = child.alloc_reg();
                child.emit(Op::LdaUndefined);
                child.emit(Op::Star(tmp));
                child.emit(Op::Ldar(r));
                child.emit(Op::StrictEq(tmp));
                let j = child.emit(Op::JumpIfFalse(0));
                child.compile_expr(def)?;
                child.emit(Op::Star(r));
                let end = child.code.len() as u32;
                child.patch_jump(j, end);
            }
        }
        if let Some(sn) = self_bind {
            if child.resolve_local(sn).is_none() {
                let r = child.define_local(sn);
                child.self_reg = Some(r);
            }
        }
        // Pre-allocate local slots for all hoisted `function` & `var` declarations AND top-level
        // `let`/`const` bindings in this function body so hoisted functions capture them as upvalues.
        child.predeclare_hoisted_vars(body, true);
        // Hoist nested function declarations
        for s in body {
            if let Stmt::FunctionDecl { name, params, body, is_async } = s {
                child.compile_func_decl(name, params, body, *is_async)?;
            }
        }
        for s in body {
            if !matches!(s, Stmt::FunctionDecl { .. }) {
                child.compile_stmt(s)?;
            }
        }
        child.emit(Op::LdaUndefined);
        child.emit(Op::Return);
        Ok(Rc::new(child.finish()))
    }

    fn predeclare_pattern(&mut self, pat: &Pattern) {
        match pat {
            Pattern::Ident(n) => {
                self.define_var_local(n);
            }
            Pattern::Array(items) => {
                for p in items.iter().flatten() {
                    self.predeclare_pattern(p);
                }
            }
            Pattern::Object(pairs) => {
                for (_, p) in pairs {
                    self.predeclare_pattern(p);
                }
            }
            Pattern::Rest(inner) | Pattern::Default(inner, _) => {
                self.predeclare_pattern(inner);
            }
        }
    }

    fn predeclare_hoisted_vars(&mut self, stmts: &[Stmt], include_lexical: bool) {
        for s in stmts {
            match s {
                Stmt::FunctionDecl { name, .. } => {
                    self.define_var_local(name);
                }
                Stmt::ClassDecl { name, .. } => {
                    if include_lexical {
                        self.define_var_local(name);
                    }
                }
                Stmt::VarDecl { kind, decls } => {
                    if matches!(kind, VarKind::Var) || include_lexical {
                        for (pat, _) in decls {
                            self.predeclare_pattern(pat);
                        }
                    }
                }
                Stmt::Block(inner) => self.predeclare_hoisted_vars(inner, false),
                Stmt::Labeled { body, .. } => {
                    self.predeclare_hoisted_vars(std::slice::from_ref(body.as_ref()), false);
                }
                Stmt::If {
                    then_branch,
                    else_branch,
                    ..
                } => {
                    self.predeclare_hoisted_vars(std::slice::from_ref(then_branch.as_ref()), false);
                    if let Some(eb) = else_branch {
                        self.predeclare_hoisted_vars(std::slice::from_ref(eb.as_ref()), false);
                    }
                }
                Stmt::While { body, .. } | Stmt::DoWhile { body, .. } => {
                    self.predeclare_hoisted_vars(std::slice::from_ref(body.as_ref()), false);
                }
                Stmt::For { init, body, .. } => {
                    if let Some(i) = init {
                        self.predeclare_hoisted_vars(std::slice::from_ref(i.as_ref()), false);
                    }
                    self.predeclare_hoisted_vars(std::slice::from_ref(body.as_ref()), false);
                }
                Stmt::Try {
                    body,
                    catch_body,
                    finally_body,
                    ..
                } => {
                    self.predeclare_hoisted_vars(body, false);
                    if let Some(cb) = catch_body {
                        self.predeclare_hoisted_vars(cb, false);
                    }
                    if let Some(fb) = finally_body {
                        self.predeclare_hoisted_vars(fb, false);
                    }
                }
                _ => {}
            }
        }
    }

    fn emit_unwind_try(&mut self, min_loop_depth: usize) -> Result<(), V8Error> {
        let mut to_unwind = Vec::new();
        for ctx in self.try_stack.iter().rev() {
            if ctx.loop_depth >= min_loop_depth {
                to_unwind.push(ctx.clone());
            } else {
                break;
            }
        }
        if to_unwind.is_empty() {
            return Ok(());
        }
        let saved_stack = self.try_stack.clone();
        let mut remaining = self.try_stack.len();
        for ctx in to_unwind {
            remaining = remaining.saturating_sub(1);
            if ctx.in_try_body {
                self.emit(Op::PopTry);
            }
            if let Some(fb) = ctx.finally_body {
                self.try_stack.truncate(remaining);
                self.push_scope();
                for s in &fb {
                    self.compile_stmt(s)?;
                }
                self.pop_scope();
            }
        }
        self.try_stack = saved_stack;
        Ok(())
    }

    fn compile_pattern_bind(&mut self, pat: &Pattern, is_var: bool) -> Result<(), V8Error> {
        match pat {
            Pattern::Ident(name) => {
                self.emit_bind_var_kind(name, is_var);
                Ok(())
            }
            Pattern::Rest(inner) => self.compile_pattern_bind(inner, is_var),
            Pattern::Default(inner, def_expr) => {
                let val_reg = self.alloc_reg();
                self.emit(Op::Star(val_reg));
                let j_ok = self.emit(Op::JumpIfNotNullish(0));
                self.compile_expr(def_expr)?;
                self.emit(Op::Star(val_reg));
                let end_pc = self.code.len() as u32;
                self.patch_jump(j_ok, end_pc);
                self.emit(Op::Ldar(val_reg));
                self.compile_pattern_bind(inner, is_var)
            }
            Pattern::Array(items) => {
                let arr_reg = self.alloc_reg();
                self.emit(Op::Star(arr_reg));
                let idx_reg = self.alloc_reg();
                for (i, slot) in items.iter().enumerate() {
                    if let Some(sub) = slot {
                        self.emit(Op::LdaSmi(i as i32));
                        self.emit(Op::Star(idx_reg));
                        self.emit(Op::GetKeyedProp {
                            obj: arr_reg,
                            key: idx_reg,
                        });
                        self.compile_pattern_bind(sub, is_var)?;
                    }
                }
                Ok(())
            }
            Pattern::Object(pairs) => {
                let obj_reg = self.alloc_reg();
                self.emit(Op::Star(obj_reg));
                let mut extracted: Vec<String> = Vec::new();
                for (key, sub) in pairs {
                    if matches!(sub, Pattern::Rest(_)) {
                        let rest_obj = self.alloc_reg();
                        self.emit(Op::CreateEmptyObject);
                        self.emit(Op::Star(rest_obj));
                        self.emit(Op::Ldar(obj_reg));
                        self.emit(Op::ObjectSpread(rest_obj));
                        if !extracted.is_empty() {
                            let kreg = self.alloc_reg();
                            for ek in &extracted {
                                let kc = self.add_str_const(ek);
                                self.emit(Op::LdaConst(kc));
                                self.emit(Op::Star(kreg));
                                self.emit(Op::DeleteProp {
                                    obj: rest_obj,
                                    key: kreg,
                                });
                            }
                        }
                        self.emit(Op::Ldar(rest_obj));
                        self.compile_pattern_bind(sub, is_var)?;
                    } else {
                        extracted.push(key.clone());
                        let name_c = self.add_str_const(key);
                        let ic = self.alloc_ic();
                        self.emit(Op::GetNamedProp {
                            obj: obj_reg,
                            name: name_c,
                            ic_slot: ic,
                        });
                        self.compile_pattern_bind(sub, is_var)?;
                    }
                }
                Ok(())
            }
        }
    }

    fn compile_func_decl(
        &mut self,
        name: &str,
        params: &[Param],
        body: &[Stmt],
        is_async: bool,
    ) -> Result<(), V8Error> {
        let chunk = self.compile_func_chunk(name, params, body, false, is_async)?;
        let cidx = self.add_fn_const(chunk);
        self.emit(Op::CreateClosure(cidx));
        self.emit_bind_var(name);
        Ok(())
    }

    fn compile_stmt(&mut self, stmt: &Stmt) -> Result<(), V8Error> {
        match stmt {
            Stmt::Empty => Ok(()),
            Stmt::Block(stmts) => {
                self.push_scope();
                for s in stmts {
                    self.compile_stmt(s)?;
                }
                self.pop_scope();
                Ok(())
            }
            Stmt::VarDecl { kind, decls } => {
                let is_var = matches!(kind, VarKind::Var);
                for (pat, init) in decls {
                    if let Some(e) = init {
                        self.compile_expr(e)?;
                    } else {
                        self.emit(Op::LdaUndefined);
                    }
                    self.compile_pattern_bind(pat, is_var)?;
                }
                Ok(())
            }
            Stmt::Expr(e) => self.compile_expr(e),
            Stmt::If {
                cond,
                then_branch,
                else_branch,
            } => {
                self.compile_expr(cond)?;
                let j_false = self.emit(Op::JumpIfFalse(0));
                self.compile_stmt(then_branch)?;
                if let Some(eb) = else_branch {
                    let j_end = self.emit(Op::Jump(0));
                    let else_pc = self.code.len() as u32;
                    self.patch_jump(j_false, else_pc);
                    self.compile_stmt(eb)?;
                    let end_pc = self.code.len() as u32;
                    self.patch_jump(j_end, end_pc);
                } else {
                    let end_pc = self.code.len() as u32;
                    self.patch_jump(j_false, end_pc);
                }
                Ok(())
            }
            Stmt::While { cond, body } => {
                let lbl = self.pending_label.take();
                let start_pc = self.code.len() as u32;
                self.loops.push(LoopCtx {
                    label: lbl,
                    is_loop: true,
                    continue_target: Some(start_pc),
                    continue_jumps: Vec::new(),
                    break_jumps: Vec::new(),
                });
                self.compile_expr(cond)?;
                let j_exit = self.emit(Op::JumpIfFalse(0));
                self.compile_stmt(body)?;
                self.emit(Op::Jump(start_pc));
                let end_pc = self.code.len() as u32;
                self.patch_jump(j_exit, end_pc);
                let lctx = self.loops.pop().unwrap();
                for bj in lctx.break_jumps {
                    self.patch_jump(bj, end_pc);
                }
                Ok(())
            }
            Stmt::DoWhile { body, cond } => {
                let lbl = self.pending_label.take();
                let start_pc = self.code.len() as u32;
                self.loops.push(LoopCtx {
                    label: lbl,
                    is_loop: true,
                    continue_target: None,
                    continue_jumps: Vec::new(),
                    break_jumps: Vec::new(),
                });
                self.compile_stmt(body)?;
                let cond_pc = self.code.len() as u32;
                self.compile_expr(cond)?;
                self.emit(Op::JumpIfTrue(start_pc));
                let end_pc = self.code.len() as u32;
                let lctx = self.loops.pop().unwrap();
                for cj in lctx.continue_jumps {
                    self.patch_jump(cj, cond_pc);
                }
                for bj in lctx.break_jumps {
                    self.patch_jump(bj, end_pc);
                }
                Ok(())
            }
            Stmt::For {
                init,
                cond,
                update,
                body,
            } => {
                let lbl = self.pending_label.take();
                self.push_scope();
                if let Some(i) = init {
                    self.compile_stmt(i)?;
                }
                let cond_pc = self.code.len() as u32;
                self.loops.push(LoopCtx {
                    label: lbl,
                    is_loop: true,
                    continue_target: None,
                    continue_jumps: Vec::new(),
                    break_jumps: Vec::new(),
                });
                let j_exit = if let Some(c) = cond {
                    self.compile_expr(c)?;
                    Some(self.emit(Op::JumpIfFalse(0)))
                } else {
                    None
                };
                self.compile_stmt(body)?;
                let upd_pc = self.code.len() as u32;
                if let Some(u) = update {
                    self.compile_expr(u)?;
                }
                self.emit(Op::Jump(cond_pc));
                let end_pc = self.code.len() as u32;
                if let Some(je) = j_exit {
                    self.patch_jump(je, end_pc);
                }
                let lctx = self.loops.pop().unwrap();
                for cj in lctx.continue_jumps {
                    self.patch_jump(cj, upd_pc);
                }
                for bj in lctx.break_jumps {
                    self.patch_jump(bj, end_pc);
                }
                self.pop_scope();
                Ok(())
            }
            Stmt::ForOf {
                binding,
                iterable,
                body,
                is_for_in,
            } => {
                self.push_scope();
                self.compile_expr(iterable)?;
                if *is_for_in {
                    self.emit(Op::OwnKeys);
                }
                let arr_reg = self.alloc_reg();
                self.emit(Op::Star(arr_reg));
                let idx_reg = self.alloc_reg();
                self.emit(Op::LdaSmi(0));
                self.emit(Op::Star(idx_reg));
                let len_reg = self.alloc_reg();
                let len_c = self.add_str_const("length");
                let ic = self.alloc_ic();
                self.emit(Op::GetNamedProp {
                    obj: arr_reg,
                    name: len_c,
                    ic_slot: ic,
                });
                self.emit(Op::Star(len_reg));

                let cond_pc = self.code.len() as u32;
                let lbl = self.pending_label.take();
                self.loops.push(LoopCtx {
                    label: lbl,
                    is_loop: true,
                    continue_target: None,
                    continue_jumps: Vec::new(),
                    break_jumps: Vec::new(),
                });
                self.emit(Op::Ldar(len_reg));
                self.emit(Op::Lt(idx_reg));
                let j_exit = self.emit(Op::JumpIfFalse(0));

                self.emit(Op::GetKeyedProp {
                    obj: arr_reg,
                    key: idx_reg,
                });
                self.compile_pattern_bind(binding, false)?;
                self.compile_stmt(body)?;

                let upd_pc = self.code.len() as u32;
                self.emit(Op::LdaSmi(1));
                self.emit(Op::Add(idx_reg));
                self.emit(Op::Star(idx_reg));
                self.emit(Op::Jump(cond_pc));

                let end_pc = self.code.len() as u32;
                self.patch_jump(j_exit, end_pc);
                let lctx = self.loops.pop().unwrap();
                for cj in lctx.continue_jumps {
                    self.patch_jump(cj, upd_pc);
                }
                for bj in lctx.break_jumps {
                    self.patch_jump(bj, end_pc);
                }
                self.pop_scope();
                Ok(())
            }
            Stmt::Switch {
                discriminant,
                cases,
            } => {
                self.compile_expr(discriminant)?;
                let disc_reg = self.alloc_reg();
                self.emit(Op::Star(disc_reg));
                let lbl = self.pending_label.take();
                self.loops.push(LoopCtx {
                    label: lbl,
                    is_loop: false,
                    continue_target: None,
                    continue_jumps: Vec::new(),
                    break_jumps: Vec::new(),
                });
                let mut case_jumps = Vec::new();
                let mut default_idx = None;
                for (i, (test, _)) in cases.iter().enumerate() {
                    if let Some(t) = test {
                        self.compile_expr(t)?;
                        self.emit(Op::StrictEq(disc_reg));
                        let j = self.emit(Op::JumpIfTrue(0));
                        case_jumps.push((i, j));
                    } else {
                        default_idx = Some(i);
                    }
                }
                let j_default = self.emit(Op::Jump(0));
                let mut case_pcs = Vec::new();
                for (_, stmts) in cases {
                    case_pcs.push(self.code.len() as u32);
                    for s in stmts {
                        self.compile_stmt(s)?;
                    }
                }
                let end_pc = self.code.len() as u32;
                for (i, j) in case_jumps {
                    self.patch_jump(j, case_pcs[i]);
                }
                self.patch_jump(
                    j_default,
                    default_idx.map(|i| case_pcs[i]).unwrap_or(end_pc),
                );
                let lctx = self.loops.pop().unwrap();
                for bj in lctx.break_jumps {
                    self.patch_jump(bj, end_pc);
                }
                Ok(())
            }
            Stmt::Labeled { label, body } => {
                let is_loop_body = matches!(
                    body.as_ref(),
                    Stmt::While { .. }
                        | Stmt::DoWhile { .. }
                        | Stmt::For { .. }
                        | Stmt::ForOf { .. }
                        | Stmt::Switch { .. }
                );
                if is_loop_body {
                    self.pending_label = Some(label.clone());
                    self.compile_stmt(body)?;
                    self.pending_label = None;
                } else {
                    self.loops.push(LoopCtx {
                        label: Some(label.clone()),
                        is_loop: false,
                        continue_target: None,
                        continue_jumps: Vec::new(),
                        break_jumps: Vec::new(),
                    });
                    self.compile_stmt(body)?;
                    let end_pc = self.code.len() as u32;
                    let lctx = self.loops.pop().unwrap();
                    for bj in lctx.break_jumps {
                        self.patch_jump(bj, end_pc);
                    }
                }
                Ok(())
            }
            Stmt::Break(target_lbl) => {
                let idx = if let Some(lbl) = target_lbl {
                    self.loops
                        .iter()
                        .rposition(|l| l.label.as_deref() == Some(lbl.as_str()))
                } else {
                    self.loops
                        .iter()
                        .rposition(|l| l.is_loop || l.label.is_none())
                };
                if let Some(i) = idx {
                    self.emit_unwind_try(i + 1)?;
                    let j = self.emit(Op::Jump(0));
                    self.loops[i].break_jumps.push(j);
                }
                Ok(())
            }
            Stmt::Continue(target_lbl) => {
                let idx = if let Some(lbl) = target_lbl {
                    self.loops
                        .iter()
                        .rposition(|l| l.is_loop && l.label.as_deref() == Some(lbl.as_str()))
                } else {
                    self.loops.iter().rposition(|l| l.is_loop)
                };
                if let Some(i) = idx {
                    self.emit_unwind_try(i + 1)?;
                    if let Some(t) = self.loops[i].continue_target {
                        self.emit(Op::Jump(t));
                    } else {
                        let j = self.emit(Op::Jump(0));
                        self.loops[i].continue_jumps.push(j);
                    }
                }
                Ok(())
            }
            Stmt::Return(e) => {
                if let Some(expr) = e {
                    self.compile_expr(expr)?;
                } else {
                    self.emit(Op::LdaUndefined);
                }
                if !self.try_stack.is_empty() {
                    let ret_reg = self.alloc_reg();
                    self.emit(Op::Star(ret_reg));
                    self.emit_unwind_try(0)?;
                    self.emit(Op::Ldar(ret_reg));
                }
                self.emit(Op::Return);
                Ok(())
            }
            Stmt::Throw(e) => {
                self.compile_expr(e)?;
                self.emit(Op::Throw);
                Ok(())
            }
            Stmt::Try {
                body,
                catch_param,
                catch_body,
                finally_body,
            } => {
                let loop_depth = self.loops.len();
                let catch_reg = self.alloc_reg();
                let push_idx = self.emit(Op::PushTry {
                    catch_pc: 0,
                    catch_reg,
                });
                self.try_stack.push(TryCtx {
                    loop_depth,
                    in_try_body: true,
                    finally_body: finally_body.clone(),
                });
                self.push_scope();
                for s in body {
                    self.compile_stmt(s)?;
                }
                self.pop_scope();
                self.emit(Op::PopTry);
                let j_after_catch = self.emit(Op::Jump(0));

                let catch_pc = self.code.len() as u32;
                self.patch_jump(push_idx, catch_pc);
                if let Some(cb) = catch_body {
                    if let Some(fb) = finally_body {
                        // Wrap catch body so exceptions thrown inside catch still run finally and rethrow
                        let catch_err_reg = self.alloc_reg();
                        let catch_push = self.emit(Op::PushTry {
                            catch_pc: 0,
                            catch_reg: catch_err_reg,
                        });
                        if let Some(top) = self.try_stack.last_mut() {
                            top.in_try_body = true;
                        }
                        self.push_scope();
                        if let Some(cp) = catch_param {
                            self.emit(Op::Ldar(catch_reg));
                            self.compile_pattern_bind(cp, false)?;
                        }
                        for s in cb {
                            self.compile_stmt(s)?;
                        }
                        self.pop_scope();
                        self.emit(Op::PopTry);
                        let j_catch_ok = self.emit(Op::Jump(0));

                        let catch_err_pc = self.code.len() as u32;
                        self.patch_jump(catch_push, catch_err_pc);
                        let saved = self.try_stack.pop();
                        self.push_scope();
                        for s in fb {
                            self.compile_stmt(s)?;
                        }
                        self.pop_scope();
                        self.emit(Op::Ldar(catch_err_reg));
                        self.emit(Op::Throw);

                        let after_pc = self.code.len() as u32;
                        self.patch_jump(j_after_catch, after_pc);
                        self.patch_jump(j_catch_ok, after_pc);
                        let _ = saved;
                        self.push_scope();
                        for s in fb {
                            self.compile_stmt(s)?;
                        }
                        self.pop_scope();
                    } else {
                        self.try_stack.pop();
                        self.push_scope();
                        if let Some(cp) = catch_param {
                            self.emit(Op::Ldar(catch_reg));
                            self.compile_pattern_bind(cp, false)?;
                        }
                        for s in cb {
                            self.compile_stmt(s)?;
                        }
                        self.pop_scope();
                        let after_pc = self.code.len() as u32;
                        self.patch_jump(j_after_catch, after_pc);
                    }
                } else if let Some(fb) = finally_body {
                    // try { ... } finally { ... } with no catch: run finally then rethrow on exception!
                    self.try_stack.pop();
                    self.push_scope();
                    for s in fb {
                        self.compile_stmt(s)?;
                    }
                    self.pop_scope();
                    self.emit(Op::Ldar(catch_reg));
                    self.emit(Op::Throw);

                    let after_pc = self.code.len() as u32;
                    self.patch_jump(j_after_catch, after_pc);
                    self.push_scope();
                    for s in fb {
                        self.compile_stmt(s)?;
                    }
                    self.pop_scope();
                } else {
                    self.try_stack.pop();
                    let after_pc = self.code.len() as u32;
                    self.patch_jump(j_after_catch, after_pc);
                }
                Ok(())
            }
            Stmt::FunctionDecl { name, params, body, is_async } => {
                self.compile_func_decl(name, params, body, *is_async)
            }
            Stmt::ClassDecl {
                name,
                super_class,
                constructor,
                methods,
                static_fields,
                static_blocks,
            } => {
                self.compile_class_value(name, super_class.as_deref(), constructor, methods, static_fields, static_blocks)?;
                self.emit_bind_var(name);
                Ok(())
            }
        }
    }

    fn compile_class_value(
        &mut self,
        name: &str,
        super_class: Option<&Expr>,
        constructor: &Option<(Vec<Param>, Vec<Stmt>)>,
        methods: &[(String, Vec<Param>, Vec<Stmt>, bool)],
        static_fields: &[(String, Expr)],
        static_blocks: &[Vec<Stmt>],
    ) -> Result<(), V8Error> {
        self.push_scope();
        let sup_reg_opt = if let Some(sup_expr) = super_class {
            self.compile_expr(sup_expr)?;
            let sr = self.define_local("__hc_super");
            self.emit(Op::Star(sr));
            Some(sr)
        } else {
            None
        };
        // ES2022 ClassDefinitionEvaluation: create inner class-name binding visible to
        // constructor, methods, static fields, and `static { ... }` blocks.
        let class_binding_reg = if !name.is_empty() && name != "<class>" {
            Some(self.define_local(name))
        } else {
            None
        };

        let (cparams, cbody) = match constructor {
            Some(c) => c.clone(),
            None if sup_reg_opt.is_some() => (
                vec![Param {
                    name: "__hc_sargs".into(),
                    default: None,
                    rest: true,
                }],
                vec![Stmt::Expr(Expr::Call {
                    callee: Box::new(Expr::Super),
                    args: vec![CallArg::Spread(Expr::Ident("__hc_sargs".into()))],
                    optional: false,
                })],
            ),
            None => (Vec::new(), Vec::new()),
        };
        let ctor_chunk = self.compile_func_chunk(name, &cparams, &cbody, false, false)?;
        let cidx = self.add_fn_const(ctor_chunk);
        self.emit(Op::CreateClosure(cidx));
        let ctor_reg = self.alloc_reg();
        self.emit(Op::Star(ctor_reg));
        if let Some(cbr) = class_binding_reg {
            self.emit(Op::Ldar(ctor_reg));
            self.emit(Op::Star(cbr));
        }

        self.emit(Op::CreateEmptyObject);
        let proto_reg = self.alloc_reg();
        self.emit(Op::Star(proto_reg));
        if let Some(sup_reg) = sup_reg_opt {
            let p_c = self.add_str_const("prototype");
            let ic = self.alloc_ic();
            self.emit(Op::GetNamedProp {
                obj: sup_reg,
                name: p_c,
                ic_slot: ic,
            });
            self.emit(Op::SetPrototype(proto_reg));
            self.emit(Op::Ldar(sup_reg));
            self.emit(Op::SetPrototype(ctor_reg));
            let sc = self.add_str_const("__super");
            let ic_s = self.alloc_ic();
            self.emit(Op::SetNamedProp {
                obj: ctor_reg,
                name: sc,
                ic_slot: ic_s,
            });
        }
        for (mname, mparams, mbody, is_static) in methods {
            let mchunk = self.compile_func_chunk(mname, mparams, mbody, false, false)?;
            let midx = self.add_fn_const(mchunk);
            self.emit(Op::CreateClosure(midx));
            let target = if *is_static { ctor_reg } else { proto_reg };
            if let Some(prop) = mname.strip_prefix("__acc_get_") {
                let m_c = self.add_str_const(prop);
                self.emit(Op::DefineAccessor {
                    obj: target,
                    name: m_c,
                    is_setter: false,
                });
            } else if let Some(prop) = mname.strip_prefix("__acc_set_") {
                let m_c = self.add_str_const(prop);
                self.emit(Op::DefineAccessor {
                    obj: target,
                    name: m_c,
                    is_setter: true,
                });
            } else {
                let m_c = self.add_str_const(mname);
                let ic = self.alloc_ic();
                self.emit(Op::SetNamedProp {
                    obj: target,
                    name: m_c,
                    ic_slot: ic,
                });
            }
        }
        self.emit(Op::Ldar(ctor_reg));
        let ctor_c = self.add_str_const("constructor");
        let ic_c = self.alloc_ic();
        self.emit(Op::SetNamedProp {
            obj: proto_reg,
            name: ctor_c,
            ic_slot: ic_c,
        });
        self.emit(Op::Ldar(proto_reg));
        let proto_c = self.add_str_const("prototype");
        let ic = self.alloc_ic();
        self.emit(Op::SetNamedProp {
            obj: ctor_reg,
            name: proto_c,
            ic_slot: ic,
        });
        for (fname, fexpr) in static_fields {
            self.compile_expr(fexpr)?;
            let fc = self.add_str_const(fname);
            let ic_f = self.alloc_ic();
            self.emit(Op::SetNamedProp {
                obj: ctor_reg,
                name: fc,
                ic_slot: ic_f,
            });
        }
        for block in static_blocks {
            let bchunk = self.compile_func_chunk("<static>", &[], block, false, false)?;
            let bidx = self.add_fn_const(bchunk);
            self.emit(Op::CreateClosure(bidx));
            let breg = self.alloc_reg();
            self.emit(Op::Star(breg));
            self.emit(Op::Call {
                callee: breg,
                receiver: ctor_reg,
                first_arg: 0,
                arg_count: 0,
                method_name: None,
            });
        }
        self.pop_scope();
        self.emit(Op::Ldar(ctor_reg));
        Ok(())
    }

    fn compile_expr(&mut self, expr: &Expr) -> Result<(), V8Error> {
        match expr {
            Expr::Undefined => {
                self.emit(Op::LdaUndefined);
                Ok(())
            }
            Expr::Null => {
                self.emit(Op::LdaNull);
                Ok(())
            }
            Expr::Bool(true) => {
                self.emit(Op::LdaTrue);
                Ok(())
            }
            Expr::Bool(false) => {
                self.emit(Op::LdaFalse);
                Ok(())
            }
            Expr::Number(n) => {
                if n.is_finite()
                    && n.fract() == 0.0
                    && *n >= (i32::MIN as f64)
                    && *n <= (i32::MAX as f64)
                    && !(*n == 0.0 && n.is_sign_negative())
                {
                    self.emit(Op::LdaSmi(*n as i32));
                } else {
                    let c = self.add_num_const(*n);
                    self.emit(Op::LdaConst(c));
                }
                Ok(())
            }
            Expr::BigInt(raw) => {
                let bi = JsBigInt::parse(raw).unwrap_or_else(JsBigInt::zero);
                let c = self.add_bigint_const(bi);
                self.emit(Op::LdaBigInt(c));
                Ok(())
            }
            Expr::String(s) => {
                let c = self.add_str_const(s);
                self.emit(Op::LdaConst(c));
                Ok(())
            }
            Expr::Regex(p, f) => {
                let pc = self.add_str_const(p);
                let fc = self.add_str_const(f);
                self.emit(Op::CreateRegex(pc, fc));
                Ok(())
            }
            Expr::This => {
                self.emit(Op::LdaThis);
                Ok(())
            }
            Expr::Super => {
                self.emit_load_var("__hc_super");
                Ok(())
            }
            Expr::Class {
                name,
                super_class,
                constructor,
                methods,
                static_fields,
                static_blocks,
            } => self.compile_class_value(
                name.as_deref().unwrap_or("<class>"),
                super_class.as_deref(),
                constructor,
                methods,
                static_fields,
                static_blocks,
            ),
            Expr::Yield(inner) => {
                if let Some(e) = inner {
                    self.compile_expr(e)?;
                } else {
                    self.emit(Op::LdaUndefined);
                }
                Ok(())
            }
            Expr::Await(inner) => {
                self.compile_expr(inner)?;
                self.emit(Op::Await);
                Ok(())
            }
            Expr::Ident(name) => {
                self.emit_load_var(name);
                Ok(())
            }
            Expr::Template { quasis, exprs } => {
                let first = self.add_str_const(&quasis[0]);
                self.emit(Op::LdaConst(first));
                let acc_reg = self.alloc_reg();
                self.emit(Op::Star(acc_reg));
                for (i, e) in exprs.iter().enumerate() {
                    self.compile_expr(e)?;
                    self.emit(Op::Add(acc_reg));
                    self.emit(Op::Star(acc_reg));
                    if let Some(q) = quasis.get(i + 1) {
                        if !q.is_empty() {
                            let qc = self.add_str_const(q);
                            self.emit(Op::LdaConst(qc));
                            self.emit(Op::Add(acc_reg));
                            self.emit(Op::Star(acc_reg));
                        }
                    }
                }
                self.emit(Op::Ldar(acc_reg));
                Ok(())
            }
            Expr::Array(elems) => {
                let has_spread = elems.iter().any(|e| matches!(e, ArrayElem::Spread(_)));
                if !has_spread {
                    let base = self.alloc_regs(elems.len() as u16);
                    for (i, el) in elems.iter().enumerate() {
                        if let ArrayElem::Expr(e) = el {
                            self.compile_expr(e)?;
                            self.emit(Op::Star(base + i as u16));
                        }
                    }
                    self.emit(Op::CreateArray(base, elems.len() as u16));
                } else {
                    let arr_reg = self.alloc_reg();
                    self.emit(Op::CreateArray(0, 0));
                    self.emit(Op::Star(arr_reg));
                    for el in elems {
                        match el {
                            ArrayElem::Expr(e) => {
                                self.compile_expr(e)?;
                                self.emit(Op::ArrayPush(arr_reg));
                            }
                            ArrayElem::Spread(e) => {
                                self.compile_expr(e)?;
                                self.emit(Op::ArraySpread(arr_reg));
                            }
                        }
                    }
                    self.emit(Op::Ldar(arr_reg));
                }
                Ok(())
            }
            Expr::Object(props) => {
                let obj_reg = self.alloc_reg();
                self.emit(Op::CreateEmptyObject);
                self.emit(Op::Star(obj_reg));
                for p in props {
                    match p {
                        ObjectProp::KeyValue {
                            key,
                            value,
                            computed,
                        } => {
                            if !*computed {
                                if let Expr::String(k) = key {
                                    self.compile_expr(value)?;
                                    let nc = self.add_str_const(k);
                                    let ic = self.alloc_ic();
                                    self.emit(Op::SetNamedProp {
                                        obj: obj_reg,
                                        name: nc,
                                        ic_slot: ic,
                                    });
                                    continue;
                                }
                            }
                            let key_reg = self.alloc_reg();
                            self.compile_expr(key)?;
                            self.emit(Op::Star(key_reg));
                            self.compile_expr(value)?;
                            self.emit(Op::SetKeyedProp {
                                obj: obj_reg,
                                key: key_reg,
                            });
                        }
                        ObjectProp::Accessor { key, func, is_setter } => {
                            self.compile_expr(func)?;
                            let nc = self.add_str_const(key);
                            self.emit(Op::DefineAccessor {
                                obj: obj_reg,
                                name: nc,
                                is_setter: *is_setter,
                            });
                        }
                        ObjectProp::Spread(e) => {
                            self.compile_expr(e)?;
                            self.emit(Op::ObjectSpread(obj_reg));
                        }
                    }
                }
                self.emit(Op::Ldar(obj_reg));
                Ok(())
            }
            Expr::Function {
                name,
                params,
                body,
                is_arrow,
                is_async,
            } => {
                let fn_name = name.as_deref().unwrap_or("<anonymous>");
                let chunk = self.compile_func_chunk_named(
                    fn_name,
                    name.as_deref(),
                    params,
                    body,
                    *is_arrow,
                    *is_async,
                )?;
                let cidx = self.add_fn_const(chunk);
                self.emit(Op::CreateClosure(cidx));
                Ok(())
            }
            Expr::Unary { op, expr } => {
                self.compile_expr(expr)?;
                match op {
                    UnaryOp::Neg => {
                        self.emit(Op::Neg);
                    }
                    UnaryOp::Pos => {
                        self.emit(Op::Pos);
                    }
                    UnaryOp::Not => {
                        self.emit(Op::LogicalNot);
                    }
                    UnaryOp::BitNot => {
                        self.emit(Op::BitNot);
                    }
                    UnaryOp::Typeof => {
                        self.emit(Op::Typeof);
                    }
                    UnaryOp::Void => {
                        self.emit(Op::LdaUndefined);
                    }
                }
                Ok(())
            }
            Expr::Delete(target) => match target.as_ref() {
                Expr::Member {
                    object, property, ..
                } => {
                    let obj_reg = self.alloc_reg();
                    self.compile_expr(object)?;
                    self.emit(Op::Star(obj_reg));
                    let key_reg = self.alloc_reg();
                    let kc = self.add_str_const(property);
                    self.emit(Op::LdaConst(kc));
                    self.emit(Op::Star(key_reg));
                    self.emit(Op::DeleteProp {
                        obj: obj_reg,
                        key: key_reg,
                    });
                    Ok(())
                }
                Expr::Index { object, index, .. } => {
                    let obj_reg = self.alloc_reg();
                    self.compile_expr(object)?;
                    self.emit(Op::Star(obj_reg));
                    let key_reg = self.alloc_reg();
                    self.compile_expr(index)?;
                    self.emit(Op::Star(key_reg));
                    self.emit(Op::DeleteProp {
                        obj: obj_reg,
                        key: key_reg,
                    });
                    Ok(())
                }
                _ => {
                    self.emit(Op::LdaTrue);
                    Ok(())
                }
            },
            Expr::Update {
                prefix,
                inc,
                target,
            } => {
                let delta = if *inc { 1 } else { -1 };
                match target.as_ref() {
                    Expr::Ident(name) => {
                        let old_reg = self.alloc_reg();
                        self.emit_load_var(name);
                        self.emit(Op::Pos);
                        self.emit(Op::Star(old_reg));
                        self.emit(Op::LdaSmi(delta));
                        self.emit(Op::Add(old_reg));
                        self.emit_store_var(name);
                        if !*prefix {
                            self.emit(Op::Ldar(old_reg));
                        }
                        Ok(())
                    }
                    Expr::Member {
                        object, property, ..
                    } => {
                        let obj_reg = self.alloc_reg();
                        self.compile_expr(object)?;
                        self.emit(Op::Star(obj_reg));
                        let nc = self.add_str_const(property);
                        let ic1 = self.alloc_ic();
                        self.emit(Op::GetNamedProp {
                            obj: obj_reg,
                            name: nc,
                            ic_slot: ic1,
                        });
                        let old_reg = self.alloc_reg();
                        self.emit(Op::Pos);
                        self.emit(Op::Star(old_reg));
                        self.emit(Op::LdaSmi(delta));
                        self.emit(Op::Add(old_reg));
                        let ic2 = self.alloc_ic();
                        self.emit(Op::SetNamedProp {
                            obj: obj_reg,
                            name: nc,
                            ic_slot: ic2,
                        });
                        if !*prefix {
                            self.emit(Op::Ldar(old_reg));
                        }
                        Ok(())
                    }
                    Expr::Index { object, index, .. } => {
                        let obj_reg = self.alloc_reg();
                        self.compile_expr(object)?;
                        self.emit(Op::Star(obj_reg));
                        let key_reg = self.alloc_reg();
                        self.compile_expr(index)?;
                        self.emit(Op::Star(key_reg));
                        self.emit(Op::GetKeyedProp {
                            obj: obj_reg,
                            key: key_reg,
                        });
                        let old_reg = self.alloc_reg();
                        self.emit(Op::Pos);
                        self.emit(Op::Star(old_reg));
                        self.emit(Op::LdaSmi(delta));
                        self.emit(Op::Add(old_reg));
                        self.emit(Op::SetKeyedProp {
                            obj: obj_reg,
                            key: key_reg,
                        });
                        if !*prefix {
                            self.emit(Op::Ldar(old_reg));
                        }
                        Ok(())
                    }
                    _ => Err(V8Error::SyntaxError("invalid update target".into())),
                }
            }
            Expr::Binary { op, left, right } => {
                let saved = self.next_reg;
                let lhs_reg = if let Some(r) = self.expr_local_or_this(left) {
                    if r != REG_THIS && Self::is_pure_for_reg(right) {
                        r
                    } else {
                        let tmp = self.alloc_reg();
                        self.compile_expr(left)?;
                        self.emit(Op::Star(tmp));
                        tmp
                    }
                } else {
                    let tmp = self.alloc_reg();
                    self.compile_expr(left)?;
                    self.emit(Op::Star(tmp));
                    tmp
                };
                self.compile_expr(right)?;
                let inst = match op {
                    BinOp::Add => Op::Add(lhs_reg),
                    BinOp::Sub => Op::Sub(lhs_reg),
                    BinOp::Mul => Op::Mul(lhs_reg),
                    BinOp::Div => Op::Div(lhs_reg),
                    BinOp::Mod => Op::Mod(lhs_reg),
                    BinOp::Pow => Op::Pow(lhs_reg),
                    BinOp::BitAnd => Op::BitAnd(lhs_reg),
                    BinOp::BitOr => Op::BitOr(lhs_reg),
                    BinOp::BitXor => Op::BitXor(lhs_reg),
                    BinOp::Shl => Op::Shl(lhs_reg),
                    BinOp::Shr => Op::Shr(lhs_reg),
                    BinOp::Ushr => Op::Ushr(lhs_reg),
                    BinOp::Eq => Op::Eq(lhs_reg),
                    BinOp::Neq => Op::Neq(lhs_reg),
                    BinOp::StrictEq => Op::StrictEq(lhs_reg),
                    BinOp::StrictNeq => Op::StrictNeq(lhs_reg),
                    BinOp::Lt => Op::Lt(lhs_reg),
                    BinOp::Le => Op::Le(lhs_reg),
                    BinOp::Gt => Op::Gt(lhs_reg),
                    BinOp::Ge => Op::Ge(lhs_reg),
                    BinOp::In => Op::In(lhs_reg),
                    BinOp::Instanceof => Op::Instanceof(lhs_reg),
                };
                self.emit(inst);
                self.reset_temp_reg(saved);
                Ok(())
            }
            Expr::Logical { op, left, right } => {
                self.compile_expr(left)?;
                let j = match op {
                    LogicalOp::And => self.emit(Op::JumpIfFalse(0)),
                    LogicalOp::Or => self.emit(Op::JumpIfTrue(0)),
                    LogicalOp::Nullish => self.emit(Op::JumpIfNotNullish(0)),
                };
                self.compile_expr(right)?;
                let end = self.code.len() as u32;
                self.patch_jump(j, end);
                Ok(())
            }
            Expr::Conditional {
                cond,
                then_expr,
                else_expr,
            } => {
                self.compile_expr(cond)?;
                let j_false = self.emit(Op::JumpIfFalse(0));
                self.compile_expr(then_expr)?;
                let j_end = self.emit(Op::Jump(0));
                let else_pc = self.code.len() as u32;
                self.patch_jump(j_false, else_pc);
                self.compile_expr(else_expr)?;
                let end_pc = self.code.len() as u32;
                self.patch_jump(j_end, end_pc);
                Ok(())
            }
            Expr::Assign { op, target, value } => self.compile_assign(*op, target, value),
            Expr::Member {
                object,
                property,
                optional,
            } => {
                if !*optional {
                    let saved = self.next_reg;
                    let obj_reg = if let Some(r) = self.expr_local_or_this(object) {
                        r
                    } else {
                        self.compile_expr(object)?;
                        let tmp = self.alloc_reg();
                        self.emit(Op::Star(tmp));
                        tmp
                    };
                    let nc = self.add_str_const(property);
                    let ic = self.alloc_ic();
                    self.emit(Op::GetNamedProp {
                        obj: obj_reg,
                        name: nc,
                        ic_slot: ic,
                    });
                    self.reset_temp_reg(saved);
                    return Ok(());
                }
                self.compile_expr(object)?;
                let j_null = self.emit(Op::JumpIfNullish(0));
                let saved = self.next_reg;
                let obj_reg = self.alloc_reg();
                self.emit(Op::Star(obj_reg));
                let nc = self.add_str_const(property);
                let ic = self.alloc_ic();
                self.emit(Op::GetNamedProp {
                    obj: obj_reg,
                    name: nc,
                    ic_slot: ic,
                });
                self.reset_temp_reg(saved);
                let j_end = self.emit(Op::Jump(0));
                let null_pc = self.code.len() as u32;
                self.patch_jump(j_null, null_pc);
                self.emit(Op::LdaUndefined);
                let end_pc = self.code.len() as u32;
                self.patch_jump(j_end, end_pc);
                Ok(())
            }
            Expr::Index {
                object,
                index,
                optional,
            } => {
                if !*optional {
                    let saved = self.next_reg;
                    let obj_reg = if let Some(r) = self.expr_local_or_this(object) {
                        if Self::is_pure_for_reg(index) {
                            r
                        } else {
                            self.compile_expr(object)?;
                            let tmp = self.alloc_reg();
                            self.emit(Op::Star(tmp));
                            tmp
                        }
                    } else {
                        self.compile_expr(object)?;
                        let tmp = self.alloc_reg();
                        self.emit(Op::Star(tmp));
                        tmp
                    };
                    let key_reg = if let Some(kr) = self.expr_local_or_this(index) {
                        if kr != REG_THIS {
                            kr
                        } else {
                            let tmp = self.alloc_reg();
                            self.compile_expr(index)?;
                            self.emit(Op::Star(tmp));
                            tmp
                        }
                    } else {
                        let tmp = self.alloc_reg();
                        self.compile_expr(index)?;
                        self.emit(Op::Star(tmp));
                        tmp
                    };
                    self.emit(Op::GetKeyedProp {
                        obj: obj_reg,
                        key: key_reg,
                    });
                    self.reset_temp_reg(saved);
                    return Ok(());
                }
                self.compile_expr(object)?;
                let j_null = self.emit(Op::JumpIfNullish(0));
                let saved = self.next_reg;
                let obj_reg = self.alloc_reg();
                self.emit(Op::Star(obj_reg));
                let key_reg = self.alloc_reg();
                self.compile_expr(index)?;
                self.emit(Op::Star(key_reg));
                self.emit(Op::GetKeyedProp {
                    obj: obj_reg,
                    key: key_reg,
                });
                self.reset_temp_reg(saved);
                let j_end = self.emit(Op::Jump(0));
                let null_pc = self.code.len() as u32;
                self.patch_jump(j_null, null_pc);
                self.emit(Op::LdaUndefined);
                let end_pc = self.code.len() as u32;
                self.patch_jump(j_end, end_pc);
                Ok(())
            }
            Expr::Call {
                callee,
                args,
                optional,
            } => {
                // Direct 1-instruction Math.* unary fast path (turns 17M Math.abs calls into single f64::abs!)
                if !optional && args.len() == 1 {
                    if let (
                        Expr::Member {
                            object,
                            property,
                            optional: false,
                        },
                        CallArg::Expr(arg_expr),
                    ) = (callee.as_ref(), &args[0])
                    {
                        if matches!(object.as_ref(), Expr::Ident(m) if m == "Math")
                            && self.resolve_local("Math").is_none()
                            && self.resolve_upvalue("Math").is_none()
                        {
                            let mop = match property.as_str() {
                                "abs" => Some(MathUnaryOp::Abs),
                                "sqrt" => Some(MathUnaryOp::Sqrt),
                                "floor" => Some(MathUnaryOp::Floor),
                                "ceil" => Some(MathUnaryOp::Ceil),
                                "round" => Some(MathUnaryOp::Round),
                                "sin" => Some(MathUnaryOp::Sin),
                                "cos" => Some(MathUnaryOp::Cos),
                                _ => None,
                            };
                            if let Some(op) = mop {
                                self.compile_expr(arg_expr)?;
                                self.emit(Op::MathUnary(op));
                                return Ok(());
                            }
                        }
                    }
                }
                let saved_call = self.next_reg;
                // Fast zero-allocation direct IIFE call (e.g. Three.js `tJ` & `HDRLoader` pixel loops!)
                if !optional && !args.iter().any(|a| matches!(a, CallArg::Spread(_))) {
                    if let Expr::Function {
                        name: None,
                        params,
                        body,
                        is_arrow: false,
                        is_async: false,
                    } = callee.as_ref()
                    {
                        let chunk = self.compile_func_chunk("<iife>", params, body, false, false)?;
                        let cidx = self.add_fn_const(chunk);
                        let arg_count = args.len() as u16;
                        let first_arg = self.alloc_regs(arg_count);
                        for (i, a) in args.iter().enumerate() {
                            if let CallArg::Expr(e) = a {
                                self.compile_expr(e)?;
                                self.emit(Op::Star(first_arg + i as u16));
                            }
                        }
                        self.emit(Op::CallDirect {
                            func_const: cidx,
                            first_arg,
                            arg_count,
                        });
                        self.reset_temp_reg(saved_call);
                        return Ok(());
                    }
                }
                let mut recv_reg = self.alloc_reg();
                let callee_reg = self.alloc_reg();
                let mut method_name: Option<u16> = None;
                match callee.as_ref() {
                    Expr::Super => {
                        recv_reg = REG_THIS;
                        self.emit_load_var("__hc_super");
                        self.emit(Op::Star(callee_reg));
                    }
                    Expr::Member {
                        object,
                        property,
                        optional: mem_opt,
                    } if matches!(object.as_ref(), Expr::Super) => {
                        let _ = mem_opt;
                        recv_reg = REG_THIS;
                        self.emit_load_var("__hc_super");
                        let sreg = self.alloc_reg();
                        self.emit(Op::Star(sreg));
                        let proto_c = self.add_str_const("prototype");
                        let ic_p = self.alloc_ic();
                        self.emit(Op::GetNamedProp {
                            obj: sreg,
                            name: proto_c,
                            ic_slot: ic_p,
                        });
                        let preg = self.alloc_reg();
                        self.emit(Op::Star(preg));
                        let nc = self.add_str_const(property);
                        method_name = Some(nc);
                        let ic = self.alloc_ic();
                        self.emit(Op::GetNamedProp {
                            obj: preg,
                            name: nc,
                            ic_slot: ic,
                        });
                        self.emit(Op::Star(callee_reg));
                    }
                    Expr::Member {
                        object,
                        property,
                        optional: mem_opt,
                    } => {
                        if *mem_opt {
                            self.compile_expr(object)?;
                            let j_null = self.emit(Op::JumpIfNullish(0));
                            self.emit(Op::Star(recv_reg));
                            let nc = self.add_str_const(property);
                            let ic = self.alloc_ic();
                            self.emit(Op::GetNamedProp {
                                obj: recv_reg,
                                name: nc,
                                ic_slot: ic,
                            });
                            self.emit(Op::Star(callee_reg));
                            self.emit_call_args(callee_reg, recv_reg, args, Some(nc))?;
                            let j_end = self.emit(Op::Jump(0));
                            let null_pc = self.code.len() as u32;
                            self.patch_jump(j_null, null_pc);
                            self.emit(Op::LdaUndefined);
                            let end_pc = self.code.len() as u32;
                            self.patch_jump(j_end, end_pc);
                            self.reset_temp_reg(saved_call);
                            return Ok(());
                        }
                        if let Some(r) = self.expr_local_or_this(object) {
                            if args.iter().all(|a| match a {
                                CallArg::Expr(e) => Self::is_pure_for_reg(e),
                                CallArg::Spread(_) => false,
                            }) {
                                recv_reg = r;
                            } else {
                                self.compile_expr(object)?;
                                self.emit(Op::Star(recv_reg));
                            }
                        } else {
                            self.compile_expr(object)?;
                            self.emit(Op::Star(recv_reg));
                        }
                        let nc = self.add_str_const(property);
                        method_name = Some(nc);
                        let ic = self.alloc_ic();
                        self.emit(Op::GetNamedProp {
                            obj: recv_reg,
                            name: nc,
                            ic_slot: ic,
                        });
                        self.emit(Op::Star(callee_reg));
                    }
                    Expr::Index { object, index, .. } => {
                        self.compile_expr(object)?;
                        self.emit(Op::Star(recv_reg));
                        let key_reg = self.alloc_reg();
                        self.compile_expr(index)?;
                        self.emit(Op::Star(key_reg));
                        self.emit(Op::GetKeyedProp {
                            obj: recv_reg,
                            key: key_reg,
                        });
                        self.emit(Op::Star(callee_reg));
                    }
                    _ => {
                        self.emit(Op::LdaUndefined);
                        self.emit(Op::Star(recv_reg));
                        self.compile_expr(callee)?;
                        self.emit(Op::Star(callee_reg));
                    }
                }
                if *optional {
                    self.emit(Op::Ldar(callee_reg));
                    let j_null = self.emit(Op::JumpIfNullish(0));
                    self.emit_call_args(callee_reg, recv_reg, args, method_name)?;
                    let j_end = self.emit(Op::Jump(0));
                    let null_pc = self.code.len() as u32;
                    self.patch_jump(j_null, null_pc);
                    self.emit(Op::LdaUndefined);
                    let end_pc = self.code.len() as u32;
                    self.patch_jump(j_end, end_pc);
                } else {
                    self.emit_call_args(callee_reg, recv_reg, args, method_name)?;
                }
                self.reset_temp_reg(saved_call);
                Ok(())
            }
            Expr::New { callee, args } => {
                let callee_reg = self.alloc_reg();
                self.compile_expr(callee)?;
                self.emit(Op::Star(callee_reg));
                let has_spread = args.iter().any(|a| matches!(a, CallArg::Spread(_)));
                if !has_spread {
                    let first_arg = self.alloc_regs(args.len() as u16);
                    for (i, a) in args.iter().enumerate() {
                        if let CallArg::Expr(e) = a {
                            self.compile_expr(e)?;
                            self.emit(Op::Star(first_arg + i as u16));
                        }
                    }
                    self.emit(Op::Construct {
                        callee: callee_reg,
                        first_arg,
                        arg_count: args.len() as u16,
                    });
                } else {
                    let arr_reg = self.alloc_reg();
                    self.emit(Op::CreateArray(0, 0));
                    self.emit(Op::Star(arr_reg));
                    for a in args {
                        match a {
                            CallArg::Expr(e) => {
                                self.compile_expr(e)?;
                                self.emit(Op::ArrayPush(arr_reg));
                            }
                            CallArg::Spread(e) => {
                                self.compile_expr(e)?;
                                self.emit(Op::ArraySpread(arr_reg));
                            }
                        }
                    }
                    self.emit(Op::ConstructSpread {
                        callee: callee_reg,
                        args_arr: arr_reg,
                    });
                }
                Ok(())
            }
            Expr::Sequence(items) => {
                for e in items {
                    self.compile_expr(e)?;
                }
                Ok(())
            }
        }
    }

    fn emit_call_args(
        &mut self,
        callee_reg: u16,
        recv_reg: u16,
        args: &[CallArg],
        method_name: Option<u16>,
    ) -> Result<(), V8Error> {
        let has_spread = args.iter().any(|a| matches!(a, CallArg::Spread(_)));
        if !has_spread {
            let first_arg = self.alloc_regs(args.len() as u16);
            for (i, a) in args.iter().enumerate() {
                if let CallArg::Expr(e) = a {
                    self.compile_expr(e)?;
                    self.emit(Op::Star(first_arg + i as u16));
                }
            }
            self.emit(Op::Call {
                callee: callee_reg,
                receiver: recv_reg,
                first_arg,
                arg_count: args.len() as u16,
                method_name,
            });
        } else {
            let arr_reg = self.alloc_reg();
            self.emit(Op::CreateArray(0, 0));
            self.emit(Op::Star(arr_reg));
            for a in args {
                match a {
                    CallArg::Expr(e) => {
                        self.compile_expr(e)?;
                        self.emit(Op::ArrayPush(arr_reg));
                    }
                    CallArg::Spread(e) => {
                        self.compile_expr(e)?;
                        self.emit(Op::ArraySpread(arr_reg));
                    }
                }
            }
            self.emit(Op::CallSpread {
                callee: callee_reg,
                receiver: recv_reg,
                args_arr: arr_reg,
                method_name,
            });
        }
        Ok(())
    }

    fn emit_compound(&mut self, op: AssignOp, lhs_reg: u16, rhs: &Expr) -> Result<(), V8Error> {
        self.compile_expr(rhs)?;
        match op {
            AssignOp::Assign => {}
            AssignOp::Add => { self.emit(Op::Add(lhs_reg)); }
            AssignOp::Sub => { self.emit(Op::Sub(lhs_reg)); }
            AssignOp::Mul => { self.emit(Op::Mul(lhs_reg)); }
            AssignOp::Div => { self.emit(Op::Div(lhs_reg)); }
            AssignOp::Mod => { self.emit(Op::Mod(lhs_reg)); }
            AssignOp::Pow => { self.emit(Op::Pow(lhs_reg)); }
            AssignOp::BitAnd => { self.emit(Op::BitAnd(lhs_reg)); }
            AssignOp::BitOr => { self.emit(Op::BitOr(lhs_reg)); }
            AssignOp::BitXor => { self.emit(Op::BitXor(lhs_reg)); }
            AssignOp::Shl => { self.emit(Op::Shl(lhs_reg)); }
            AssignOp::Shr => { self.emit(Op::Shr(lhs_reg)); }
            AssignOp::Ushr => { self.emit(Op::Ushr(lhs_reg)); }
            AssignOp::And | AssignOp::Or | AssignOp::Nullish => {}
        }
        Ok(())
    }

    fn compile_assign(&mut self, op: AssignOp, target: &Expr, value: &Expr) -> Result<(), V8Error> {
        match target {
            Expr::Ident(name) => {
                if op == AssignOp::Assign {
                    self.compile_expr(value)?;
                } else {
                    let lhs = self.alloc_reg();
                    self.emit_load_var(name);
                    self.emit(Op::Star(lhs));
                    self.emit_compound(op, lhs, value)?;
                }
                self.emit_store_var(name);
                Ok(())
            }
            Expr::Member {
                object, property, ..
            } => {
                let saved = self.next_reg;
                let obj_reg = if let Some(r) = self.expr_local_or_this(object) {
                    if Self::is_pure_for_reg(value) {
                        r
                    } else {
                        let tmp = self.alloc_reg();
                        self.compile_expr(object)?;
                        self.emit(Op::Star(tmp));
                        tmp
                    }
                } else {
                    let tmp = self.alloc_reg();
                    self.compile_expr(object)?;
                    self.emit(Op::Star(tmp));
                    tmp
                };
                let nc = self.add_str_const(property);
                if op == AssignOp::Assign {
                    self.compile_expr(value)?;
                } else {
                    let ic1 = self.alloc_ic();
                    self.emit(Op::GetNamedProp {
                        obj: obj_reg,
                        name: nc,
                        ic_slot: ic1,
                    });
                    let lhs = self.alloc_reg();
                    self.emit(Op::Star(lhs));
                    self.emit_compound(op, lhs, value)?;
                }
                let ic2 = self.alloc_ic();
                self.emit(Op::SetNamedProp {
                    obj: obj_reg,
                    name: nc,
                    ic_slot: ic2,
                });
                self.reset_temp_reg(saved);
                Ok(())
            }
            Expr::Index { object, index, .. } => {
                let obj_reg = self.alloc_reg();
                self.compile_expr(object)?;
                self.emit(Op::Star(obj_reg));
                let key_reg = self.alloc_reg();
                self.compile_expr(index)?;
                self.emit(Op::Star(key_reg));
                if op == AssignOp::Assign {
                    self.compile_expr(value)?;
                } else {
                    self.emit(Op::GetKeyedProp {
                        obj: obj_reg,
                        key: key_reg,
                    });
                    let lhs = self.alloc_reg();
                    self.emit(Op::Star(lhs));
                    self.emit_compound(op, lhs, value)?;
                }
                self.emit(Op::SetKeyedProp {
                    obj: obj_reg,
                    key: key_reg,
                });
                Ok(())
            }
            Expr::Array(elems) if op == AssignOp::Assign => {
                self.compile_expr(value)?;
                let arr_reg = self.alloc_reg();
                self.emit(Op::Star(arr_reg));
                let idx_reg = self.alloc_reg();
                for (i, el) in elems.iter().enumerate() {
                    if let ArrayElem::Expr(t) = el {
                        if matches!(t, Expr::Undefined) {
                            continue;
                        }
                        self.emit(Op::LdaSmi(i as i32));
                        self.emit(Op::Star(idx_reg));
                        self.emit(Op::GetKeyedProp { obj: arr_reg, key: idx_reg });
                        let tmp = self.alloc_reg();
                        self.emit(Op::Star(tmp));
                        match t {
                            Expr::Ident(n) => self.emit_store_var(n),
                            Expr::Member { object, property, .. } => {
                                let o = self.alloc_reg();
                                self.compile_expr(object)?;
                                self.emit(Op::Star(o));
                                self.emit(Op::Ldar(tmp));
                                let nc = self.add_str_const(property);
                                let ic = self.alloc_ic();
                                self.emit(Op::SetNamedProp { obj: o, name: nc, ic_slot: ic });
                            }
                            _ => {}
                        }
                    }
                }
                self.emit(Op::Ldar(arr_reg));
                Ok(())
            }
            Expr::Object(props) if op == AssignOp::Assign => {
                self.compile_expr(value)?;
                let obj_reg = self.alloc_reg();
                self.emit(Op::Star(obj_reg));
                for p in props {
                    if let ObjectProp::KeyValue { key: Expr::String(k), value: target_expr, .. } = p {
                        let nc = self.add_str_const(k);
                        let ic = self.alloc_ic();
                        self.emit(Op::GetNamedProp { obj: obj_reg, name: nc, ic_slot: ic });
                        let tmp = self.alloc_reg();
                        self.emit(Op::Star(tmp));
                        match target_expr {
                            Expr::Ident(n) => self.emit_store_var(n),
                            Expr::Member { object, property, .. } => {
                                let o = self.alloc_reg();
                                self.compile_expr(object)?;
                                self.emit(Op::Star(o));
                                self.emit(Op::Ldar(tmp));
                                let pnc = self.add_str_const(property);
                                let pic = self.alloc_ic();
                                self.emit(Op::SetNamedProp { obj: o, name: pnc, ic_slot: pic });
                            }
                            Expr::Index { object, index, .. } => {
                                let o = self.alloc_reg();
                                self.compile_expr(object)?;
                                self.emit(Op::Star(o));
                                let idx = self.alloc_reg();
                                self.compile_expr(index)?;
                                self.emit(Op::Star(idx));
                                self.emit(Op::Ldar(tmp));
                                self.emit(Op::SetKeyedProp { obj: o, key: idx });
                            }
                            _ => {}
                        }
                    }
                }
                self.emit(Op::Ldar(obj_reg));
                Ok(())
            }
            _ => Err(V8Error::SyntaxError("invalid assignment target".into())),
        }
    }
}
