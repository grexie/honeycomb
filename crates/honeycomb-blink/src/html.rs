//! Resilient HTML5 Tokenizer & Tree Builder for `honeycomb-blink`.

use crate::dom::{is_void_tag, Document, NodeId};

pub fn parse_html(html: &str, url: &str) -> Document {
    let mut doc = Document::new();
    doc.url = url.to_string();
    let root = doc.root();
    parse_into(&mut doc, root, html);

    // Ensure <html> and <body> exist when parsing bare fragments as full documents
    if doc.find_first_tag("html").is_none() {
        let html_id = doc.create_element("html");
        let body_id = doc.create_element("body");
        let existing = std::mem::take(&mut doc.nodes[root].children);
        for c in existing {
            doc.nodes[c].parent = None;
            doc.append_child(body_id, c);
        }
        doc.append_child(html_id, body_id);
        doc.append_child(root, html_id);
    } else if doc.find_first_tag("body").is_none() {
        let html_id = doc.find_first_tag("html").unwrap();
        let body_id = doc.create_element("body");
        doc.append_child(html_id, body_id);
    }
    doc
}

pub fn parse_fragment_into(doc: &mut Document, parent: NodeId, html: &str) {
    doc.clear_children(parent);
    parse_into(doc, parent, html);
}

fn parse_into(doc: &mut Document, root: NodeId, input: &str) {
    let bytes = input.as_bytes();
    let mut pos = 0usize;
    let mut stack: Vec<(NodeId, String)> = vec![(root, String::new())];

    while pos < bytes.len() {
        if bytes[pos] == b'<' {
            // Comment
            if bytes[pos..].starts_with(b"<!--") {
                pos += 4;
                let start = pos;
                while pos + 2 < bytes.len() && &bytes[pos..pos + 3] != b"-->" {
                    pos += 1;
                }
                let text = String::from_utf8_lossy(&bytes[start..pos]).into_owned();
                let cid = doc.create_comment(text);
                doc.append_child(stack.last().unwrap().0, cid);
                if pos + 3 <= bytes.len() {
                    pos += 3;
                }
                continue;
            }
            // DOCTYPE or processing instruction
            if bytes[pos..].starts_with(b"<!") || bytes[pos..].starts_with(b"<?") {
                while pos < bytes.len() && bytes[pos] != b'>' {
                    pos += 1;
                }
                if pos < bytes.len() {
                    pos += 1;
                }
                continue;
            }
            // Closing tag
            if pos + 1 < bytes.len() && bytes[pos + 1] == b'/' {
                pos += 2;
                let start = pos;
                while pos < bytes.len() && !bytes[pos].is_ascii_whitespace() && bytes[pos] != b'>' {
                    pos += 1;
                }
                let close_tag = String::from_utf8_lossy(&bytes[start..pos]).to_ascii_lowercase();
                while pos < bytes.len() && bytes[pos] != b'>' {
                    pos += 1;
                }
                if pos < bytes.len() {
                    pos += 1;
                }
                if let Some(idx) = stack.iter().rposition(|(_, t)| t == &close_tag) {
                    if idx > 0 {
                        stack.truncate(idx);
                    }
                }
                continue;
            }
            // Opening tag
            if pos + 1 < bytes.len() && bytes[pos + 1].is_ascii_alphabetic() {
                pos += 1;
                let tstart = pos;
                while pos < bytes.len()
                    && !bytes[pos].is_ascii_whitespace()
                    && bytes[pos] != b'>'
                    && bytes[pos] != b'/'
                {
                    pos += 1;
                }
                let tag = String::from_utf8_lossy(&bytes[tstart..pos]).to_ascii_lowercase();
                let mut attrs = Vec::new();
                let mut self_closing = false;

                while pos < bytes.len() {
                    while pos < bytes.len() && bytes[pos].is_ascii_whitespace() {
                        pos += 1;
                    }
                    if pos >= bytes.len() {
                        break;
                    }
                    if bytes[pos] == b'/' {
                        self_closing = true;
                        pos += 1;
                        continue;
                    }
                    if bytes[pos] == b'>' {
                        pos += 1;
                        break;
                    }
                    let astart = pos;
                    while pos < bytes.len()
                        && !bytes[pos].is_ascii_whitespace()
                        && bytes[pos] != b'='
                        && bytes[pos] != b'>'
                        && bytes[pos] != b'/'
                    {
                        pos += 1;
                    }
                    let attr_name =
                        String::from_utf8_lossy(&bytes[astart..pos]).to_ascii_lowercase();
                    while pos < bytes.len() && bytes[pos].is_ascii_whitespace() {
                        pos += 1;
                    }
                    let attr_val = if pos < bytes.len() && bytes[pos] == b'=' {
                        pos += 1;
                        while pos < bytes.len() && bytes[pos].is_ascii_whitespace() {
                            pos += 1;
                        }
                        if pos < bytes.len() && (bytes[pos] == b'"' || bytes[pos] == b'\'') {
                            let q = bytes[pos];
                            pos += 1;
                            let vstart = pos;
                            while pos < bytes.len() && bytes[pos] != q {
                                pos += 1;
                            }
                            let v = decode_entities(&String::from_utf8_lossy(&bytes[vstart..pos]));
                            if pos < bytes.len() {
                                pos += 1;
                            }
                            v
                        } else {
                            let vstart = pos;
                            while pos < bytes.len()
                                && !bytes[pos].is_ascii_whitespace()
                                && bytes[pos] != b'>'
                            {
                                pos += 1;
                            }
                            decode_entities(&String::from_utf8_lossy(&bytes[vstart..pos]))
                        }
                    } else {
                        String::new()
                    };
                    if !attr_name.is_empty() {
                        attrs.push((attr_name, attr_val));
                    }
                }

                // HTML5 §13.2.6.4 implicit element closing for <p>, <li>, <td>, <th>, <tr>, <dt>, <dd>, <option>
                if tag == "p" && stack.last().map(|(_, t)| t.as_str()) == Some("p") {
                    stack.pop();
                } else if tag == "li" && stack.last().map(|(_, t)| t.as_str()) == Some("li") {
                    stack.pop();
                } else if matches!(tag.as_str(), "td" | "th")
                    && matches!(stack.last().map(|(_, t)| t.as_str()), Some("td" | "th"))
                {
                    stack.pop();
                } else if tag == "tr" {
                    while matches!(stack.last().map(|(_, t)| t.as_str()), Some("td" | "th" | "tr")) {
                        stack.pop();
                    }
                } else if matches!(tag.as_str(), "dt" | "dd")
                    && matches!(stack.last().map(|(_, t)| t.as_str()), Some("dt" | "dd"))
                {
                    stack.pop();
                } else if tag == "option" && stack.last().map(|(_, t)| t.as_str()) == Some("option") {
                    stack.pop();
                }

                let el = doc.create_element(&tag);
                for (k, v) in attrs {
                    doc.nodes[el].set_attr(&k, v);
                }
                doc.append_child(stack.last().unwrap().0, el);

                // Raw text elements: <script>, <style>
                if tag == "script" || tag == "style" {
                    let close_seq = format!("</{tag}");
                    let raw_start = pos;
                    let lower_rest = String::from_utf8_lossy(&bytes[pos..]).to_ascii_lowercase();
                    if let Some(rel) = lower_rest.find(&close_seq) {
                        let raw_end = pos + rel;
                        let content =
                            String::from_utf8_lossy(&bytes[raw_start..raw_end]).into_owned();
                        if !content.is_empty() {
                            let tid = doc.create_text(content);
                            doc.append_child(el, tid);
                        }
                        pos = raw_end + close_seq.len();
                        while pos < bytes.len() && bytes[pos] != b'>' {
                            pos += 1;
                        }
                        if pos < bytes.len() {
                            pos += 1;
                        }
                    } else {
                        let content = String::from_utf8_lossy(&bytes[raw_start..]).into_owned();
                        if !content.is_empty() {
                            let tid = doc.create_text(content);
                            doc.append_child(el, tid);
                        }
                        pos = bytes.len();
                    }
                    continue;
                }

                if !self_closing && !is_void_tag(&tag) {
                    stack.push((el, tag));
                }
                continue;
            }
        }

        // Text node
        let tstart = pos;
        pos += 1;
        while pos < bytes.len() && bytes[pos] != b'<' {
            pos += 1;
        }
        let raw = String::from_utf8_lossy(&bytes[tstart..pos]);
        let decoded = decode_entities(&raw);
        if !decoded.is_empty() {
            let tid = doc.create_text(decoded);
            doc.append_child(stack.last().unwrap().0, tid);
        }
    }
}

