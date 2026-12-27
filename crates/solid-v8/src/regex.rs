//! Zero-dependency pure-Rust ECMAScript RegExp parser & backtracking matcher.
//! Supports groups `(...)`, `(?:...)`, lookaheads `(?=...)`/`(?!...)`, alternation `|`,
//! quantifiers `*`, `+`, `?`, `{n,m}` (greedy and lazy), character classes `[...]`,
//! shorthand classes `\d`/`\w`/`\s`, anchors `^`/`$` (with `m` multiline), `\b`/`\B`,
//! and flags `g`, `i`, `m`, `s`.

#[derive(Debug, Clone)]
pub struct RegexMatch {
    pub start_byte: usize,
    pub end_byte: usize,
    pub start_char: usize,
    pub end_char: usize,
    pub full: String,
    pub groups: Vec<Option<String>>,
    pub named_groups: Vec<(String, Option<String>)>,
}

#[derive(Debug, Clone)]
enum ClassItem {
    Char(char),
    Range(char, char),
    Digit,
    NotDigit,
    Word,
    NotWord,
    Space,
    NotSpace,
}

#[derive(Debug, Clone)]
enum Node {
    Alt(Vec<Node>),
    Seq(Vec<Node>),
    Group { idx: Option<usize>, body: Box<Node> },
    Lookahead { positive: bool, body: Box<Node> },
    Repeat {
        body: Box<Node>,
        min: usize,
        max: Option<usize>,
        lazy: bool,
    },
    AnchorStart,
    AnchorEnd,
    WordBoundary(bool),
    Any,
    Lit(char),
    Class { negated: bool, items: Vec<ClassItem> },
}

pub struct CompiledRegex {
    root: Node,
    group_count: usize,
    named_groups: Vec<(String, usize)>,
    pub ignore_case: bool,
    pub multiline: bool,
    pub dot_all: bool,
    pub global: bool,
}

impl CompiledRegex {
    pub fn compile(pattern: &str, flags: &str) -> Self {
        let chars: Vec<char> = pattern.chars().collect();
        let mut parser = Parser {
            chars: &chars,
            pos: 0,
            group_count: 0,
            named_groups: Vec::new(),
        };
        let root = parser.parse_alt();
        Self {
            root,
            group_count: parser.group_count,
            named_groups: parser.named_groups,
            ignore_case: flags.contains('i'),
            multiline: flags.contains('m'),
            dot_all: flags.contains('s'),
            global: flags.contains('g'),
        }
    }

    pub fn is_match(&self, input: &str) -> bool {
        self.find_from(input, 0).is_some()
    }

    pub fn find_from(&self, input: &str, start_char: usize) -> Option<RegexMatch> {
        let chars: Vec<char> = input.chars().collect();
        let byte_offsets: Vec<usize> = input
            .char_indices()
            .map(|(b, _)| b)
            .chain(std::iter::once(input.len()))
            .collect();
        if start_char > chars.len() {
            return None;
        }
        for s in start_char..=chars.len() {
            let mut m = Matcher {
                re: self,
                chars: &chars,
                steps: 0,
            };
            let caps = vec![None; self.group_count];
            if let Some((end, final_caps)) = m.match_node(&self.root, s, caps) {
                let start_byte = byte_offsets[s];
                let end_byte = byte_offsets[end];
                let full = input[start_byte..end_byte].to_string();
                let groups: Vec<Option<String>> = final_caps
                    .into_iter()
                    .map(|g| g.map(|(a, b)| input[byte_offsets[a]..byte_offsets[b]].to_string()))
                    .collect();
                let named_groups = self
                    .named_groups
                    .iter()
                    .map(|(name, idx)| {
                        let val = groups.get(idx.saturating_sub(1)).cloned().flatten();
                        (name.clone(), val)
                    })
                    .collect();
                return Some(RegexMatch {
                    start_byte,
                    end_byte,
                    start_char: s,
                    end_char: end,
                    full,
                    groups,
                    named_groups,
                });
            }
        }
        None
    }

