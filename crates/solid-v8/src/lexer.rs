//! ECMAScript Scanner (Tokenizer) for `solid-v8`.

use crate::value::V8Error;

#[derive(Debug, Clone, PartialEq)]
pub enum TokenKind {
    // Literals
    Number(f64),
    BigInt(String),
    String(String),
    TemplateNoSub(String),
    TemplateHead(String),
    TemplateMiddle(String),
    TemplateTail(String),
    Regex(String, String),
    Ident(String),

    // Keywords
    Var,
    Let,
    Const,
    Function,
    Return,
    If,
    Else,
    While,
    Do,
    For,
    In,
    Of,
    Break,
    Continue,
    Switch,
    Case,
    Default,
    Try,
    Catch,
    Finally,
    Throw,
    New,
    This,
    True,
    False,
    Null,
    Undefined,
    Typeof,
    Void,
    Delete,
    Instanceof,
    Class,
    Extends,
    Super,
    Static,
    Async,
    Await,

    // Punctuation & Operators
    LParen,
    RParen,
    LBrace,
    RBrace,
    LBracket,
    RBracket,
    Semicolon,
    Comma,
    Dot,
    DotDotDot,
    Colon,
    Question,
    QuestionDot,
    QuestionQuestion,
    Arrow, // =>

    Plus,
    Minus,
    Star,
    StarStar,
    Slash,
    Percent,
    PlusPlus,
    MinusMinus,

    Eq,
    EqEq,
    EqEqEq,
    Bang,
    BangEq,
    BangEqEq,
    Lt,
    Le,
    Gt,
    Ge,
    Shl,
    Shr,
    Ushr,

    Amp,
    AmpAmp,
    Pipe,
    PipePipe,
    Caret,
    Tilde,

    PlusEq,
    MinusEq,
    StarEq,
    StarStarEq,
    SlashEq,
    PercentEq,
    AmpEq,
    PipeEq,
    CaretEq,
    ShlEq,
    ShrEq,
    UshrEq,
    AmpAmpEq,
    PipePipeEq,
    QuestionQuestionEq,

    Eof,
}

#[derive(Debug, Clone)]
pub struct Token {
    pub kind: TokenKind,
    pub line: u32,
    pub newline_before: bool,
}

pub struct Lexer<'a> {
    src: &'a [u8],
    pos: usize,
    line: u32,
    template_brace_depth: Vec<usize>,
    brace_depth: usize,
    last_can_divide: bool,
}

impl<'a> Lexer<'a> {
    pub fn new(source: &'a str) -> Self {
        Self {
            src: source.as_bytes(),
            pos: 0,
            line: 1,
            template_brace_depth: Vec::new(),
            brace_depth: 0,
            last_can_divide: false,
        }
    }

    pub fn tokenize(mut self) -> Result<Vec<Token>, V8Error> {
        let mut tokens = Vec::new();
        loop {
            let tok = self.next_token()?;
            let is_eof = tok.kind == TokenKind::Eof;
            self.last_can_divide = matches!(
                tok.kind,
                TokenKind::Number(_)
                    | TokenKind::BigInt(_)
                    | TokenKind::String(_)
                    | TokenKind::TemplateNoSub(_)
                    | TokenKind::TemplateTail(_)
                    | TokenKind::Ident(_)
                    | TokenKind::True
                    | TokenKind::False
                    | TokenKind::Null
                    | TokenKind::Undefined
                    | TokenKind::This
                    | TokenKind::RParen
                    | TokenKind::RBracket
                    | TokenKind::PlusPlus
                    | TokenKind::MinusMinus
            );
            tokens.push(tok);
            if is_eof {
                break;
            }
        }
        Ok(tokens)
    }

    fn peek(&self) -> Option<u8> {
        self.src.get(self.pos).copied()
    }

    fn peek2(&self) -> Option<u8> {
        self.src.get(self.pos + 1).copied()
    }

    fn bump(&mut self) -> Option<u8> {
        let b = self.src.get(self.pos).copied()?;
        self.pos += 1;
        if b == b'\n' {
            self.line += 1;
        }
        Some(b)
    }

