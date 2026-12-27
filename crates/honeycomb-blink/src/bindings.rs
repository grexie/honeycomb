//! Live Blink DOM <-> `solid-v8` Bindings (`window`, `document`, `Element`, `style`, Events).

use crate::dom::{Document, NodeId};
use crate::html::parse_fragment_into;
use crate::webgl_bindings::{create_2d_context_object, create_webgl_context_object, CanvasRegistry};
use solid_v8::{Isolate, JsValue, ObjId, V8Error};
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

const TAG_DOCUMENT: u32 = 1;
const TAG_ELEMENT: u32 = 2;
const TAG_STYLE: u32 = 3;

#[derive(Default)]
pub struct EventRegistry {
    /// `(node_id, event_type)` -> list of JS listener function `ObjId`s
    pub listeners: HashMap<(NodeId, String), Vec<ObjId>>,
    pub pending_nav: Option<String>,
    pub local_storage: HashMap<String, String>,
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
    let canvases_s = canvases.clone();
    iso.set_host_property_hooks(
        Box::new(move |iso, tag, handle, key| match tag {
            TAG_DOCUMENT => match key {
                "title" => Some(JsValue::Str(doc_g.borrow().title())),
                "URL" | "documentURI" => Some(JsValue::Str(doc_g.borrow().url.clone())),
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
                    .nodes
                    .iter()
                    .rev()
                    .find(|n| n.tag() == Some("script"))
                    .and_then(|n| wrap_element(iso, n.id, doc_g.clone(), events_g.clone(), canvases_g.clone()).ok()),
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
                    "width" => {
                        let w = doc_g
                            .borrow()
                            .nodes
                            .get(nid)
                            .and_then(|n| n.attr("width"))
                            .and_then(|s| s.parse::<i32>().ok())
                            .unwrap_or(300);
                        Some(JsValue::Smi(w))
                    }
                    "height" => {
                        let h = doc_g
                            .borrow()
                            .nodes
                            .get(nid)
                            .and_then(|n| n.attr("height"))
                            .and_then(|s| s.parse::<i32>().ok())
                            .unwrap_or(150);
                        Some(JsValue::Smi(h))
                    }
                    "tagName" | "nodeName" => Some(JsValue::Str(
                        doc_g
                            .borrow()
                            .nodes
                            .get(nid)
                            .and_then(|n| n.tag())
                            .unwrap_or("")
                            .to_ascii_uppercase(),
                    )),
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
                        .and_then(|p| wrap_element(iso, p, doc_g.clone(), events_g.clone(), canvases_g.clone()).ok()),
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
                    "textContent" | "innerText" => {
                        doc_s.borrow_mut().set_text_content(nid, s);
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
                        if let Some(crate::webgl_bindings::CanvasBacking::WebGl(gl)) = canvases_s.borrow_mut().canvases.get_mut(&nid) {
                            gl.resize(w, h);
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
    iso.heap.set_property(loc, "href", JsValue::Str(doc.borrow().url.clone()));
    let ev_nav = events.clone();
    iso.define_native_method(loc, "assign", move |iso, _, args| {
        if let Some(u) = args.first() {
            ev_nav.borrow_mut().pending_nav = Some(iso.to_string(u));
        }
        Ok(JsValue::Undefined)
    })?;
    iso.set_global("location", JsValue::Object(loc));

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

    iso.define_native_method(global, "requestAnimationFrame", |iso, _, args| {
        if let Some(cb) = args.first().cloned() {
            let id = iso.schedule_timer(cb, 16);
            return Ok(JsValue::Smi(id as i32));
        }
        Ok(JsValue::Smi(0))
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
    let oid = iso.alloc_host_object(TAG_ELEMENT, nid as u64)?;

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
    iso.heap.set_property(oid, "classList", JsValue::Object(cl));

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

    // HTMLCanvasElement.getContext('webgl' | 'webgl2' | 'experimental-webgl' | '2d')
    let dc_ctx = doc.clone();
    let cv_ctx = canvases.clone();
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
            "webgl2" => create_webgl_context_object(iso, nid, w, h, true, cv_ctx.clone()),
            "webgl" | "experimental-webgl" => create_webgl_context_object(iso, nid, w, h, false, cv_ctx.clone()),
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
    let mut cur = Some(target);
    while let Some(id) = cur {
        chain.push(id);
        cur = doc.borrow().nodes.get(id).and_then(|n| n.parent);
    }

    let ev_obj = iso.alloc_object()?;
    iso.heap.set_property(ev_obj, "type", JsValue::Str(event_type.to_string()));
    let target_val = wrap_element(iso, target, doc.clone(), events.clone(), canvases.clone())?;
    iso.heap.set_property(ev_obj, "target", target_val);

    let on_attr = format!("on{event_type}");
    for nid in chain {
        let inline_code = doc
            .borrow()
            .nodes
            .get(nid)
            .and_then(|n| n.attr(&on_attr))
            .map(|s| s.to_string());
        if let Some(code) = inline_code {
            let _ = iso.eval(&code, "<inline-handler>");
        }
        let cbs = events
            .borrow()
            .listeners
            .get(&(nid, event_type.to_string()))
            .cloned()
            .unwrap_or_default();
        for cb in cbs {
            let this_el = wrap_element(iso, nid, doc.clone(), events.clone(), canvases.clone())?;
            let _ = iso.call_value(JsValue::Object(cb), this_el, &[JsValue::Object(ev_obj)]);
        }
    }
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
