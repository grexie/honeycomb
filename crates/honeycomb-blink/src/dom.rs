//! Blink DOM Tree (`Document`, `DomNode`, `NodeId`, attributes, serialization, selector matching).

use std::collections::HashMap;

pub type NodeId = usize;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NodeKind {
    Document,
    Element {
        tag: String,
        attrs: Vec<(String, String)>,
    },
    Text(String),
    Comment(String),
}

#[derive(Debug, Clone)]
pub struct DomNode {
    pub id: NodeId,
    pub kind: NodeKind,
    pub parent: Option<NodeId>,
    pub children: Vec<NodeId>,
}

impl DomNode {
    pub fn tag(&self) -> Option<&str> {
        match &self.kind {
            NodeKind::Element { tag, .. } => Some(tag.as_str()),
            _ => None,
        }
    }

    pub fn attr(&self, name: &str) -> Option<&str> {
        match &self.kind {
            NodeKind::Element { attrs, .. } => attrs
                .iter()
                .find(|(k, _)| k.eq_ignore_ascii_case(name))
                .map(|(_, v)| v.as_str()),
            _ => None,
        }
    }

    pub fn set_attr(&mut self, name: &str, value: String) {
        if let NodeKind::Element { attrs, .. } = &mut self.kind {
            if let Some((_, v)) = attrs.iter_mut().find(|(k, _)| k.eq_ignore_ascii_case(name)) {
                *v = value;
            } else {
                attrs.push((name.to_ascii_lowercase(), value));
            }
        }
    }

    pub fn remove_attr(&mut self, name: &str) {
        if let NodeKind::Element { attrs, .. } = &mut self.kind {
            attrs.retain(|(k, _)| !k.eq_ignore_ascii_case(name));
        }
    }

    pub fn id_attr(&self) -> Option<&str> {
        self.attr("id")
    }

    pub fn has_class(&self, cls: &str) -> bool {
        self.attr("class")
            .map(|c| c.split_whitespace().any(|w| w == cls))
            .unwrap_or(false)
    }
}

/// Mutable Blink DOM Document.
#[derive(Debug, Clone)]
pub struct Document {
    pub nodes: Vec<DomNode>,
    pub url: String,
    pub hovered_node: Option<NodeId>,
    pub focused_node: Option<NodeId>,
    pub current_script: Option<NodeId>,
    pub input_values: HashMap<NodeId, String>,
    pub title_override: Option<String>,
    pub dirty: bool,
}

impl Default for Document {
    fn default() -> Self {
        Self::new()
    }
}

impl Document {
    pub fn new() -> Self {
        Self {
            nodes: vec![DomNode {
                id: 0,
                kind: NodeKind::Document,
                parent: None,
                children: Vec::new(),
            }],
            url: "about:blank".to_string(),
            hovered_node: None,
            focused_node: None,
            current_script: None,
            input_values: HashMap::new(),
            title_override: None,
            dirty: true,
        }
    }

    pub fn root(&self) -> NodeId {
        0
    }

    pub fn create_element(&mut self, tag: &str) -> NodeId {
        let id = self.nodes.len();
        self.nodes.push(DomNode {
            id,
            kind: NodeKind::Element {
                tag: tag.to_ascii_lowercase(),
                attrs: Vec::new(),
            },
            parent: None,
            children: Vec::new(),
        });
        self.dirty = true;
        id
    }

    pub fn create_text(&mut self, text: String) -> NodeId {
        let id = self.nodes.len();
        self.nodes.push(DomNode {
            id,
            kind: NodeKind::Text(text),
            parent: None,
            children: Vec::new(),
        });
        self.dirty = true;
        id
    }

    pub fn create_comment(&mut self, text: String) -> NodeId {
        let id = self.nodes.len();
        self.nodes.push(DomNode {
            id,
            kind: NodeKind::Comment(text),
            parent: None,
            children: Vec::new(),
        });
        id
    }

    pub fn append_child(&mut self, parent: NodeId, child: NodeId) {
        if parent == child || parent >= self.nodes.len() || child >= self.nodes.len() {
            return;
        }
        if let Some(old_p) = self.nodes[child].parent {
            self.nodes[old_p].children.retain(|&c| c != child);
        }
        self.nodes[child].parent = Some(parent);
        self.nodes[parent].children.push(child);
        self.dirty = true;
    }

