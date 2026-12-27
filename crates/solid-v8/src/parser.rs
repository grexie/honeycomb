//! Recursive-descent + Pratt ECMAScript parser for `solid-v8`.

use crate::ast::*;
use crate::lexer::{Lexer, Token, TokenKind};
use crate::value::V8Error;

pub fn parse_program(source: &str) -> Result<Program, V8Error> {
    let tokens = Lexer::new(source).tokenize()?;
    let mut p = Parser { tokens, pos: 0 };
    let mut body = Vec::new();
    while !p.at_eof() {
        body.push(p.parse_stmt()?);
    }
    Ok(Program { body })
}

struct Parser {
    tokens: Vec<Token>,
    pos: usize,
}

impl Parser {
    fn peek(&self) -> &TokenKind {
        self.tokens
            .get(self.pos)
            .map(|t| &t.kind)
            .unwrap_or(&TokenKind::Eof)
    }

    fn peek_tok(&self) -> &Token {
        &self.tokens[self.pos.min(self.tokens.len() - 1)]
    }

    fn peek_n(&self, n: usize) -> &TokenKind {
        self.tokens
            .get(self.pos + n)
            .map(|t| &t.kind)
            .unwrap_or(&TokenKind::Eof)
    }

    fn at_eof(&self) -> bool {
        *self.peek() == TokenKind::Eof
    }

    fn bump(&mut self) -> Token {
        let tok = self.peek_tok().clone();
        if self.pos < self.tokens.len() - 1 {
            self.pos += 1;
        }
        tok
    }

    fn eat(&mut self, kind: &TokenKind) -> bool {
        if self.peek() == kind {
            self.bump();
            true
        } else {
            false
        }
    }

    fn expect(&mut self, kind: &TokenKind) -> Result<(), V8Error> {
        if self.peek() == kind {
            self.bump();
            Ok(())
        } else {
            Err(V8Error::SyntaxError(format!(
                "expected {:?}, found {:?} at line {}",
                kind,
                self.peek(),
                self.peek_tok().line
            )))
        }
    }

    fn eat_semi(&mut self) {
        let _ = self.eat(&TokenKind::Semicolon);
    }

    fn expect_ident_or_prop(&mut self) -> Result<String, V8Error> {
        let tok = self.bump();
        let name = match tok.kind {
            TokenKind::Ident(s) => s,
            TokenKind::Default => "default".into(),
            TokenKind::Delete => "delete".into(),
            TokenKind::In => "in".into(),
            TokenKind::Of => "of".into(),
            TokenKind::New => "new".into(),
            TokenKind::Return => "return".into(),
            TokenKind::For => "for".into(),
            TokenKind::If => "if".into(),
            TokenKind::Else => "else".into(),
            TokenKind::Class => "class".into(),
            TokenKind::Static => "static".into(),
            TokenKind::Async => "async".into(),
            TokenKind::Await => "await".into(),
            TokenKind::Catch => "catch".into(),
            TokenKind::Finally => "finally".into(),
            TokenKind::Case => "case".into(),
            TokenKind::Try => "try".into(),
            TokenKind::Throw => "throw".into(),
            TokenKind::Typeof => "typeof".into(),
            TokenKind::Void => "void".into(),
            TokenKind::Function => "function".into(),
            TokenKind::Null => "null".into(),
            TokenKind::True => "true".into(),
            TokenKind::False => "false".into(),
            TokenKind::Undefined => "undefined".into(),
            TokenKind::Extends => "extends".into(),
            TokenKind::Super => "super".into(),
            TokenKind::Switch => "switch".into(),
            TokenKind::While => "while".into(),
            TokenKind::Do => "do".into(),
            TokenKind::Break => "break".into(),
            TokenKind::Continue => "continue".into(),
            TokenKind::Instanceof => "instanceof".into(),
            TokenKind::Var => "var".into(),
            TokenKind::Let => "let".into(),
            TokenKind::Const => "const".into(),
            TokenKind::This => "this".into(),
            other => {
                return Err(V8Error::SyntaxError(format!(
                    "expected identifier, found {:?} at line {}",
                    other, tok.line
                )));
            }
        };
        Ok(name)
    }

    fn parse_stmt(&mut self) -> Result<Stmt, V8Error> {
        match self.peek().clone() {
            TokenKind::Semicolon => {
                self.bump();
                Ok(Stmt::Empty)
            }
            TokenKind::LBrace => self.parse_block(),
            TokenKind::Var => self.parse_var_decl(VarKind::Var, true),
            TokenKind::Let => self.parse_var_decl(VarKind::Let, true),
            TokenKind::Const => self.parse_var_decl(VarKind::Const, true),
            TokenKind::If => self.parse_if(),
            TokenKind::While => self.parse_while(),
            TokenKind::Do => self.parse_do_while(),
            TokenKind::For => self.parse_for(),
            TokenKind::Switch => self.parse_switch(),
            TokenKind::Break => {
                self.bump();
                let label = if !self.peek_tok().newline_before {
                    if let TokenKind::Ident(s) = self.peek().clone() {
                        self.bump();
                        Some(s)
                    } else {
                        None
                    }
                } else {
                    None
                };
                self.eat_semi();
                Ok(Stmt::Break(label))
            }
            TokenKind::Continue => {
                self.bump();
                let label = if !self.peek_tok().newline_before {
                    if let TokenKind::Ident(s) = self.peek().clone() {
                        self.bump();
                        Some(s)
                    } else {
                        None
                    }
                } else {
                    None
                };
                self.eat_semi();
                Ok(Stmt::Continue(label))
            }
            TokenKind::Return => {
                self.bump();
                if self.peek_tok().newline_before
                    || matches!(self.peek(), TokenKind::Semicolon | TokenKind::RBrace | TokenKind::Eof)
                {
                    self.eat_semi();
                    Ok(Stmt::Return(None))
                } else {
                    let e = self.parse_expr()?;
                    self.eat_semi();
                    Ok(Stmt::Return(Some(e)))
                }
            }
            TokenKind::Throw => {
                self.bump();
                let e = self.parse_expr()?;
                self.eat_semi();
                Ok(Stmt::Throw(e))
            }
            TokenKind::Try => self.parse_try(),
            TokenKind::Function => self.parse_function_decl(false),
            TokenKind::Async if *self.peek_n(1) == TokenKind::Function => {
                self.bump();
                self.parse_function_decl(true)
            }
            TokenKind::Class => self.parse_class_decl(),
            TokenKind::Ident(ref s) if *self.peek_n(1) == TokenKind::Colon => {
                let label = s.clone();
                self.pos += 2;
                let body = Box::new(self.parse_stmt()?);
                Ok(Stmt::Labeled { label, body })
            }
            _ => {
                let e = self.parse_expr()?;
                self.eat_semi();
                Ok(Stmt::Expr(e))
            }
        }
    }