    fn skip_ws_and_comments(&mut self) -> bool {
        let mut saw_nl = false;
        loop {
            while let Some(b) = self.peek() {
                if b == b'\n' || b == b'\r' {
                    saw_nl = true;
                    self.bump();
                } else if b == b' ' || b == b'\t' || b == 0x0b || b == 0x0c {
                    self.bump();
                } else if b >= 0x80 {
                    // ECMAScript Unicode whitespace (NBSP \u00A0, BOM \uFEFF, LS \u2028, PS \u2029, etc.)
                    if let Ok(s) = std::str::from_utf8(&self.src[self.pos..]) {
                        if let Some(ch) = s.chars().next() {
                            if ch == '\u{2028}' || ch == '\u{2029}' {
                                saw_nl = true;
                                self.line += 1;
                                self.pos += ch.len_utf8();
                                continue;
                            } else if ch == '\u{FEFF}' || ch.is_whitespace() {
                                self.pos += ch.len_utf8();
                                continue;
                            }
                        }
                    }
                    break;
                } else {
                    break;
                }
            }
            if self.peek() == Some(b'/') && self.peek2() == Some(b'/') {
                while let Some(b) = self.bump() {
                    if b == b'\n' {
                        saw_nl = true;
                        break;
                    }
                }
                continue;
            }
            if self.peek() == Some(b'/') && self.peek2() == Some(b'*') {
                self.pos += 2;
                while self.pos < self.src.len() {
                    if self.peek() == Some(b'*') && self.peek2() == Some(b'/') {
                        self.pos += 2;
                        break;
                    }
                    if self.bump() == Some(b'\n') {
                        saw_nl = true;
                    }
                }
                continue;
            }
            // HTML comment opener `<!--` at start
            if self.peek() == Some(b'<')
                && self.src[self.pos..].starts_with(b"<!--")
            {
                while let Some(b) = self.bump() {
                    if b == b'\n' {
                        saw_nl = true;
                        break;
                    }
                }
                continue;
            }
            break;
        }
        saw_nl
    }

    fn read_escape(&mut self) -> String {
        let Some(b) = self.bump() else {
            return String::new();
        };
        match b {
            b'n' => "\n".into(),
            b'r' => "\r".into(),
            b't' => "\t".into(),
            b'\\' => "\\".into(),
            b'\'' => "'".into(),
            b'"' => "\"".into(),
            b'`' => "`".into(),
            b'0' => "\0".into(),
            b'x' => {
                if self.pos + 2 <= self.src.len() {
                    if let Ok(hex) = std::str::from_utf8(&self.src[self.pos..self.pos + 2]) {
                        if let Ok(v) = u32::from_str_radix(hex, 16) {
                            self.pos += 2;
                            return char::from_u32(v).map(|c| c.to_string()).unwrap_or_default();
                        }
                    }
                }
                "x".into()
            }
            b'u' => {
                if self.peek() == Some(b'{') {
                    self.bump();
                    let start = self.pos;
                    while let Some(c) = self.peek() {
                        if c == b'}' {
                            break;
                        }
                        self.bump();
                    }
                    let hex = std::str::from_utf8(&self.src[start..self.pos]).unwrap_or("");
                    if self.peek() == Some(b'}') {
                        self.bump();
                    }
                    if let Ok(v) = u32::from_str_radix(hex, 16) {
                        return char::from_u32(v).map(|c| c.to_string()).unwrap_or_default();
                    }
                } else if self.pos + 4 <= self.src.len() {
                    if let Ok(hex) = std::str::from_utf8(&self.src[self.pos..self.pos + 4]) {
                        if let Ok(v) = u32::from_str_radix(hex, 16) {
                            self.pos += 4;
                            return char::from_u32(v).map(|c| c.to_string()).unwrap_or_default();
                        }
                    }
                }
                "u".into()
            }
            other => (other as char).to_string(),
        }
    }

    fn read_string(&mut self, quote: u8) -> Result<String, V8Error> {
        let mut out = String::new();
        while self.pos < self.src.len() {
            let b = self.src[self.pos];
            if b == quote {
                self.pos += 1;
                return Ok(out);
            }
            if b == b'\\' {
                self.pos += 1;
                out.push_str(&self.read_escape());
                continue;
            }
            let s = std::str::from_utf8(&self.src[self.pos..])
                .map_err(|_| V8Error::SyntaxError("invalid UTF-8 in string".into()))?;
            let ch = s.chars().next().unwrap();
            if ch == '\n' {
                self.line += 1;
            }
            out.push(ch);
            self.pos += ch.len_utf8();
        }
        Err(V8Error::SyntaxError("unterminated string literal".into()))
    }

