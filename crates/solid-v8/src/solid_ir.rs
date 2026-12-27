//! V8 → Solid-IR & WebAssembly / `.solid` Compilation Tier.
//!
//! Lowers JavaScript AST functions directly into Solid's canonical intermediate representation
//! (`SolidIrModule`, matching `solid-compiler::ir::IrProgram`), pretty-prints `.solid-ir`,
//! compiles numeric/control-flow functions to compact core WebAssembly 1.0 (`.wasm`), and
//! wraps valid `SOLID01\0` `.solid` envelopes consumable by `solid run` and `solid-native-asm`!

use crate::ast::*;
use crate::parser::parse_program;
use crate::value::V8Error;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SolidIrType {
    F64,
    I32,
    Bool,
    Void,
}

#[derive(Debug, Clone)]
pub struct SolidIrFunc {
    pub name: String,
    pub params: Vec<(String, SolidIrType)>,
    pub ret: SolidIrType,
    pub locals: Vec<(String, SolidIrType)>,
    pub body: Vec<SolidIrStmt>,
    pub exported: bool,
}

#[derive(Debug, Clone)]
pub enum SolidIrStmt {
    SetLocal(u32, SolidIrExpr),
    If {
        cond: SolidIrExpr,
        then_body: Vec<SolidIrStmt>,
        else_body: Vec<SolidIrStmt>,
    },
    While {
        cond: SolidIrExpr,
        body: Vec<SolidIrStmt>,
    },
    Return(Option<SolidIrExpr>),
    Expr(SolidIrExpr),
}

#[derive(Debug, Clone)]
pub enum SolidIrExpr {
    F64(f64),
    LocalGet(u32),
    Binary {
        op: BinOp,
        left: Box<SolidIrExpr>,
        right: Box<SolidIrExpr>,
    },
    Neg(Box<SolidIrExpr>),
    Call {
        func_idx: u32,
        args: Vec<SolidIrExpr>,
    },
}

/// Canonical Solid-IR module lowered from JavaScript AST.
#[derive(Debug, Clone)]
pub struct SolidIrModule {
    pub name: String,
    pub functions: Vec<SolidIrFunc>,
}

impl SolidIrModule {
    /// Compiles JavaScript source into Solid-IR (`SolidIrModule`).
    pub fn compile_js(source: &str, name: &str) -> Result<Self, V8Error> {
        let prog = parse_program(source)?;
        let mut func_names: Vec<String> = Vec::new();
        for s in &prog.body {
            if let Stmt::FunctionDecl { name, .. } = s {
                func_names.push(name.clone());
            }
        }
        let mut functions = Vec::new();
        for s in &prog.body {
            if let Stmt::FunctionDecl {
                name: fname,
                params,
                body,
                ..
            } = s
            {
                let f = lower_func(fname, params, body, &func_names)?;
                functions.push(f);
            }
        }
        // Synthesize `_start` / `main` if there are top-level statements
        let top_stmts: Vec<Stmt> = prog
            .body
            .into_iter()
            .filter(|s| !matches!(s, Stmt::FunctionDecl { .. }))
            .collect();
        if !top_stmts.is_empty() {
            let main_f = lower_func("main", &[], &top_stmts, &func_names)?;
            functions.push(main_f);
        }
        Ok(Self {
            name: name.to_string(),
            functions,
        })
    }

    /// Formats canonical Solid-IR text (`.solid-ir`) for inspection or downstream Solid tools.
    pub fn to_ir_text(&self) -> String {
        let mut out = format!("; solid-ir/v1 module \"{}\"\n", self.name);
        for f in &self.functions {
            let params = f
                .params
                .iter()
                .map(|(n, t)| format!("{n}: {t:?}"))
                .collect::<Vec<_>>()
                .join(", ");
            out.push_str(&format!(
                "{}fn {}({}) -> {:?} {{\n",
                if f.exported { "export " } else { "" },
                f.name,
                params,
                f.ret
            ));
            for st in &f.body {
                fmt_stmt(st, 2, &mut out);
            }
            out.push_str("}\n\n");
        }
        out
    }

