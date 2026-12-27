//! Live Blink DOM <-> `solid-v8` Bindings (`window`, `document`, `Element`, `style`, Events).

use crate::dom::{Document, NodeId};
use crate::html::parse_fragment_into;
use crate::webgl_bindings::{create_2d_context_object, create_webgl_context_object, CanvasRegistry};
use honeycomb_skia::{decode_image, SkImage};
use solid_v8::{Isolate, JsValue, ObjId, ObjectKind, V8Error};
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

const TAG_DOCUMENT: u32 = 1;
const TAG_ELEMENT: u32 = 2;
const TAG_STYLE: u32 = 3;

/// Callback wired from Chromium's `NetworkTransport` into Blink for live `fetch()` & `<img>` loads.
/// Receives an absolute or relative URL and returns `(http_status, content_type, body_bytes)`.
pub type ResourceFetcher = Rc<dyn Fn(&str) -> Result<(u16, String, Vec<u8>), String>>;

#[derive(Default)]
pub struct EventRegistry {
    /// `(node_id, event_type)` -> list of JS listener function `ObjId`s
    pub listeners: HashMap<(NodeId, String), Vec<ObjId>>,
    /// Stable JS wrapper identity cache: `NodeId` -> `ObjId` (preserves `===` & expando properties like React's `__reactFiber$`)
    pub node_wrappers: HashMap<NodeId, ObjId>,
    pub pending_nav: Option<String>,
    pub local_storage: HashMap<String, String>,
    pub fetcher: Option<ResourceFetcher>,
    /// `blob:honeycomb/...` URL -> `(raw_bytes, mime_type)`
    pub blobs: HashMap<String, (Vec<u8>, String)>,
    pub next_blob_id: u64,
    /// Decoded `SkImage` backing `<img>` elements loaded dynamically via JS (`img.src = ...`), readable by WebGL `texImage2D`.
    pub loaded_images: HashMap<NodeId, SkImage>,
    /// Queued `requestAnimationFrame` callbacks `(id, callback)`.
    pub raf_callbacks: Vec<(u32, JsValue)>,
    pub next_raf_id: u32,
    /// Registered `ResizeObserver` callbacks fired when the viewport resizes.
    pub resize_observers: Vec<JsValue>,
    /// Optional cooperative UI-pump hook forwarded into `solid_v8::Isolate`.
    pub interrupt_hook: Option<Rc<dyn Fn() -> bool>>,
}

fn resolve_relative_url(base: &str, rel: &str) -> String {
    let r = rel.trim();
    if r.starts_with("http://")
        || r.starts_with("https://")
        || r.starts_with("blob:")
        || r.starts_with("data:")
    {
        return r.to_string();
    }
    if r.starts_with("//") {
        let scheme = base.split("://").next().unwrap_or("https");
        return format!("{scheme}:{r}");
    }
    if let Some((scheme, rest)) = base.split_once("://") {
        let host = rest.split('/').next().unwrap_or("");
        if r.starts_with('/') {
            return format!("{scheme}://{host}{r}");
        }
        let path = match rest.find('/') {
            Some(i) => &rest[i..],
            None => "/",
        };
        let dir = match path.rfind('/') {
            Some(i) => &path[..=i],
            None => "/",
        };
        return format!("{scheme}://{host}{dir}{r}");
    }
    r.to_string()
}

fn decode_base64(input: &str) -> Vec<u8> {
    let mut out = Vec::with_capacity(input.len() * 3 / 4);
    let mut buf = 0u32;
    let mut bits = 0u32;
    for b in input.bytes() {
        let val = match b {
            b'A'..=b'Z' => b - b'A',
            b'a'..=b'z' => b - b'a' + 26,
            b'0'..=b'9' => b - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            b'=' | b'\n' | b'\r' | b' ' | b'\t' => continue,
            _ => continue,
        };
        buf = (buf << 6) | (val as u32);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push(((buf >> bits) & 0xff) as u8);
        }
    }
    out
}

fn fetch_resource_bytes(
    base_url: &str,
    raw_url: &str,
    events: &Rc<RefCell<EventRegistry>>,
) -> Result<(u16, String, Vec<u8>), String> {
    if raw_url.starts_with("blob:") {
        if let Some((bytes, mime)) = events.borrow().blobs.get(raw_url).cloned() {
            return Ok((200, mime, bytes));
        }
        return Err(format!("blob URL not found: {raw_url}"));
    }
    if let Some(rest) = raw_url.strip_prefix("data:") {
        if let Some((meta, payload)) = rest.split_once(',') {
            let mime = meta.split(';').next().unwrap_or("application/octet-stream").to_string();
            let bytes = if meta.ends_with(";base64") {
                decode_base64(payload)
            } else {
                payload.as_bytes().to_vec()
            };
            return Ok((200, mime, bytes));
        }
    }
    let resolved = resolve_relative_url(base_url, raw_url);
    let fetcher = events.borrow().fetcher.clone();
    if let Some(f) = fetcher {
        f(&resolved)
    } else {
        Err(format!("no network fetcher configured for {resolved}"))
    }
}

fn make_fulfilled_promise(iso: &mut Isolate, value: JsValue) -> Result<JsValue, V8Error> {
    let pid = iso.heap.alloc(
        ObjectKind::Promise(solid_v8::heap::PromiseState::Fulfilled(value)),
        None,
    )?;
    Ok(JsValue::Object(pid))
}

fn make_rejected_promise(iso: &mut Isolate, err: JsValue) -> Result<JsValue, V8Error> {
    let pid = iso.heap.alloc(
        ObjectKind::Promise(solid_v8::heap::PromiseState::Rejected(err)),
        None,
    )?;
    Ok(JsValue::Object(pid))
}

fn array_buffer_proto(iso: &Isolate) -> Option<ObjId> {
    if let JsValue::Object(ctor) = iso.get_global("ArrayBuffer") {
        if let Some(JsValue::Object(proto)) = iso.heap.get_own_property(ctor, "prototype") {
            return Some(proto);
        }
    }
    None
}

fn build_response_object(
    iso: &mut Isolate,
    status: u16,
    url: String,
    content_type: String,
    body: Vec<u8>,
) -> Result<JsValue, V8Error> {
    let resp = iso.alloc_object()?;
    iso.heap.set_property(resp, "status", JsValue::Smi(status as i32));
    iso.heap.set_property(resp, "ok", JsValue::Bool((200..300).contains(&status)));
    iso.heap.set_property(resp, "statusText", JsValue::Str(if status == 200 { "OK".into() } else { String::new() }));
    iso.heap.set_property(resp, "url", JsValue::Str(url));
    iso.heap.set_property(resp, "type", JsValue::Str("basic".into()));

    let headers = iso.alloc_object()?;
    let ct_l = content_type.clone();
    let body_len_str = body.len().to_string();
    iso.define_native_method(headers, "get", move |iso, _, args| {
        let name = args.first().map(|v| iso.to_string(v).to_ascii_lowercase()).unwrap_or_default();
        match name.as_str() {
            "content-type" => Ok(JsValue::Str(ct_l.clone())),
            "content-length" => Ok(JsValue::Str(body_len_str.clone())),
            _ => Ok(JsValue::Null),
        }
    })?;
    iso.define_native_method(headers, "has", move |iso, _, args| {
        let name = args.first().map(|v| iso.to_string(v).to_ascii_lowercase()).unwrap_or_default();
        Ok(JsValue::Bool(matches!(name.as_str(), "content-type" | "content-length")))
    })?;
    iso.heap.set_property(resp, "headers", JsValue::Object(headers));

    let body_rc = Rc::new(body);
    let b1 = body_rc.clone();
    iso.define_native_method(resp, "arrayBuffer", move |iso, _, _| {
        let proto = array_buffer_proto(iso);
        let ab = iso.heap.alloc(ObjectKind::ArrayBuffer(Rc::new(RefCell::new((*b1).clone()))), proto)?;
        make_fulfilled_promise(iso, JsValue::Object(ab))
    })?;
    let b2 = body_rc.clone();
    iso.define_native_method(resp, "text", move |iso, _, _| {
        let s = String::from_utf8_lossy(&b2).into_owned();
        make_fulfilled_promise(iso, JsValue::Str(s))
    })?;
    let b3 = body_rc.clone();
    iso.define_native_method(resp, "json", move |iso, _, _| {
        let s = String::from_utf8_lossy(&b3);
        match solid_v8::json_parse(&mut iso.heap, &s) {
            Ok(v) => make_fulfilled_promise(iso, v),
            Err(e) => make_rejected_promise(iso, JsValue::Str(e.to_string())),
        }
    })?;
    let b4 = body_rc.clone();
    let ct4 = content_type.clone();
    iso.define_native_method(resp, "blob", move |iso, _, _| {
        let blob = build_blob_object(iso, (*b4).clone(), ct4.clone())?;
        make_fulfilled_promise(iso, blob)
    })?;
    Ok(JsValue::Object(resp))
}

fn build_blob_object(iso: &mut Isolate, bytes: Vec<u8>, mime: String) -> Result<JsValue, V8Error> {
    let obj = iso.alloc_object()?;
    let len = bytes.len();
    let proto = array_buffer_proto(iso);
    let ab = iso.heap.alloc(ObjectKind::ArrayBuffer(Rc::new(RefCell::new(bytes.clone()))), proto)?;
    iso.heap.set_property(obj, "__blobBuf", JsValue::Object(ab));
    iso.heap.set_property(obj, "size", JsValue::Smi(len as i32));
    iso.heap.set_property(obj, "type", JsValue::Str(mime));
    let bytes_rc = Rc::new(bytes);
    let b1 = bytes_rc.clone();
    iso.define_native_method(obj, "arrayBuffer", move |iso, _, _| {
        let proto = array_buffer_proto(iso);
        let ab = iso.heap.alloc(ObjectKind::ArrayBuffer(Rc::new(RefCell::new((*b1).clone()))), proto)?;
        make_fulfilled_promise(iso, JsValue::Object(ab))
    })?;
    let b2 = bytes_rc;
    iso.define_native_method(obj, "text", move |iso, _, _| {
        let s = String::from_utf8_lossy(&b2).into_owned();
        make_fulfilled_promise(iso, JsValue::Str(s))
    })?;
    Ok(JsValue::Object(obj))
}

