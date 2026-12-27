//! ES Module (`<script type="module">`) Graph Loader & Linker for `honeycomb-blink`.
//!
//! Transforms ES2022 `import` / `export` / `import.meta` / dynamic `import()` statements
//! into isolated module-scoped scripts backed by `globalThis.__hc_mods`, resolving and
//! recursively loading dependency modules via the page's live `ResourceFetcher`.

use crate::bindings::ResourceFetcher;
use solid_v8::{Isolate, V8Error};
use std::collections::HashSet;

/// Resolves a relative ES module specifier against its importing module URL.
pub fn resolve_module_url(base_url: &str, spec: &str) -> String {
    let r = spec.trim();
    if r.starts_with("http://")
        || r.starts_with("https://")
        || r.starts_with("file://")
        || r.starts_with("data:")
        || r.starts_with("blob:")
    {
        return r.to_string();
    }
    if r.starts_with("//") {
        let scheme = base_url.split("://").next().unwrap_or("https");
        return format!("{scheme}:{r}");
    }
    if let Some((scheme, rest)) = base_url.split_once("://") {
        let (host, path_raw) = match rest.find('/') {
            Some(i) => (&rest[..i], &rest[i..]),
            None => (rest, "/"),
        };
        let path_no_q = path_raw.split('?').next().unwrap_or(path_raw);
        let path_no_f = path_no_q.split('#').next().unwrap_or(path_no_q);
        let raw_combined = if r.starts_with('/') {
            r.to_string()
        } else {
            let dir = match path_no_f.rfind('/') {
                Some(i) => &path_no_f[..=i],
                None => "/",
            };
            format!("{dir}{r}")
        };
        // Normalize `.` and `..` segments
        let (p_part, q_part) = match raw_combined.find('?') {
            Some(i) => (&raw_combined[..i], &raw_combined[i..]),
            None => (raw_combined.as_str(), ""),
        };
        let mut segs: Vec<&str> = Vec::new();
        for seg in p_part.split('/') {
            match seg {
                "" | "." => {}
                ".." => {
                    segs.pop();
                }
                s => segs.push(s),
            }
        }
        return format!("{scheme}://{host}/{}{q_part}", segs.join("/"));
    }
    r.to_string()
}

/// Checks if a JS source file contains top-level ES module `import` or `export` syntax.
pub fn looks_like_es_module(code: &str) -> bool {
    let trimmed = code.trim_start_matches(|c: char| c.is_whitespace() || c == '\u{feff}');
    if trimmed.starts_with("import")
        && trimmed[6..]
            .chars()
            .next()
            .map(|c| matches!(c, ' ' | '\t' | '\n' | '\r' | '{' | '*' | '"' | '\''))
            .unwrap_or(false)
    {
        return true;
    }
    if trimmed.starts_with("export")
        && trimmed[6..]
            .chars()
            .next()
            .map(|c| matches!(c, ' ' | '\t' | '\n' | '\r' | '{' | '*'))
            .unwrap_or(false)
    {
        return true;
    }
    // Also detect export at end of Vite/Rollup bundles (e.g. `...;export{...};`)
    let tail = &trimmed[trimmed.len().saturating_sub(2048)..];
    tail.contains("export{") || tail.contains("export {") || tail.contains("export default")
}