    fn read_template_part(&mut self, is_head: bool) -> Result<TokenKind, V8Error> {
        let mut out = String::new();
        while self.pos < self.src.len() {
            let b = self.src[self.pos];
            if b == b'`' {
                self.pos += 1;
                return Ok(if is_head {
                    TokenKind::TemplateNoSub(out)
                } else {
                    TokenKind::TemplateTail(out)
                });
            }
            if b == b'$' && self.peek2() == Some(b'{') {
                self.pos += 2;
                self.brace_depth += 1;
                self.template_brace_depth.push(self.brace_depth);
                return Ok(if is_head {
                    TokenKind::TemplateHead(out)
                } else {
                    TokenKind::TemplateMiddle(out)
                });
            }
            if b == b'\\' {
                self.pos += 1;
                out.push_str(&self.read_escape());
                continue;
            }
            let s = std::str::from_utf8(&self.src[self.pos..])
                .map_err(|_| V8Error::SyntaxError("invalid UTF-8 in template".into()))?;
            let ch = s.chars().next().unwrap();
            if ch == '\n' {
                self.line += 1;
            }
            out.push(ch);
            self.pos += ch.len_utf8();
        }
        Err(V8Error::SyntaxError("unterminated template literal".into()))
    }

    fn read_regex(&mut self) -> Result<TokenKind, V8Error> {
        let mut pat = String::new();
        let mut in_class = false;
        while self.pos < self.src.len() {
            let b = self.src[self.pos];
            if b == b'\\' {
                self.pos += 1;
                pat.push('\\');
                if self.pos < self.src.len() {
                    let s = std::str::from_utf8(&self.src[self.pos..]).unwrap_or("");
                    if let Some(ch) = s.chars().next() {
                        pat.push(ch);
                        self.pos += ch.len_utf8();
                    }
                }
                continue;
            }
            if b == b'[' {
                in_class = true;
                pat.push('[');
                self.pos += 1;
                continue;
            } else if b == b']' {
                in_class = false;
                pat.push(']');
                self.pos += 1;
                continue;
            } else if b == b'/' && !in_class {
                self.pos += 1;
                let mut flags = String::new();
                while let Some(f) = self.peek() {
                    if f.is_ascii_alphabetic() {
                        flags.push(f as char);
                        self.bump();
                    } else {
                        break;
                    }
                }
                return Ok(TokenKind::Regex(pat, flags));
            }
            let s = std::str::from_utf8(&self.src[self.pos..])
                .map_err(|_| V8Error::SyntaxError("invalid UTF-8 in regex".into()))?;
            let ch = s.chars().next().unwrap();
            pat.push(ch);
            self.pos += ch.len_utf8();
        }
        Err(V8Error::SyntaxError("unterminated regular expression".into()))
    }