    fn parse_block(&mut self) -> Result<Stmt, V8Error> {
        self.expect(&TokenKind::LBrace)?;
        let mut stmts = Vec::new();
        while !self.at_eof() && *self.peek() != TokenKind::RBrace {
            stmts.push(self.parse_stmt()?);
        }
        self.expect(&TokenKind::RBrace)?;
        Ok(Stmt::Block(stmts))
    }

    fn parse_block_stmts(&mut self) -> Result<Vec<Stmt>, V8Error> {
        match self.parse_block()? {
            Stmt::Block(s) => Ok(s),
            _ => unreachable!(),
        }
    }

    fn parse_pattern(&mut self) -> Result<Pattern, V8Error> {
        let base = match self.peek().clone() {
            TokenKind::LBracket => {
                self.bump();
                let mut items = Vec::new();
                while *self.peek() != TokenKind::RBracket && !self.at_eof() {
                    if *self.peek() == TokenKind::Comma {
                        items.push(None);
                        self.bump();
                        continue;
                    }
                    if self.eat(&TokenKind::DotDotDot) {
                        let inner = self.parse_pattern()?;
                        items.push(Some(Pattern::Rest(Box::new(inner))));
                        let _ = self.eat(&TokenKind::Comma);
                        break;
                    }
                    let mut pat = self.parse_pattern()?;
                    if self.eat(&TokenKind::Eq) {
                        let def = self.parse_assignment()?;
                        pat = Pattern::Default(Box::new(pat), def);
                    }
                    items.push(Some(pat));
                    if !self.eat(&TokenKind::Comma) {
                        break;
                    }
                }
                self.expect(&TokenKind::RBracket)?;
                Pattern::Array(items)
            }
            TokenKind::LBrace => {
                self.bump();
                let mut pairs = Vec::new();
                while *self.peek() != TokenKind::RBrace && !self.at_eof() {
                    if self.eat(&TokenKind::DotDotDot) {
                        let inner = self.parse_pattern()?;
                        pairs.push(("__rest".into(), Pattern::Rest(Box::new(inner))));
                        let _ = self.eat(&TokenKind::Comma);
                        break;
                    }
                    let key = match self.peek().clone() {
                        TokenKind::String(s) => {
                            self.bump();
                            s
                        }
                        TokenKind::Number(n) => {
                            self.bump();
                            crate::value::JsValue::format_number(n)
                        }
                        TokenKind::LBracket => {
                            self.bump();
                            let _kexpr = self.parse_assignment()?;
                            self.expect(&TokenKind::RBracket)?;
                            "__computed".into()
                        }
                        _ => self.expect_ident_or_prop()?,
                    };
                    let mut pat = if self.eat(&TokenKind::Colon) {
                        self.parse_pattern()?
                    } else {
                        Pattern::Ident(key.clone())
                    };
                    if self.eat(&TokenKind::Eq) {
                        let def = self.parse_assignment()?;
                        pat = Pattern::Default(Box::new(pat), def);
                    }
                    pairs.push((key, pat));
                    if !self.eat(&TokenKind::Comma) {
                        break;
                    }
                }
                self.expect(&TokenKind::RBrace)?;
                Pattern::Object(pairs)
            }
            _ => Pattern::Ident(self.expect_ident_or_prop()?),
        };
        Ok(base)
    }

    fn parse_var_decl(&mut self, kind: VarKind, eat_sc: bool) -> Result<Stmt, V8Error> {
        self.bump(); // var/let/const
        let mut decls = Vec::new();
        loop {
            let pat = self.parse_pattern()?;
            let init = if self.eat(&TokenKind::Eq) {
                Some(self.parse_assignment()?)
            } else {
                None
            };
            decls.push((pat, init));
            if !self.eat(&TokenKind::Comma) {
                break;
            }
        }
        if eat_sc {
            self.eat_semi();
        }
        Ok(Stmt::VarDecl { kind, decls })
    }

    fn parse_if(&mut self) -> Result<Stmt, V8Error> {
        self.bump();
        self.expect(&TokenKind::LParen)?;
        let cond = self.parse_expr()?;
        self.expect(&TokenKind::RParen)?;
        let then_branch = Box::new(self.parse_stmt()?);
        let else_branch = if self.eat(&TokenKind::Else) {
            Some(Box::new(self.parse_stmt()?))
        } else {
            None
        };
        Ok(Stmt::If {
            cond,
            then_branch,
            else_branch,
        })
    }

    fn parse_while(&mut self) -> Result<Stmt, V8Error> {
        self.bump();
        self.expect(&TokenKind::LParen)?;
        let cond = self.parse_expr()?;
        self.expect(&TokenKind::RParen)?;
        let body = Box::new(self.parse_stmt()?);
        Ok(Stmt::While { cond, body })
    }