    pub fn find_all(&self, input: &str) -> Vec<RegexMatch> {
        let char_len = input.chars().count();
        let mut out = Vec::new();
        let mut pos = 0usize;
        while pos <= char_len {
            let Some(m) = self.find_from(input, pos) else {
                break;
            };
            let next = if m.end_char == m.start_char {
                m.end_char + 1
            } else {
                m.end_char
            };
            out.push(m);
            if !self.global {
                break;
            }
            pos = next;
        }
        out
    }
}

struct Parser<'a> {
    chars: &'a [char],
    pos: usize,
    group_count: usize,
    named_groups: Vec<(String, usize)>,
}

impl<'a> Parser<'a> {
    fn peek(&self) -> Option<char> {
        self.chars.get(self.pos).copied()
    }

    fn next(&mut self) -> Option<char> {
        let c = self.peek()?;
        self.pos += 1;
        Some(c)
    }

    fn parse_alt(&mut self) -> Node {
        let mut branches = vec![self.parse_seq()];
        while self.peek() == Some('|') {
            self.pos += 1;
            branches.push(self.parse_seq());
        }
        if branches.len() == 1 {
            branches.pop().unwrap()
        } else {
            Node::Alt(branches)
        }
    }

    fn parse_seq(&mut self) -> Node {
        let mut items = Vec::new();
        while let Some(c) = self.peek() {
            if c == '|' || c == ')' {
                break;
            }
            let atom = self.parse_atom();
            let quant = self.parse_quantifier(atom);
            items.push(quant);
        }
        if items.len() == 1 {
            items.pop().unwrap()
        } else {
            Node::Seq(items)
        }
    }

    fn parse_atom(&mut self) -> Node {
        let Some(c) = self.next() else {
            return Node::Seq(Vec::new());
        };
        match c {
            '^' => Node::AnchorStart,
            '$' => Node::AnchorEnd,
            '.' => Node::Any,
            '[' => self.parse_class(),
            '(' => {
                if self.peek() == Some('?') {
                    self.pos += 1;
                    match self.peek() {
                        Some(':') => {
                            self.pos += 1;
                            let body = self.parse_alt();
                            if self.peek() == Some(')') {
                                self.pos += 1;
                            }
                            Node::Group {
                                idx: None,
                                body: Box::new(body),
                            }
                        }
                        Some('=') => {
                            self.pos += 1;
                            let body = self.parse_alt();
                            if self.peek() == Some(')') {
                                self.pos += 1;
                            }
                            Node::Lookahead {
                                positive: true,
                                body: Box::new(body),
                            }
                        }
                        Some('!') => {
                            self.pos += 1;
                            let body = self.parse_alt();
                            if self.peek() == Some(')') {
                                self.pos += 1;
                            }
                            Node::Lookahead {
                                positive: false,
                                body: Box::new(body),
                            }
                        }
                        Some('<') => {
                            self.pos += 1;
                            if self.peek() == Some('=') || self.peek() == Some('!') {
                                // Lookbehind (?<=...) / (?<!...) — consume body without capturing
                                self.pos += 1;
                                let _body = self.parse_alt();
                                if self.peek() == Some(')') {
                                    self.pos += 1;
                                }
                                Node::Seq(Vec::new())
                            } else {
                                // ES2018 Named capture group (?<name>...)
                                let mut name = String::new();
                                while let Some(ch) = self.peek() {
                                    self.pos += 1;
                                    if ch == '>' {
                                        break;
                                    }
                                    name.push(ch);
                                }
                                self.group_count += 1;
                                let idx = self.group_count;
                                if !name.is_empty() {
                                    self.named_groups.push((name, idx));
                                }
                                let body = self.parse_alt();
                                if self.peek() == Some(')') {
                                    self.pos += 1;
                                }
                                Node::Group {
                                    idx: Some(idx),
                                    body: Box::new(body),
                                }
                            }
                        }
                        _ => {
                            let body = self.parse_alt();
                            if self.peek() == Some(')') {
                                self.pos += 1;
                            }
                            Node::Group {
                                idx: None,
                                body: Box::new(body),
                            }
                        }
                    }
                } else {
                    self.group_count += 1;
                    let idx = self.group_count;
                    let body = self.parse_alt();
                    if self.peek() == Some(')') {
                        self.pos += 1;
                    }
                    Node::Group {
                        idx: Some(idx),
                        body: Box::new(body),
                    }
                }
            }
            '\\' => self.parse_escape(),
            other => Node::Lit(other),
        }
    }