/// Loads and executes an ES module graph starting at `(module_url, code)`.
pub fn eval_es_module(
    iso: &mut Isolate,
    fetcher: Option<&ResourceFetcher>,
    loaded: &mut HashSet<String>,
    module_url: &str,
    code: &str,
) -> Result<(), V8Error> {
    if loaded.contains(module_url) {
        return Ok(());
    }
    loaded.insert(module_url.to_string());

    // Ensure global module namespace table exists
    let _ = iso.eval("globalThis.__hc_mods = globalThis.__hc_mods || {};", "<esm-init>");

    let (deps, transformed) = transform_module(code, module_url);

    // Recursively fetch & evaluate static dependencies in depth-first order
    if let Some(fetch) = fetcher {
        for dep_url in deps {
            if loaded.contains(&dep_url) {
                continue;
            }
            if let Ok((status, _ct, body)) = fetch(&dep_url) {
                if status < 400 {
                    let dep_code = String::from_utf8_lossy(&body).into_owned();
                    eval_es_module(iso, fetcher, loaded, &dep_url, &dep_code)?;
                }
            }
        }
    }

    let url_lit = js_string_literal(module_url);
    let wrapped = format!(
        "(function(__hc_exp){{\n{transformed}\n}})(globalThis.__hc_mods[{url_lit}] = globalThis.__hc_mods[{url_lit}] || {{}});"
    );
    iso.eval(&wrapped, module_url).map(|_| ())
}