    fn parse_do_while(&mut self) -> Result<Stmt, V8Error> {
        self.bump();
        let body = Box::new(self.parse_stmt()?);
        self.expect(&TokenKind::While)?;
        self.expect(&TokenKind::LParen)?;
        let cond = self.parse_expr()?;
        self.expect(&TokenKind::RParen)?;
        self.eat_semi();
        Ok(Stmt::DoWhile { body, cond })
    }

    fn parse_for(&mut self) -> Result<Stmt, V8Error> {
        self.bump();
        let _is_await = self.eat(&TokenKind::Await);
        self.expect(&TokenKind::LParen)?;

        // Check for `for (let/const/var <pattern> of/in expr)` or `for (<ident> of/in expr)`
        let save = self.pos;
        if matches!(self.peek(), TokenKind::Let | TokenKind::Const | TokenKind::Var) {
            self.bump();
            if let Ok(pat) = self.parse_pattern() {
                let is_of = matches!(self.peek(), TokenKind::Ident(s) if s == "of");
                let is_in = *self.peek() == TokenKind::In;
                if is_of || is_in {
                    self.bump();
                    let iterable = self.parse_expr()?;
                    self.expect(&TokenKind::RParen)?;
                    let body = Box::new(self.parse_stmt()?);
                    return Ok(Stmt::ForOf {
                        binding: pat,
                        iterable,
                        body,
                        is_for_in: is_in,
                    });
                }
            }
            self.pos = save;
        } else if let Ok(pat) = self.parse_pattern() {
            let is_of = matches!(self.peek(), TokenKind::Ident(s) if s == "of");
            let is_in = *self.peek() == TokenKind::In;
            if is_of || is_in {
                self.bump();
                let iterable = self.parse_expr()?;
                self.expect(&TokenKind::RParen)?;
                let body = Box::new(self.parse_stmt()?);
                return Ok(Stmt::ForOf {
                    binding: pat,
                    iterable,
                    body,
                    is_for_in: is_in,
                });
            }
            self.pos = save;
        } else {
            self.pos = save;
        }

        let init = if self.eat(&TokenKind::Semicolon) {
            None
        } else {
            let s = match self.peek() {
                TokenKind::Var => self.parse_var_decl(VarKind::Var, false)?,
                TokenKind::Let => self.parse_var_decl(VarKind::Let, false)?,
                TokenKind::Const => self.parse_var_decl(VarKind::Const, false)?,
                _ => Stmt::Expr(self.parse_expr()?),
            };
            self.expect(&TokenKind::Semicolon)?;
            Some(Box::new(s))
        };
        let cond = if self.eat(&TokenKind::Semicolon) {
            None
        } else {
            let e = self.parse_expr()?;
            self.expect(&TokenKind::Semicolon)?;
            Some(e)
        };
        let update = if self.eat(&TokenKind::RParen) {
            None
        } else {
            let e = self.parse_expr()?;
            self.expect(&TokenKind::RParen)?;
            Some(e)
        };
        let body = Box::new(self.parse_stmt()?);
        Ok(Stmt::For {
            init,
            cond,
            update,
            body,
        })
    }

    fn parse_switch(&mut self) -> Result<Stmt, V8Error> {
        self.bump();
        self.expect(&TokenKind::LParen)?;
        let discriminant = self.parse_expr()?;
        self.expect(&TokenKind::RParen)?;
        self.expect(&TokenKind::LBrace)?;
        let mut cases = Vec::new();
        while !self.at_eof() && *self.peek() != TokenKind::RBrace {
            let test = if self.eat(&TokenKind::Case) {
                let e = self.parse_expr()?;
                self.expect(&TokenKind::Colon)?;
                Some(e)
            } else if self.eat(&TokenKind::Default) {
                self.expect(&TokenKind::Colon)?;
                None
            } else {
                return Err(V8Error::SyntaxError("expected case or default in switch".into()));
            };
            let mut stmts = Vec::new();
            while !self.at_eof()
                && !matches!(
                    self.peek(),
                    TokenKind::Case | TokenKind::Default | TokenKind::RBrace
                )
            {
                stmts.push(self.parse_stmt()?);
            }
            cases.push((test, stmts));
        }
        self.expect(&TokenKind::RBrace)?;
        Ok(Stmt::Switch { discriminant, cases })
    }

    fn parse_try(&mut self) -> Result<Stmt, V8Error> {
        self.bump();
        let body = self.parse_block_stmts()?;
        let (catch_param, catch_body) = if self.eat(&TokenKind::Catch) {
            let param = if self.eat(&TokenKind::LParen) {
                let p = self.parse_pattern()?;
                self.expect(&TokenKind::RParen)?;
                Some(p)
            } else {
                None
            };
            (param, Some(self.parse_block_stmts()?))
        } else {
            (None, None)
        };
        let finally_body = if self.eat(&TokenKind::Finally) {
            Some(self.parse_block_stmts()?)
        } else {
            None
        };
        Ok(Stmt::Try {
            body,
            catch_param,
            catch_body,
            finally_body,
        })
    }

    fn parse_params(&mut self) -> Result<(Vec<Param>, Vec<Stmt>), V8Error> {
        self.expect(&TokenKind::LParen)?;
        let mut params = Vec::new();
        let mut preamble = Vec::new();
        let mut idx = 0usize;
        while !self.at_eof() && *self.peek() != TokenKind::RParen {
            let rest = self.eat(&TokenKind::DotDotDot);
            let pat = self.parse_pattern()?;
            let default = if self.eat(&TokenKind::Eq) {
                Some(self.parse_assignment()?)
            } else {
                None
            };
            match pat {
                Pattern::Ident(name) => {
                    params.push(Param { name, default, rest });
                }
                complex => {
                    let synth = format!("__hc_p{idx}");
                    idx += 1;
                    params.push(Param {
                        name: synth.clone(),
                        default,
                        rest,
                    });
                    preamble.push(Stmt::VarDecl {
                        kind: VarKind::Let,
                        decls: vec![(complex, Some(Expr::Ident(synth)))],
                    });
                }
            }
            if !self.eat(&TokenKind::Comma) {
                break;
            }
        }
        self.expect(&TokenKind::RParen)?;
        Ok((params, preamble))
    }

