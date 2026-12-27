//! V8 Ignition-style Register + Accumulator Bytecode ISA and AST-to-Bytecode Compiler.

use crate::ast::*;
use crate::value::V8Error;
use std::collections::HashMap;
use std::rc::Rc;

/// Ignition register + accumulator bytecode instruction.
#[derive(Debug, Clone)]
pub enum Op {
    LdaUndefined,
    LdaNull,
    LdaTrue,
    LdaFalse,
    LdaSmi(i32),
    LdaConst(u16),
    LdaThis,
    Star(u16),
    Ldar(u16),

    LdaGlobal(u16),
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
    GetNamedProp { obj: u16, name: u16, ic_slot: u16 },
    SetNamedProp { obj: u16, name: u16, ic_slot: u16 },
    GetKeyedProp { obj: u16, key: u16 },
    SetKeyedProp { obj: u16, key: u16 },
    DeleteProp { obj: u16, key: u16 },
    OwnKeys,
    CreateRegex(u16, u16),

    // Functions & Closures
    CreateClosure(u16),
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
    Return,

    // Exceptions
    PushTry { catch_pc: u32, catch_reg: u16 },
    PopTry,
    Throw,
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
    Str(String),
    Function(Rc<BytecodeChunk>),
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
}

pub fn compile_program(program: &Program, filename: &str) -> Result<Rc<BytecodeChunk>, V8Error> {
    let mut c = Compiler::new(filename.to_string(), None, false);
    c.is_script = true;
    // Hoist top-level function declarations
    for stmt in &program.body {
        if let Stmt::FunctionDecl { name, params, body } = stmt {
            c.compile_func_decl(name, params, body)?;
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
    continue_target: Option<u32>,
    continue_jumps: Vec<usize>,
    break_jumps: Vec<usize>,
}

struct ParentInfo {
    locals: Vec<HashMap<String, u16>>,
    upvalues: Vec<(String, UpvalueDesc)>,
}

struct Compiler {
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
    parent: Option<Box<ParentInfo>>,
    loops: Vec<LoopCtx>,
    is_script: bool,
    is_arrow: bool,
}

impl Compiler {
    fn new(name: String, parent: Option<ParentInfo>, is_arrow: bool) -> Self {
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
            parent: parent.map(Box::new),
            loops: Vec::new(),
            is_script: false,
            is_arrow,
        }
    }

    fn finish(self) -> BytecodeChunk {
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

    fn resolve_local(&self, name: &str) -> Option<u16> {
        for scope in self.scopes.iter().rev() {
            if let Some(&r) = scope.locals.get(name) {
                return Some(r);
            }
        }
        None
    }

    fn resolve_upvalue(&mut self, name: &str) -> Option<u16> {
        for (i, (n, _)) in self.upvalues.iter().enumerate() {
            if n == name {
                return Some(i as u16);
            }
        }
        let parent = self.parent.as_ref()?;
        for scope in parent.locals.iter().rev() {
            if let Some(&r) = scope.get(name) {
                let idx = self.upvalues.len() as u16;
                self.upvalues.push((
                    name.to_string(),
                    UpvalueDesc {
                        is_local: true,
                        index: r,
                    },
                ));
                return Some(idx);
            }
        }
        for (i, (n, _)) in parent.upvalues.iter().enumerate() {
            if n == name {
                let idx = self.upvalues.len() as u16;
                self.upvalues.push((
                    name.to_string(),
                    UpvalueDesc {
                        is_local: false,
                        index: i as u16,
                    },
                ));
                return Some(idx);
            }
        }
        None
    }

    fn snapshot_for_child(&self) -> ParentInfo {
        ParentInfo {
            locals: self.scopes.iter().map(|s| s.locals.clone()).collect(),
            upvalues: self.upvalues.clone(),
        }
    }

    fn emit_load_var(&mut self, name: &str) {
        if let Some(r) = self.resolve_local(name) {
            self.emit(Op::Ldar(r));
        } else if let Some(u) = self.resolve_upvalue(name) {
            self.emit(Op::LdaUpvalue(u));
        } else {
            let c = self.add_str_const(name);
            self.emit(Op::LdaGlobal(c));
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
    ) -> Result<Rc<BytecodeChunk>, V8Error> {
        let mut child = Compiler::new(name.to_string(), Some(self.snapshot_for_child()), is_arrow);
        child.param_count = params.len() as u16;
        child.has_rest_param = params.last().map(|p| p.rest).unwrap_or(false);
        for p in params {
            let r = child.define_local(&p.name);
            if let Some(def) = &p.default {
                child.emit(Op::Ldar(r));
                let j = child.emit(Op::JumpIfNotNullish(0));
                child.compile_expr(def)?;
                child.emit(Op::Star(r));
                let end = child.code.len() as u32;
                child.patch_jump(j, end);
            }
        }
        // Pre-allocate local slots for all hoisted `function` & `var` declarations so nested
        // closures capture sibling functions and `var` bindings regardless of declaration order.
        child.predeclare_hoisted_vars(body);
        // Hoist nested function declarations
        for s in body {
            if let Stmt::FunctionDecl { name, params, body } = s {
                child.compile_func_decl(name, params, body)?;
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

    fn predeclare_hoisted_vars(&mut self, stmts: &[Stmt]) {
        for s in stmts {
            match s {
                Stmt::FunctionDecl { name, .. } => {
                    self.define_var_local(name);
                }
                Stmt::VarDecl {
                    kind: VarKind::Var,
                    decls,
                } => {
                    for (pat, _) in decls {
                        match pat {
                            Pattern::Ident(n) => {
                                self.define_var_local(n);
                            }
                            Pattern::Array(items) => {
                                for n in items.iter().flatten() {
                                    self.define_var_local(n);
                                }
                            }
                            Pattern::Object(pairs) => {
                                for (_, n) in pairs {
                                    self.define_var_local(n);
                                }
                            }
                        }
                    }
                }
                Stmt::Block(inner) => self.predeclare_hoisted_vars(inner),
                Stmt::If {
                    then_branch,
                    else_branch,
                    ..
                } => {
                    self.predeclare_hoisted_vars(std::slice::from_ref(then_branch.as_ref()));
                    if let Some(eb) = else_branch {
                        self.predeclare_hoisted_vars(std::slice::from_ref(eb.as_ref()));
                    }
                }
                Stmt::While { body, .. } | Stmt::DoWhile { body, .. } => {
                    self.predeclare_hoisted_vars(std::slice::from_ref(body.as_ref()));
                }
                Stmt::For { init, body, .. } => {
                    if let Some(i) = init {
                        self.predeclare_hoisted_vars(std::slice::from_ref(i.as_ref()));
                    }
                    self.predeclare_hoisted_vars(std::slice::from_ref(body.as_ref()));
                }
                Stmt::Try {
                    body,
                    catch_body,
                    finally_body,
                    ..
                } => {
                    self.predeclare_hoisted_vars(body);
                    if let Some(cb) = catch_body {
                        self.predeclare_hoisted_vars(cb);
                    }
                    if let Some(fb) = finally_body {
                        self.predeclare_hoisted_vars(fb);
                    }
                }
                _ => {}
            }
        }
    }

    fn compile_func_decl(
        &mut self,
        name: &str,
        params: &[Param],
        body: &[Stmt],
    ) -> Result<(), V8Error> {
        let chunk = self.compile_func_chunk(name, params, body, false)?;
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
                    match pat {
                        Pattern::Ident(name) => self.emit_bind_var_kind(name, is_var),
                        Pattern::Array(names) => {
                            let arr_reg = self.alloc_reg();
                            self.emit(Op::Star(arr_reg));
                            let idx_reg = self.alloc_reg();
                            for (i, slot) in names.iter().enumerate() {
                                if let Some(n) = slot {
                                    self.emit(Op::LdaSmi(i as i32));
                                    self.emit(Op::Star(idx_reg));
                                    self.emit(Op::GetKeyedProp {
                                        obj: arr_reg,
                                        key: idx_reg,
                                    });
                                    self.emit_bind_var_kind(n, is_var);
                                }
                            }
                        }
                        Pattern::Object(pairs) => {
                            let obj_reg = self.alloc_reg();
                            self.emit(Op::Star(obj_reg));
                            for (key, local) in pairs {
                                let name_c = self.add_str_const(key);
                                let ic = self.alloc_ic();
                                self.emit(Op::GetNamedProp {
                                    obj: obj_reg,
                                    name: name_c,
                                    ic_slot: ic,
                                });
                                self.emit_bind_var_kind(local, is_var);
                            }
                        }
                    }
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
                let start_pc = self.code.len() as u32;
                self.loops.push(LoopCtx {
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
                let start_pc = self.code.len() as u32;
                self.loops.push(LoopCtx {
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
                self.push_scope();
                if let Some(i) = init {
                    self.compile_stmt(i)?;
                }
                let cond_pc = self.code.len() as u32;
                self.loops.push(LoopCtx {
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
                self.loops.push(LoopCtx {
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
                let bind_reg = self.define_local(binding);
                self.emit(Op::Star(bind_reg));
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
                self.loops.push(LoopCtx {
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
            Stmt::Break => {
                let j = self.emit(Op::Jump(0));
                if let Some(lctx) = self.loops.last_mut() {
                    lctx.break_jumps.push(j);
                }
                Ok(())
            }
            Stmt::Continue => {
                let target = self.loops.last().and_then(|l| l.continue_target);
                if let Some(t) = target {
                    self.emit(Op::Jump(t));
                } else if !self.loops.is_empty() {
                    let j = self.emit(Op::Jump(0));
                    self.loops.last_mut().unwrap().continue_jumps.push(j);
                }
                Ok(())
            }
            Stmt::Return(e) => {
                if let Some(expr) = e {
                    self.compile_expr(expr)?;
                } else {
                    self.emit(Op::LdaUndefined);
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
                let catch_reg = self.alloc_reg();
                let push_idx = self.emit(Op::PushTry {
                    catch_pc: 0,
                    catch_reg,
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
                    self.push_scope();
                    if let Some(cp) = catch_param {
                        let r = self.define_local(cp);
                        self.emit(Op::Ldar(catch_reg));
                        self.emit(Op::Star(r));
                    }
                    for s in cb {
                        self.compile_stmt(s)?;
                    }
                    self.pop_scope();
                }
                let after_pc = self.code.len() as u32;
                self.patch_jump(j_after_catch, after_pc);
                if let Some(fb) = finally_body {
                    self.push_scope();
                    for s in fb {
                        self.compile_stmt(s)?;
                    }
                    self.pop_scope();
                }
                Ok(())
            }
            Stmt::FunctionDecl { name, params, body } => {
                self.compile_func_decl(name, params, body)
            }
            Stmt::ClassDecl {
                name,
                super_class,
                constructor,
                methods,
            } => {
                // Compile constructor function
                let (cparams, cbody) = constructor.clone().unwrap_or_default();
                let ctor_chunk = self.compile_func_chunk(name, &cparams, &cbody, false)?;
                let cidx = self.add_fn_const(ctor_chunk);
                self.emit(Op::CreateClosure(cidx));
                let ctor_reg = self.alloc_reg();
                self.emit(Op::Star(ctor_reg));

                // Create prototype object & attach to ctor.prototype
                self.emit(Op::CreateEmptyObject);
                let proto_reg = self.alloc_reg();
                self.emit(Op::Star(proto_reg));
                if let Some(sup) = super_class {
                    // Inherit static / prototype methods from super_class.prototype if present
                    self.emit_load_var(sup);
                    let sup_reg = self.alloc_reg();
                    self.emit(Op::Star(sup_reg));
                    let p_c = self.add_str_const("prototype");
                    let ic = self.alloc_ic();
                    self.emit(Op::GetNamedProp {
                        obj: sup_reg,
                        name: p_c,
                        ic_slot: ic,
                    });
                    self.emit(Op::ObjectSpread(proto_reg));
                }
                for (mname, mparams, mbody, is_static) in methods {
                    let mchunk = self.compile_func_chunk(mname, mparams, mbody, false)?;
                    let midx = self.add_fn_const(mchunk);
                    self.emit(Op::CreateClosure(midx));
                    let m_c = self.add_str_const(mname);
                    let ic = self.alloc_ic();
                    let target = if *is_static { ctor_reg } else { proto_reg };
                    self.emit(Op::SetNamedProp {
                        obj: target,
                        name: m_c,
                        ic_slot: ic,
                    });
                }
                self.emit(Op::Ldar(proto_reg));
                let proto_c = self.add_str_const("prototype");
                let ic = self.alloc_ic();
                self.emit(Op::SetNamedProp {
                    obj: ctor_reg,
                    name: proto_c,
                    ic_slot: ic,
                });

                self.emit(Op::Ldar(ctor_reg));
                self.emit_bind_var(name);
                Ok(())
            }
        }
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
            } => {
                let fn_name = name.as_deref().unwrap_or("<anonymous>");
                let chunk = self.compile_func_chunk(fn_name, params, body, *is_arrow)?;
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
                let lhs_reg = self.alloc_reg();
                self.compile_expr(left)?;
                self.emit(Op::Star(lhs_reg));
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
                self.compile_expr(object)?;
                if *optional {
                    let j_null = self.emit(Op::JumpIfNullish(0));
                    let obj_reg = self.alloc_reg();
                    self.emit(Op::Star(obj_reg));
                    let nc = self.add_str_const(property);
                    let ic = self.alloc_ic();
                    self.emit(Op::GetNamedProp {
                        obj: obj_reg,
                        name: nc,
                        ic_slot: ic,
                    });
                    let j_end = self.emit(Op::Jump(0));
                    let null_pc = self.code.len() as u32;
                    self.patch_jump(j_null, null_pc);
                    self.emit(Op::LdaUndefined);
                    let end_pc = self.code.len() as u32;
                    self.patch_jump(j_end, end_pc);
                } else {
                    let obj_reg = self.alloc_reg();
                    self.emit(Op::Star(obj_reg));
                    let nc = self.add_str_const(property);
                    let ic = self.alloc_ic();
                    self.emit(Op::GetNamedProp {
                        obj: obj_reg,
                        name: nc,
                        ic_slot: ic,
                    });
                }
                Ok(())
            }
            Expr::Index {
                object,
                index,
                optional,
            } => {
                self.compile_expr(object)?;
                if *optional {
                    let j_null = self.emit(Op::JumpIfNullish(0));
                    let obj_reg = self.alloc_reg();
                    self.emit(Op::Star(obj_reg));
                    let key_reg = self.alloc_reg();
                    self.compile_expr(index)?;
                    self.emit(Op::Star(key_reg));
                    self.emit(Op::GetKeyedProp {
                        obj: obj_reg,
                        key: key_reg,
                    });
                    let j_end = self.emit(Op::Jump(0));
                    let null_pc = self.code.len() as u32;
                    self.patch_jump(j_null, null_pc);
                    self.emit(Op::LdaUndefined);
                    let end_pc = self.code.len() as u32;
                    self.patch_jump(j_end, end_pc);
                } else {
                    let obj_reg = self.alloc_reg();
                    self.emit(Op::Star(obj_reg));
                    let key_reg = self.alloc_reg();
                    self.compile_expr(index)?;
                    self.emit(Op::Star(key_reg));
                    self.emit(Op::GetKeyedProp {
                        obj: obj_reg,
                        key: key_reg,
                    });
                }
                Ok(())
            }
            Expr::Call {
                callee,
                args,
                optional,
            } => {
                let recv_reg = self.alloc_reg();
                let callee_reg = self.alloc_reg();
                let mut method_name: Option<u16> = None;
                match callee.as_ref() {
                    Expr::Member {
                        object,
                        property,
                        optional: mem_opt,
                    } => {
                        self.compile_expr(object)?;
                        if *mem_opt {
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
                            return Ok(());
                        }
                        self.emit(Op::Star(recv_reg));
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
                Ok(())
            }
            Expr::New { callee, args } => {
                let callee_reg = self.alloc_reg();
                self.compile_expr(callee)?;
                self.emit(Op::Star(callee_reg));
                let first_arg = self.alloc_regs(args.len() as u16);
                for (i, a) in args.iter().enumerate() {
                    match a {
                        CallArg::Expr(e) | CallArg::Spread(e) => {
                            self.compile_expr(e)?;
                            self.emit(Op::Star(first_arg + i as u16));
                        }
                    }
                }
                self.emit(Op::Construct {
                    callee: callee_reg,
                    first_arg,
                    arg_count: args.len() as u16,
                });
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
            AssignOp::Add => {
                self.emit(Op::Add(lhs_reg));
            }
            AssignOp::Sub => {
                self.emit(Op::Sub(lhs_reg));
            }
            AssignOp::Mul => {
                self.emit(Op::Mul(lhs_reg));
            }
            AssignOp::Div => {
                self.emit(Op::Div(lhs_reg));
            }
            AssignOp::Mod => {
                self.emit(Op::Mod(lhs_reg));
            }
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
                let obj_reg = self.alloc_reg();
                self.compile_expr(object)?;
                self.emit(Op::Star(obj_reg));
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
            _ => Err(V8Error::SyntaxError("invalid assignment target".into())),
        }
    }
}