fn js_string_literal(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for ch in s.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// Skips a JS string/template literal/comment starting at `b[i]` and returns the index right after it.
fn skip_literal_or_comment(b: &[u8], i: usize) -> Option<usize> {
    let len = b.len();
    if i >= len {
        return None;
    }
    match b[i] {
        b'"' | b'\'' => {
            let q = b[i];
            let mut j = i + 1;
            while j < len {
                if b[j] == b'\\' {
                    j += 2;
                    continue;
                }
                if b[j] == q {
                    return Some(j + 1);
                }
                j += 1;
            }
            Some(len)
        }
        b'`' => {
            let mut j = i + 1;
            let mut tmpl_brace = 0usize;
            while j < len {
                if b[j] == b'\\' {
                    j += 2;
                    continue;
                }
                if b[j] == b'$' && j + 1 < len && b[j + 1] == b'{' {
                    tmpl_brace += 1;
                    j += 2;
                    continue;
                }
                if tmpl_brace > 0 {
                    if b[j] == b'{' {
                        tmpl_brace += 1;
                    } else if b[j] == b'}' {
                        tmpl_brace -= 1;
                    } else if matches!(b[j], b'"' | b'\'') {
                        if let Some(next) = skip_literal_or_comment(b, j) {
                            j = next;
                            continue;
                        }
                    }
                    j += 1;
                    continue;
                }
                if b[j] == b'`' {
                    return Some(j + 1);
                }
                j += 1;
            }
            Some(len)
        }
        b'/' if i + 1 < len && b[i + 1] == b'/' => {
            let mut j = i + 2;
            while j < len && b[j] != b'\n' {
                j += 1;
            }
            Some(j)
        }
        b'/' if i + 1 < len && b[i + 1] == b'*' => {
            let mut j = i + 2;
            while j + 1 < len && !(b[j] == b'*' && b[j + 1] == b'/') {
                j += 1;
            }
            Some((j + 2).min(len))
        }
        _ => None,
    }
}

fn is_ident_char(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_' || b == b'$'
}

fn skip_ws_comments(b: &[u8], mut i: usize) -> usize {
    let len = b.len();
    while i < len {
        if b[i].is_ascii_whitespace() {
            i += 1;
        } else if b[i] == b'/' && i + 1 < len && (b[i + 1] == b'/' || b[i + 1] == b'*') {
            i = skip_literal_or_comment(b, i).unwrap_or(i + 1);
        } else {
            break;
        }
    }
    i
}

fn parse_quoted_str(code: &str, i: usize) -> Option<(String, usize)> {
    let b = code.as_bytes();
    let i = skip_ws_comments(b, i);
    if i >= b.len() || (b[i] != b'"' && b[i] != b'\'') {
        return None;
    }
    let end = skip_literal_or_comment(b, i)?;
    let inner = &code[i + 1..end.saturating_sub(1)];
    Some((inner.to_string(), end))
}

fn find_matching_brace(b: &[u8], open_pos: usize) -> Option<usize> {
    let mut j = open_pos + 1;
    let mut depth = 1usize;
    while j < b.len() {
        if let Some(next) = skip_literal_or_comment(b, j) {
            j = next;
            continue;
        }
        if b[j] == b'{' {
            depth += 1;
        } else if b[j] == b'}' {
            depth -= 1;
            if depth == 0 {
                return Some(j);
            }
        }
        j += 1;
    }
    None
}

/// Checks if `/` at `i` starts a JS regex literal based on preceding non-whitespace text.
fn can_start_regex(code: &str, i: usize, prev_non_ws: u8) -> bool {
    if matches!(
        prev_non_ws,
        b';' | b',' | b'(' | b'[' | b'{' | b'}' | b':' | b'=' | b'!' | b'&' | b'|' | b'?'
            | b'+' | b'-' | b'*' | b'/' | b'%' | b'^' | b'~' | b'<' | b'>'
    ) {
        return true;
    }
    if is_ident_char(prev_non_ws) {
        // Check if preceded by a keyword that expects an expression (e.g. `return /foo/`)
        let b = code.as_bytes();
        let mut end = i;
        while end > 0 && b[end - 1].is_ascii_whitespace() {
            end -= 1;
        }
        let mut start = end;
        while start > 0 && is_ident_char(b[start - 1]) {
            start -= 1;
        }
        let word = &code[start..end];
        return matches!(
            word,
            "return" | "throw" | "case" | "typeof" | "void" | "delete" | "in" | "of"
                | "new" | "else" | "do" | "yield" | "await" | "instanceof"
        );
    }
    false
}

/// Skips a JS regex literal starting at `b[i] == b'/'`, returning the index right after flags.
fn skip_regex_literal(b: &[u8], i: usize) -> Option<usize> {
    let len = b.len();
    if i >= len || b[i] != b'/' || (i + 1 < len && (b[i + 1] == b'/' || b[i + 1] == b'*')) {
        return None;
    }
    let mut j = i + 1;
    let mut in_class = false;
    while j < len {
        let c = b[j];
        if c == b'\n' || c == b'\r' {
            return None; // regex literals cannot span raw newlines
        }
        if c == b'\\' {
            j += 2;
            continue;
        }
        if c == b'[' {
            in_class = true;
        } else if c == b']' && in_class {
            in_class = false;
        } else if c == b'/' && !in_class {
            j += 1;
            while j < len && b[j].is_ascii_alphabetic() {
                j += 1;
            }
            return Some(j);
        }
        j += 1;
    }
    None
}

/// Transforms ES module syntax into plain JS backed by `globalThis.__hc_mods` & `__hc_exp`.
fn transform_module(code: &str, module_url: &str) -> (Vec<String>, String) {
    let b = code.as_bytes();
    let len = b.len();
    let mut out = String::with_capacity(len + 512);
    let mut deps: Vec<String> = Vec::new();
    let mut deferred_exports: Vec<String> = Vec::new();

    let mut i = 0usize;
    let mut brace_depth = 0usize;
    let mut paren_depth = 0usize;
    let mut bracket_depth = 0usize;
    let mut prev_non_ws: u8 = b';';

    while i < len {
        // 1. Copy strings, template literals, and comments verbatim
        if let Some(next) = skip_literal_or_comment(b, i) {
            out.push_str(&code[i..next]);
            if b[i] != b'/' {
                prev_non_ws = b'"';
            }
            i = next;
            continue;
        }

        // 1b. Copy JS regex literals verbatim so `'`, `"`, `{`, `(`, `[` inside regexes don't corrupt depth!
        if b[i] == b'/' && can_start_regex(code, i, prev_non_ws) {
            if let Some(next) = skip_regex_literal(b, i) {
                out.push_str(&code[i..next]);
                prev_non_ws = b')';
                i = next;
                continue;
            }
        }

        // 2. Replace `import.meta.url` anywhere in the module
        if b[i] == b'i'
            && code[i..].starts_with("import.meta.url")
            && (i == 0 || !is_ident_char(b[i - 1]))
            && (i + 15 >= len || !is_ident_char(b[i + 15]))
        {
            out.push_str(&js_string_literal(module_url));
            prev_non_ws = b'"';
            i += 15;
            continue;
        }
        if b[i] == b'i'
            && code[i..].starts_with("import.meta")
            && (i == 0 || !is_ident_char(b[i - 1]))
            && (i + 11 >= len || !is_ident_char(b[i + 11]))
        {
            out.push_str(&format!("({{url:{}}})", js_string_literal(module_url)));
            prev_non_ws = b')';
            i += 11;
            continue;
        }

        // 3. Top-level `import` statement (not property access like `.import`)
        let at_stmt_boundary = brace_depth == 0
            && paren_depth == 0
            && bracket_depth == 0
            && prev_non_ws != b'.'
            && (i == 0 || !is_ident_char(b[i - 1]));

        if at_stmt_boundary
            && b[i] == b'i'
            && code[i..].starts_with("import")
            && i + 6 < len
            && !is_ident_char(b[i + 6])
        {
            let after_kw = skip_ws_comments(b, i + 6);
            // Dynamic import(`...`) -> skip here (handled as expression)
            if after_kw < len && b[after_kw] != b'(' && b[after_kw] != b'.' {
                if let Some((stmt_js, dep_url, end_pos)) = parse_import_stmt(code, after_kw, module_url) {
                    if !deps.contains(&dep_url) {
                        deps.push(dep_url);
                    }
                    out.push_str(&stmt_js);
                    prev_non_ws = b';';
                    i = end_pos;
                    continue;
                }
            }
        }

        // 4. Top-level `export` statement
        if at_stmt_boundary
            && b[i] == b'e'
            && code[i..].starts_with("export")
            && i + 6 < len
            && !is_ident_char(b[i + 6])
        {
            let after_kw = skip_ws_comments(b, i + 6);
            if let Some((stmt_js, dep_opt, end_pos, defer_exp)) =
                parse_export_stmt(code, after_kw, module_url)
            {
                if let Some(dep_url) = dep_opt {
                    if !deps.contains(&dep_url) {
                        deps.push(dep_url);
                    }
                }
                out.push_str(&stmt_js);
                if let Some(de) = defer_exp {
                    deferred_exports.push(de);
                }
                prev_non_ws = b';';
                i = end_pos;
                continue;
            }
        }

        let ch = code[i..].chars().next().unwrap();
        match ch {
            '{' => brace_depth += 1,
            '}' => brace_depth = brace_depth.saturating_sub(1),
            '(' => paren_depth += 1,
            ')' => paren_depth = paren_depth.saturating_sub(1),
            '[' => bracket_depth += 1,
            ']' => bracket_depth = bracket_depth.saturating_sub(1),
            _ => {}
        }
        if !ch.is_whitespace() {
            prev_non_ws = b[i];
        }
        out.push(ch);
        i += ch.len_utf8();
    }

    for de in deferred_exports {
        out.push('\n');
        out.push_str(&de);
    }

    (deps, out)
}

fn consume_opt_semi(b: &[u8], i: usize) -> usize {
    let j = skip_ws_comments(b, i);
    if j < b.len() && b[j] == b';' {
        j + 1
    } else {
        i
    }
}

fn parse_import_stmt(code: &str, start: usize, module_url: &str) -> Option<(String, String, usize)> {
    let b = code.as_bytes();
    let len = b.len();
    let i = skip_ws_comments(b, start);
    if i >= len {
        return None;
    }

    // Side-effect import: `import "spec";`
    if b[i] == b'"' || b[i] == b'\'' {
        let (spec, end) = parse_quoted_str(code, i)?;
        let resolved = resolve_module_url(module_url, &spec);
        return Some((String::new(), resolved, consume_opt_semi(b, end)));
    }

    // Find `from "spec"`
    let mut cur = i;
    let mut default_ident: Option<String> = None;
    let mut ns_ident: Option<String> = None;
    let mut named_bindings: Vec<(String, String)> = Vec::new();

    if b[cur] == b'*' {
        cur = skip_ws_comments(b, cur + 1);
        if !code[cur..].starts_with("as") {
            return None;
        }
        cur = skip_ws_comments(b, cur + 2);
        let id_start = cur;
        while cur < len && is_ident_char(b[cur]) {
            cur += 1;
        }
        ns_ident = Some(code[id_start..cur].to_string());
    } else if b[cur] == b'{' {
        let close = find_matching_brace(b, cur)?;
        parse_specifier_list(&code[cur + 1..close], &mut named_bindings);
        cur = close + 1;
    } else if is_ident_char(b[cur]) {
        let id_start = cur;
        while cur < len && is_ident_char(b[cur]) {
            cur += 1;
        }
        default_ident = Some(code[id_start..cur].to_string());
        cur = skip_ws_comments(b, cur);
        if cur < len && b[cur] == b',' {
            cur = skip_ws_comments(b, cur + 1);
            if cur < len && b[cur] == b'*' {
                cur = skip_ws_comments(b, cur + 1);
                if !code[cur..].starts_with("as") {
                    return None;
                }
                cur = skip_ws_comments(b, cur + 2);
                let ns_start = cur;
                while cur < len && is_ident_char(b[cur]) {
                    cur += 1;
                }
                ns_ident = Some(code[ns_start..cur].to_string());
            } else if cur < len && b[cur] == b'{' {
                let close = find_matching_brace(b, cur)?;
                parse_specifier_list(&code[cur + 1..close], &mut named_bindings);
                cur = close + 1;
            }
        }
    } else {
        return None;
    }

    cur = skip_ws_comments(b, cur);
    if !code[cur..].starts_with("from") {
        return None;
    }
    cur += 4;
    let (spec, end) = parse_quoted_str(code, cur)?;
    let resolved = resolve_module_url(module_url, &spec);
    let mod_expr = format!("(globalThis.__hc_mods[{}]||{{}})", js_string_literal(&resolved));

    let mut js = String::new();
    if let Some(def) = default_ident {
        js.push_str(&format!("var {def}={mod_expr}.default;"));
    }
    if let Some(ns) = ns_ident {
        js.push_str(&format!("var {ns}={mod_expr};"));
    }
    if !named_bindings.is_empty() {
        js.push_str("var {");
        for (idx, (orig, local)) in named_bindings.iter().enumerate() {
            if idx > 0 {
                js.push(',');
            }
            if orig == local {
                js.push_str(orig);
            } else {
                js.push_str(&format!("{orig}:{local}"));
            }
        }
        js.push_str(&format!("}}={mod_expr};"));
    }

    Some((js, resolved, consume_opt_semi(b, end)))
}

fn parse_specifier_list(inner: &str, out: &mut Vec<(String, String)>) {
    for part in inner.split(',') {
        let p = part.trim();
        if p.is_empty() {
            continue;
        }
        let tokens: Vec<&str> = p.split_whitespace().collect();
        if tokens.len() == 3 && tokens[1] == "as" {
            out.push((
                tokens[0].trim_matches(|c| c == '"' || c == '\'').to_string(),
                tokens[2].trim_matches(|c| c == '"' || c == '\'').to_string(),
            ));
        } else if tokens.len() == 1 {
            let name = tokens[0].to_string();
            out.push((name.clone(), name));
        }
    }
}

fn parse_export_stmt(
    code: &str,
    start: usize,
    module_url: &str,
) -> Option<(String, Option<String>, usize, Option<String>)> {
    let b = code.as_bytes();
    let len = b.len();
    let i = skip_ws_comments(b, start);
    if i >= len {
        return None;
    }

    // `export * from "spec";` or `export * as ns from "spec";`
    if b[i] == b'*' {
        let mut cur = skip_ws_comments(b, i + 1);
        let mut ns_as: Option<String> = None;
        if code[cur..].starts_with("as") && cur + 2 < len && !is_ident_char(b[cur + 2]) {
            cur = skip_ws_comments(b, cur + 2);
            let ns_start = cur;
            while cur < len && is_ident_char(b[cur]) {
                cur += 1;
            }
            ns_as = Some(code[ns_start..cur].to_string());
            cur = skip_ws_comments(b, cur);
        }
        if !code[cur..].starts_with("from") {
            return None;
        }
        let (spec, end) = parse_quoted_str(code, cur + 4)?;
        let resolved = resolve_module_url(module_url, &spec);
        let mod_expr = format!("(globalThis.__hc_mods[{}]||{{}})", js_string_literal(&resolved));
        let js = if let Some(ns) = ns_as {
            format!("__hc_exp.{ns}={mod_expr};")
        } else {
            format!("Object.assign(__hc_exp,{mod_expr});")
        };
        return Some((js, Some(resolved), consume_opt_semi(b, end), None));
    }

    // `export { a as b, c };` or `export { a as b } from "spec";`
    if b[i] == b'{' {
        let close = find_matching_brace(b, i)?;
        let mut specs = Vec::new();
        parse_specifier_list(&code[i + 1..close], &mut specs);
        let after = skip_ws_comments(b, close + 1);
        if code[after..].starts_with("from") && after + 4 < len && !is_ident_char(b[after + 4]) {
            let (spec, end) = parse_quoted_str(code, after + 4)?;
            let resolved = resolve_module_url(module_url, &spec);
            let mod_expr = format!("(globalThis.__hc_mods[{}]||{{}})", js_string_literal(&resolved));
            let mut js = String::new();
            for (orig, exported) in specs {
                js.push_str(&format!("__hc_exp[{exp}]={mod_expr}[{orig_s}];", exp = js_string_literal(&exported), orig_s = js_string_literal(&orig)));
            }
            return Some((js, Some(resolved), consume_opt_semi(b, end), None));
        } else {
            let mut js = String::from("Object.assign(__hc_exp,{");
            for (idx, (local, exported)) in specs.iter().enumerate() {
                if idx > 0 {
                    js.push(',');
                }
                js.push_str(&format!("{}:{}", js_string_literal(exported), local));
            }
            js.push_str("});");
            return Some((js, None, consume_opt_semi(b, close + 1), None));
        }
    }

    // `export default ...`
    if code[i..].starts_with("default") && i + 7 < len && !is_ident_char(b[i + 7]) {
        let after = skip_ws_comments(b, i + 7);
        return Some(("__hc_exp.default=".to_string(), None, after, None));
    }

    // `export async function foo` / `export function foo` / `export class Foo` / `export const/let/var x`
    let mut cur = i;
    if code[cur..].starts_with("async") && cur + 5 < len && !is_ident_char(b[cur + 5]) {
        let next = skip_ws_comments(b, cur + 5);
        if code[next..].starts_with("function") {
            let name_start = skip_ws_comments(b, next + 8);
            let mut name_end = name_start;
            while name_end < len && is_ident_char(b[name_end]) {
                name_end += 1;
            }
            if name_end > name_start {
                let name = &code[name_start..name_end];
                return Some((
                    String::new(),
                    None,
                    cur,
                    Some(format!("__hc_exp.{name}={name};")),
                ));
            }
        }
    }
    for kw in ["function", "class", "const", "let", "var"] {
        if code[cur..].starts_with(kw) && cur + kw.len() < len && !is_ident_char(b[cur + kw.len()]) {
            let mut name_start = skip_ws_comments(b, cur + kw.len());
            if kw == "function" && name_start < len && b[name_start] == b'*' {
                name_start = skip_ws_comments(b, name_start + 1);
            }
            let mut name_end = name_start;
            while name_end < len && is_ident_char(b[name_end]) {
                name_end += 1;
            }
            if name_end > name_start {
                let name = &code[name_start..name_end];
                return Some((
                    String::new(),
                    None,
                    cur,
                    Some(format!("__hc_exp.{name}={name};")),
                ));
            }
            cur = name_start;
            break;
        }
    }
    let _ = cur;
    None
}