    fn parse_function_decl(&mut self, is_async: bool) -> Result<Stmt, V8Error> {
        self.expect(&TokenKind::Function)?;
        let _is_gen = self.eat(&TokenKind::Star);
        let name = self.expect_ident_or_prop()?;
        let (params, mut body) = self.parse_params()?;
        body.extend(self.parse_block_stmts()?);
        Ok(Stmt::FunctionDecl { name, params, body, is_async })
    }

    fn parse_class_parts(
        &mut self,
        require_name: bool,
    ) -> Result<
        (
            Option<String>,
            Option<Box<Expr>>,
            Option<(Vec<Param>, Vec<Stmt>)>,
            Vec<(String, Vec<Param>, Vec<Stmt>, bool)>,
            Vec<(String, Expr)>,
            Vec<Vec<Stmt>>,
        ),
        V8Error,
    > {
        self.expect(&TokenKind::Class)?;
        let name = if require_name {
            Some(self.expect_ident_or_prop()?)
        } else if !matches!(self.peek(), TokenKind::Extends | TokenKind::LBrace) {
            Some(self.expect_ident_or_prop()?)
        } else {
            None
        };
        let super_class = if self.eat(&TokenKind::Extends) {
            Some(Box::new(self.parse_call_member()?))
        } else {
            None
        };
        self.expect(&TokenKind::LBrace)?;
        let mut constructor: Option<(Vec<Param>, Vec<Stmt>)> = None;
        let mut field_inits: Vec<Stmt> = Vec::new();
        let mut static_fields: Vec<(String, Expr)> = Vec::new();
        let mut static_blocks: Vec<Vec<Stmt>> = Vec::new();
        let mut methods = Vec::new();
        while !self.at_eof() && *self.peek() != TokenKind::RBrace {
            if self.eat(&TokenKind::Semicolon) {
                continue;
            }
            let is_static = if *self.peek() == TokenKind::Static
                && !matches!(self.peek_n(1), TokenKind::LParen | TokenKind::Eq | TokenKind::Semicolon | TokenKind::RBrace)
            {
                self.bump();
                true
            } else {
                false
            };
            // Static initialization block `static { ... }`
            if is_static && *self.peek() == TokenKind::LBrace {
                let block = self.parse_block_stmts()?;
                static_blocks.push(block);
                continue;
            }
            let _is_async = if *self.peek() == TokenKind::Async
                && !matches!(self.peek_n(1), TokenKind::LParen | TokenKind::Eq | TokenKind::Semicolon | TokenKind::RBrace)
            {
                self.bump();
                true
            } else {
                false
            };
            let _is_gen = self.eat(&TokenKind::Star);
            let mut accessor_prefix: Option<&'static str> = None;
            if let TokenKind::Ident(ref kw) = self.peek().clone() {
                if (kw == "get" || kw == "set")
                    && !matches!(
                        self.peek_n(1),
                        TokenKind::LParen | TokenKind::Eq | TokenKind::Semicolon | TokenKind::RBrace
                    )
                {
                    accessor_prefix = Some(if kw == "get" { "get_" } else { "set_" });
                    self.bump();
                }
            }
            let mname = if self.eat(&TokenKind::LBracket) {
                let _k = self.parse_assignment()?;
                self.expect(&TokenKind::RBracket)?;
                "__computed".to_string()
            } else {
                match self.peek().clone() {
                    TokenKind::String(s) => {
                        self.bump();
                        s
                    }
                    TokenKind::Number(n) => {
                        self.bump();
                        crate::value::JsValue::format_number(n)
                    }
                    _ => self.expect_ident_or_prop()?,
                }
            };
            if *self.peek() == TokenKind::LParen {
                let (params, mut body) = self.parse_params()?;
                body.extend(self.parse_block_stmts()?);
                if !is_static && accessor_prefix.is_none() && mname == "constructor" {
                    constructor = Some((params, body));
                } else {
                    let final_name = if let Some(pref) = accessor_prefix {
                        format!("__acc_{pref}{mname}")
                    } else {
                        mname
                    };
                    methods.push((final_name, params, body, is_static));
                }
            } else {
                // Class field `foo = expr;` or `foo;`
                let init_expr = if self.eat(&TokenKind::Eq) {
                    self.parse_assignment()?
                } else {
                    Expr::Undefined
                };
                self.eat_semi();
                if !is_static {
                    field_inits.push(Stmt::Expr(Expr::Assign {
                        op: AssignOp::Assign,
                        target: Box::new(Expr::Member {
                            object: Box::new(Expr::This),
                            property: mname,
                            optional: false,
                        }),
                        value: Box::new(init_expr),
                    }));
                } else {
                    static_fields.push((mname, init_expr));
                }
            }
        }
        self.expect(&TokenKind::RBrace)?;
        if !field_inits.is_empty() {
            match constructor {
                Some((params, mut body)) => {
                    field_inits.extend(body);
                    body = field_inits;
                    constructor = Some((params, body));
                }
                None if super_class.is_some() => {
                    let mut body = vec![Stmt::Expr(Expr::Call {
                        callee: Box::new(Expr::Super),
                        args: vec![CallArg::Spread(Expr::Ident("__hc_sargs".into()))],
                        optional: false,
                    })];
                    body.extend(field_inits);
                    constructor = Some((
                        vec![Param {
                            name: "__hc_sargs".into(),
                            default: None,
                            rest: true,
                        }],
                        body,
                    ));
                }
                None => {
                    constructor = Some((Vec::new(), field_inits));
                }
            }
        }
        Ok((name, super_class, constructor, methods, static_fields, static_blocks))
    }