    fn parse_escape(&mut self) -> Node {
        let Some(c) = self.next() else {
            return Node::Lit('\\');
        };
        match c {
            'd' => Node::Class {
                negated: false,
                items: vec![ClassItem::Digit],
            },
            'D' => Node::Class {
                negated: false,
                items: vec![ClassItem::NotDigit],
            },
            'w' => Node::Class {
                negated: false,
                items: vec![ClassItem::Word],
            },
            'W' => Node::Class {
                negated: false,
                items: vec![ClassItem::NotWord],
            },
            's' => Node::Class {
                negated: false,
                items: vec![ClassItem::Space],
            },
            'S' => Node::Class {
                negated: false,
                items: vec![ClassItem::NotSpace],
            },
            'b' => Node::WordBoundary(true),
            'B' => Node::WordBoundary(false),
            'n' => Node::Lit('\n'),
            'r' => Node::Lit('\r'),
            't' => Node::Lit('\t'),
            'f' => Node::Lit('\x0c'),
            'v' => Node::Lit('\x0b'),
            'x' => Node::Lit(self.parse_hex_char(2).unwrap_or('x')),
            'u' => Node::Lit(self.parse_hex_char(4).unwrap_or('u')),
            other => Node::Lit(other),
        }
    }

    fn parse_hex_char(&mut self, n: usize) -> Option<char> {
        if self.pos + n > self.chars.len() {
            return None;
        }
        let s: String = self.chars[self.pos..self.pos + n].iter().collect();
        let code = u32::from_str_radix(&s, 16).ok()?;
        let ch = char::from_u32(code)?;
        self.pos += n;
        Some(ch)
    }

    fn parse_class(&mut self) -> Node {
        let negated = if self.peek() == Some('^') {
            self.pos += 1;
            true
        } else {
            false
        };
        let mut items = Vec::new();
        let mut first = true;
        while let Some(c) = self.peek() {
            if c == ']' && !first {
                self.pos += 1;
                break;
            }
            first = false;
            let item = self.parse_class_item();
            if self.peek() == Some('-') {
                if let ClassItem::Char(start) = item {
                    if self.chars.get(self.pos + 1).copied() != Some(']') {
                        self.pos += 1; // '-'
                        let end_item = self.parse_class_item();
                        if let ClassItem::Char(end) = end_item {
                            items.push(ClassItem::Range(start, end));
                            continue;
                        }
                        items.push(ClassItem::Char(start));
                        items.push(ClassItem::Char('-'));
                        items.push(end_item);
                        continue;
                    }
                }
            }
            items.push(item);
        }
        Node::Class { negated, items }
    }

    fn parse_class_item(&mut self) -> ClassItem {
        let Some(c) = self.next() else {
            return ClassItem::Char('\0');
        };
        if c == '\\' {
            let Some(e) = self.next() else {
                return ClassItem::Char('\\');
            };
            match e {
                'd' => ClassItem::Digit,
                'D' => ClassItem::NotDigit,
                'w' => ClassItem::Word,
                'W' => ClassItem::NotWord,
                's' => ClassItem::Space,
                'S' => ClassItem::NotSpace,
                'n' => ClassItem::Char('\n'),
                'r' => ClassItem::Char('\r'),
                't' => ClassItem::Char('\t'),
                'x' => ClassItem::Char(self.parse_hex_char(2).unwrap_or('x')),
                'u' => ClassItem::Char(self.parse_hex_char(4).unwrap_or('u')),
                other => ClassItem::Char(other),
            }
        } else {
            ClassItem::Char(c)
        }
    }