pub fn decode_entities(s: &str) -> String {
    if !s.contains('&') {
        return s.to_string();
    }
    let mut out = String::with_capacity(s.len());
    let mut i = 0;
    let bytes = s.as_bytes();
    while i < bytes.len() {
        if bytes[i] == b'&' {
            if let Some(semi) = s[i..].find(';') {
                if semi <= 12 {
                    let ent = &s[i + 1..i + semi];
                    let rep = match ent {
                        "amp" => Some("&".to_string()),
                        "lt" => Some("<".to_string()),
                        "gt" => Some(">".to_string()),
                        "quot" => Some("\"".to_string()),
                        "apos" | "#39" => Some("'".to_string()),
                        "nbsp" => Some(" ".to_string()),
                        "mdash" => Some("—".to_string()),
                        "ndash" => Some("–".to_string()),
                        "bull" => Some("•".to_string()),
                        "copy" => Some("(c)".to_string()),
                        "larr" => Some("←".to_string()),
                        "rarr" => Some("→".to_string()),
                        _ if ent.starts_with("#x") || ent.starts_with("#X") => {
                            u32::from_str_radix(&ent[2..], 16)
                                .ok()
                                .and_then(char::from_u32)
                                .map(|c| c.to_string())
                        }
                        _ if ent.starts_with('#') => ent[1..]
                            .parse::<u32>()
                            .ok()
                            .and_then(char::from_u32)
                            .map(|c| c.to_string()),
                        _ => None,
                    };
                    if let Some(r) = rep {
                        out.push_str(&r);
                        i += semi + 1;
                        continue;
                    }
                }
            }
        }
        let ch = s[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}