    fn parse_class_decl(&mut self) -> Result<Stmt, V8Error> {
        let (name, super_class, constructor, methods, static_fields, static_blocks) = self.parse_class_parts(true)?;
        Ok(Stmt::ClassDecl {
            name: name.unwrap_or_default(),
            super_class,
            constructor,
            methods,
            static_fields,
            static_blocks,
        })
    }

    fn parse_expr(&mut self) -> Result<Expr, V8Error> {
        let first = self.parse_assignment()?;
        if *self.peek() != TokenKind::Comma {
            return Ok(first);
        }
        let mut items = vec![first];
        while self.eat(&TokenKind::Comma) {
            items.push(self.parse_assignment()?);
        }
        Ok(Expr::Sequence(items))
    }

    fn try_parse_arrow(&mut self) -> Result<Option<Expr>, V8Error> {
        let save = self.pos;
        let is_async = if *self.peek() == TokenKind::Async
            && !self.peek_tok().newline_before
            && matches!(self.peek_n(1), TokenKind::Ident(_) | TokenKind::LParen)
        {
            self.bump();
            true
        } else {
            false
        };
        if let TokenKind::Ident(name) = self.peek().clone() {
            if *self.peek_n(1) == TokenKind::Arrow {
                self.pos += 2;
                let body = self.parse_arrow_body()?;
                return Ok(Some(Expr::Function {
                    name: None,
                    params: vec![Param {
                        name,
                        default: None,
                        rest: false,
                    }],
                    body,
                    is_arrow: true,
                    is_async,
                }));
            }
        }
        if *self.peek() == TokenKind::LParen {
            if let Ok((params, mut preamble)) = self.parse_params() {
                if self.eat(&TokenKind::Arrow) {
                    preamble.extend(self.parse_arrow_body()?);
                    return Ok(Some(Expr::Function {
                        name: None,
                        params,
                        body: preamble,
                        is_arrow: true,
                        is_async,
                    }));
                }
            }
        }
        self.pos = save;
        Ok(None)
    }

    fn parse_arrow_body(&mut self) -> Result<Vec<Stmt>, V8Error> {
        if *self.peek() == TokenKind::LBrace {
            self.parse_block_stmts()
        } else {
            let expr = self.parse_assignment()?;
            Ok(vec![Stmt::Return(Some(expr))])
        }
    }

    fn parse_assignment(&mut self) -> Result<Expr, V8Error> {
        if let Some(arrow) = self.try_parse_arrow()? {
            return Ok(arrow);
        }
        let left = self.parse_conditional()?;
        let op = match self.peek() {
            TokenKind::Eq => AssignOp::Assign,
            TokenKind::PlusEq => AssignOp::Add,
            TokenKind::MinusEq => AssignOp::Sub,
            TokenKind::StarEq => AssignOp::Mul,
            TokenKind::StarStarEq => AssignOp::Pow,
            TokenKind::SlashEq => AssignOp::Div,
            TokenKind::PercentEq => AssignOp::Mod,
            TokenKind::AmpEq => AssignOp::BitAnd,
            TokenKind::PipeEq => AssignOp::BitOr,
            TokenKind::CaretEq => AssignOp::BitXor,
            TokenKind::ShlEq => AssignOp::Shl,
            TokenKind::ShrEq => AssignOp::Shr,
            TokenKind::UshrEq => AssignOp::Ushr,
            TokenKind::AmpAmpEq => AssignOp::And,
            TokenKind::PipePipeEq => AssignOp::Or,
            TokenKind::QuestionQuestionEq => AssignOp::Nullish,
            _ => return Ok(left),
        };
        self.bump();
        let right = self.parse_assignment()?;
        Ok(Expr::Assign {
            op,
            target: Box::new(left),
            value: Box::new(right),
        })
    }

    fn parse_conditional(&mut self) -> Result<Expr, V8Error> {
        let cond = self.parse_binary(1)?;
        if self.eat(&TokenKind::Question) {
            let then_expr = self.parse_assignment()?;
            self.expect(&TokenKind::Colon)?;
            let else_expr = self.parse_assignment()?;
            Ok(Expr::Conditional {
                cond: Box::new(cond),
                then_expr: Box::new(then_expr),
                else_expr: Box::new(else_expr),
            })
        } else {
            Ok(cond)
        }
    }

    fn bin_prec(tok: &TokenKind) -> Option<(u8, bool)> {
        // (precedence, right_assoc)
        match tok {
            TokenKind::QuestionQuestion => Some((1, false)),
            TokenKind::PipePipe => Some((2, false)),
            TokenKind::AmpAmp => Some((3, false)),
            TokenKind::Pipe => Some((4, false)),
            TokenKind::Caret => Some((5, false)),
            TokenKind::Amp => Some((6, false)),
            TokenKind::EqEq | TokenKind::BangEq | TokenKind::EqEqEq | TokenKind::BangEqEq => {
                Some((7, false))
            }
            TokenKind::Lt
            | TokenKind::Le
            | TokenKind::Gt
            | TokenKind::Ge
            | TokenKind::In
            | TokenKind::Instanceof => Some((8, false)),
            TokenKind::Shl | TokenKind::Shr | TokenKind::Ushr => Some((9, false)),
            TokenKind::Plus | TokenKind::Minus => Some((10, false)),
            TokenKind::Star | TokenKind::Slash | TokenKind::Percent => Some((11, false)),
            TokenKind::StarStar => Some((12, true)),
            _ => None,
        }
    }