    fn parse_quantifier(&mut self, atom: Node) -> Node {
        let (min, max) = match self.peek() {
            Some('*') => {
                self.pos += 1;
                (0, None)
            }
            Some('+') => {
                self.pos += 1;
                (1, None)
            }
            Some('?') => {
                self.pos += 1;
                (0, Some(1))
            }
            Some('{') => {
                let save = self.pos;
                if let Some(bounds) = self.try_parse_braces() {
                    bounds
                } else {
                    self.pos = save;
                    return atom;
                }
            }
            _ => return atom,
        };
        let lazy = if self.peek() == Some('?') {
            self.pos += 1;
            true
        } else {
            false
        };
        Node::Repeat {
            body: Box::new(atom),
            min,
            max,
            lazy,
        }
    }

    fn try_parse_braces(&mut self) -> Option<(usize, Option<usize>)> {
        self.pos += 1; // '{'
        let min = self.parse_uint()?;
        match self.peek() {
            Some('}') => {
                self.pos += 1;
                Some((min, Some(min)))
            }
            Some(',') => {
                self.pos += 1;
                if self.peek() == Some('}') {
                    self.pos += 1;
                    Some((min, None))
                } else {
                    let max = self.parse_uint()?;
                    if self.peek() == Some('}') {
                        self.pos += 1;
                        Some((min, Some(max)))
                    } else {
                        None
                    }
                }
            }
            _ => None,
        }
    }

    fn parse_uint(&mut self) -> Option<usize> {
        let start = self.pos;
        while let Some(c) = self.peek() {
            if c.is_ascii_digit() {
                self.pos += 1;
            } else {
                break;
            }
        }
        if self.pos == start {
            return None;
        }
        let s: String = self.chars[start..self.pos].iter().collect();
        s.parse::<usize>().ok()
    }
}

type Captures = Vec<Option<(usize, usize)>>;

struct Matcher<'a> {
    re: &'a CompiledRegex,
    chars: &'a [char],
    steps: usize,
}

impl<'a> Matcher<'a> {
    fn match_node(&mut self, node: &Node, pos: usize, caps: Captures) -> Option<(usize, Captures)> {
        self.match_cont(node, pos, caps, &mut |end, c| Some((end, c)))
    }

    fn match_cont(
        &mut self,
        node: &Node,
        pos: usize,
        caps: Captures,
        cont: &mut dyn FnMut(usize, Captures) -> Option<(usize, Captures)>,
    ) -> Option<(usize, Captures)> {
        self.steps += 1;
        if self.steps > 4_000_000 {
            return None;
        }
        match node {
            Node::Alt(branches) => {
                for b in branches {
                    if let Some(res) = self.match_cont(b, pos, caps.clone(), cont) {
                        return Some(res);
                    }
                }
                None
            }
            Node::Seq(items) => self.match_seq(items, pos, caps, cont),
            Node::Group { idx, body } => {
                let start = pos;
                let idx = *idx;
                self.match_cont(body, pos, caps, &mut |end, mut c| {
                    if let Some(i) = idx {
                        if let Some(slot) = c.get_mut(i - 1) {
                            *slot = Some((start, end));
                        }
                    }
                    cont(end, c)
                })
            }
            Node::Lookahead { positive, body } => {
                let matched = self.match_node(body, pos, caps.clone()).is_some();
                if matched == *positive {
                    cont(pos, caps)
                } else {
                    None
                }
            }
            Node::Repeat {
                body,
                min,
                max,
                lazy,
            } => self.match_repeat(body, *min, *max, *lazy, 0, pos, caps, cont),
            Node::AnchorStart => {
                let ok = pos == 0
                    || (self.re.multiline
                        && pos > 0
                        && matches!(self.chars[pos - 1], '\n' | '\r'));
                if ok {
                    cont(pos, caps)
                } else {
                    None
                }
            }
            Node::AnchorEnd => {
                let ok = pos == self.chars.len()
                    || (self.re.multiline && matches!(self.chars[pos], '\n' | '\r'));
                if ok {
                    cont(pos, caps)
                } else {
                    None
                }
            }
            Node::WordBoundary(positive) => {
                let left = pos > 0 && is_word(self.chars[pos - 1]);
                let right = pos < self.chars.len() && is_word(self.chars[pos]);
                let is_b = left != right;
                if is_b == *positive {
                    cont(pos, caps)
                } else {
                    None
                }
            }
            Node::Any => {
                let &c = self.chars.get(pos)?;
                if self.re.dot_all || !matches!(c, '\n' | '\r') {
                    cont(pos + 1, caps)
                } else {
                    None
                }
            }
            Node::Lit(target) => {
                let &c = self.chars.get(pos)?;
                if self.char_eq(c, *target) {
                    cont(pos + 1, caps)
                } else {
                    None
                }
            }
            Node::Class { negated, items } => {
                let &c = self.chars.get(pos)?;
                let matched = items.iter().any(|it| self.match_class_item(it, c));
                if matched != *negated {
                    cont(pos + 1, caps)
                } else {
                    None
                }
            }
        }
    }