    /// Emits a valid, self-contained core WebAssembly 1.0 binary (`.wasm`) directly from Solid-IR.
    pub fn emit_core_wasm(&self) -> Vec<u8> {
        let mut wasm = Vec::new();
        wasm.extend_from_slice(b"\0asm\x01\x00\x00\x00");

        // 1. Type section (section id 1)
        let mut type_sec = Vec::new();
        push_uleb(&mut type_sec, self.functions.len() as u32);
        for f in &self.functions {
            type_sec.push(0x60); // func type
            push_uleb(&mut type_sec, f.params.len() as u32);
            for _ in &f.params {
                type_sec.push(0x7c); // f64
            }
            if f.ret == SolidIrType::Void {
                push_uleb(&mut type_sec, 0);
            } else {
                push_uleb(&mut type_sec, 1);
                type_sec.push(0x7c); // f64
            }
        }
        push_section(&mut wasm, 1, &type_sec);

        // 2. Function section (section id 3)
        let mut fn_sec = Vec::new();
        push_uleb(&mut fn_sec, self.functions.len() as u32);
        for i in 0..self.functions.len() {
            push_uleb(&mut fn_sec, i as u32);
        }
        push_section(&mut wasm, 3, &fn_sec);

        // 3. Memory section (section id 5): 1 page (64 KiB)
        let mut mem_sec = Vec::new();
        push_uleb(&mut mem_sec, 1);
        mem_sec.push(0x00); // min only
        push_uleb(&mut mem_sec, 1);
        push_section(&mut wasm, 5, &mem_sec);

        // 4. Export section (section id 7)
        let mut exp_sec = Vec::new();
        let exported_count = self.functions.iter().filter(|f| f.exported).count() + 1;
        push_uleb(&mut exp_sec, exported_count as u32);
        push_wasm_str(&mut exp_sec, "memory");
        exp_sec.push(0x02); // memory export
        push_uleb(&mut exp_sec, 0);
        for (i, f) in self.functions.iter().enumerate() {
            if f.exported {
                push_wasm_str(&mut exp_sec, &f.name);
                exp_sec.push(0x00); // func export
                push_uleb(&mut exp_sec, i as u32);
            }
        }
        push_section(&mut wasm, 7, &exp_sec);

        // 5. Code section (section id 10)
        let mut code_sec = Vec::new();
        push_uleb(&mut code_sec, self.functions.len() as u32);
        for f in &self.functions {
            let mut body = Vec::new();
            let extra_locals = f.locals.len().saturating_sub(f.params.len());
            if extra_locals > 0 {
                push_uleb(&mut body, 1);
                push_uleb(&mut body, extra_locals as u32);
                body.push(0x7c); // f64
            } else {
                push_uleb(&mut body, 0);
            }
            for st in &f.body {
                emit_wasm_stmt(st, &mut body);
            }
            if f.ret != SolidIrType::Void {
                body.push(0x44); // f64.const 0.0 default fallback
                body.extend_from_slice(&0.0f64.to_le_bytes());
            }
            body.push(0x0b); // end
            push_uleb(&mut code_sec, body.len() as u32);
            code_sec.extend_from_slice(&body);
        }
        push_section(&mut wasm, 10, &code_sec);

        wasm
    }

    /// Wraps the compiled core Wasm module in a valid `SOLID01\0` `.solid` artifact envelope
    /// matching `solid-pkg` and `solid-native-asm::extract_core_wasm`.
    pub fn emit_solid_artifact(&self) -> Vec<u8> {
        let wasm = self.emit_core_wasm();
        let meta = format!(
            r#"{{"format_version":1,"name":"{}","entry":"main","compiler":"solid-v8/solid-ir-v1"}}"#,
            self.name
        );
        let mut out = Vec::with_capacity(20 + meta.len() + wasm.len());
        out.extend_from_slice(b"SOLID01\0");
        out.extend_from_slice(&(meta.len() as u32).to_le_bytes());
        out.extend_from_slice(meta.as_bytes());
        out.extend_from_slice(&(wasm.len() as u64).to_le_bytes());
        out.extend_from_slice(&wasm);
        out
    }
}

fn lower_func(
    name: &str,
    params: &[Param],
    stmts: &[Stmt],
    func_names: &[String],
) -> Result<SolidIrFunc, V8Error> {
    let mut locals: Vec<(String, SolidIrType)> = params
        .iter()
        .map(|p| (p.name.clone(), SolidIrType::F64))
        .collect();
    let mut body = Vec::new();
    for (i, s) in stmts.iter().enumerate() {
        let is_last = i + 1 == stmts.len();
        if is_last && name == "main" {
            if let Stmt::Expr(e) = s {
                let expr = lower_expr(e, &locals, func_names)?;
                body.push(SolidIrStmt::Return(Some(expr)));
                continue;
            }
        }
        lower_stmt(s, &mut locals, func_names, &mut body)?;
    }
    Ok(SolidIrFunc {
        name: name.to_string(),
        params: params
            .iter()
            .map(|p| (p.name.clone(), SolidIrType::F64))
            .collect(),
        ret: SolidIrType::F64,
        locals,
        body,
        exported: true,
    })
}