    fn parse_binary(&mut self, min_prec: u8) -> Result<Expr, V8Error> {
        let mut left = self.parse_unary()?;
        while let Some((prec, right_assoc)) = Self::bin_prec(self.peek()) {
            if prec < min_prec {
                break;
            }
            let tok = self.bump().kind;
            let next_min = if right_assoc { prec } else { prec + 1 };
            let right = self.parse_binary(next_min)?;
            left = match tok {
                TokenKind::AmpAmp => Expr::Logical {
                    op: LogicalOp::And,
                    left: Box::new(left),
                    right: Box::new(right),
                },
                TokenKind::PipePipe => Expr::Logical {
                    op: LogicalOp::Or,
                    left: Box::new(left),
                    right: Box::new(right),
                },
                TokenKind::QuestionQuestion => Expr::Logical {
                    op: LogicalOp::Nullish,
                    left: Box::new(left),
                    right: Box::new(right),
                },
                _ => {
                    let op = match tok {
                        TokenKind::Plus => BinOp::Add,
                        TokenKind::Minus => BinOp::Sub,
                        TokenKind::Star => BinOp::Mul,
                        TokenKind::Slash => BinOp::Div,
                        TokenKind::Percent => BinOp::Mod,
                        TokenKind::StarStar => BinOp::Pow,
                        TokenKind::EqEq => BinOp::Eq,
                        TokenKind::BangEq => BinOp::Neq,
                        TokenKind::EqEqEq => BinOp::StrictEq,
                        TokenKind::BangEqEq => BinOp::StrictNeq,
                        TokenKind::Lt => BinOp::Lt,
                        TokenKind::Le => BinOp::Le,
                        TokenKind::Gt => BinOp::Gt,
                        TokenKind::Ge => BinOp::Ge,
                        TokenKind::Amp => BinOp::BitAnd,
                        TokenKind::Pipe => BinOp::BitOr,
                        TokenKind::Caret => BinOp::BitXor,
                        TokenKind::Shl => BinOp::Shl,
                        TokenKind::Shr => BinOp::Shr,
                        TokenKind::Ushr => BinOp::Ushr,
                        TokenKind::In => BinOp::In,
                        TokenKind::Instanceof => BinOp::Instanceof,
                        _ => unreachable!(),
                    };
                    Expr::Binary {
                        op,
                        left: Box::new(left),
                        right: Box::new(right),
                    }
                }
            };
        }
        Ok(left)
    }

    fn parse_unary(&mut self) -> Result<Expr, V8Error> {
        match self.peek() {
            TokenKind::Minus => {
                self.bump();
                Ok(Expr::Unary {
                    op: UnaryOp::Neg,
                    expr: Box::new(self.parse_unary()?),
                })
            }
            TokenKind::Plus => {
                self.bump();
                Ok(Expr::Unary {
                    op: UnaryOp::Pos,
                    expr: Box::new(self.parse_unary()?),
                })
            }
            TokenKind::Bang => {
                self.bump();
                Ok(Expr::Unary {
                    op: UnaryOp::Not,
                    expr: Box::new(self.parse_unary()?),
                })
            }
            TokenKind::Tilde => {
                self.bump();
                Ok(Expr::Unary {
                    op: UnaryOp::BitNot,
                    expr: Box::new(self.parse_unary()?),
                })
            }
            TokenKind::Typeof => {
                self.bump();
                Ok(Expr::Unary {
                    op: UnaryOp::Typeof,
                    expr: Box::new(self.parse_unary()?),
                })
            }
            TokenKind::Void => {
                self.bump();
                Ok(Expr::Unary {
                    op: UnaryOp::Void,
                    expr: Box::new(self.parse_unary()?),
                })
            }
            TokenKind::Delete => {
                self.bump();
                Ok(Expr::Delete(Box::new(self.parse_unary()?)))
            }
            TokenKind::Await => {
                self.bump();
                Ok(Expr::Await(Box::new(self.parse_unary()?)))
            }
            TokenKind::PlusPlus => {
                self.bump();
                Ok(Expr::Update {
                    prefix: true,
                    inc: true,
                    target: Box::new(self.parse_unary()?),
                })
            }
            TokenKind::MinusMinus => {
                self.bump();
                Ok(Expr::Update {
                    prefix: true,
                    inc: false,
                    target: Box::new(self.parse_unary()?),
                })
            }
            _ => self.parse_postfix(),
        }
    }

    fn parse_postfix(&mut self) -> Result<Expr, V8Error> {
        let mut expr = self.parse_call_member()?;
        if !self.peek_tok().newline_before {
            if self.eat(&TokenKind::PlusPlus) {
                expr = Expr::Update {
                    prefix: false,
                    inc: true,
                    target: Box::new(expr),
                };
            } else if self.eat(&TokenKind::MinusMinus) {
                expr = Expr::Update {
                    prefix: false,
                    inc: false,
                    target: Box::new(expr),
                };
            }
        }
        Ok(expr)
    }

    fn parse_args(&mut self) -> Result<Vec<CallArg>, V8Error> {
        self.expect(&TokenKind::LParen)?;
        let mut args = Vec::new();
        while !self.at_eof() && *self.peek() != TokenKind::RParen {
            if self.eat(&TokenKind::DotDotDot) {
                args.push(CallArg::Spread(self.parse_assignment()?));
            } else {
                args.push(CallArg::Expr(self.parse_assignment()?));
            }
            if !self.eat(&TokenKind::Comma) {
                break;
            }
        }
        self.expect(&TokenKind::RParen)?;
        Ok(args)
    }