    fn match_seq(
        &mut self,
        items: &[Node],
        pos: usize,
        caps: Captures,
        cont: &mut dyn FnMut(usize, Captures) -> Option<(usize, Captures)>,
    ) -> Option<(usize, Captures)> {
        let Some((first, rest)) = items.split_first() else {
            return cont(pos, caps);
        };
        if rest.is_empty() {
            return self.match_cont(first, pos, caps, cont);
        }
        // Recursive continuation on slice tail
        // Use a local borrow-safe wrapper via raw pointer to `self` is unnecessary:
        // collect via recursive helper passing `self`.
        self.match_seq_step(first, rest, pos, caps, cont)
    }

    fn match_seq_step(
        &mut self,
        first: &Node,
        rest: &[Node],
        pos: usize,
        caps: Captures,
        cont: &mut dyn FnMut(usize, Captures) -> Option<(usize, Captures)>,
    ) -> Option<(usize, Captures)> {
        // Enumerate all ways `first` can match only when needed:
        // Most common fast paths (Lit, Any, Class, Anchor) are deterministic (1 result).
        match first {
            Node::Lit(_) | Node::Any | Node::Class { .. } | Node::AnchorStart | Node::AnchorEnd | Node::WordBoundary(_) => {
                let (next_pos, next_caps) = self.match_node(first, pos, caps)?;
                self.match_seq(rest, next_pos, next_caps, cont)
            }
            _ => {
                let mut candidates = Vec::new();
                self.collect_matches(first, pos, caps, &mut candidates, 32_768);
                for (next_pos, next_caps) in candidates {
                    if let Some(res) = self.match_seq(rest, next_pos, next_caps, cont) {
                        return Some(res);
                    }
                }
                None
            }
        }
    }

    fn collect_matches(
        &mut self,
        node: &Node,
        pos: usize,
        caps: Captures,
        out: &mut Vec<(usize, Captures)>,
        limit: usize,
    ) {
        let _ = self.match_cont(node, pos, caps, &mut |end, c| {
            out.push((end, c));
            if out.len() >= limit {
                Some((end, Vec::new()))
            } else {
                None
            }
        });
    }