fn find_or_add_local(locals: &mut Vec<(String, SolidIrType)>, name: &str) -> u32 {
    if let Some(pos) = locals.iter().position(|(n, _)| n == name) {
        return pos as u32;
    }
    let idx = locals.len() as u32;
    locals.push((name.to_string(), SolidIrType::F64));
    idx
}

fn lower_stmt(
    stmt: &Stmt,
    locals: &mut Vec<(String, SolidIrType)>,
    func_names: &[String],
    out: &mut Vec<SolidIrStmt>,
) -> Result<(), V8Error> {
    match stmt {
        Stmt::Empty => {}
        Stmt::Block(ss) => {
            for s in ss {
                lower_stmt(s, locals, func_names, out)?;
            }
        }
        Stmt::VarDecl { decls, .. } => {
            for (pat, init) in decls {
                if let Pattern::Ident(name) = pat {
                    let idx = find_or_add_local(locals, name);
                    let expr = match init {
                        Some(e) => lower_expr(e, locals, func_names)?,
                        None => SolidIrExpr::F64(0.0),
                    };
                    out.push(SolidIrStmt::SetLocal(idx, expr));
                }
            }
        }
        Stmt::Expr(Expr::Assign {
            op,
            target,
            value,
        }) => {
            if let Expr::Ident(name) = target.as_ref() {
                let idx = find_or_add_local(locals, name);
                let rhs = lower_expr(value, locals, func_names)?;
                let val = match op {
                    AssignOp::Assign => rhs,
                    AssignOp::Add => SolidIrExpr::Binary {
                        op: BinOp::Add,
                        left: Box::new(SolidIrExpr::LocalGet(idx)),
                        right: Box::new(rhs),
                    },
                    AssignOp::Sub => SolidIrExpr::Binary {
                        op: BinOp::Sub,
                        left: Box::new(SolidIrExpr::LocalGet(idx)),
                        right: Box::new(rhs),
                    },
                    AssignOp::Mul => SolidIrExpr::Binary {
                        op: BinOp::Mul,
                        left: Box::new(SolidIrExpr::LocalGet(idx)),
                        right: Box::new(rhs),
                    },
                    AssignOp::Div => SolidIrExpr::Binary {
                        op: BinOp::Div,
                        left: Box::new(SolidIrExpr::LocalGet(idx)),
                        right: Box::new(rhs),
                    },
                    _ => rhs,
                };
                out.push(SolidIrStmt::SetLocal(idx, val));
            }
        }
        Stmt::Expr(Expr::Update { inc, target, .. }) => {
            if let Expr::Ident(name) = target.as_ref() {
                let idx = find_or_add_local(locals, name);
                out.push(SolidIrStmt::SetLocal(
                    idx,
                    SolidIrExpr::Binary {
                        op: if *inc { BinOp::Add } else { BinOp::Sub },
                        left: Box::new(SolidIrExpr::LocalGet(idx)),
                        right: Box::new(SolidIrExpr::F64(1.0)),
                    },
                ));
            }
        }
        Stmt::Expr(e) => {
            out.push(SolidIrStmt::Expr(lower_expr(e, locals, func_names)?));
        }
        Stmt::If {
            cond,
            then_branch,
            else_branch,
        } => {
            let c = lower_expr(cond, locals, func_names)?;
            let mut tb = Vec::new();
            lower_stmt(then_branch, locals, func_names, &mut tb)?;
            let mut eb = Vec::new();
            if let Some(e) = else_branch {
                lower_stmt(e, locals, func_names, &mut eb)?;
            }
            out.push(SolidIrStmt::If {
                cond: c,
                then_body: tb,
                else_body: eb,
            });
        }
        Stmt::While { cond, body } => {
            let c = lower_expr(cond, locals, func_names)?;
            let mut b = Vec::new();
            lower_stmt(body, locals, func_names, &mut b)?;
            out.push(SolidIrStmt::While { cond: c, body: b });
        }
        Stmt::For {
            init,
            cond,
            update,
            body,
        } => {
            if let Some(i) = init {
                lower_stmt(i, locals, func_names, out)?;
            }
            let c = match cond {
                Some(ce) => lower_expr(ce, locals, func_names)?,
                None => SolidIrExpr::F64(1.0),
            };
            let mut b = Vec::new();
            lower_stmt(body, locals, func_names, &mut b)?;
            if let Some(u) = update {
                lower_stmt(&Stmt::Expr(u.clone()), locals, func_names, &mut b)?;
            }
            out.push(SolidIrStmt::While { cond: c, body: b });
        }
        Stmt::Return(e) => {
            let ex = match e {
                Some(expr) => Some(lower_expr(expr, locals, func_names)?),
                None => Some(SolidIrExpr::F64(0.0)),
            };
            out.push(SolidIrStmt::Return(ex));
        }
        Stmt::Throw(_) | Stmt::Try { .. } | Stmt::ClassDecl { .. } | Stmt::ForOf { .. } => {
            return Err(V8Error::TypeError(
                "dynamic JS statement requires Tier-1 Ignition VM runtime (bailout from static Solid-IR)".into(),
            ));
        }
        _ => {}
    }
    Ok(())
}