pub fn install_dom_bindings(
    iso: &mut Isolate,
    doc: Rc<RefCell<Document>>,
    events: Rc<RefCell<EventRegistry>>,
    canvases: Rc<RefCell<CanvasRegistry>>,
    viewport: (u32, u32),
) -> Result<(), V8Error> {
    let global = iso.global_object();

    // Install dynamic property hooks for Document, Element, and Element.style
    let doc_g = doc.clone();
    let events_g = events.clone();
    let canvases_g = canvases.clone();
    let doc_s = doc.clone();
    let events_s = events.clone();
    let canvases_s = canvases.clone();
    iso.set_host_property_hooks(
        Box::new(move |iso, tag, handle, key| match tag {
            TAG_DOCUMENT => match key {
                "title" => Some(JsValue::Str(doc_g.borrow().title())),
                "URL" | "documentURI" => Some(JsValue::Str(doc_g.borrow().url.clone())),
                "readyState" => Some(JsValue::Str("complete".into())),
                "visibilityState" => Some(JsValue::Str("visible".into())),
                "hidden" => Some(JsValue::Bool(false)),
                "compatMode" => Some(JsValue::Str("CSS1Compat".into())),
                "nodeType" => Some(JsValue::Smi(9)),
                "nodeName" => Some(JsValue::Str("#document".into())),
                "defaultView" => Some(JsValue::Object(iso.global_object())),
                "body" => doc_g
                    .borrow()
                    .find_first_tag("body")
                    .and_then(|id| wrap_element(iso, id, doc_g.clone(), events_g.clone(), canvases_g.clone()).ok()),
                "head" => doc_g
                    .borrow()
                    .find_first_tag("head")
                    .and_then(|id| wrap_element(iso, id, doc_g.clone(), events_g.clone(), canvases_g.clone()).ok()),
                "documentElement" => doc_g
                    .borrow()
                    .find_first_tag("html")
                    .and_then(|id| wrap_element(iso, id, doc_g.clone(), events_g.clone(), canvases_g.clone()).ok()),
                "scripts" => {
                    let ids: Vec<NodeId> = doc_g
                        .borrow()
                        .nodes
                        .iter()
                        .filter(|n| n.tag() == Some("script"))
                        .map(|n| n.id)
                        .collect();
                    let mut vals = Vec::new();
                    for id in ids {
                        if let Ok(v) = wrap_element(iso, id, doc_g.clone(), events_g.clone(), canvases_g.clone()) {
                            vals.push(v);
                        }
                    }
                    iso.heap
                        .alloc(solid_v8::ObjectKind::Array(vals), None)
                        .ok()
                        .map(JsValue::Object)
                }
                "currentScript" => doc_g
                    .borrow()
                    .current_script
                    .and_then(|id| wrap_element(iso, id, doc_g.clone(), events_g.clone(), canvases_g.clone()).ok())
                    .or(Some(JsValue::Null)),
                _ => None,
            },
            TAG_ELEMENT => {
                let nid = handle as NodeId;
                match key {
                    "id" => Some(JsValue::Str(
                        doc_g.borrow().nodes.get(nid).and_then(|n| n.id_attr()).unwrap_or("").to_string(),
                    )),
                    "className" => Some(JsValue::Str(
                        doc_g.borrow().nodes.get(nid).and_then(|n| n.attr("class")).unwrap_or("").to_string(),
                    )),
                    "href" => Some(JsValue::Str(
                        doc_g.borrow().nodes.get(nid).and_then(|n| n.attr("href")).unwrap_or("").to_string(),
                    )),
                    "src" => Some(JsValue::Str(
                        doc_g.borrow().nodes.get(nid).and_then(|n| n.attr("src")).unwrap_or("").to_string(),
                    )),
                    "width" | "naturalWidth" => {
                        if let Some(img) = events_g.borrow().loaded_images.get(&nid) {
                            return Some(JsValue::Smi(img.width as i32));
                        }
                        let w = doc_g
                            .borrow()
                            .nodes
                            .get(nid)
                            .and_then(|n| n.attr("width"))
                            .and_then(|s| s.parse::<i32>().ok())
                            .unwrap_or(300);
                        Some(JsValue::Smi(w))
                    }
                    "height" | "naturalHeight" => {
                        if let Some(img) = events_g.borrow().loaded_images.get(&nid) {
                            return Some(JsValue::Smi(img.height as i32));
                        }
                        let h = doc_g
                            .borrow()
                            .nodes
                            .get(nid)
                            .and_then(|n| n.attr("height"))
                            .and_then(|s| s.parse::<i32>().ok())
                            .unwrap_or(150);
                        Some(JsValue::Smi(h))
                    }
                    "complete" => Some(JsValue::Bool(events_g.borrow().loaded_images.contains_key(&nid))),
                    "relList" => {
                        if let Ok(rl) = iso.alloc_object() {
                            let _ = iso.define_native_method(rl, "supports", |_, _, _| Ok(JsValue::Bool(false)));
                            return Some(JsValue::Object(rl));
                        }
                        None
                    }
                    "tagName" | "nodeName" => {
                        let d = doc_g.borrow();
                        let s = match d.nodes.get(nid).map(|n| &n.kind) {
                            Some(crate::dom::NodeKind::Element { tag, .. }) => tag.to_ascii_uppercase(),
                            Some(crate::dom::NodeKind::Text(_)) => "#text".into(),
                            Some(crate::dom::NodeKind::Comment(_)) => "#comment".into(),
                            Some(crate::dom::NodeKind::Document) => "#document".into(),
                            None => String::new(),
                        };
                        Some(JsValue::Str(s))
                    }
                    "nodeType" => {
                        let d = doc_g.borrow();
                        let t = match d.nodes.get(nid).map(|n| &n.kind) {
                            Some(crate::dom::NodeKind::Element { .. }) => 1,
                            Some(crate::dom::NodeKind::Text(_)) => 3,
                            Some(crate::dom::NodeKind::Comment(_)) => 8,
                            Some(crate::dom::NodeKind::Document) => 9,
                            None => 1,
                        };
                        Some(JsValue::Smi(t))
                    }
                    "nodeValue" | "data" => {
                        let d = doc_g.borrow();
                        let s = match d.nodes.get(nid).map(|n| &n.kind) {
                            Some(crate::dom::NodeKind::Text(t)) | Some(crate::dom::NodeKind::Comment(t)) => t.clone(),
                            _ => String::new(),
                        };
                        Some(JsValue::Str(s))
                    }
                    "firstChild" => {
                        let cid = doc_g.borrow().nodes.get(nid).and_then(|n| n.children.first().copied());
                        match cid {
                            Some(c) => wrap_element(iso, c, doc_g.clone(), events_g.clone(), canvases_g.clone()).ok(),
                            None => Some(JsValue::Null),
                        }
                    }
                    "lastChild" => {
                        let cid = doc_g.borrow().nodes.get(nid).and_then(|n| n.children.last().copied());
                        match cid {
                            Some(c) => wrap_element(iso, c, doc_g.clone(), events_g.clone(), canvases_g.clone()).ok(),
                            None => Some(JsValue::Null),
                        }
                    }
                    "nextSibling" => {
                        let sib = {
                            let d = doc_g.borrow();
                            d.nodes.get(nid).and_then(|n| n.parent).and_then(|p| {
                                let kids = &d.nodes[p].children;
                                kids.iter().position(|&c| c == nid).and_then(|i| kids.get(i + 1).copied())
                            })
                        };
                        match sib {
                            Some(c) => wrap_element(iso, c, doc_g.clone(), events_g.clone(), canvases_g.clone()).ok(),
                            None => Some(JsValue::Null),
                        }
                    }
                    "previousSibling" => {
                        let sib = {
                            let d = doc_g.borrow();
                            d.nodes.get(nid).and_then(|n| n.parent).and_then(|p| {
                                let kids = &d.nodes[p].children;
                                kids.iter().position(|&c| c == nid).and_then(|i| if i > 0 { kids.get(i - 1).copied() } else { None })
                            })
                        };
                        match sib {
                            Some(c) => wrap_element(iso, c, doc_g.clone(), events_g.clone(), canvases_g.clone()).ok(),
                            None => Some(JsValue::Null),
                        }
                    }
                    "ownerDocument" => Some(iso.get_global("document")),
                    "clientWidth" | "offsetWidth" | "scrollWidth" => {
                        let w = iso.get_global("innerWidth");
                        Some(if w.is_nullish() { JsValue::Smi(viewport.0 as i32) } else { w })
                    }
                    "clientHeight" | "offsetHeight" | "scrollHeight" => {
                        let h = iso.get_global("innerHeight");
                        Some(if h.is_nullish() { JsValue::Smi(viewport.1 as i32) } else { h })
                    }
                    "scrollTop" | "scrollLeft" => Some(JsValue::Smi(0)),
                    "namespaceURI" => Some(JsValue::Str("http://www.w3.org/1999/xhtml".into())),
                    "textContent" | "innerText" => Some(JsValue::Str(doc_g.borrow().text_content(nid))),
                    "innerHTML" => Some(JsValue::Str(doc_g.borrow().inner_html(nid))),
                    "outerHTML" => Some(JsValue::Str(doc_g.borrow().outer_html(nid))),
                    "value" => Some(JsValue::Str(doc_g.borrow().input_value(nid))),
                    "style" => iso.alloc_host_object(TAG_STYLE, nid as u64).ok().map(JsValue::Object),
                    "parentNode" | "parentElement" => doc_g
                        .borrow()
                        .nodes
                        .get(nid)
                        .and_then(|n| n.parent)
                        .and_then(|p| wrap_element(iso, p, doc_g.clone(), events_g.clone(), canvases_g.clone()).ok())
                        .or(Some(JsValue::Null)),
                    "children" | "childNodes" => {
                        let kids: Vec<NodeId> = doc_g
                            .borrow()
                            .nodes
                            .get(nid)
                            .map(|n| n.children.clone())
                            .unwrap_or_default();
                        let mut vals = Vec::new();
                        for k in kids {
                            if let Ok(v) = wrap_element(iso, k, doc_g.clone(), events_g.clone(), canvases_g.clone()) {
                                vals.push(v);
                            }
                        }
                        iso.heap
                            .alloc(solid_v8::ObjectKind::Array(vals), None)
                            .ok()
                            .map(JsValue::Object)
                    }
                    "content" => wrap_element(iso, nid, doc_g.clone(), events_g.clone(), canvases_g.clone()).ok(),
                    _ => None,
                }
            }
            TAG_STYLE => {
                let nid = handle as NodeId;
                let css_prop = camel_to_kebab(key);
                let style_str = doc_g
                    .borrow()
                    .nodes
                    .get(nid)
                    .and_then(|n| n.attr("style"))
                    .unwrap_or("")
                    .to_string();
                let decls = crate::css::parse_declarations(&style_str);
                let val = decls
                    .into_iter()
                    .rev()
                    .find(|d| d.property == css_prop)
                    .map(|d| d.value)
                    .unwrap_or_default();
                Some(JsValue::Str(val))
            }
            _ => None,
        }),
        Box::new(move |iso, tag, handle, key, val| match tag {
            TAG_DOCUMENT => {
                if key == "title" {
                    doc_s.borrow_mut().title_override = Some(iso.to_string(&val));
                    return true;
                }
                false
            }
            TAG_ELEMENT => {
                let nid = handle as NodeId;
                let s = iso.to_string(&val);
                match key {
                    "textContent" | "innerText" | "nodeValue" | "data" => {
                        doc_s.borrow_mut().set_text_content(nid, s);
                        true
                    }
                    "src" => {
                        let is_img = {
                            let mut d = doc_s.borrow_mut();
                            let tag_img = d.nodes.get(nid).and_then(|n| n.tag()) == Some("img");
                            if let Some(n) = d.nodes.get_mut(nid) {
                                n.set_attr("src", s.clone());
                            }
                            d.dirty = true;
                            tag_img
                        };
                        if is_img && !s.is_empty() {
                            let base_url = doc_s.borrow().url.clone();
                            let debug = std::env::var("HONEYCOMB_DEBUG_JS").is_ok();
                            let ok = match fetch_resource_bytes(&base_url, &s, &events_s) {
                                Ok((status, _, bytes)) if status < 400 => match decode_image(&bytes) {
                                    Ok(img) => {
                                        if debug {
                                            eprintln!("[img ok] {s} ({}x{})", img.width, img.height);
                                        }
                                        let (iw, ih) = (img.width, img.height);
                                        events_s.borrow_mut().loaded_images.insert(nid, img);
                                        if let Some(n) = doc_s.borrow_mut().nodes.get_mut(nid) {
                                            n.set_attr("width", iw.to_string());
                                            n.set_attr("height", ih.to_string());
                                        }
                                        true
                                    }
                                    Err(e) => {
                                        if debug {
                                            eprintln!("[img decode err] {s}: {e}");
                                        }
                                        false
                                    }
                                },
                                Ok((status, _, _)) => {
                                    if debug {
                                        eprintln!("[img http {status}] {s}");
                                    }
                                    false
                                }
                                Err(e) => {
                                    if debug {
                                        eprintln!("[img fetch err] {s}: {e}");
                                    }
                                    false
                                }
                            };
                            let ev_name = if ok { "load" } else { "error" };
                            let d_cb = doc_s.clone();
                            let e_cb = events_s.clone();
                            let c_cb = canvases_s.clone();
                            if let Ok(fn_id) = iso.register_native("__img_ev", move |iso, _, _| {
                                dispatch_dom_event(iso, &d_cb, &e_cb, &c_cb, nid, ev_name)?;
                                Ok(JsValue::Undefined)
                            }) {
                                iso.schedule_timer(JsValue::Object(fn_id), 0);
                            }
                        }
                        true
                    }
                    "rel" => {
                        if let Some(n) = doc_s.borrow_mut().nodes.get_mut(nid) {
                            n.set_attr("rel", s);
                        }
                        true
                    }
                    "innerHTML" => {
                        parse_fragment_into(&mut doc_s.borrow_mut(), nid, &s);
                        true
                    }
                    "id" => {
                        if let Some(n) = doc_s.borrow_mut().nodes.get_mut(nid) {
                            n.set_attr("id", s);
                        }
                        doc_s.borrow_mut().dirty = true;
                        true
                    }
                    "className" => {
                        if let Some(n) = doc_s.borrow_mut().nodes.get_mut(nid) {
                            n.set_attr("class", s);
                        }
                        doc_s.borrow_mut().dirty = true;
                        true
                    }
                    "href" => {
                        if let Some(n) = doc_s.borrow_mut().nodes.get_mut(nid) {
                            n.set_attr("href", s);
                        }
                        doc_s.borrow_mut().dirty = true;
                        true
                    }
                    "width" | "height" => {
                        if let Some(n) = doc_s.borrow_mut().nodes.get_mut(nid) {
                            n.set_attr(key, s.clone());
                        }
                        let w = doc_s.borrow().nodes.get(nid).and_then(|n| n.attr("width")).and_then(|v| v.parse::<u32>().ok()).unwrap_or(300);
                        let h = doc_s.borrow().nodes.get(nid).and_then(|n| n.attr("height")).and_then(|v| v.parse::<u32>().ok()).unwrap_or(150);
                        let mut reg = canvases_s.borrow_mut();
                        if let Some(crate::webgl_bindings::CanvasBacking::WebGl(gl)) = reg.canvases.get_mut(&nid) {
                            gl.resize(w, h);
                        }
                        if let Some(&gl_oid) = reg.gl_objs.get(&nid) {
                            iso.heap.set_property(gl_oid, "drawingBufferWidth", JsValue::Smi(w as i32));
                            iso.heap.set_property(gl_oid, "drawingBufferHeight", JsValue::Smi(h as i32));
                        }
                        doc_s.borrow_mut().dirty = true;
                        true
                    }
                    "value" => {
                        doc_s.borrow_mut().set_input_value(nid, s);
                        true
                    }
                    _ => false,
                }
            }
            TAG_STYLE => {
                let nid = handle as NodeId;
                let css_prop = camel_to_kebab(key);
                let v = iso.to_string(&val);
                let mut d = doc_s.borrow_mut();
                let existing = d
                    .nodes
                    .get(nid)
                    .and_then(|n| n.attr("style"))
                    .unwrap_or("")
                    .to_string();
                let mut decls = crate::css::parse_declarations(&existing);
                if let Some(slot) = decls.iter_mut().find(|x| x.property == css_prop) {
                    slot.value = v;
                } else {
                    decls.push(crate::css::Declaration {
                        property: css_prop,
                        value: v,
                        important: false,
                    });
                }
                let serialized = decls
                    .into_iter()
                    .map(|x| format!("{}: {}", x.property, x.value))
                    .collect::<Vec<_>>()
                    .join("; ");
                if let Some(n) = d.nodes.get_mut(nid) {
                    n.set_attr("style", serialized);
                }
                d.dirty = true;
                true
            }
            _ => false,
        }),
    );

    // document object
    let document_obj = iso.alloc_host_object(TAG_DOCUMENT, 0)?;

    let d1 = doc.clone();
    let e1 = events.clone();
    let c1 = canvases.clone();
    iso.define_native_method(document_obj, "getElementById", move |iso, _, args| {
        let id_str = args.first().map(|v| iso.to_string(v)).unwrap_or_default();
        let found = d1.borrow().get_element_by_id(&id_str);
        match found {
            Some(nid) => wrap_element(iso, nid, d1.clone(), e1.clone(), c1.clone()),
            None => Ok(JsValue::Null),
        }
    })?;

    let d2 = doc.clone();
    let e2 = events.clone();
    let c2 = canvases.clone();
    iso.define_native_method(document_obj, "querySelector", move |iso, _, args| {
        let sel = args.first().map(|v| iso.to_string(v)).unwrap_or_default();
        let found = d2.borrow().query_selector(&sel);
        match found {
            Some(nid) => wrap_element(iso, nid, d2.clone(), e2.clone(), c2.clone()),
            None => Ok(JsValue::Null),
        }
    })?;

    let d3 = doc.clone();
    let e3 = events.clone();
    let c3 = canvases.clone();
    iso.define_native_method(document_obj, "querySelectorAll", move |iso, _, args| {
        let sel = args.first().map(|v| iso.to_string(v)).unwrap_or_default();
        let ids = d3.borrow().query_selector_all(&sel);
        let mut arr = Vec::with_capacity(ids.len());
        for nid in ids {
            arr.push(wrap_element(iso, nid, d3.clone(), e3.clone(), c3.clone())?);
        }
        let oid = iso.heap.alloc(solid_v8::ObjectKind::Array(arr), None)?;
        Ok(JsValue::Object(oid))
    })?;

    let d4 = doc.clone();
    let e4 = events.clone();
    let c4 = canvases.clone();
    iso.define_native_method(document_obj, "createElement", move |iso, _, args| {
        let tag = args.first().map(|v| iso.to_string(v)).unwrap_or_else(|| "div".into());
        let nid = d4.borrow_mut().create_element(&tag);
        wrap_element(iso, nid, d4.clone(), e4.clone(), c4.clone())
    })?;

    let d5 = doc.clone();
    let e5 = events.clone();
    let c5 = canvases.clone();
    iso.define_native_method(document_obj, "createTextNode", move |iso, _, args| {
        let txt = args.first().map(|v| iso.to_string(v)).unwrap_or_default();
        let nid = d5.borrow_mut().create_text(txt);
        wrap_element(iso, nid, d5.clone(), e5.clone(), c5.clone())
    })?;

    let d6 = doc.clone();
    let e6 = events.clone();
    let c6 = canvases.clone();
    iso.define_native_method(document_obj, "createElementNS", move |iso, _, args| {
        let tag = args.get(1).map(|v| iso.to_string(v)).unwrap_or_else(|| "div".into());
        let nid = d6.borrow_mut().create_element(&tag);
        wrap_element(iso, nid, d6.clone(), e6.clone(), c6.clone())
    })?;

    let d7 = doc.clone();
    let e7 = events.clone();
    let c7 = canvases.clone();
    iso.define_native_method(document_obj, "createComment", move |iso, _, args| {
        let txt = args.first().map(|v| iso.to_string(v)).unwrap_or_default();
        let nid = d7.borrow_mut().create_comment(txt);
        wrap_element(iso, nid, d7.clone(), e7.clone(), c7.clone())
    })?;

    let d8 = doc.clone();
    let e8 = events.clone();
    let c8 = canvases.clone();
    iso.define_native_method(document_obj, "createDocumentFragment", move |iso, _, _| {
        let nid = d8.borrow_mut().create_element("#fragment");
        wrap_element(iso, nid, d8.clone(), e8.clone(), c8.clone())
    })?;

    let d9 = doc.clone();
    let e9 = events.clone();
    let c9 = canvases.clone();
    iso.define_native_method(document_obj, "getElementsByTagName", move |iso, _, args| {
        let tag = args.first().map(|v| iso.to_string(v)).unwrap_or_default();
        let ids = d9.borrow().query_selector_all(&tag);
        let mut arr = Vec::with_capacity(ids.len());
        for nid in ids {
            arr.push(wrap_element(iso, nid, d9.clone(), e9.clone(), c9.clone())?);
        }
        let oid = iso.heap.alloc(solid_v8::ObjectKind::Array(arr), None)?;
        Ok(JsValue::Object(oid))
    })?;

    let d10 = doc.clone();
    let e10 = events.clone();
    let c10 = canvases.clone();
    iso.define_native_method(document_obj, "getElementsByClassName", move |iso, _, args| {
        let raw = args.first().map(|v| iso.to_string(v)).unwrap_or_default();
        let sel: String = raw
            .split_whitespace()
            .map(|c| format!(".{c}"))
            .collect();
        let ids = if sel.is_empty() { Vec::new() } else { d10.borrow().query_selector_all(&sel) };
        let mut arr = Vec::with_capacity(ids.len());
        for nid in ids {
            arr.push(wrap_element(iso, nid, d10.clone(), e10.clone(), c10.clone())?);
        }
        let oid = iso.heap.alloc(solid_v8::ObjectKind::Array(arr), None)?;
        Ok(JsValue::Object(oid))
    })?;

    let ev_doc = events.clone();
    iso.define_native_method(document_obj, "addEventListener", move |iso, _, args| {
        if let (Some(ty), Some(JsValue::Object(cb))) = (args.first(), args.get(1)) {
            let t = iso.to_string(ty);
            ev_doc.borrow_mut().listeners.entry((0, t)).or_default().push(*cb);
        }
        Ok(JsValue::Undefined)
    })?;
    iso.define_native_method(document_obj, "removeEventListener", |_, _, _| Ok(JsValue::Undefined))?;
    iso.define_native_method(document_obj, "dispatchEvent", |_, _, _| Ok(JsValue::Bool(true)))?;
    iso.define_native_method(document_obj, "hasFocus", |_, _, _| Ok(JsValue::Bool(true)))?;

    iso.set_global("document", JsValue::Object(document_obj));

    // window / navigator / location / localStorage
    iso.set_global("window", JsValue::Object(global));
    iso.set_global("innerWidth", JsValue::Smi(viewport.0 as i32));
    iso.set_global("innerHeight", JsValue::Smi(viewport.1 as i32));
    iso.set_global("devicePixelRatio", JsValue::Smi(1));

    let nav = iso.alloc_object()?;
    iso.heap.set_property(
        nav,
        "userAgent",
        JsValue::Str("Mozilla/5.0 (Solid; Honeycomb/0.1) Blink/0.1 Honeycomb/0.1".into()),
    );
    iso.heap.set_property(nav, "platform", JsValue::Str("Solid".into()));
    iso.heap.set_property(nav, "language", JsValue::Str("en-US".into()));
    iso.set_global("navigator", JsValue::Object(nav));

    let loc = iso.alloc_object()?;
    let cur_url = doc.borrow().url.clone();
    let loc_proto = cur_url.split_once(':').map(|(p, _)| format!("{p}:")).unwrap_or_else(|| "https:".into());
    let after_p = cur_url.split_once("://").map(|(_, r)| r).unwrap_or("");
    let (loc_host, loc_rest) = match after_p.find('/') {
        Some(i) => (&after_p[..i], &after_p[i..]),
        None => (after_p, "/"),
    };
    let (loc_pq, loc_hash) = match loc_rest.find('#') {
        Some(i) => (&loc_rest[..i], &loc_rest[i..]),
        None => (loc_rest, ""),
    };
    let (loc_path, loc_search) = match loc_pq.find('?') {
        Some(i) => (&loc_pq[..i], &loc_pq[i..]),
        None => (loc_pq, ""),
    };
    let loc_origin = if !loc_host.is_empty() { format!("{loc_proto}//{loc_host}") } else { String::new() };
    iso.heap.set_property(loc, "href", JsValue::Str(cur_url.clone()));
    iso.heap.set_property(loc, "origin", JsValue::Str(loc_origin));
    iso.heap.set_property(loc, "protocol", JsValue::Str(loc_proto));
    iso.heap.set_property(loc, "host", JsValue::Str(loc_host.into()));
    iso.heap.set_property(loc, "hostname", JsValue::Str(loc_host.split(':').next().unwrap_or(loc_host).into()));
    iso.heap.set_property(loc, "port", JsValue::Str(loc_host.split(':').nth(1).unwrap_or("").into()));
    iso.heap.set_property(loc, "pathname", JsValue::Str(loc_path.into()));
    iso.heap.set_property(loc, "search", JsValue::Str(loc_search.into()));
    iso.heap.set_property(loc, "hash", JsValue::Str(loc_hash.into()));
    let ev_nav = events.clone();
    iso.define_native_method(loc, "assign", move |iso, _, args| {
        if let Some(u) = args.first() {
            ev_nav.borrow_mut().pending_nav = Some(iso.to_string(u));
        }
        Ok(JsValue::Undefined)
    })?;
    iso.define_native_method(loc, "replace", |_, _, _| Ok(JsValue::Undefined))?;
    iso.define_native_method(loc, "reload", |_, _, _| Ok(JsValue::Undefined))?;
    iso.set_global("location", JsValue::Object(loc));

    // history & screen
    let hist = iso.alloc_object()?;
    iso.heap.set_property(hist, "state", JsValue::Null);
    iso.heap.set_property(hist, "length", JsValue::Smi(1));
    iso.define_native_method(hist, "pushState", |_, _, _| Ok(JsValue::Undefined))?;
    iso.define_native_method(hist, "replaceState", |_, _, _| Ok(JsValue::Undefined))?;
    iso.define_native_method(hist, "back", |_, _, _| Ok(JsValue::Undefined))?;
    iso.define_native_method(hist, "forward", |_, _, _| Ok(JsValue::Undefined))?;
    iso.set_global("history", JsValue::Object(hist));

    let scr = iso.alloc_object()?;
    iso.heap.set_property(scr, "width", JsValue::Smi(viewport.0 as i32));
    iso.heap.set_property(scr, "height", JsValue::Smi(viewport.1 as i32));
    iso.heap.set_property(scr, "availWidth", JsValue::Smi(viewport.0 as i32));
    iso.heap.set_property(scr, "availHeight", JsValue::Smi(viewport.1 as i32));
    iso.heap.set_property(scr, "colorDepth", JsValue::Smi(24));
    iso.set_global("screen", JsValue::Object(scr));

    // Window EventTarget + Web Platform constructors (MessageChannel, AbortController, Observers, Event)
    let ev_win = events.clone();
    iso.define_native_method(global, "addEventListener", move |iso, _, args| {
        if let (Some(ty), Some(JsValue::Object(cb))) = (args.first(), args.get(1)) {
            let t = iso.to_string(ty);
            ev_win.borrow_mut().listeners.entry((usize::MAX, t)).or_default().push(*cb);
        }
        Ok(JsValue::Undefined)
    })?;
    iso.define_native_method(global, "removeEventListener", |_, _, _| Ok(JsValue::Undefined))?;
    iso.define_native_method(global, "dispatchEvent", |_, _, _| Ok(JsValue::Bool(true)))?;
    iso.define_native_method(global, "cancelAnimationFrame", |iso, _, args| {
        if let Some(id) = args.first().map(|v| v.to_u32()) {
            iso.cancel_timer(id);
        }
        Ok(JsValue::Undefined)
    })?;
    iso.define_native_method(global, "getComputedStyle", |iso, _, _| {
        let o = iso.alloc_object()?;
        iso.define_native_method(o, "getPropertyValue", |_, _, _| Ok(JsValue::Str(String::new())))?;
        Ok(JsValue::Object(o))
    })?;
    iso.define_native_method(global, "scrollTo", |_, _, _| Ok(JsValue::Undefined))?;

    // MessageChannel (used by React 19 Scheduler to schedule hydration & renders!)
    let mc_ctor = iso.register_native("MessageChannel", |iso, _, _| {
        let ch = iso.alloc_object()?;
        let port1 = iso.alloc_object()?;
        let port2 = iso.alloc_object()?;
        iso.heap.set_property(port1, "onmessage", JsValue::Null);
        let p1_id = port1;
        iso.define_native_method(port2, "postMessage", move |iso, _, args| {
            let msg = args.first().cloned().unwrap_or(JsValue::Undefined);
            if let Some(cb) = iso.heap.get_property(p1_id, "onmessage") {
                if matches!(cb, JsValue::Object(_)) {
                    let ev = iso.alloc_object()?;
                    iso.heap.set_property(ev, "data", msg);
                    iso.schedule_timer(cb, 0);
                }
            }
            Ok(JsValue::Undefined)
        })?;
        iso.heap.set_property(ch, "port1", JsValue::Object(port1));
        iso.heap.set_property(ch, "port2", JsValue::Object(port2));
        Ok(JsValue::Object(ch))
    })?;
    iso.set_global("MessageChannel", JsValue::Object(mc_ctor));

    // AbortController & AbortSignal
    let as_ctor = iso.register_native("AbortSignal", |iso, _, _| {
        let sig = iso.alloc_object()?;
        iso.heap.set_property(sig, "aborted", JsValue::Bool(false));
        iso.define_native_method(sig, "addEventListener", |_, _, _| Ok(JsValue::Undefined))?;
        iso.define_native_method(sig, "removeEventListener", |_, _, _| Ok(JsValue::Undefined))?;
        Ok(JsValue::Object(sig))
    })?;
    iso.define_native_method(as_ctor, "any", |iso, _, _| {
        let sig = iso.alloc_object()?;
        iso.heap.set_property(sig, "aborted", JsValue::Bool(false));
        iso.define_native_method(sig, "addEventListener", |_, _, _| Ok(JsValue::Undefined))?;
        iso.define_native_method(sig, "removeEventListener", |_, _, _| Ok(JsValue::Undefined))?;
        Ok(JsValue::Object(sig))
    })?;
    iso.define_native_method(as_ctor, "abort", |iso, _, _| {
        let sig = iso.alloc_object()?;
        iso.heap.set_property(sig, "aborted", JsValue::Bool(true));
        Ok(JsValue::Object(sig))
    })?;
    iso.set_global("AbortSignal", JsValue::Object(as_ctor));

    let ac_ctor = iso.register_native("AbortController", |iso, _, _| {
        let ctrl = iso.alloc_object()?;
        let sig = iso.alloc_object()?;
        iso.heap.set_property(sig, "aborted", JsValue::Bool(false));
        iso.define_native_method(sig, "addEventListener", |_, _, _| Ok(JsValue::Undefined))?;
        iso.define_native_method(sig, "removeEventListener", |_, _, _| Ok(JsValue::Undefined))?;
        let sig_id = sig;
        iso.define_native_method(ctrl, "abort", move |iso, _, _| {
            iso.heap.set_property(sig_id, "aborted", JsValue::Bool(true));
            Ok(JsValue::Undefined)
        })?;
        iso.heap.set_property(ctrl, "signal", JsValue::Object(sig));
        Ok(JsValue::Object(ctrl))
    })?;
    iso.set_global("AbortController", JsValue::Object(ac_ctor));

    let ev_ro = events.clone();
    let ro_ctor = iso.register_native("ResizeObserver", move |iso, _, args| {
        if let Some(cb) = args.first() {
            if matches!(cb, JsValue::Object(_)) {
                ev_ro.borrow_mut().resize_observers.push(cb.clone());
            }
        }
        let o = iso.alloc_object()?;
        iso.define_native_method(o, "observe", |_, _, _| Ok(JsValue::Undefined))?;
        iso.define_native_method(o, "unobserve", |_, _, _| Ok(JsValue::Undefined))?;
        iso.define_native_method(o, "disconnect", |_, _, _| Ok(JsValue::Undefined))?;
        iso.define_native_method(o, "takeRecords", |iso, _, _| {
            let a = iso.heap.alloc(solid_v8::ObjectKind::Array(Vec::new()), None)?;
            Ok(JsValue::Object(a))
        })?;
        Ok(JsValue::Object(o))
    })?;
    iso.set_global("ResizeObserver", JsValue::Object(ro_ctor));

    let bc_ctor = iso.register_native("BroadcastChannel", |iso, _, args| {
        let o = iso.alloc_object()?;
        let name = args.first().map(|v| iso.to_string(v)).unwrap_or_default();
        iso.heap.set_property(o, "name", JsValue::Str(name));
        iso.define_native_method(o, "postMessage", |_, _, _| Ok(JsValue::Undefined))?;
        iso.define_native_method(o, "close", |_, _, _| Ok(JsValue::Undefined))?;
        iso.define_native_method(o, "addEventListener", |_, _, _| Ok(JsValue::Undefined))?;
        iso.define_native_method(o, "removeEventListener", |_, _, _| Ok(JsValue::Undefined))?;
        Ok(JsValue::Object(o))
    })?;
    iso.set_global("BroadcastChannel", JsValue::Object(bc_ctor));

    let ws_ctor = iso.register_native("WebSocket", |iso, _, args| {
        let o = iso.alloc_object()?;
        let url = args.first().map(|v| iso.to_string(v)).unwrap_or_default();
        iso.heap.set_property(o, "url", JsValue::Str(url));
        iso.heap.set_property(o, "readyState", JsValue::Smi(3)); // CLOSED
        iso.define_native_method(o, "send", |_, _, _| Ok(JsValue::Undefined))?;
        iso.define_native_method(o, "close", |_, _, _| Ok(JsValue::Undefined))?;
        iso.define_native_method(o, "addEventListener", |_, _, _| Ok(JsValue::Undefined))?;
        iso.define_native_method(o, "removeEventListener", |_, _, _| Ok(JsValue::Undefined))?;
        Ok(JsValue::Object(o))
    })?;
    iso.heap.set_property(ws_ctor, "CONNECTING", JsValue::Smi(0));
    iso.heap.set_property(ws_ctor, "OPEN", JsValue::Smi(1));
    iso.heap.set_property(ws_ctor, "CLOSING", JsValue::Smi(2));
    iso.heap.set_property(ws_ctor, "CLOSED", JsValue::Smi(3));
    iso.set_global("WebSocket", JsValue::Object(ws_ctor));

    for obs_name in ["IntersectionObserver", "MutationObserver"] {
        let obs_ctor = iso.register_native(obs_name, |iso, _, _| {
            let o = iso.alloc_object()?;
            iso.define_native_method(o, "observe", |_, _, _| Ok(JsValue::Undefined))?;
            iso.define_native_method(o, "unobserve", |_, _, _| Ok(JsValue::Undefined))?;
            iso.define_native_method(o, "disconnect", |_, _, _| Ok(JsValue::Undefined))?;
            iso.define_native_method(o, "takeRecords", |iso, _, _| {
                let a = iso.heap.alloc(solid_v8::ObjectKind::Array(Vec::new()), None)?;
                Ok(JsValue::Object(a))
            })?;
            Ok(JsValue::Object(o))
        })?;
        iso.set_global(obs_name, JsValue::Object(obs_ctor));
    }

    for ctor_name in [
        "Event",
        "CustomEvent",
        "ProgressEvent",
        "Node",
        "Element",
        "HTMLElement",
        "HTMLImageElement",
        "HTMLCanvasElement",
        "HTMLVideoElement",
        "ImageBitmap",
        "OffscreenCanvas",
        "WebGLRenderingContext",
        "WebGL2RenderingContext",
        "Document",
        "Window",
        "CSSAnimation",
    ] {
        let c = iso.register_native(ctor_name, |iso, _, args| {
            let o = iso.alloc_object()?;
            if let Some(t) = args.first() {
                let s = iso.to_string(t);
                iso.heap.set_property(o, "type", JsValue::Str(s));
            }
            Ok(JsValue::Object(o))
        })?;
        iso.set_global(ctor_name, JsValue::Object(c));
    }

    // Image constructor -> detached <img> element
    let d_img = doc.clone();
    let e_img = events.clone();
    let c_img = canvases.clone();
    let img_ctor = iso.register_native("Image", move |iso, _, args| {
        let nid = d_img.borrow_mut().create_element("img");
        if let Some(w) = args.first().filter(|v| !v.is_nullish()) {
            let ws = iso.to_string(w);
            if let Some(n) = d_img.borrow_mut().nodes.get_mut(nid) {
                n.set_attr("width", ws);
            }
        }
        if let Some(h) = args.get(1).filter(|v| !v.is_nullish()) {
            let hs = iso.to_string(h);
            if let Some(n) = d_img.borrow_mut().nodes.get_mut(nid) {
                n.set_attr("height", hs);
            }
        }
        wrap_element(iso, nid, d_img.clone(), e_img.clone(), c_img.clone())
    })?;
    iso.set_global("Image", JsValue::Object(img_ctor));

    // Blob constructor & URL.createObjectURL / revokeObjectURL
    let blob_ctor = iso.register_native("Blob", |iso, _, args| {
        let mut raw = Vec::new();
        if let Some(JsValue::Object(pid)) = args.first() {
            if let Some(ObjectKind::Array(parts)) = iso.heap.get(*pid).map(|o| o.kind.clone()) {
                for p in parts {
                    match &p {
                        JsValue::Str(s) => raw.extend_from_slice(s.as_bytes()),
                        JsValue::Object(oid) => {
                            if let Some(JsValue::Object(bb)) = iso.heap.get_own_property(*oid, "__blobBuf") {
                                raw.extend_from_slice(&solid_v8::builtins::extract_bytes_from_value(iso, Some(&JsValue::Object(bb))));
                            } else {
                                let b = solid_v8::builtins::extract_bytes_from_value(iso, Some(&p));
                                if !b.is_empty() {
                                    raw.extend_from_slice(&b);
                                }
                            }
                        }
                        _ => {}
                    }
                }
            }
        }
        let mime = args
            .get(1)
            .map(|v| iso.get_property_value(v.clone(), "type"))
            .filter(|v| !v.is_nullish())
            .map(|v| iso.to_string(&v))
            .unwrap_or_default();
        build_blob_object(iso, raw, mime)
    })?;
    iso.set_global("Blob", JsValue::Object(blob_ctor));

    if let JsValue::Object(url_ctor) = iso.get_global("URL") {
        let e_b1 = events.clone();
        iso.define_native_method(url_ctor, "createObjectURL", move |iso, _, args| {
            let (bytes, mime) = match args.first() {
                Some(JsValue::Object(oid)) => {
                    let mime = iso
                        .heap
                        .get_own_property(*oid, "type")
                        .map(|v| iso.to_string(&v))
                        .unwrap_or_default();
                    let bytes = match iso.heap.get_own_property(*oid, "__blobBuf") {
                        Some(bb) => solid_v8::builtins::extract_bytes_from_value(iso, Some(&bb)),
                        None => solid_v8::builtins::extract_bytes_from_value(iso, args.first()),
                    };
                    (bytes, mime)
                }
                _ => (Vec::new(), String::new()),
            };
            let mut ev = e_b1.borrow_mut();
            ev.next_blob_id += 1;
            let url = format!("blob:honeycomb/{}", ev.next_blob_id);
            ev.blobs.insert(url.clone(), (bytes, mime));
            Ok(JsValue::Str(url))
        })?;
        let e_b2 = events.clone();
        iso.define_native_method(url_ctor, "revokeObjectURL", move |iso, _, args| {
            if let Some(u) = args.first() {
                let s = iso.to_string(u);
                e_b2.borrow_mut().blobs.remove(&s);
            }
            Ok(JsValue::Undefined)
        })?;
    }

    // Request, Headers & fetch(url, init)
    let req_ctor = iso.register_native("Request", |iso, _, args| {
        let url = args.first().map(|v| iso.to_string(v)).unwrap_or_default();
        let o = iso.alloc_object()?;
        iso.heap.set_property(o, "url", JsValue::Str(url));
        iso.heap.set_property(o, "method", JsValue::Str("GET".into()));
        Ok(JsValue::Object(o))
    })?;
    iso.set_global("Request", JsValue::Object(req_ctor));

    let hdr_ctor = iso.register_native("Headers", |iso, _, _| {
        let map = Rc::new(RefCell::new(HashMap::<String, String>::new()));
        let o = iso.alloc_object()?;
        let m1 = map.clone();
        iso.define_native_method(o, "set", move |iso, _, args| {
            let k = args.first().map(|v| iso.to_string(v).to_ascii_lowercase()).unwrap_or_default();
            let v = args.get(1).map(|v| iso.to_string(v)).unwrap_or_default();
            m1.borrow_mut().insert(k, v);
            Ok(JsValue::Undefined)
        })?;
        let m2 = map.clone();
        iso.define_native_method(o, "get", move |iso, _, args| {
            let k = args.first().map(|v| iso.to_string(v).to_ascii_lowercase()).unwrap_or_default();
            Ok(m2.borrow().get(&k).cloned().map(JsValue::Str).unwrap_or(JsValue::Null))
        })?;
        let m3 = map;
        iso.define_native_method(o, "has", move |iso, _, args| {
            let k = args.first().map(|v| iso.to_string(v).to_ascii_lowercase()).unwrap_or_default();
            Ok(JsValue::Bool(m3.borrow().contains_key(&k)))
        })?;
        Ok(JsValue::Object(o))
    })?;
    iso.set_global("Headers", JsValue::Object(hdr_ctor));

    let d_fetch = doc.clone();
    let e_fetch = events.clone();
    iso.define_native_method(global, "fetch", move |iso, _, args| {
        let raw_url = match args.first() {
            Some(JsValue::Str(s)) => s.clone(),
            Some(JsValue::Object(oid)) => iso
                .heap
                .get_property(*oid, "url")
                .map(|v| iso.to_string(&v))
                .unwrap_or_default(),
            Some(v) => iso.to_string(v),
            None => String::new(),
        };
        let base_url = d_fetch.borrow().url.clone();
        let debug = std::env::var("HONEYCOMB_DEBUG_JS").is_ok();
        match fetch_resource_bytes(&base_url, &raw_url, &e_fetch) {
            Ok((status, ct, body)) => {
                if debug {
                    eprintln!("[fetch {status}] {raw_url} ({} bytes)", body.len());
                }
                let resolved = resolve_relative_url(&base_url, &raw_url);
                let resp = build_response_object(iso, status, resolved, ct, body)?;
                make_fulfilled_promise(iso, resp)
            }
            Err(e) => {
                if debug {
                    eprintln!("[fetch err] {raw_url}: {e}");
                }
                make_rejected_promise(iso, JsValue::Str(e))
            }
        }
    })?;

    let ls = iso.alloc_object()?;
    let ev_s1 = events.clone();
    iso.define_native_method(ls, "getItem", move |iso, _, args| {
        let k = args.first().map(|v| iso.to_string(v)).unwrap_or_default();
        Ok(ev_s1
            .borrow()
            .local_storage
            .get(&k)
            .cloned()
            .map(JsValue::Str)
            .unwrap_or(JsValue::Null))
    })?;
    let ev_s2 = events.clone();
    iso.define_native_method(ls, "setItem", move |iso, _, args| {
        let k = args.first().map(|v| iso.to_string(v)).unwrap_or_default();
        let v = args.get(1).map(|v| iso.to_string(v)).unwrap_or_default();
        ev_s2.borrow_mut().local_storage.insert(k, v);
        Ok(JsValue::Undefined)
    })?;
    iso.set_global("localStorage", JsValue::Object(ls));

    let ev_raf1 = events.clone();
    iso.define_native_method(global, "requestAnimationFrame", move |_iso, _, args| {
        if let Some(cb) = args.first().cloned() {
            let mut ev = ev_raf1.borrow_mut();
            ev.next_raf_id += 1;
            let id = ev.next_raf_id;
            ev.raf_callbacks.push((id, cb));
            return Ok(JsValue::Smi(id as i32));
        }
        Ok(JsValue::Smi(0))
    })?;

    let ev_raf2 = events.clone();
    iso.define_native_method(global, "cancelAnimationFrame", move |_iso, _, args| {
        let id = args.first().map(|v| v.to_i32().max(0) as u32).unwrap_or(0);
        ev_raf2.borrow_mut().raf_callbacks.retain(|(i, _)| *i != id);
        Ok(JsValue::Undefined)
    })?;

    iso.define_native_method(global, "matchMedia", |iso, _, args| {
        let q = args.first().map(|v| iso.to_string(v)).unwrap_or_default();
        let obj = iso.alloc_object()?;
        iso.heap.set_property(obj, "media", JsValue::Str(q));
        iso.heap.set_property(obj, "matches", JsValue::Bool(false));
        iso.define_native_method(obj, "addEventListener", |_, _, _| Ok(JsValue::Undefined))?;
        iso.define_native_method(obj, "removeEventListener", |_, _, _| Ok(JsValue::Undefined))?;
        Ok(JsValue::Object(obj))
    })?;

    Ok(())
}