    pub fn remove_child(&mut self, parent: NodeId, child: NodeId) {
        if parent < self.nodes.len() {
            self.nodes[parent].children.retain(|&c| c != child);
        }
        if child < self.nodes.len() && self.nodes[child].parent == Some(parent) {
            self.nodes[child].parent = None;
        }
        self.dirty = true;
    }

    pub fn insert_before(&mut self, parent: NodeId, new_child: NodeId, ref_child: Option<NodeId>) {
        if parent >= self.nodes.len() || new_child >= self.nodes.len() || parent == new_child {
            return;
        }
        if let Some(old_p) = self.nodes[new_child].parent {
            self.nodes[old_p].children.retain(|&c| c != new_child);
        }
        self.nodes[new_child].parent = Some(parent);
        if let Some(rc) = ref_child {
            if let Some(pos) = self.nodes[parent].children.iter().position(|&c| c == rc) {
                self.nodes[parent].children.insert(pos, new_child);
                self.dirty = true;
                return;
            }
        }
        self.nodes[parent].children.push(new_child);
        self.dirty = true;
    }

    pub fn contains_node(&self, ancestor: NodeId, target: NodeId) -> bool {
        let mut cur = Some(target);
        while let Some(id) = cur {
            if id == ancestor {
                return true;
            }
            cur = self.nodes.get(id).and_then(|n| n.parent);
        }
        false
    }

    pub fn replace_child(&mut self, parent: NodeId, new_child: NodeId, old_child: NodeId) {
        if parent >= self.nodes.len() || new_child >= self.nodes.len() || old_child >= self.nodes.len() {
            return;
        }
        if let Some(old_p) = self.nodes[new_child].parent {
            self.nodes[old_p].children.retain(|&c| c != new_child);
        }
        if let Some(pos) = self.nodes[parent].children.iter().position(|&c| c == old_child) {
            self.nodes[parent].children[pos] = new_child;
            self.nodes[new_child].parent = Some(parent);
            self.nodes[old_child].parent = None;
            self.dirty = true;
        }
    }

    pub fn query_selector_all_in(&self, root: NodeId, selector: &str) -> Vec<NodeId> {
        let mut out = Vec::new();
        let mut stack = vec![root];
        while let Some(id) = stack.pop() {
            if id != root && self.matches_selector_list(id, selector) {
                out.push(id);
            }
            if let Some(n) = self.nodes.get(id) {
                for &c in n.children.iter().rev() {
                    stack.push(c);
                }
            }
        }
        out
    }

    pub fn clear_children(&mut self, parent: NodeId) {
        if parent >= self.nodes.len() {
            return;
        }
        let kids = std::mem::take(&mut self.nodes[parent].children);
        for k in kids {
            if k < self.nodes.len() {
                self.nodes[k].parent = None;
            }
        }
        self.dirty = true;
    }

    pub fn set_text_content(&mut self, node: NodeId, text: String) {
        if node >= self.nodes.len() {
            return;
        }
        match &mut self.nodes[node].kind {
            NodeKind::Text(t) => {
                *t = text;
                self.dirty = true;
            }
            NodeKind::Element { .. } => {
                self.clear_children(node);
                if !text.is_empty() {
                    let tid = self.create_text(text);
                    self.append_child(node, tid);
                }
            }
            _ => {}
        }
    }

    pub fn text_content(&self, node: NodeId) -> String {
        let mut out = String::new();
        self.collect_text(node, &mut out);
        out
    }

    fn collect_text(&self, node: NodeId, out: &mut String) {
        let Some(n) = self.nodes.get(node) else { return };
        match &n.kind {
            NodeKind::Text(t) => out.push_str(t),
            _ => {
                for &c in &n.children {
                    self.collect_text(c, out);
                }
            }
        }
    }

    pub fn find_first_tag(&self, tag: &str) -> Option<NodeId> {
        let mut stack = vec![0usize];
        while let Some(id) = stack.pop() {
            let n = &self.nodes[id];
            if n.tag().map(|t| t.eq_ignore_ascii_case(tag)).unwrap_or(false) {
                return Some(id);
            }
            for &c in n.children.iter().rev() {
                stack.push(c);
            }
        }
        None
    }

    pub fn title(&self) -> String {
        if let Some(ref t) = self.title_override {
            return t.clone();
        }
        self.find_first_tag("title")
            .map(|id| self.text_content(id).trim().to_string())
            .unwrap_or_default()
    }