    fn read_number_tok(&mut self, first: u8) -> Result<TokenKind, V8Error> {
        let start = self.pos - 1;
        if first == b'0' {
            match self.peek() {
                Some(b'x' | b'X') => {
                    self.bump();
                    let hs = self.pos;
                    while let Some(b) = self.peek() {
                        if b.is_ascii_hexdigit() || b == b'_' {
                            self.bump();
                        } else {
                            break;
                        }
                    }
                    let s: String = std::str::from_utf8(&self.src[hs..self.pos])
                        .unwrap_or("")
                        .chars()
                        .filter(|&c| c != '_')
                        .collect();
                    if self.peek() == Some(b'n') {
                        self.bump();
                        return Ok(TokenKind::BigInt(format!("0x{s}")));
                    }
                    if s.is_empty() {
                        return Err(V8Error::SyntaxError("invalid hex literal 0x".into()));
                    }
                    if let Ok(v) = u64::from_str_radix(&s, 16) {
                        return Ok(TokenKind::Number(v as f64));
                    }
                    let mut val = 0.0f64;
                    for ch in s.chars() {
                        let d = ch.to_digit(16).ok_or_else(|| {
                            V8Error::SyntaxError(format!("invalid hex literal 0x{s}"))
                        })?;
                        val = val * 16.0 + d as f64;
                    }
                    return Ok(TokenKind::Number(val));
                }
                Some(b'b' | b'B') => {
                    self.bump();
                    let bs = self.pos;
                    while let Some(b) = self.peek() {
                        if b == b'0' || b == b'1' || b == b'_' {
                            self.bump();
                        } else {
                            break;
                        }
                    }
                    let s: String = std::str::from_utf8(&self.src[bs..self.pos])
                        .unwrap_or("")
                        .chars()
                        .filter(|&c| c != '_')
                        .collect();
                    if self.peek() == Some(b'n') {
                        self.bump();
                        return Ok(TokenKind::BigInt(format!("0b{s}")));
                    }
                    if s.is_empty() {
                        return Err(V8Error::SyntaxError("invalid binary literal 0b".into()));
                    }
                    if let Ok(v) = u64::from_str_radix(&s, 2) {
                        return Ok(TokenKind::Number(v as f64));
                    }
                    let mut val = 0.0f64;
                    for ch in s.chars() {
                        let d = ch.to_digit(2).ok_or_else(|| {
                            V8Error::SyntaxError(format!("invalid binary literal 0b{s}"))
                        })?;
                        val = val * 2.0 + d as f64;
                    }
                    return Ok(TokenKind::Number(val));
                }
                Some(b'o' | b'O') => {
                    self.bump();
                    let os = self.pos;
                    while let Some(b) = self.peek() {
                        if (b'0'..=b'7').contains(&b) || b == b'_' {
                            self.bump();
                        } else {
                            break;
                        }
                    }
                    let s: String = std::str::from_utf8(&self.src[os..self.pos])
                        .unwrap_or("")
                        .chars()
                        .filter(|&c| c != '_')
                        .collect();
                    if self.peek() == Some(b'n') {
                        self.bump();
                        return Ok(TokenKind::BigInt(format!("0o{s}")));
                    }
                    if s.is_empty() {
                        return Err(V8Error::SyntaxError("invalid octal literal 0o".into()));
                    }
                    if let Ok(v) = u64::from_str_radix(&s, 8) {
                        return Ok(TokenKind::Number(v as f64));
                    }
                    let mut val = 0.0f64;
                    for ch in s.chars() {
                        let d = ch.to_digit(8).ok_or_else(|| {
                            V8Error::SyntaxError(format!("invalid octal literal 0o{s}"))
                        })?;
                        val = val * 8.0 + d as f64;
                    }
                    return Ok(TokenKind::Number(val));
                }
                _ => {}
            }
        }
        while let Some(b) = self.peek() {
            if b.is_ascii_digit() || b == b'_' {
                self.bump();
            } else {
                break;
            }
        }
        if first != b'.' && self.peek() == Some(b'.') {
            let next2 = self.peek2();
            if next2.map(|b| b.is_ascii_digit()).unwrap_or(false)
                || !next2
                    .map(|b| b.is_ascii_alphabetic() || b == b'_' || b == b'$' || b == b'.')
                    .unwrap_or(false)
            {
                self.bump();
                while let Some(b) = self.peek() {
                    if b.is_ascii_digit() || b == b'_' {
                        self.bump();
                    } else {
                        break;
                    }
                }
            }
        }
        if matches!(self.peek(), Some(b'e' | b'E')) {
            self.bump();
            if matches!(self.peek(), Some(b'+' | b'-')) {
                self.bump();
            }
            while let Some(b) = self.peek() {
                if b.is_ascii_digit() || b == b'_' {
                    self.bump();
                } else {
                    break;
                }
            }
        }
        // Optional BigInt suffix `n`
        if self.peek() == Some(b'n') {
            self.bump();
            let s: String = std::str::from_utf8(&self.src[start..self.pos])
                .unwrap_or("0")
                .trim_end_matches('n')
                .chars()
                .filter(|&c| c != '_')
                .collect();
            return Ok(TokenKind::BigInt(s));
        }
        let s: String = std::str::from_utf8(&self.src[start..self.pos])
            .unwrap_or("0")
            .chars()
            .filter(|&c| c != '_')
            .collect();
        s.parse::<f64>()
            .map(TokenKind::Number)
            .map_err(|_| V8Error::SyntaxError(format!("invalid number literal '{s}'")))
    }