fn lower_expr(
    expr: &Expr,
    locals: &[(String, SolidIrType)],
    func_names: &[String],
) -> Result<SolidIrExpr, V8Error> {
    match expr {
        Expr::Number(n) => Ok(SolidIrExpr::F64(*n)),
        Expr::Bool(b) => Ok(SolidIrExpr::F64(if *b { 1.0 } else { 0.0 })),
        Expr::Ident(name) => {
            let idx = locals
                .iter()
                .position(|(n, _)| n == name)
                .ok_or_else(|| V8Error::ReferenceError(format!("unknown local '{name}' in Solid-IR")))?;
            Ok(SolidIrExpr::LocalGet(idx as u32))
        }
        Expr::Unary {
            op: UnaryOp::Neg,
            expr,
        } => Ok(SolidIrExpr::Neg(Box::new(lower_expr(
            expr, locals, func_names,
        )?))),
        Expr::Binary { op, left, right } => Ok(SolidIrExpr::Binary {
            op: *op,
            left: Box::new(lower_expr(left, locals, func_names)?),
            right: Box::new(lower_expr(right, locals, func_names)?),
        }),
        Expr::Call { callee, args, .. } => {
            if let Expr::Ident(fname) = callee.as_ref() {
                if let Some(fidx) = func_names.iter().position(|n| n == fname) {
                    let mut lowered_args = Vec::new();
                    for a in args {
                        if let CallArg::Expr(e) = a {
                            lowered_args.push(lower_expr(e, locals, func_names)?);
                        }
                    }
                    return Ok(SolidIrExpr::Call {
                        func_idx: fidx as u32,
                        args: lowered_args,
                    });
                }
            }
            Ok(SolidIrExpr::F64(0.0))
        }
        _ => Err(V8Error::TypeError(
            "dynamic JS expression requires Tier-1 Ignition VM runtime (bailout from static Solid-IR)".into(),
        )),
    }
}

fn fmt_stmt(st: &SolidIrStmt, indent: usize, out: &mut String) {
    let pad = " ".repeat(indent);
    match st {
        SolidIrStmt::SetLocal(idx, e) => out.push_str(&format!("{pad}local.set %{idx} = {e:?}\n")),
        SolidIrStmt::Return(Some(e)) => out.push_str(&format!("{pad}return {e:?}\n")),
        SolidIrStmt::Return(None) => out.push_str(&format!("{pad}return\n")),
        SolidIrStmt::Expr(e) => out.push_str(&format!("{pad}eval {e:?}\n")),
        SolidIrStmt::If {
            cond,
            then_body,
            else_body,
        } => {
            out.push_str(&format!("{pad}if {cond:?} {{\n"));
            for s in then_body {
                fmt_stmt(s, indent + 2, out);
            }
            if !else_body.is_empty() {
                out.push_str(&format!("{pad}}} else {{\n"));
                for s in else_body {
                    fmt_stmt(s, indent + 2, out);
                }
            }
            out.push_str(&format!("{pad}}}\n"));
        }
        SolidIrStmt::While { cond, body } => {
            out.push_str(&format!("{pad}while {cond:?} {{\n"));
            for s in body {
                fmt_stmt(s, indent + 2, out);
            }
            out.push_str(&format!("{pad}}}\n"));
        }
    }
}