    #[allow(clippy::too_many_arguments)]
    fn match_repeat(
        &mut self,
        body: &Node,
        min: usize,
        max: Option<usize>,
        lazy: bool,
        count: usize,
        pos: usize,
        caps: Captures,
        cont: &mut dyn FnMut(usize, Captures) -> Option<(usize, Captures)>,
    ) -> Option<(usize, Captures)> {
        self.steps += 1;
        if self.steps > 4_000_000 {
            return None;
        }
        // Fast iterative path for single-char atoms (e.g. `[\s\S]+?`, `\s*`, `.*`) — O(N) & stack-safe!
        if count == 0 && matches!(body, Node::Lit(_) | Node::Any | Node::Class { .. }) {
            let mut end = pos;
            let mut matched = 0usize;
            while max.map(|m| matched < m).unwrap_or(true) && end < self.chars.len() {
                let c = self.chars[end];
                let ok = match body {
                    Node::Lit(t) => self.char_eq(c, *t),
                    Node::Any => self.re.dot_all || !matches!(c, '\n' | '\r'),
                    Node::Class { negated, items } => {
                        let m = items.iter().any(|it| self.match_class_item(it, c));
                        m != *negated
                    }
                    _ => false,
                };
                if !ok {
                    break;
                }
                end += 1;
                matched += 1;
            }
            if matched < min {
                return None;
            }
            if lazy {
                for cur in (pos + min)..=end {
                    if let Some(res) = cont(cur, caps.clone()) {
                        return Some(res);
                    }
                }
            } else {
                for cur in ((pos + min)..=end).rev() {
                    if let Some(res) = cont(cur, caps.clone()) {
                        return Some(res);
                    }
                }
            }
            return None;
        }
        if count < min {
            let mut nexts = Vec::new();
            self.collect_matches(body, pos, caps, &mut nexts, 64);
            for (next_pos, next_caps) in nexts {
                if let Some(res) =
                    self.match_repeat(body, min, max, lazy, count + 1, next_pos, next_caps, cont)
                {
                    return Some(res);
                }
            }
            return None;
        }
        let can_more = max.map(|m| count < m).unwrap_or(true);
        if lazy {
            if let Some(res) = cont(pos, caps.clone()) {
                return Some(res);
            }
            if can_more {
                let mut nexts = Vec::new();
                self.collect_matches(body, pos, caps, &mut nexts, 64);
                for (next_pos, next_caps) in nexts {
                    if next_pos == pos {
                        continue; // prevent zero-length infinite repeat
                    }
                    if let Some(res) = self.match_repeat(
                        body,
                        min,
                        max,
                        lazy,
                        count + 1,
                        next_pos,
                        next_caps,
                        cont,
                    ) {
                        return Some(res);
                    }
                }
            }
            None
        } else {
            if can_more {
                let mut nexts = Vec::new();
                self.collect_matches(body, pos, caps.clone(), &mut nexts, 64);
                for (next_pos, next_caps) in nexts {
                    if next_pos == pos {
                        continue;
                    }
                    if let Some(res) = self.match_repeat(
                        body,
                        min,
                        max,
                        lazy,
                        count + 1,
                        next_pos,
                        next_caps,
                        cont,
                    ) {
                        return Some(res);
                    }
                }
            }
            cont(pos, caps)
        }
    }

    fn char_eq(&self, a: char, b: char) -> bool {
        if self.re.ignore_case {
            a.to_ascii_lowercase() == b.to_ascii_lowercase()
        } else {
            a == b
        }
    }

    fn match_class_item(&self, item: &ClassItem, c: char) -> bool {
        match item {
            ClassItem::Char(t) => self.char_eq(c, *t),
            ClassItem::Range(a, b) => {
                if self.re.ignore_case {
                    let lc = c.to_ascii_lowercase();
                    lc >= a.to_ascii_lowercase() && lc <= b.to_ascii_lowercase()
                } else {
                    c >= *a && c <= *b
                }
            }
            ClassItem::Digit => c.is_ascii_digit(),
            ClassItem::NotDigit => !c.is_ascii_digit(),
            ClassItem::Word => is_word(c),
            ClassItem::NotWord => !is_word(c),
            ClassItem::Space => c.is_whitespace(),
            ClassItem::NotSpace => !c.is_whitespace(),
        }
    }
}

fn is_word(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_'
}

/// Expand JS replacement pattern (`$&`, `$$`, `$1`..`$9`, `` $` ``, `$'`).
pub fn expand_replacement(template: &str, input: &str, m: &RegexMatch) -> String {
    let mut out = String::with_capacity(template.len() + m.full.len());
    let chars: Vec<char> = template.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        if chars[i] == '$' && i + 1 < chars.len() {
            match chars[i + 1] {
                '$' => {
                    out.push('$');
                    i += 2;
                    continue;
                }
                '&' => {
                    out.push_str(&m.full);
                    i += 2;
                    continue;
                }
                '`' => {
                    out.push_str(&input[..m.start_byte]);
                    i += 2;
                    continue;
                }
                '\'' => {
                    out.push_str(&input[m.end_byte..]);
                    i += 2;
                    continue;
                }
                d @ '1'..='9' => {
                    let idx = (d as usize) - ('1' as usize);
                    if let Some(Some(g)) = m.groups.get(idx) {
                        out.push_str(g);
                    }
                    i += 2;
                    continue;
                }
                _ => {}
            }
        }
        out.push(chars[i]);
        i += 1;
    }
    out
}