    fn parse_call_member(&mut self) -> Result<Expr, V8Error> {
        let mut expr = if self.eat(&TokenKind::New) {
            if self.eat(&TokenKind::Dot) {
                // `new.target`
                let _ = self.expect_ident_or_prop()?;
                Expr::Undefined
            } else {
                let mut callee = self.parse_primary()?;
                loop {
                    if self.eat(&TokenKind::Dot) {
                        let prop = self.expect_ident_or_prop()?;
                        callee = Expr::Member {
                            object: Box::new(callee),
                            property: prop,
                            optional: false,
                        };
                    } else if self.eat(&TokenKind::LBracket) {
                        let idx = self.parse_expr()?;
                        self.expect(&TokenKind::RBracket)?;
                        callee = Expr::Index {
                            object: Box::new(callee),
                            index: Box::new(idx),
                            optional: false,
                        };
                    } else {
                        break;
                    }
                }
                let args = if *self.peek() == TokenKind::LParen {
                    self.parse_args()?
                } else {
                    Vec::new()
                };
                Expr::New {
                    callee: Box::new(callee),
                    args,
                }
            }
        } else {
            self.parse_primary()?
        };

        loop {
            match self.peek() {
                TokenKind::Dot => {
                    self.bump();
                    let prop = self.expect_ident_or_prop()?;
                    expr = Expr::Member {
                        object: Box::new(expr),
                        property: prop,
                        optional: false,
                    };
                }
                TokenKind::QuestionDot => {
                    self.bump();
                    if *self.peek() == TokenKind::LParen {
                        let args = self.parse_args()?;
                        expr = Expr::Call {
                            callee: Box::new(expr),
                            args,
                            optional: true,
                        };
                    } else if self.eat(&TokenKind::LBracket) {
                        let idx = self.parse_expr()?;
                        self.expect(&TokenKind::RBracket)?;
                        expr = Expr::Index {
                            object: Box::new(expr),
                            index: Box::new(idx),
                            optional: true,
                        };
                    } else {
                        let prop = self.expect_ident_or_prop()?;
                        expr = Expr::Member {
                            object: Box::new(expr),
                            property: prop,
                            optional: true,
                        };
                    }
                }
                TokenKind::LBracket => {
                    self.bump();
                    let idx = self.parse_expr()?;
                    self.expect(&TokenKind::RBracket)?;
                    expr = Expr::Index {
                        object: Box::new(expr),
                        index: Box::new(idx),
                        optional: false,
                    };
                }
                TokenKind::LParen => {
                    let args = self.parse_args()?;
                    expr = Expr::Call {
                        callee: Box::new(expr),
                        args,
                        optional: false,
                    };
                }
                TokenKind::TemplateNoSub(s) => {
                    let s = s.clone();
                    self.bump();
                    let quasis = Expr::Array(vec![ArrayElem::Expr(Expr::String(s))]);
                    expr = Expr::Call {
                        callee: Box::new(expr),
                        args: vec![CallArg::Expr(quasis)],
                        optional: false,
                    };
                }
                TokenKind::TemplateHead(head) => {
                    let head = head.clone();
                    self.bump();
                    let mut quasis = vec![ArrayElem::Expr(Expr::String(head))];
                    let mut sub_args = Vec::new();
                    loop {
                        sub_args.push(CallArg::Expr(self.parse_expr()?));
                        match self.bump().kind {
                            TokenKind::TemplateMiddle(m) => {
                                quasis.push(ArrayElem::Expr(Expr::String(m)));
                            }
                            TokenKind::TemplateTail(t) => {
                                quasis.push(ArrayElem::Expr(Expr::String(t)));
                                break;
                            }
                            other => {
                                return Err(V8Error::SyntaxError(format!(
                                    "expected template middle/tail, found {other:?}"
                                )));
                            }
                        }
                    }
                    let mut call_args = Vec::with_capacity(1 + sub_args.len());
                    call_args.push(CallArg::Expr(Expr::Array(quasis)));
                    call_args.extend(sub_args);
                    expr = Expr::Call {
                        callee: Box::new(expr),
                        args: call_args,
                        optional: false,
                    };
                }
                _ => break,
            }
        }
        Ok(expr)
    }