pub fn wrap_element(
    iso: &mut Isolate,
    nid: NodeId,
    doc: Rc<RefCell<Document>>,
    events: Rc<RefCell<EventRegistry>>,
    canvases: Rc<RefCell<CanvasRegistry>>,
) -> Result<JsValue, V8Error> {
    if let Some(&existing) = events.borrow().node_wrappers.get(&nid) {
        return Ok(JsValue::Object(existing));
    }
    let oid = iso.alloc_host_object(TAG_ELEMENT, nid as u64)?;
    events.borrow_mut().node_wrappers.insert(nid, oid);

    // classList helper object
    let cl = iso.alloc_object()?;
    let dc1 = doc.clone();
    iso.define_native_method(cl, "add", move |iso, _, args| {
        let mut d = dc1.borrow_mut();
        if let Some(n) = d.nodes.get_mut(nid) {
            let mut classes: Vec<String> = n.attr("class").unwrap_or("").split_whitespace().map(String::from).collect();
            for a in args {
                let c = iso.to_string(a);
                if !c.is_empty() && !classes.contains(&c) {
                    classes.push(c);
                }
            }
            n.set_attr("class", classes.join(" "));
        }
        d.dirty = true;
        Ok(JsValue::Undefined)
    })?;
    let dc2 = doc.clone();
    iso.define_native_method(cl, "remove", move |iso, _, args| {
        let mut d = dc2.borrow_mut();
        if let Some(n) = d.nodes.get_mut(nid) {
            let to_rm: Vec<String> = args.iter().map(|a| iso.to_string(a)).collect();
            let classes: Vec<String> = n
                .attr("class")
                .unwrap_or("")
                .split_whitespace()
                .filter(|c| !to_rm.iter().any(|r| r == c))
                .map(String::from)
                .collect();
            n.set_attr("class", classes.join(" "));
        }
        d.dirty = true;
        Ok(JsValue::Undefined)
    })?;
    let dc3 = doc.clone();
    iso.define_native_method(cl, "contains", move |iso, _, args| {
        let target = args.first().map(|v| iso.to_string(v)).unwrap_or_default();
        let has = dc3
            .borrow()
            .nodes
            .get(nid)
            .and_then(|n| n.attr("class"))
            .map(|c| c.split_whitespace().any(|w| w == target))
            .unwrap_or(false);
        Ok(JsValue::Bool(has))
    })?;
    let dc4 = doc.clone();
    iso.define_native_method(cl, "toggle", move |iso, _, args| {
        let target = args.first().map(|v| iso.to_string(v)).unwrap_or_default();
        let force = args.get(1).and_then(|v| {
            if matches!(v, JsValue::Undefined) { None } else { Some(v.to_bool()) }
        });
        let mut present = false;
        let mut d = dc4.borrow_mut();
        if let Some(n) = d.nodes.get_mut(nid) {
            let mut classes: Vec<String> = n
                .attr("class")
                .unwrap_or("")
                .split_whitespace()
                .map(String::from)
                .collect();
            let has = classes.iter().any(|c| c == &target);
            let want = force.unwrap_or(!has);
            if want && !has && !target.is_empty() {
                classes.push(target);
            } else if !want && has {
                classes.retain(|c| c != &target);
            }
            present = want;
            n.set_attr("class", classes.join(" "));
        }
        d.dirty = true;
        Ok(JsValue::Bool(present))
    })?;
    iso.heap.set_property(oid, "classList", JsValue::Object(cl));

    // dataset (reflects data-* attributes with camelCase keys per HTML5 DOMStringMap)
    let ds = iso.alloc_object()?;
    {
        let d = doc.borrow();
        if let Some(crate::dom::NodeKind::Element { attrs, .. }) = d.nodes.get(nid).map(|n| &n.kind) {
            for (k, v) in attrs {
                if let Some(rest) = k.strip_prefix("data-") {
                    let mut camel = String::with_capacity(rest.len());
                    let mut upper_next = false;
                    for ch in rest.chars() {
                        if ch == '-' {
                            upper_next = true;
                        } else if upper_next {
                            camel.push(ch.to_ascii_uppercase());
                            upper_next = false;
                        } else {
                            camel.push(ch);
                        }
                    }
                    iso.heap.set_property(ds, &camel, JsValue::Str(v.clone()));
                }
            }
        }
    }
    iso.heap.set_property(oid, "dataset", JsValue::Object(ds));

    let dq1 = doc.clone();
    let eq1 = events.clone();
    let cq1 = canvases.clone();
    iso.define_native_method(oid, "querySelectorAll", move |iso, _, args| {
        let sel = args.first().map(|v| iso.to_string(v)).unwrap_or_default();
        let ids = dq1.borrow().query_selector_all_in(nid, &sel);
        let mut arr = Vec::with_capacity(ids.len());
        for cid in ids {
            arr.push(wrap_element(iso, cid, dq1.clone(), eq1.clone(), cq1.clone())?);
        }
        let arr_id = iso.heap.alloc(solid_v8::ObjectKind::Array(arr), None)?;
        Ok(JsValue::Object(arr_id))
    })?;

    let dq2 = doc.clone();
    let eq2 = events.clone();
    let cq2 = canvases.clone();
    iso.define_native_method(oid, "querySelector", move |iso, _, args| {
        let sel = args.first().map(|v| iso.to_string(v)).unwrap_or_default();
        let found = dq2.borrow().query_selector_all_in(nid, &sel).into_iter().next();
        match found {
            Some(cid) => wrap_element(iso, cid, dq2.clone(), eq2.clone(), cq2.clone()),
            None => Ok(JsValue::Null),
        }
    })?;

    let dq3 = doc.clone();
    let eq3 = events.clone();
    let cq3 = canvases.clone();
    iso.define_native_method(oid, "getElementsByClassName", move |iso, _, args| {
        let raw = args.first().map(|v| iso.to_string(v)).unwrap_or_default();
        let sel: String = raw
            .split_whitespace()
            .map(|c| format!(".{c}"))
            .collect();
        let ids = if sel.is_empty() { Vec::new() } else { dq3.borrow().query_selector_all_in(nid, &sel) };
        let mut arr = Vec::with_capacity(ids.len());
        for cid in ids {
            arr.push(wrap_element(iso, cid, dq3.clone(), eq3.clone(), cq3.clone())?);
        }
        let arr_id = iso.heap.alloc(solid_v8::ObjectKind::Array(arr), None)?;
        Ok(JsValue::Object(arr_id))
    })?;

    let dq4 = doc.clone();
    let eq4 = events.clone();
    let cq4 = canvases.clone();
    iso.define_native_method(oid, "getElementsByTagName", move |iso, _, args| {
        let tag = args.first().map(|v| iso.to_string(v)).unwrap_or_default();
        let ids = dq4.borrow().query_selector_all_in(nid, &tag);
        let mut arr = Vec::with_capacity(ids.len());
        for cid in ids {
            arr.push(wrap_element(iso, cid, dq4.clone(), eq4.clone(), cq4.clone())?);
        }
        let arr_id = iso.heap.alloc(solid_v8::ObjectKind::Array(arr), None)?;
        Ok(JsValue::Object(arr_id))
    })?;

    let dr = doc.clone();
    iso.define_native_method(oid, "replaceChild", move |iso, _, args| {
        if let (Some(JsValue::Object(new_o)), Some(JsValue::Object(old_o))) = (args.first(), args.get(1)) {
            let new_h = match iso.heap.get(*new_o).map(|o| &o.kind) {
                Some(solid_v8::ObjectKind::HostData { tag: TAG_ELEMENT, handle }) => Some(*handle as NodeId),
                _ => None,
            };
            let old_h = match iso.heap.get(*old_o).map(|o| &o.kind) {
                Some(solid_v8::ObjectKind::HostData { tag: TAG_ELEMENT, handle }) => Some(*handle as NodeId),
                _ => None,
            };
            if let (Some(nh), Some(oh)) = (new_h, old_h) {
                dr.borrow_mut().replace_child(nid, nh, oh);
                return Ok(JsValue::Object(*old_o));
            }
        }
        Ok(JsValue::Undefined)
    })?;

    let di = doc.clone();
    iso.define_native_method(oid, "insertBefore", move |iso, _, args| {
        if let Some(JsValue::Object(new_o)) = args.first() {
            let new_h = match iso.heap.get(*new_o).map(|o| &o.kind) {
                Some(solid_v8::ObjectKind::HostData { tag: TAG_ELEMENT, handle }) => Some(*handle as NodeId),
                _ => None,
            };
            let ref_h = match args.get(1) {
                Some(JsValue::Object(ro)) => match iso.heap.get(*ro).map(|o| &o.kind) {
                    Some(solid_v8::ObjectKind::HostData { tag: TAG_ELEMENT, handle }) => Some(*handle as NodeId),
                    _ => None,
                },
                _ => None,
            };
            if let Some(nh) = new_h {
                di.borrow_mut().insert_before(nid, nh, ref_h);
                return Ok(JsValue::Object(*new_o));
            }
        }
        Ok(JsValue::Undefined)
    })?;

    let dprep = doc.clone();
    iso.define_native_method(oid, "prepend", move |iso, _, args| {
        for a in args.iter().rev() {
            match a {
                JsValue::Object(cid) => {
                    if let Some(solid_v8::ObjectKind::HostData {
                        tag: TAG_ELEMENT,
                        handle,
                    }) = iso.heap.get(*cid).map(|o| &o.kind).cloned()
                    {
                        let first = dprep.borrow().nodes.get(nid).and_then(|n| n.children.first().copied());
                        dprep.borrow_mut().insert_before(nid, handle as NodeId, first);
                    }
                }
                v => {
                    let s = iso.to_string(v);
                    let mut d = dprep.borrow_mut();
                    let tid = d.create_text(s);
                    let first = d.nodes.get(nid).and_then(|n| n.children.first().copied());
                    d.insert_before(nid, tid, first);
                }
            }
        }
        Ok(JsValue::Undefined)
    })?;

    let dapp = doc.clone();
    iso.define_native_method(oid, "append", move |iso, _, args| {
        for a in args {
            match a {
                JsValue::Object(cid) => {
                    if let Some(solid_v8::ObjectKind::HostData {
                        tag: TAG_ELEMENT,
                        handle,
                    }) = iso.heap.get(*cid).map(|o| &o.kind).cloned()
                    {
                        dapp.borrow_mut().append_child(nid, handle as NodeId);
                    }
                }
                v => {
                    let s = iso.to_string(v);
                    let mut d = dapp.borrow_mut();
                    let tid = d.create_text(s);
                    d.append_child(nid, tid);
                }
            }
        }
        Ok(JsValue::Undefined)
    })?;

    let drem = doc.clone();
    iso.define_native_method(oid, "remove", move |_, _, _| {
        let parent = drem.borrow().nodes.get(nid).and_then(|n| n.parent);
        if let Some(p) = parent {
            drem.borrow_mut().remove_child(p, nid);
        }
        Ok(JsValue::Undefined)
    })?;

    let dhas = doc.clone();
    iso.define_native_method(oid, "hasAttribute", move |iso, _, args| {
        let k = args.first().map(|v| iso.to_string(v)).unwrap_or_default();
        let has = dhas.borrow().nodes.get(nid).and_then(|n| n.attr(&k)).is_some();
        Ok(JsValue::Bool(has))
    })?;

    let dcont = doc.clone();
    iso.define_native_method(oid, "contains", move |iso, _, args| {
        let found = match args.first() {
            Some(JsValue::Object(o)) => match iso.heap.get(*o).map(|obj| &obj.kind) {
                Some(solid_v8::ObjectKind::HostData { tag: TAG_ELEMENT, handle }) => {
                    dcont.borrow().contains_node(nid, *handle as NodeId)
                }
                _ => false,
            },
            _ => false,
        };
        Ok(JsValue::Bool(found))
    })?;

    iso.define_native_method(oid, "removeEventListener", |_, _, _| Ok(JsValue::Undefined))?;
    iso.define_native_method(oid, "focus", |_, _, _| Ok(JsValue::Undefined))?;
    iso.define_native_method(oid, "blur", |_, _, _| Ok(JsValue::Undefined))?;
    iso.define_native_method(oid, "getAnimations", |iso, _, _| {
        let a = iso.heap.alloc(solid_v8::ObjectKind::Array(Vec::new()), None)?;
        Ok(JsValue::Object(a))
    })?;
    iso.define_native_method(oid, "getBoundingClientRect", |iso, _, _| {
        let w = iso.get_global("innerWidth");
        let h = iso.get_global("innerHeight");
        let vw = if w.is_nullish() { JsValue::Smi(1280) } else { w };
        let vh = if h.is_nullish() { JsValue::Smi(800) } else { h };
        let r = iso.alloc_object()?;
        iso.heap.set_property(r, "x", JsValue::Smi(0));
        iso.heap.set_property(r, "y", JsValue::Smi(0));
        iso.heap.set_property(r, "top", JsValue::Smi(0));
        iso.heap.set_property(r, "left", JsValue::Smi(0));
        iso.heap.set_property(r, "width", vw.clone());
        iso.heap.set_property(r, "height", vh.clone());
        iso.heap.set_property(r, "right", vw);
        iso.heap.set_property(r, "bottom", vh);
        Ok(JsValue::Object(r))
    })?;

    // HTMLCanvasElement.getContext('webgl' | 'webgl2' | 'experimental-webgl' | '2d')
    let dc_ctx = doc.clone();
    let cv_ctx = canvases.clone();
    let ev_ctx = events.clone();
    iso.define_native_method(oid, "getContext", move |iso, _, args| {
        let kind = args.first().map(|v| iso.to_string(v)).unwrap_or_default().to_ascii_lowercase();
        let (w, h) = {
            let d = dc_ctx.borrow();
            let n = d.nodes.get(nid);
            let w = n.and_then(|n| n.attr("width")).and_then(|s| s.parse::<u32>().ok()).unwrap_or(300);
            let h = n.and_then(|n| n.attr("height")).and_then(|s| s.parse::<u32>().ok()).unwrap_or(150);
            (w, h)
        };
        match kind.as_str() {
            "webgl2" => create_webgl_context_object(iso, nid, oid, w, h, true, cv_ctx.clone(), ev_ctx.clone()),
            "webgl" | "experimental-webgl" => create_webgl_context_object(iso, nid, oid, w, h, false, cv_ctx.clone(), ev_ctx.clone()),
            "2d" => create_2d_context_object(iso, nid, w, h, cv_ctx.clone()),
            _ => Ok(JsValue::Null),
        }
    })?;

    let d1 = doc.clone();
    iso.define_native_method(oid, "getAttribute", move |iso, _, args| {
        let k = args.first().map(|v| iso.to_string(v)).unwrap_or_default();
        Ok(d1
            .borrow()
            .nodes
            .get(nid)
            .and_then(|n| n.attr(&k))
            .map(|s| JsValue::Str(s.to_string()))
            .unwrap_or(JsValue::Null))
    })?;

    let d2 = doc.clone();
    iso.define_native_method(oid, "setAttribute", move |iso, _, args| {
        let k = args.first().map(|v| iso.to_string(v)).unwrap_or_default();
        let v = args.get(1).map(|v| iso.to_string(v)).unwrap_or_default();
        let mut d = d2.borrow_mut();
        if let Some(n) = d.nodes.get_mut(nid) {
            n.set_attr(&k, v);
        }
        d.dirty = true;
        Ok(JsValue::Undefined)
    })?;

    let d3 = doc.clone();
    iso.define_native_method(oid, "removeAttribute", move |iso, _, args| {
        let k = args.first().map(|v| iso.to_string(v)).unwrap_or_default();
        let mut d = d3.borrow_mut();
        if let Some(n) = d.nodes.get_mut(nid) {
            n.remove_attr(&k);
        }
        d.dirty = true;
        Ok(JsValue::Undefined)
    })?;

    let d4 = doc.clone();
    iso.define_native_method(oid, "appendChild", move |iso, _, args| {
        if let Some(JsValue::Object(cid)) = args.first() {
            if let Some(solid_v8::ObjectKind::HostData {
                tag: TAG_ELEMENT,
                handle,
            }) = iso.heap.get(*cid).map(|o| &o.kind).cloned()
            {
                d4.borrow_mut().append_child(nid, handle as NodeId);
                return Ok(JsValue::Object(*cid));
            }
        }
        Ok(JsValue::Undefined)
    })?;

    let d5 = doc.clone();
    iso.define_native_method(oid, "removeChild", move |iso, _, args| {
        if let Some(JsValue::Object(cid)) = args.first() {
            if let Some(solid_v8::ObjectKind::HostData {
                tag: TAG_ELEMENT,
                handle,
            }) = iso.heap.get(*cid).map(|o| &o.kind).cloned()
            {
                d5.borrow_mut().remove_child(nid, handle as NodeId);
                return Ok(JsValue::Object(*cid));
            }
        }
        Ok(JsValue::Undefined)
    })?;

    let ev1 = events.clone();
    iso.define_native_method(oid, "addEventListener", move |iso, _, args| {
        let kind = args.first().map(|v| iso.to_string(v)).unwrap_or_default();
        if let Some(JsValue::Object(cb)) = args.get(1) {
            ev1.borrow_mut()
                .listeners
                .entry((nid, kind))
                .or_default()
                .push(*cb);
        }
        Ok(JsValue::Undefined)
    })?;

    let ev_rm = events.clone();
    iso.define_native_method(oid, "removeEventListener", move |iso, _, args| {
        let kind = args.first().map(|v| iso.to_string(v)).unwrap_or_default();
        if let Some(JsValue::Object(cb)) = args.get(1) {
            if let Some(list) = ev_rm.borrow_mut().listeners.get_mut(&(nid, kind)) {
                list.retain(|x| *x != *cb);
            }
        }
        Ok(JsValue::Undefined)
    })?;

    let d6 = doc.clone();
    let ev2 = events.clone();
    let cv2 = canvases.clone();
    iso.define_native_method(oid, "click", move |iso, _, _| {
        dispatch_dom_event(iso, &d6, &ev2, &cv2, nid, "click")?;
        Ok(JsValue::Undefined)
    })?;

    Ok(JsValue::Object(oid))
}