fn emit_wasm_stmt(st: &SolidIrStmt, out: &mut Vec<u8>) {
    match st {
        SolidIrStmt::SetLocal(idx, e) => {
            emit_wasm_expr(e, out);
            out.push(0x21); // local.set
            push_uleb(out, *idx);
        }
        SolidIrStmt::Expr(e) => {
            emit_wasm_expr(e, out);
            out.push(0x1a); // drop
        }
        SolidIrStmt::Return(Some(e)) => {
            emit_wasm_expr(e, out);
            out.push(0x0f); // return
        }
        SolidIrStmt::Return(None) => {
            out.push(0x0f);
        }
        SolidIrStmt::If {
            cond,
            then_body,
            else_body,
        } => {
            emit_wasm_cond_i32(cond, out);
            out.push(0x04); // if
            out.push(0x40); // void
            for s in then_body {
                emit_wasm_stmt(s, out);
            }
            if !else_body.is_empty() {
                out.push(0x05); // else
                for s in else_body {
                    emit_wasm_stmt(s, out);
                }
            }
            out.push(0x0b); // end
        }
        SolidIrStmt::While { cond, body } => {
            out.push(0x02); // block (exit)
            out.push(0x40);
            out.push(0x03); // loop (continue)
            out.push(0x40);
            emit_wasm_cond_i32(cond, out);
            out.push(0x45); // i32.eqz
            out.push(0x0d); // br_if 1 (exit block)
            push_uleb(out, 1);
            for s in body {
                emit_wasm_stmt(s, out);
            }
            out.push(0x0c); // br 0 (loop)
            push_uleb(out, 0);
            out.push(0x0b); // end loop
            out.push(0x0b); // end block
        }
    }
}

fn emit_wasm_cond_i32(expr: &SolidIrExpr, out: &mut Vec<u8>) {
    emit_wasm_expr(expr, out);
    out.push(0x44); // f64.const 0.0
    out.extend_from_slice(&0.0f64.to_le_bytes());
    out.push(0x62); // f64.ne -> i32
}

fn emit_wasm_expr(expr: &SolidIrExpr, out: &mut Vec<u8>) {
    match expr {
        SolidIrExpr::F64(n) => {
            out.push(0x44); // f64.const
            out.extend_from_slice(&n.to_le_bytes());
        }
        SolidIrExpr::LocalGet(idx) => {
            out.push(0x20); // local.get
            push_uleb(out, *idx);
        }
        SolidIrExpr::Neg(e) => {
            emit_wasm_expr(e, out);
            out.push(0x9a); // f64.neg
        }
        SolidIrExpr::Binary { op, left, right } => {
            emit_wasm_expr(left, out);
            emit_wasm_expr(right, out);
            match op {
                BinOp::Add => out.push(0xa0),
                BinOp::Sub => out.push(0xa1),
                BinOp::Mul => out.push(0xa2),
                BinOp::Div => out.push(0xa3),
                BinOp::Eq | BinOp::StrictEq => {
                    out.push(0x61); // f64.eq -> i32
                    out.push(0xb7); // f64.convert_i32_s
                }
                BinOp::Neq | BinOp::StrictNeq => {
                    out.push(0x62);
                    out.push(0xb7);
                }
                BinOp::Lt => {
                    out.push(0x63);
                    out.push(0xb7);
                }
                BinOp::Gt => {
                    out.push(0x64);
                    out.push(0xb7);
                }
                BinOp::Le => {
                    out.push(0x65);
                    out.push(0xb7);
                }
                BinOp::Ge => {
                    out.push(0x66);
                    out.push(0xb7);
                }
                _ => out.push(0xa0),
            }
        }
        SolidIrExpr::Call { func_idx, args } => {
            for a in args {
                emit_wasm_expr(a, out);
            }
            out.push(0x10); // call
            push_uleb(out, *func_idx);
        }
    }
}

fn push_section(wasm: &mut Vec<u8>, id: u8, payload: &[u8]) {
    wasm.push(id);
    push_uleb(wasm, payload.len() as u32);
    wasm.extend_from_slice(payload);
}

fn push_wasm_str(out: &mut Vec<u8>, s: &str) {
    push_uleb(out, s.len() as u32);
    out.extend_from_slice(s.as_bytes());
}

fn push_uleb(out: &mut Vec<u8>, mut val: u32) {
    loop {
        let mut byte = (val & 0x7f) as u8;
        val >>= 7;
        if val != 0 {
            byte |= 0x80;
        }
        out.push(byte);
        if val == 0 {
            break;
        }
    }
}