    fn parse_primary(&mut self) -> Result<Expr, V8Error> {
        let tok = self.bump();
        match tok.kind {
            TokenKind::Undefined => Ok(Expr::Undefined),
            TokenKind::Null => Ok(Expr::Null),
            TokenKind::True => Ok(Expr::Bool(true)),
            TokenKind::False => Ok(Expr::Bool(false)),
            TokenKind::Number(n) => Ok(Expr::Number(n)),
            TokenKind::BigInt(s) => Ok(Expr::BigInt(s)),
            TokenKind::String(s) => Ok(Expr::String(s)),
            TokenKind::Regex(p, f) => Ok(Expr::Regex(p, f)),
            TokenKind::This => Ok(Expr::This),
            TokenKind::Super => Ok(Expr::Super),
            TokenKind::Ident(s) => {
                if s == "yield"
                    && !self.peek_tok().newline_before
                    && !matches!(
                        self.peek(),
                        TokenKind::Semicolon
                            | TokenKind::RBrace
                            | TokenKind::RParen
                            | TokenKind::RBracket
                            | TokenKind::Comma
                            | TokenKind::Colon
                            | TokenKind::Dot
                            | TokenKind::Eq
                            | TokenKind::LParen
                            | TokenKind::Eof
                    )
                {
                    let _ = self.eat(&TokenKind::Star);
                    let e = self.parse_assignment()?;
                    Ok(Expr::Yield(Some(Box::new(e))))
                } else {
                    Ok(Expr::Ident(s))
                }
            }
            TokenKind::TemplateNoSub(s) => Ok(Expr::String(s)),
            TokenKind::TemplateHead(head) => {
                let mut quasis = vec![head];
                let mut exprs = Vec::new();
                loop {
                    exprs.push(self.parse_expr()?);
                    match self.bump().kind {
                        TokenKind::TemplateMiddle(m) => quasis.push(m),
                        TokenKind::TemplateTail(t) => {
                            quasis.push(t);
                            break;
                        }
                        other => {
                            return Err(V8Error::SyntaxError(format!(
                                "unexpected token in template literal: {other:?}"
                            )));
                        }
                    }
                }
                Ok(Expr::Template { quasis, exprs })
            }
            TokenKind::LParen => {
                let e = self.parse_expr()?;
                self.expect(&TokenKind::RParen)?;
                Ok(e)
            }
            TokenKind::LBracket => {
                let mut elems = Vec::new();
                while !self.at_eof() && *self.peek() != TokenKind::RBracket {
                    if self.eat(&TokenKind::Comma) {
                        elems.push(ArrayElem::Expr(Expr::Undefined));
                        continue;
                    }
                    if self.eat(&TokenKind::DotDotDot) {
                        elems.push(ArrayElem::Spread(self.parse_assignment()?));
                    } else {
                        elems.push(ArrayElem::Expr(self.parse_assignment()?));
                    }
                    if !self.eat(&TokenKind::Comma) {
                        break;
                    }
                }
                self.expect(&TokenKind::RBracket)?;
                Ok(Expr::Array(elems))
            }
            TokenKind::LBrace => {
                let mut props = Vec::new();
                while !self.at_eof() && *self.peek() != TokenKind::RBrace {
                    if self.eat(&TokenKind::DotDotDot) {
                        props.push(ObjectProp::Spread(self.parse_assignment()?));
                    } else {
                        let is_async = if *self.peek() == TokenKind::Async
                            && !matches!(
                                self.peek_n(1),
                                TokenKind::Colon | TokenKind::LParen | TokenKind::Comma | TokenKind::RBrace
                            )
                        {
                            self.bump();
                            true
                        } else {
                            false
                        };
                        let _is_gen = self.eat(&TokenKind::Star);
                        let mut accessor_kind: Option<bool> = None; // Some(false)=get, Some(true)=set
                        if let TokenKind::Ident(ref kw) = self.peek().clone() {
                            if (kw == "get" || kw == "set")
                                && !matches!(
                                    self.peek_n(1),
                                    TokenKind::Colon | TokenKind::LParen | TokenKind::Comma | TokenKind::RBrace
                                )
                            {
                                accessor_kind = Some(kw == "set");
                                self.bump();
                            }
                        }
                        if self.eat(&TokenKind::LBracket) {
                            let k = self.parse_expr()?;
                            self.expect(&TokenKind::RBracket)?;
                            if *self.peek() == TokenKind::LParen {
                                let (params, mut body) = self.parse_params()?;
                                body.extend(self.parse_block_stmts()?);
                                props.push(ObjectProp::KeyValue {
                                    key: k,
                                    value: Expr::Function {
                                        name: None,
                                        params,
                                        body,
                                        is_arrow: false,
                                        is_async,
                                    },
                                    computed: true,
                                });
                            } else {
                                self.expect(&TokenKind::Colon)?;
                                let v = self.parse_assignment()?;
                                props.push(ObjectProp::KeyValue {
                                    key: k,
                                    value: v,
                                    computed: true,
                                });
                            }
                        } else {
                            let (key_str, is_ident) = match self.peek().clone() {
                                TokenKind::String(s) => {
                                    self.bump();
                                    (s, false)
                                }
                                TokenKind::Number(n) => {
                                    self.bump();
                                    (crate::value::JsValue::format_number(n), false)
                                }
                                _ => (self.expect_ident_or_prop()?, true),
                            };
                            if self.eat(&TokenKind::Colon) {
                                let v = self.parse_assignment()?;
                                props.push(ObjectProp::KeyValue {
                                    key: Expr::String(key_str),
                                    value: v,
                                    computed: false,
                                });
                            } else if *self.peek() == TokenKind::LParen {
                                let (params, mut body) = self.parse_params()?;
                                body.extend(self.parse_block_stmts()?);
                                let func_expr = Expr::Function {
                                    name: Some(key_str.clone()),
                                    params,
                                    body,
                                    is_arrow: false,
                                    is_async,
                                };
                                if let Some(is_setter) = accessor_kind {
                                    props.push(ObjectProp::Accessor {
                                        key: key_str,
                                        func: func_expr,
                                        is_setter,
                                    });
                                } else {
                                    props.push(ObjectProp::KeyValue {
                                        key: Expr::String(key_str),
                                        value: func_expr,
                                        computed: false,
                                    });
                                }
                            } else if is_ident {
                                props.push(ObjectProp::KeyValue {
                                    key: Expr::String(key_str.clone()),
                                    value: Expr::Ident(key_str),
                                    computed: false,
                                });
                            } else {
                                return Err(V8Error::SyntaxError(format!(
                                    "expected ':' in object literal at line {}",
                                    self.peek_tok().line
                                )));
                            }
                        }
                    }
                    if !self.eat(&TokenKind::Comma) {
                        break;
                    }
                }
                self.expect(&TokenKind::RBrace)?;
                Ok(Expr::Object(props))
            }
            TokenKind::Class => {
                self.pos -= 1;
                let (name, super_class, constructor, methods, static_fields, static_blocks) = self.parse_class_parts(false)?;
                Ok(Expr::Class {
                    name,
                    super_class,
                    constructor,
                    methods,
                    static_fields,
                    static_blocks,
                })
            }
            TokenKind::Function => {
                let _is_gen = self.eat(&TokenKind::Star);
                let name = if *self.peek() != TokenKind::LParen {
                    Some(self.expect_ident_or_prop()?)
                } else {
                    None
                };
                let (params, mut body) = self.parse_params()?;
                body.extend(self.parse_block_stmts()?);
                Ok(Expr::Function {
                    name,
                    params,
                    body,
                    is_arrow: false,
                    is_async: false,
                })
            }
            TokenKind::Async => {
                if self.eat(&TokenKind::Function) {
                    let _is_gen = self.eat(&TokenKind::Star);
                    let name = if *self.peek() != TokenKind::LParen {
                        Some(self.expect_ident_or_prop()?)
                    } else {
                        None
                    };
                    let (params, mut body) = self.parse_params()?;
                    body.extend(self.parse_block_stmts()?);
                    Ok(Expr::Function {
                        name,
                        params,
                        body,
                        is_arrow: false,
                        is_async: true,
                    })
                } else if let Some(arrow) = self.try_parse_arrow()? {
                    Ok(arrow)
                } else {
                    Ok(Expr::Ident("async".into()))
                }
            }
            other => Err(V8Error::SyntaxError(format!(
                "unexpected token {:?} on line {}",
                other, tok.line
            ))),
        }
    }
}