    pub fn input_value(&self, id: NodeId) -> String {
        if let Some(v) = self.input_values.get(&id) {
            return v.clone();
        }
        self.nodes
            .get(id)
            .and_then(|n| n.attr("value"))
            .unwrap_or("")
            .to_string()
    }

    pub fn set_input_value(&mut self, id: NodeId, val: String) {
        self.input_values.insert(id, val.clone());
        if let Some(n) = self.nodes.get_mut(id) {
            n.set_attr("value", val);
        }
        self.dirty = true;
    }

    pub fn get_element_by_id(&self, id_str: &str) -> Option<NodeId> {
        let mut stack = vec![0usize];
        while let Some(id) = stack.pop() {
            let n = &self.nodes[id];
            if n.id_attr() == Some(id_str) {
                return Some(id);
            }
            for &c in n.children.iter().rev() {
                stack.push(c);
            }
        }
        None
    }

    pub fn query_selector(&self, selector: &str) -> Option<NodeId> {
        self.query_selector_all(selector).into_iter().next()
    }

    pub fn query_selector_all(&self, selector: &str) -> Vec<NodeId> {
        let mut out = Vec::new();
        let mut stack = vec![0usize];
        while let Some(id) = stack.pop() {
            let n = &self.nodes[id];
            if matches!(n.kind, NodeKind::Element { .. }) && self.matches_selector_list(id, selector) {
                out.push(id);
            }
            for &c in n.children.iter().rev() {
                stack.push(c);
            }
        }
        out
    }

    /// Matches a comma-separated CSS selector list (supporting `#id`, `.class`, `tag`, `[attr]`,
    /// `:hover`, `:focus`, `:first-child`, `:last-child`, `:root`, `:not(...)`, descendant, `>`).
    pub fn matches_selector_list(&self, node: NodeId, list: &str) -> bool {
        list.split(',').any(|s| self.matches_complex(node, s.trim()))
    }

    pub fn matches_complex(&self, node: NodeId, sel: &str) -> bool {
        if sel.is_empty() {
            return false;
        }
        // Tokenize into compound parts and combinators (` `, `>`, `+`, `~`)
        let mut parts: Vec<(Option<char>, String)> = Vec::new();
        let mut cur = String::new();
        let mut next_comb: Option<char> = None;
        let mut in_bracket = 0usize;
        let mut in_paren = 0usize;
        for ch in sel.chars() {
            match ch {
                '[' => {
                    in_bracket += 1;
                    cur.push(ch);
                }
                ']' => {
                    in_bracket = in_bracket.saturating_sub(1);
                    cur.push(ch);
                }
                '(' => {
                    in_paren += 1;
                    cur.push(ch);
                }
                ')' => {
                    in_paren = in_paren.saturating_sub(1);
                    cur.push(ch);
                }
                '>' | '+' | '~' if in_bracket == 0 && in_paren == 0 => {
                    if !cur.trim().is_empty() {
                        parts.push((next_comb, cur.trim().to_string()));
                        cur.clear();
                    }
                    next_comb = Some(ch);
                }
                c if c.is_whitespace() && in_bracket == 0 && in_paren == 0 => {
                    if !cur.trim().is_empty() {
                        parts.push((next_comb, cur.trim().to_string()));
                        cur.clear();
                        next_comb = Some(' ');
                    }
                }
                _ => cur.push(ch),
            }
        }
        if !cur.trim().is_empty() {
            parts.push((next_comb, cur.trim().to_string()));
        }
        if parts.is_empty() {
            return false;
        }

        let mut idx = parts.len() - 1;
        if !self.matches_compound(node, &parts[idx].1) {
            return false;
        }
        let mut cur_node = node;
        while idx > 0 {
            let comb = parts[idx].0.unwrap_or(' ');
            idx -= 1;
            let target_sel = &parts[idx].1;
            match comb {
                '>' => {
                    let Some(p) = self.nodes[cur_node].parent else { return false };
                    if !self.matches_compound(p, target_sel) {
                        return false;
                    }
                    cur_node = p;
                }
                '+' => {
                    let Some(prev) = self.prev_element_sibling(cur_node) else { return false };
                    if !self.matches_compound(prev, target_sel) {
                        return false;
                    }
                    cur_node = prev;
                }
                '~' => {
                    let mut prev = self.prev_element_sibling(cur_node);
                    let mut found = None;
                    while let Some(s) = prev {
                        if self.matches_compound(s, target_sel) {
                            found = Some(s);
                            break;
                        }
                        prev = self.prev_element_sibling(s);
                    }
                    match found {
                        Some(s) => cur_node = s,
                        None => return false,
                    }
                }
                _ => {
                    let mut anc = self.nodes[cur_node].parent;
                    let mut found = None;
                    while let Some(a) = anc {
                        if self.matches_compound(a, target_sel) {
                            found = Some(a);
                            break;
                        }
                        anc = self.nodes[a].parent;
                    }
                    match found {
                        Some(a) => cur_node = a,
                        None => return false,
                    }
                }
            }
        }
        true
    }