    fn next_token(&mut self) -> Result<Token, V8Error> {
        let newline_before = self.skip_ws_and_comments();
        let line = self.line;
        let Some(b) = self.bump() else {
            return Ok(Token {
                kind: TokenKind::Eof,
                line,
                newline_before,
            });
        };

        let kind = match b {
            b'(' => TokenKind::LParen,
            b')' => TokenKind::RParen,
            b'{' => {
                self.brace_depth += 1;
                TokenKind::LBrace
            }
            b'}' => {
                if self.template_brace_depth.last().copied() == Some(self.brace_depth) {
                    self.template_brace_depth.pop();
                    self.brace_depth = self.brace_depth.saturating_sub(1);
                    self.read_template_part(false)?
                } else {
                    self.brace_depth = self.brace_depth.saturating_sub(1);
                    TokenKind::RBrace
                }
            }
            b'[' => TokenKind::LBracket,
            b']' => TokenKind::RBracket,
            b';' => TokenKind::Semicolon,
            b',' => TokenKind::Comma,
            b':' => TokenKind::Colon,
            b'~' => TokenKind::Tilde,
            b'^' => {
                if self.peek() == Some(b'=') {
                    self.bump();
                    TokenKind::CaretEq
                } else {
                    TokenKind::Caret
                }
            }
            b'#' => {
                let start = self.pos - 1;
                while let Some(n) = self.peek() {
                    if n.is_ascii_alphanumeric() || n == b'_' || n == b'$' {
                        self.bump();
                    } else {
                        break;
                    }
                }
                let word = std::str::from_utf8(&self.src[start..self.pos]).unwrap_or("#");
                TokenKind::Ident(word.to_string())
            }
            b'.' => {
                if self.peek() == Some(b'.') && self.peek2() == Some(b'.') {
                    self.pos += 2;
                    TokenKind::DotDotDot
                } else if self.peek().map(|c| c.is_ascii_digit()).unwrap_or(false) {
                    self.read_number_tok(b'.')?
                } else {
                    TokenKind::Dot
                }
            }
            b'?' => {
                if self.peek() == Some(b'.')
                    && !self.peek2().map(|c| c.is_ascii_digit()).unwrap_or(false)
                {
                    self.bump();
                    TokenKind::QuestionDot
                } else if self.peek() == Some(b'?') {
                    self.bump();
                    if self.peek() == Some(b'=') {
                        self.bump();
                        TokenKind::QuestionQuestionEq
                    } else {
                        TokenKind::QuestionQuestion
                    }
                } else {
                    TokenKind::Question
                }
            }
            b'+' => match self.peek() {
                Some(b'+') => {
                    self.bump();
                    TokenKind::PlusPlus
                }
                Some(b'=') => {
                    self.bump();
                    TokenKind::PlusEq
                }
                _ => TokenKind::Plus,
            },
            b'-' => match self.peek() {
                Some(b'-') => {
                    self.bump();
                    TokenKind::MinusMinus
                }
                Some(b'=') => {
                    self.bump();
                    TokenKind::MinusEq
                }
                _ => TokenKind::Minus,
            },
            b'*' => match self.peek() {
                Some(b'*') => {
                    self.bump();
                    if self.peek() == Some(b'=') {
                        self.bump();
                        TokenKind::StarStarEq
                    } else {
                        TokenKind::StarStar
                    }
                }
                Some(b'=') => {
                    self.bump();
                    TokenKind::StarEq
                }
                _ => TokenKind::Star,
            },
            b'/' => {
                if !self.last_can_divide {
                    self.read_regex()?
                } else if self.peek() == Some(b'=') {
                    self.bump();
                    TokenKind::SlashEq
                } else {
                    TokenKind::Slash
                }
            }
            b'%' => {
                if self.peek() == Some(b'=') {
                    self.bump();
                    TokenKind::PercentEq
                } else {
                    TokenKind::Percent
                }
            }
            b'=' => match self.peek() {
                Some(b'=') => {
                    self.bump();
                    if self.peek() == Some(b'=') {
                        self.bump();
                        TokenKind::EqEqEq
                    } else {
                        TokenKind::EqEq
                    }
                }
                Some(b'>') => {
                    self.bump();
                    TokenKind::Arrow
                }
                _ => TokenKind::Eq,
            },
            b'!' => {
                if self.peek() == Some(b'=') {
                    self.bump();
                    if self.peek() == Some(b'=') {
                        self.bump();
                        TokenKind::BangEqEq
                    } else {
                        TokenKind::BangEq
                    }
                } else {
                    TokenKind::Bang
                }
            }
            b'<' => match self.peek() {
                Some(b'=') => {
                    self.bump();
                    TokenKind::Le
                }
                Some(b'<') => {
                    self.bump();
                    if self.peek() == Some(b'=') {
                        self.bump();
                        TokenKind::ShlEq
                    } else {
                        TokenKind::Shl
                    }
                }
                _ => TokenKind::Lt,
            },
            b'>' => match self.peek() {
                Some(b'=') => {
                    self.bump();
                    TokenKind::Ge
                }
                Some(b'>') => {
                    self.bump();
                    if self.peek() == Some(b'>') {
                        self.bump();
                        if self.peek() == Some(b'=') {
                            self.bump();
                            TokenKind::UshrEq
                        } else {
                            TokenKind::Ushr
                        }
                    } else if self.peek() == Some(b'=') {
                        self.bump();
                        TokenKind::ShrEq
                    } else {
                        TokenKind::Shr
                    }
                }
                _ => TokenKind::Gt,
            },
            b'&' => match self.peek() {
                Some(b'&') => {
                    self.bump();
                    if self.peek() == Some(b'=') {
                        self.bump();
                        TokenKind::AmpAmpEq
                    } else {
                        TokenKind::AmpAmp
                    }
                }
                Some(b'=') => {
                    self.bump();
                    TokenKind::AmpEq
                }
                _ => TokenKind::Amp,
            },
            b'|' => match self.peek() {
                Some(b'|') => {
                    self.bump();
                    if self.peek() == Some(b'=') {
                        self.bump();
                        TokenKind::PipePipeEq
                    } else {
                        TokenKind::PipePipe
                    }
                }
                Some(b'=') => {
                    self.bump();
                    TokenKind::PipeEq
                }
                _ => TokenKind::Pipe,
            },
            b'\'' | b'"' => TokenKind::String(self.read_string(b)?),
            b'`' => self.read_template_part(true)?,
            b'0'..=b'9' => self.read_number_tok(b)?,
            c if c.is_ascii_alphabetic() || c == b'_' || c == b'$' || c == b'\\' || c >= 0x80 => {
                let mut word = String::new();
                if c == b'\\' {
                    word.push_str(&self.read_escape());
                } else if c >= 0x80 {
                    let start = self.pos - 1;
                    if let Ok(s) = std::str::from_utf8(&self.src[start..]) {
                        if let Some(ch) = s.chars().next() {
                            word.push(ch);
                            self.pos = start + ch.len_utf8();
                        }
                    }
                } else {
                    word.push(c as char);
                }
                while let Some(n) = self.peek() {
                    if n.is_ascii_alphanumeric() || n == b'_' || n == b'$' {
                        word.push(n as char);
                        self.bump();
                    } else if n == b'\\' {
                        self.bump();
                        word.push_str(&self.read_escape());
                    } else if n >= 0x80 {
                        if let Ok(s) = std::str::from_utf8(&self.src[self.pos..]) {
                            if let Some(ch) = s.chars().next() {
                                if !ch.is_whitespace() && ch != '\u{FEFF}' && ch != '\u{2028}' && ch != '\u{2029}' {
                                    word.push(ch);
                                    self.pos += ch.len_utf8();
                                    continue;
                                }
                            }
                        }
                        break;
                    } else {
                        break;
                    }
                }
                match word.as_str() {
                    "var" => TokenKind::Var,
                    "let" => TokenKind::Let,
                    "const" => TokenKind::Const,
                    "function" => TokenKind::Function,
                    "return" => TokenKind::Return,
                    "if" => TokenKind::If,
                    "else" => TokenKind::Else,
                    "while" => TokenKind::While,
                    "do" => TokenKind::Do,
                    "for" => TokenKind::For,
                    "in" => TokenKind::In,
                    "break" => TokenKind::Break,
                    "continue" => TokenKind::Continue,
                    "switch" => TokenKind::Switch,
                    "case" => TokenKind::Case,
                    "default" => TokenKind::Default,
                    "try" => TokenKind::Try,
                    "catch" => TokenKind::Catch,
                    "finally" => TokenKind::Finally,
                    "throw" => TokenKind::Throw,
                    "new" => TokenKind::New,
                    "this" => TokenKind::This,
                    "true" => TokenKind::True,
                    "false" => TokenKind::False,
                    "null" => TokenKind::Null,
                    "undefined" => TokenKind::Undefined,
                    "typeof" => TokenKind::Typeof,
                    "void" => TokenKind::Void,
                    "delete" => TokenKind::Delete,
                    "instanceof" => TokenKind::Instanceof,
                    "class" => TokenKind::Class,
                    "extends" => TokenKind::Extends,
                    "super" => TokenKind::Super,
                    "static" => TokenKind::Static,
                    "async" => TokenKind::Async,
                    "await" => TokenKind::Await,
                    _ => TokenKind::Ident(word.to_string()),
                }
            }
            other => {
                return Err(V8Error::SyntaxError(format!(
                    "unexpected character '{}' on line {line}",
                    other as char
                )));
            }
        };

        Ok(Token {
            kind,
            line,
            newline_before,
        })
    }
}