/// Dispatches an event (bubbling up ancestors, running both inline `on<event>` and `addEventListener`).
pub fn dispatch_dom_event(
    iso: &mut Isolate,
    doc: &Rc<RefCell<Document>>,
    events: &Rc<RefCell<EventRegistry>>,
    canvases: &Rc<RefCell<CanvasRegistry>>,
    target: NodeId,
    event_type: &str,
) -> Result<(), V8Error> {
    let mut chain = Vec::new();
    let bubble = !matches!(event_type, "load" | "error");
    let mut cur = Some(target);
    while let Some(id) = cur {
        chain.push(id);
        if !bubble {
            break;
        }
        cur = doc.borrow().nodes.get(id).and_then(|n| n.parent);
    }

    let ev_obj = iso.alloc_object()?;
    iso.heap.set_property(ev_obj, "type", JsValue::Str(event_type.to_string()));
    iso.heap.set_property(ev_obj, "bubbles", JsValue::Bool(bubble));
    iso.heap.set_property(ev_obj, "cancelable", JsValue::Bool(true));
    iso.heap.set_property(ev_obj, "defaultPrevented", JsValue::Bool(false));
    iso.heap.set_property(ev_obj, "isTrusted", JsValue::Bool(true));
    iso.heap.set_property(ev_obj, "eventPhase", JsValue::Smi(3));
    iso.heap.set_property(ev_obj, "timeStamp", JsValue::Number(0.0));
    let target_val = wrap_element(iso, target, doc.clone(), events.clone(), canvases.clone())?;
    iso.heap.set_property(ev_obj, "target", target_val.clone());
    iso.heap.set_property(ev_obj, "srcElement", target_val);
    let stopped = Rc::new(std::cell::Cell::new(false));
    let st1 = stopped.clone();
    iso.define_native_method(ev_obj, "stopPropagation", move |_, _, _| {
        st1.set(true);
        Ok(JsValue::Undefined)
    })?;
    let st2 = stopped.clone();
    iso.define_native_method(ev_obj, "stopImmediatePropagation", move |_, _, _| {
        st2.set(true);
        Ok(JsValue::Undefined)
    })?;
    iso.define_native_method(ev_obj, "preventDefault", move |iso, _, _| {
        iso.heap.set_property(ev_obj, "defaultPrevented", JsValue::Bool(true));
        Ok(JsValue::Undefined)
    })?;
    let mut path_vals = Vec::with_capacity(chain.len());
    for &nid in &chain {
        path_vals.push(wrap_element(iso, nid, doc.clone(), events.clone(), canvases.clone())?);
    }
    iso.define_native_method(ev_obj, "composedPath", move |iso, _, _| {
        let a = iso.heap.alloc(solid_v8::ObjectKind::Array(path_vals.clone()), None)?;
        Ok(JsValue::Object(a))
    })?;

    let on_attr = format!("on{event_type}");
    for nid in chain {
        if stopped.get() {
            break;
        }
        let inline_code = doc
            .borrow()
            .nodes
            .get(nid)
            .and_then(|n| n.attr(&on_attr))
            .map(|s| s.to_string());
        if let Some(code) = inline_code {
            let _ = iso.eval(&code, "<inline-handler>");
        }
        let this_el = wrap_element(iso, nid, doc.clone(), events.clone(), canvases.clone())?;
        iso.heap.set_property(ev_obj, "currentTarget", this_el.clone());
        if let JsValue::Object(el_oid) = this_el {
            if let Some(JsValue::Object(on_fn)) = iso.heap.get_own_property(el_oid, &on_attr) {
                let _ = iso.call_value(JsValue::Object(on_fn), this_el.clone(), &[JsValue::Object(ev_obj)]);
            }
        }
        let cbs = events
            .borrow()
            .listeners
            .get(&(nid, event_type.to_string()))
            .cloned()
            .unwrap_or_default();
        let dbg_ev = std::env::var("HONEYCOMB_DEBUG_JS").is_ok();
        for cb in cbs {
            if let Err(e) = iso.call_value(JsValue::Object(cb), this_el.clone(), &[JsValue::Object(ev_obj)]) {
                if dbg_ev {
                    eprintln!("[event {event_type} err] {e}");
                }
            }
        }
    }
    // Also dispatch to window listeners if not stopped
    if !stopped.get() {
        let win_cbs = events
            .borrow()
            .listeners
            .get(&(usize::MAX, event_type.to_string()))
            .cloned()
            .unwrap_or_default();
        let win_val = iso.get_global("window");
        iso.heap.set_property(ev_obj, "currentTarget", win_val.clone());
        for cb in win_cbs {
            let _ = iso.call_value(JsValue::Object(cb), win_val.clone(), &[JsValue::Object(ev_obj)]);
        }
    }
    iso.drain_microtasks()?;
    let _ = iso.run_due_timers(0);
    iso.drain_microtasks()?;
    Ok(())
}

fn camel_to_kebab(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 4);
    for ch in s.chars() {
        if ch.is_ascii_uppercase() {
            out.push('-');
            out.push(ch.to_ascii_lowercase());
        } else {
            out.push(ch);
        }
    }
    out
}