    fn prev_element_sibling(&self, node: NodeId) -> Option<NodeId> {
        let p = self.nodes[node].parent?;
        let kids = &self.nodes[p].children;
        let pos = kids.iter().position(|&c| c == node)?;
        for &cand in kids[..pos].iter().rev() {
            if matches!(self.nodes[cand].kind, NodeKind::Element { .. }) {
                return Some(cand);
            }
        }
        None
    }

    pub fn matches_compound(&self, node: NodeId, sel: &str) -> bool {
        let Some(el) = self.nodes.get(node) else { return false };
        let NodeKind::Element { tag, .. } = &el.kind else { return false };
        let bytes = sel.as_bytes();
        let mut i = 0;
        while i < bytes.len() {
            match bytes[i] {
                b'*' => i += 1,
                b'#' => {
                    i += 1;
                    let want = read_css_ident(sel, &mut i);
                    if el.id_attr() != Some(want.as_str()) {
                        return false;
                    }
                }
                b'.' => {
                    i += 1;
                    let want = read_css_ident(sel, &mut i);
                    if !el.has_class(&want) {
                        return false;
                    }
                }
                b'[' => {
                    i += 1;
                    let start = i;
                    while i < bytes.len() && bytes[i] != b']' {
                        i += 1;
                    }
                    let expr = sel[start..i].trim();
                    if i < bytes.len() {
                        i += 1;
                    }
                    if !match_attr_expr(el, expr) {
                        return false;
                    }
                }
                b':' => {
                    i += 1;
                    if i < bytes.len() && bytes[i] == b':' {
                        return false;
                    }
                    let start = i;
                    let mut depth = 0;
                    while i < bytes.len() {
                        if bytes[i] == b'(' {
                            depth += 1;
                        } else if bytes[i] == b')' {
                            depth -= 1;
                            if depth == 0 {
                                i += 1;
                                break;
                            }
                        } else if depth == 0 && matches!(bytes[i], b'.' | b'#' | b'[' | b':') {
                            break;
                        }
                        i += 1;
                    }
                    let pseudo = &sel[start..i];
                    if !self.matches_pseudo(node, pseudo) {
                        return false;
                    }
                }
                _ => {
                    let want = read_css_ident(sel, &mut i);
                    if !tag.eq_ignore_ascii_case(&want) {
                        return false;
                    }
                }
            }
        }
        true
    }

    fn element_index_in_parent(&self, node: NodeId) -> usize {
        let Some(p) = self.nodes[node].parent else { return 1 };
        let mut idx = 0usize;
        for &c in &self.nodes[p].children {
            if matches!(self.nodes[c].kind, NodeKind::Element { .. }) {
                idx += 1;
                if c == node {
                    return idx;
                }
            }
        }
        1
    }

