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
                self.eat_semi();
                Ok(Stmt::Break)
            }
            TokenKind::Continue => {
                self.bump();
                self.eat_semi();
                Ok(Stmt::Continue)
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
            TokenKind::Function => self.parse_function_decl(),
            TokenKind::Async if *self.peek_n(1) == TokenKind::Function => {
                self.bump();
                self.parse_function_decl()
            }
            TokenKind::Class => self.parse_class_decl(),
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
        match self.peek().clone() {
            TokenKind::LBracket => {
                self.bump();
                let mut names = Vec::new();
                while *self.peek() != TokenKind::RBracket && !self.at_eof() {
                    if *self.peek() == TokenKind::Comma {
                        names.push(None);
                        self.bump();
                        continue;
                    }
                    let n = self.expect_ident_or_prop()?;
                    names.push(Some(n));
                    if !self.eat(&TokenKind::Comma) {
                        break;
                    }
                }
                self.expect(&TokenKind::RBracket)?;
                Ok(Pattern::Array(names))
            }
            TokenKind::LBrace => {
                self.bump();
                let mut pairs = Vec::new();
                while *self.peek() != TokenKind::RBrace && !self.at_eof() {
                    let key = self.expect_ident_or_prop()?;
                    let local = if self.eat(&TokenKind::Colon) {
                        self.expect_ident_or_prop()?
                    } else {
                        key.clone()
                    };
                    pairs.push((key, local));
                    if !self.eat(&TokenKind::Comma) {
                        break;
                    }
                }
                self.expect(&TokenKind::RBrace)?;
                Ok(Pattern::Object(pairs))
            }
            _ => Ok(Pattern::Ident(self.expect_ident_or_prop()?)),
        }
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
        self.expect(&TokenKind::LParen)?;

        // Check for `for (let/const/var x of/in expr)`
        let save = self.pos;
        if matches!(self.peek(), TokenKind::Let | TokenKind::Const | TokenKind::Var) {
            self.bump();
            if let TokenKind::Ident(name) = self.peek().clone() {
                if matches!(self.peek_n(1), TokenKind::Of | TokenKind::In) {
                    self.bump();
                    let is_for_in = *self.peek() == TokenKind::In;
                    self.bump();
                    let iterable = self.parse_expr()?;
                    self.expect(&TokenKind::RParen)?;
                    let body = Box::new(self.parse_stmt()?);
                    return Ok(Stmt::ForOf {
                        binding: name,
                        iterable,
                        body,
                        is_for_in,
                    });
                }
            }
            self.pos = save;
        } else if let TokenKind::Ident(name) = self.peek().clone() {
            if matches!(self.peek_n(1), TokenKind::Of | TokenKind::In) {
                self.bump();
                let is_for_in = *self.peek() == TokenKind::In;
                self.bump();
                let iterable = self.parse_expr()?;
                self.expect(&TokenKind::RParen)?;
                let body = Box::new(self.parse_stmt()?);
                return Ok(Stmt::ForOf {
                    binding: name,
                    iterable,
                    body,
                    is_for_in,
                });
            }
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
                let n = self.expect_ident_or_prop()?;
                self.expect(&TokenKind::RParen)?;
                Some(n)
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

    fn parse_params(&mut self) -> Result<Vec<Param>, V8Error> {
        self.expect(&TokenKind::LParen)?;
        let mut params = Vec::new();
        while !self.at_eof() && *self.peek() != TokenKind::RParen {
            let rest = self.eat(&TokenKind::DotDotDot);
            let name = self.expect_ident_or_prop()?;
            let default = if self.eat(&TokenKind::Eq) {
                Some(self.parse_assignment()?)
            } else {
                None
            };
            params.push(Param { name, default, rest });
            if !self.eat(&TokenKind::Comma) {
                break;
            }
        }
        self.expect(&TokenKind::RParen)?;
        Ok(params)
    }

    fn parse_function_decl(&mut self) -> Result<Stmt, V8Error> {
        self.expect(&TokenKind::Function)?;
        let name = self.expect_ident_or_prop()?;
        let params = self.parse_params()?;
        let body = self.parse_block_stmts()?;
        Ok(Stmt::FunctionDecl { name, params, body })
    }

    fn parse_class_decl(&mut self) -> Result<Stmt, V8Error> {
        self.expect(&TokenKind::Class)?;
        let name = self.expect_ident_or_prop()?;
        let super_class = if self.eat(&TokenKind::Extends) {
            Some(self.expect_ident_or_prop()?)
        } else {
            None
        };
        self.expect(&TokenKind::LBrace)?;
        let mut constructor = None;
        let mut methods = Vec::new();
        while !self.at_eof() && *self.peek() != TokenKind::RBrace {
            if self.eat(&TokenKind::Semicolon) {
                continue;
            }
            let is_static = self.eat(&TokenKind::Static);
            let mname = self.expect_ident_or_prop()?;
            let params = self.parse_params()?;
            let body = self.parse_block_stmts()?;
            if !is_static && mname == "constructor" {
                constructor = Some((params, body));
            } else {
                methods.push((mname, params, body, is_static));
            }
        }
        self.expect(&TokenKind::RBrace)?;
        Ok(Stmt::ClassDecl {
            name,
            super_class,
            constructor,
            methods,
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
                }));
            }
        }
        if *self.peek() == TokenKind::LParen {
            if let Ok(params) = self.parse_params() {
                if self.eat(&TokenKind::Arrow) {
                    let body = self.parse_arrow_body()?;
                    return Ok(Some(Expr::Function {
                        name: None,
                        params,
                        body,
                        is_arrow: true,
                    }));
                }
            }
            self.pos = save;
        }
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
            TokenKind::SlashEq => AssignOp::Div,
            TokenKind::PercentEq => AssignOp::Mod,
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
                self.parse_unary()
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
            TokenKind::String(s) => Ok(Expr::String(s)),
            TokenKind::Regex(p, f) => Ok(Expr::Regex(p, f)),
            TokenKind::This => Ok(Expr::This),
            TokenKind::Ident(s) => Ok(Expr::Ident(s)),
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
                    } else if self.eat(&TokenKind::LBracket) {
                        let k = self.parse_expr()?;
                        self.expect(&TokenKind::RBracket)?;
                        self.expect(&TokenKind::Colon)?;
                        let v = self.parse_assignment()?;
                        props.push(ObjectProp::KeyValue {
                            key: k,
                            value: v,
                            computed: true,
                        });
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
                            let params = self.parse_params()?;
                            let body = self.parse_block_stmts()?;
                            props.push(ObjectProp::KeyValue {
                                key: Expr::String(key_str.clone()),
                                value: Expr::Function {
                                    name: Some(key_str),
                                    params,
                                    body,
                                    is_arrow: false,
                                },
                                computed: false,
                            });
                        } else if is_ident {
                            props.push(ObjectProp::KeyValue {
                                key: Expr::String(key_str.clone()),
                                value: Expr::Ident(key_str),
                                computed: false,
                            });
                        } else {
                            return Err(V8Error::SyntaxError("expected ':' in object literal".into()));
                        }
                    }
                    if !self.eat(&TokenKind::Comma) {
                        break;
                    }
                }
                self.expect(&TokenKind::RBrace)?;
                Ok(Expr::Object(props))
            }
            TokenKind::Function => {
                let name = if let TokenKind::Ident(_) = self.peek() {
                    Some(self.expect_ident_or_prop()?)
                } else {
                    None
                };
                let params = self.parse_params()?;
                let body = self.parse_block_stmts()?;
                Ok(Expr::Function {
                    name,
                    params,
                    body,
                    is_arrow: false,
                })
            }
            TokenKind::Async => {
                if self.eat(&TokenKind::Function) {
                    let name = if let TokenKind::Ident(_) = self.peek() {
                        Some(self.expect_ident_or_prop()?)
                    } else {
                        None
                    };
                    let params = self.parse_params()?;
                    let body = self.parse_block_stmts()?;
                    Ok(Expr::Function {
                        name,
                        params,
                        body,
                        is_arrow: false,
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