    fn matches_pseudo(&self, node: NodeId, pseudo: &str) -> bool {
        if let Some(inner) = pseudo.strip_prefix("not(").and_then(|s| s.strip_suffix(')')) {
            return !self.matches_selector_list(node, inner.trim());
        }
        if let Some(inner) = pseudo
            .strip_prefix("is(")
            .or_else(|| pseudo.strip_prefix("where("))
            .and_then(|s| s.strip_suffix(')'))
        {
            return self.matches_selector_list(node, inner.trim());
        }
        if let Some(inner) = pseudo
            .strip_prefix("nth-child(")
            .or_else(|| pseudo.strip_prefix("nth-of-type("))
            .and_then(|s| s.strip_suffix(')'))
        {
            let idx = self.element_index_in_parent(node);
            let expr: String = inner.chars().filter(|c| !c.is_whitespace()).collect();
            return match expr.as_str() {
                "odd" | "2n+1" => idx % 2 == 1,
                "even" | "2n" | "2n+2" => idx % 2 == 0,
                "3n+1" => idx % 3 == 1,
                "3n+2" => idx % 3 == 2,
                "3n" | "3n+3" => idx % 3 == 0,
                n => n.parse::<usize>().map(|k| k == idx).unwrap_or(false),
            };
        }
        match pseudo {
            "link" | "any-link" => {
                self.nodes[node].tag() == Some("a") && self.nodes[node].attr("href").is_some()
            }
            "hover" => self.hovered_node == Some(node),
            "focus" | "focus-visible" => self.focused_node == Some(node),
            "root" | "host" => self.nodes[node].tag() == Some("html"),
            "first-child" => self.prev_element_sibling(node).is_none(),
            "last-child" => {
                if let Some(p) = self.nodes[node].parent {
                    let kids = &self.nodes[p].children;
                    kids.iter()
                        .rev()
                        .find(|&&c| matches!(self.nodes[c].kind, NodeKind::Element { .. }))
                        == Some(&node)
                } else {
                    false
                }
            }
            _ => false,
        }
    }

    pub fn outer_html(&self, node: NodeId) -> String {
        let mut out = String::new();
        self.write_html(node, &mut out);
        out
    }

    pub fn inner_html(&self, node: NodeId) -> String {
        let mut out = String::new();
        if let Some(n) = self.nodes.get(node) {
            for &c in &n.children {
                self.write_html(c, &mut out);
            }
        }
        out
    }

    fn write_html(&self, node: NodeId, out: &mut String) {
        let Some(n) = self.nodes.get(node) else { return };
        match &n.kind {
            NodeKind::Document => {
                for &c in &n.children {
                    self.write_html(c, out);
                }
            }
            NodeKind::Text(t) => out.push_str(t),
            NodeKind::Comment(c) => {
                out.push_str("<!--");
                out.push_str(c);
                out.push_str("-->");
            }
            NodeKind::Element { tag, attrs } => {
                out.push('<');
                out.push_str(tag);
                for (k, v) in attrs {
                    out.push(' ');
                    out.push_str(k);
                    out.push_str("=\"");
                    out.push_str(&v.replace('"', "&quot;"));
                    out.push('"');
                }
                out.push('>');
                if !is_void_tag(tag) {
                    for &c in &n.children {
                        self.write_html(c, out);
                    }
                    out.push_str("</");
                    out.push_str(tag);
                    out.push('>');
                }
            }
        }
    }
}

pub fn is_void_tag(tag: &str) -> bool {
    matches!(
        tag,
        "area"
            | "base"
            | "br"
            | "col"
            | "embed"
            | "hr"
            | "img"
            | "input"
            | "link"
            | "meta"
            | "param"
            | "source"
            | "track"
            | "wbr"
    )
}

pub(crate) fn read_css_ident(sel: &str, i: &mut usize) -> String {
    let bytes = sel.as_bytes();
    let mut out = String::new();
    while *i < bytes.len() {
        let b = bytes[*i];
        if b == b'\\' && *i + 1 < bytes.len() {
            *i += 1;
            out.push(bytes[*i] as char);
            *i += 1;
        } else if matches!(b, b'.' | b'#' | b'[' | b':') {
            break;
        } else {
            let ch = sel[*i..].chars().next().unwrap();
            out.push(ch);
            *i += ch.len_utf8();
        }
    }
    out
}

fn match_attr_expr(el: &DomNode, expr: &str) -> bool {
    for (op, mode) in [("^=", 1), ("$=", 2), ("*=", 3), ("~=", 4), ("|=", 5), ("=", 0)] {
        if let Some(pos) = expr.find(op) {
            let name = expr[..pos].trim();
            let raw_val = expr[pos + op.len()..].trim();
            let val = raw_val.trim_matches('"').trim_matches('\'');
            let Some(actual) = el.attr(name) else { return false };
            return match mode {
                0 => actual == val,
                1 => actual.starts_with(val),
                2 => actual.ends_with(val),
                3 => actual.contains(val),
                4 => actual.split_whitespace().any(|w| w == val),
                5 => actual == val || actual.starts_with(&format!("{val}-")),
                _ => false,
            };
        }
    }
    el.attr(expr).is_some()
}
