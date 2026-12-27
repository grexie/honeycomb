//! V8 Standard Library Builtins (`Object`, `Array`, `String`, `Number`, `Math`, `JSON`,
//! `Date`, `Map`, `Set`, `Error`, `Promise`, `RegExp`, `console`, timers) for `solid-v8`.

use crate::heap::{Heap, ObjectKind, PromiseState};
use crate::value::{JsValue, ObjId, V8Error};
use crate::vm::Isolate;

pub fn register_builtins(iso: &mut Isolate) -> Result<(), V8Error> {
    let global = iso.global_object();

    // Global functions
    iso.define_native_method(global, "parseInt", |iso, _this, args| {
        let s = args.first().map(|v| iso.to_string(v)).unwrap_or_default();
        let radix = args.get(1).map(|v| v.to_i32()).unwrap_or(0);
        let t = s.trim_start();
        let (neg, rest) = if let Some(r) = t.strip_prefix('-') {
            (true, r)
        } else if let Some(r) = t.strip_prefix('+') {
            (false, r)
        } else {
            (false, t)
        };
        let (rad, digits) = if radix == 0 || radix == 16 {
            if let Some(hex) = rest.strip_prefix("0x").or_else(|| rest.strip_prefix("0X")) {
                (16u32, hex)
            } else if radix == 16 {
                (16u32, rest)
            } else {
                (10u32, rest)
            }
        } else if (2..=36).contains(&radix) {
            (radix as u32, rest)
        } else {
            return Ok(JsValue::Number(f64::NAN));
        };
        let mut acc: f64 = 0.0;
        let mut count = 0;
        for ch in digits.chars() {
            if let Some(d) = ch.to_digit(rad) {
                acc = acc * (rad as f64) + (d as f64);
                count += 1;
            } else {
                break;
            }
        }
        if count == 0 {
            Ok(JsValue::Number(f64::NAN))
        } else {
            Ok(JsValue::from_f64(if neg { -acc } else { acc }))
        }
    })?;

    iso.define_native_method(global, "parseFloat", |iso, _this, args| {
        let s = args.first().map(|v| iso.to_string(v)).unwrap_or_default();
        let t = s.trim_start();
        let mut end = 0;
        let bytes = t.as_bytes();
        if end < bytes.len() && (bytes[end] == b'+' || bytes[end] == b'-') {
            end += 1;
        }
        let mut saw_dot = false;
        while end < bytes.len() {
            let b = bytes[end];
            if b.is_ascii_digit() {
                end += 1;
            } else if b == b'.' && !saw_dot {
                saw_dot = true;
                end += 1;
            } else {
                break;
            }
        }
        if end < bytes.len() && (bytes[end] == b'e' || bytes[end] == b'E') {
            let save = end;
            end += 1;
            if end < bytes.len() && (bytes[end] == b'+' || bytes[end] == b'-') {
                end += 1;
            }
            let dstart = end;
            while end < bytes.len() && bytes[end].is_ascii_digit() {
                end += 1;
            }
            if end == dstart {
                end = save;
            }
        }
        let n = t[..end].parse::<f64>().unwrap_or(f64::NAN);
        Ok(JsValue::from_f64(n))
    })?;

    iso.define_native_method(global, "isNaN", |_iso, _this, args| {
        let n = args.first().map(|v| v.to_f64()).unwrap_or(f64::NAN);
        Ok(JsValue::Bool(n.is_nan()))
    })?;

    iso.define_native_method(global, "isFinite", |_iso, _this, args| {
        let n = args.first().map(|v| v.to_f64()).unwrap_or(f64::NAN);
        Ok(JsValue::Bool(n.is_finite()))
    })?;

    iso.define_native_method(global, "encodeURIComponent", |iso, _this, args| {
        let s = args.first().map(|v| iso.to_string(v)).unwrap_or_default();
        let mut out = String::with_capacity(s.len());
        for b in s.as_bytes() {
            if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'!' | b'~' | b'*' | b'\'' | b'(' | b')') {
                out.push(*b as char);
            } else {
                out.push_str(&format!("%{:02X}", b));
            }
        }
        Ok(JsValue::Str(out))
    })?;

    iso.define_native_method(global, "decodeURIComponent", |iso, _this, args| {
        let s = args.first().map(|v| iso.to_string(v)).unwrap_or_default();
        let bytes = s.as_bytes();
        let mut out = Vec::with_capacity(bytes.len());
        let mut i = 0;
        while i < bytes.len() {
            if bytes[i] == b'%' && i + 2 < bytes.len() {
                if let Ok(hex) = std::str::from_utf8(&bytes[i + 1..i + 3]) {
                    if let Ok(v) = u8::from_str_radix(hex, 16) {
                        out.push(v);
                        i += 3;
                        continue;
                    }
                }
            }
            out.push(bytes[i]);
            i += 1;
        }
        Ok(JsValue::Str(String::from_utf8_lossy(&out).into_owned()))
    })?;

    iso.define_native_method(global, "escape", |iso, _this, args| {
        let s = args.first().map(|v| iso.to_string(v)).unwrap_or_default();
        let mut out = String::with_capacity(s.len());
        for ch in s.chars() {
            let code = ch as u32;
            if ch.is_ascii_alphanumeric() || matches!(ch, '@' | '*' | '_' | '+' | '-' | '.' | '/') {
                out.push(ch);
            } else if code < 256 {
                out.push_str(&format!("%{:02X}", code));
            } else {
                out.push_str(&format!("%u{:04X}", code));
            }
        }
        Ok(JsValue::Str(out))
    })?;

    iso.define_native_method(global, "unescape", |iso, _this, args| {
        let s = args.first().map(|v| iso.to_string(v)).unwrap_or_default();
        let bytes = s.as_bytes();
        let mut out = String::with_capacity(s.len());
        let mut i = 0;
        while i < bytes.len() {
            if bytes[i] == b'%' && i + 2 < bytes.len() {
                if bytes[i + 1] == b'u' && i + 5 < bytes.len() {
                    if let Ok(hex) = std::str::from_utf8(&bytes[i + 2..i + 6]) {
                        if let Ok(v) = u32::from_str_radix(hex, 16) {
                            if let Some(c) = char::from_u32(v) {
                                out.push(c);
                                i += 6;
                                continue;
                            }
                        }
                    }
                } else if let Ok(hex) = std::str::from_utf8(&bytes[i + 1..i + 3]) {
                    if let Ok(v) = u8::from_str_radix(hex, 16) {
                        out.push(v as char);
                        i += 3;
                        continue;
                    }
                }
            }
            out.push(bytes[i] as char);
            i += 1;
        }
        Ok(JsValue::Str(out))
    })?;

    iso.define_native_method(global, "setTimeout", |iso, _this, args| {
        let cb = args.first().cloned().unwrap_or(JsValue::Undefined);
        let delay = args.get(1).map(|v| v.to_f64().max(0.0) as u64).unwrap_or(0);
        let id = iso.schedule_timer(cb, delay);
        Ok(JsValue::Smi(id as i32))
    })?;

    iso.define_native_method(global, "clearTimeout", |iso, _this, args| {
        if let Some(id) = args.first().map(|v| v.to_u32()) {
            iso.cancel_timer(id);
        }
        Ok(JsValue::Undefined)
    })?;

    iso.define_native_method(global, "queueMicrotask", |iso, _this, args| {
        if let Some(JsValue::Object(cb)) = args.first() {
            iso.enqueue_microtask(*cb, JsValue::Undefined);
        }
        Ok(JsValue::Undefined)
    })?;

    // console
    let console = iso.alloc_object()?;
    for level in ["log", "info", "warn", "error", "debug"] {
        let lvl = level.to_string();
        iso.define_native_method(console, level, move |iso, _this, args| {
            let msg = args
                .iter()
                .map(|v| iso.to_string(v))
                .collect::<Vec<_>>()
                .join(" ");
            let line = if lvl == "log" || lvl == "info" {
                msg
            } else {
                format!("[{lvl}] {msg}")
            };
            iso.push_console_line(line);
            Ok(JsValue::Undefined)
        })?;
    }
    iso.set_global("console", JsValue::Object(console));

    // Math
    let math = iso.alloc_object()?;
    iso.heap.set_property(math, "PI", JsValue::Number(std::f64::consts::PI));
    iso.heap.set_property(math, "E", JsValue::Number(std::f64::consts::E));
    iso.heap.set_property(math, "LN2", JsValue::Number(std::f64::consts::LN_2));
    iso.heap.set_property(math, "SQRT2", JsValue::Number(std::f64::consts::SQRT_2));
    iso.define_native_method(math, "abs", |_, _, a| Ok(JsValue::from_f64(arg_f64(a, 0).abs())))?;
    iso.define_native_method(math, "floor", |_, _, a| Ok(JsValue::from_f64(arg_f64(a, 0).floor())))?;
    iso.define_native_method(math, "ceil", |_, _, a| Ok(JsValue::from_f64(arg_f64(a, 0).ceil())))?;
    iso.define_native_method(math, "round", |_, _, a| Ok(JsValue::from_f64(arg_f64(a, 0).round())))?;
    iso.define_native_method(math, "trunc", |_, _, a| Ok(JsValue::from_f64(arg_f64(a, 0).trunc())))?;
    iso.define_native_method(math, "sqrt", |_, _, a| Ok(JsValue::from_f64(arg_f64(a, 0).sqrt())))?;
    iso.define_native_method(math, "sin", |_, _, a| Ok(JsValue::from_f64(arg_f64(a, 0).sin())))?;
    iso.define_native_method(math, "cos", |_, _, a| Ok(JsValue::from_f64(arg_f64(a, 0).cos())))?;
    iso.define_native_method(math, "tan", |_, _, a| Ok(JsValue::from_f64(arg_f64(a, 0).tan())))?;
    iso.define_native_method(math, "exp", |_, _, a| Ok(JsValue::from_f64(arg_f64(a, 0).exp())))?;
    iso.define_native_method(math, "log", |_, _, a| Ok(JsValue::from_f64(arg_f64(a, 0).ln())))?;
    iso.define_native_method(math, "pow", |_, _, a| {
        Ok(JsValue::from_f64(arg_f64(a, 0).powf(arg_f64(a, 1))))
    })?;
    iso.define_native_method(math, "min", |_, _, a| {
        let mut best = f64::INFINITY;
        for v in a {
            let n = v.to_f64();
            if n.is_nan() {
                return Ok(JsValue::Number(f64::NAN));
            }
            if n < best {
                best = n;
            }
        }
        Ok(JsValue::from_f64(best))
    })?;
    iso.define_native_method(math, "max", |_, _, a| {
        let mut best = f64::NEG_INFINITY;
        for v in a {
            let n = v.to_f64();
            if n.is_nan() {
                return Ok(JsValue::Number(f64::NAN));
            }
            if n > best {
                best = n;
            }
        }
        Ok(JsValue::from_f64(best))
    })?;
    iso.define_native_method(math, "random", |iso, _, _| {
        Ok(JsValue::Number(iso.next_random()))
    })?;
    iso.define_native_method(math, "sign", |_, _, a| {
        let n = arg_f64(a, 0);
        let r = if n.is_nan() || n == 0.0 { n } else if n > 0.0 { 1.0 } else { -1.0 };
        Ok(JsValue::from_f64(r))
    })?;
    iso.set_global("Math", JsValue::Object(math));

    // JSON
    let json = iso.alloc_object()?;
    iso.define_native_method(json, "stringify", |iso, _, args| {
        let v = args.first().cloned().unwrap_or(JsValue::Undefined);
        Ok(JsValue::Str(json_stringify(&iso.heap, &v)))
    })?;
    iso.define_native_method(json, "parse", |iso, _, args| {
        let s = args.first().map(|v| iso.to_string(v)).unwrap_or_default();
        json_parse(&mut iso.heap, &s)
    })?;
    iso.set_global("JSON", JsValue::Object(json));

    // Object
    let object_ctor = iso.alloc_object()?;
    iso.define_native_method(object_ctor, "keys", |iso, _, args| {
        let keys = match args.first() {
            Some(JsValue::Object(id)) => iso
                .heap
                .own_keys(*id)
                .into_iter()
                .map(JsValue::Str)
                .collect(),
            _ => Vec::new(),
        };
        let arr = iso.heap.alloc(ObjectKind::Array(keys), None)?;
        Ok(JsValue::Object(arr))
    })?;
    iso.define_native_method(object_ctor, "values", |iso, _, args| {
        let mut vals = Vec::new();
        if let Some(JsValue::Object(id)) = args.first() {
            let keys = iso.heap.own_keys(*id);
            for k in keys {
                vals.push(iso.get_property_value(JsValue::Object(*id), &k));
            }
        }
        let arr = iso.heap.alloc(ObjectKind::Array(vals), None)?;
        Ok(JsValue::Object(arr))
    })?;
    iso.define_native_method(object_ctor, "entries", |iso, _, args| {
        let mut entries = Vec::new();
        if let Some(JsValue::Object(id)) = args.first() {
            let keys = iso.heap.own_keys(*id);
            for k in keys {
                let v = iso.get_property_value(JsValue::Object(*id), &k);
                let pair = iso.heap.alloc(ObjectKind::Array(vec![JsValue::Str(k), v]), None)?;
                entries.push(JsValue::Object(pair));
            }
        }
        let arr = iso.heap.alloc(ObjectKind::Array(entries), None)?;
        Ok(JsValue::Object(arr))
    })?;
    iso.define_native_method(object_ctor, "assign", |iso, _, args| {
        let Some(JsValue::Object(target)) = args.first().cloned() else {
            return Err(V8Error::TypeError("Cannot convert undefined or null to object".into()));
        };
        for src in args.iter().skip(1) {
            if let JsValue::Object(sid) = src {
                let keys = iso.heap.own_keys(*sid);
                for k in keys {
                    let v = iso.get_property_value(JsValue::Object(*sid), &k);
                    iso.heap.set_property(target, &k, v);
                }
            }
        }
        Ok(JsValue::Object(target))
    })?;
    iso.define_native_method(object_ctor, "create", |iso, _, args| {
        let proto = match args.first() {
            Some(JsValue::Object(id)) => Some(*id),
            _ => None,
        };
        let obj = iso.heap.alloc(ObjectKind::Ordinary, proto)?;
        Ok(JsValue::Object(obj))
    })?;
    iso.set_global("Object", JsValue::Object(object_ctor));

    // Array
    let array_ctor = iso.alloc_object()?;
    iso.define_native_method(array_ctor, "isArray", |iso, _, args| {
        let is = match args.first() {
            Some(JsValue::Object(id)) => matches!(iso.heap.get(*id).map(|o| &o.kind), Some(ObjectKind::Array(_))),
            _ => false,
        };
        Ok(JsValue::Bool(is))
    })?;
    iso.define_native_method(array_ctor, "from", |iso, _, args| {
        let elems = match args.first() {
            Some(JsValue::Object(id)) => match iso.heap.get(*id).map(|o| &o.kind) {
                Some(ObjectKind::Array(v)) => v.clone(),
                Some(ObjectKind::Set(v)) => v.clone(),
                _ => Vec::new(),
            },
            Some(JsValue::Str(s)) => s.chars().map(|c| JsValue::Str(c.to_string())).collect(),
            _ => Vec::new(),
        };
        let arr = iso.heap.alloc(ObjectKind::Array(elems), None)?;
        Ok(JsValue::Object(arr))
    })?;
    iso.set_global("Array", JsValue::Object(array_ctor));

    // Number / String / Boolean / Error / Date / Map / Set / Promise constructors
    let num_fn = iso.register_native("Number", |_iso, _this, args| {
        Ok(JsValue::from_f64(args.first().map(|v| v.to_f64()).unwrap_or(0.0)))
    })?;
    iso.define_native_method(num_fn, "isInteger", |_, _, a| {
        let n = arg_f64(a, 0);
        Ok(JsValue::Bool(n.is_finite() && n.fract() == 0.0))
    })?;
    iso.define_native_method(num_fn, "isNaN", |_, _, a| {
        Ok(JsValue::Bool(matches!(a.first(), Some(JsValue::Number(n)) if n.is_nan())))
    })?;
    iso.set_global("Number", JsValue::Object(num_fn));

    let str_fn = iso.register_native("String", |iso, _this, args| {
        Ok(JsValue::Str(args.first().map(|v| iso.to_string(v)).unwrap_or_default()))
    })?;
    iso.define_native_method(str_fn, "fromCharCode", |_, _, args| {
        let mut s = String::new();
        for a in args {
            if let Some(ch) = char::from_u32(a.to_u32()) {
                s.push(ch);
            }
        }
        Ok(JsValue::Str(s))
    })?;
    iso.set_global("String", JsValue::Object(str_fn));

    let bool_fn = iso.register_native("Boolean", |_iso, _this, args| {
        Ok(JsValue::Bool(args.first().map(|v| v.to_bool()).unwrap_or(false)))
    })?;
    iso.set_global("Boolean", JsValue::Object(bool_fn));

    for err_name in ["Error", "TypeError", "RangeError", "ReferenceError", "SyntaxError"] {
        let en = err_name.to_string();
        let efn = iso.register_native(err_name, move |iso, _this, args| {
            let msg = args.first().map(|v| iso.to_string(v)).unwrap_or_default();
            let obj = iso.heap.alloc(
                ObjectKind::Error {
                    name: en.clone(),
                    message: msg.clone(),
                },
                None,
            )?;
            iso.heap.set_property(obj, "name", JsValue::Str(en.clone()));
            iso.heap.set_property(obj, "message", JsValue::Str(msg));
            Ok(JsValue::Object(obj))
        })?;
        iso.set_global(err_name, JsValue::Object(efn));
    }

    let map_fn = iso.register_native("Map", |iso, _this, _args| {
        let obj = iso.heap.alloc(ObjectKind::Map(Vec::new()), None)?;
        Ok(JsValue::Object(obj))
    })?;
    iso.set_global("Map", JsValue::Object(map_fn));

    let set_fn = iso.register_native("Set", |iso, _this, args| {
        let mut items = Vec::new();
        if let Some(JsValue::Object(id)) = args.first() {
            if let Some(ObjectKind::Array(elems)) = iso.heap.get(*id).map(|o| &o.kind).cloned() {
                for e in elems {
                    if !items.iter().any(|x: &JsValue| x.strict_eq(&e)) {
                        items.push(e);
                    }
                }
            }
        }
        let obj = iso.heap.alloc(ObjectKind::Set(items), None)?;
        Ok(JsValue::Object(obj))
    })?;
    iso.set_global("Set", JsValue::Object(set_fn));

    let promise_fn = iso.register_native("Promise", |iso, _this, args| {
        let pid = iso.heap.alloc(
            ObjectKind::Promise(PromiseState::Pending {
                on_fulfilled: Vec::new(),
                on_rejected: Vec::new(),
            }),
            None,
        )?;
        if let Some(executor) = args.first().cloned() {
            let res_fn = iso.register_native("resolve", move |iso, _, rargs| {
                let v = rargs.first().cloned().unwrap_or(JsValue::Undefined);
                iso.resolve_promise(pid, v);
                Ok(JsValue::Undefined)
            })?;
            let rej_fn = iso.register_native("reject", move |iso, _, rargs| {
                let v = rargs.first().cloned().unwrap_or(JsValue::Undefined);
                iso.reject_promise(pid, v);
                Ok(JsValue::Undefined)
            })?;
            let _ = iso.call_value(
                executor,
                JsValue::Undefined,
                &[JsValue::Object(res_fn), JsValue::Object(rej_fn)],
            );
        }
        Ok(JsValue::Object(pid))
    })?;
    iso.define_native_method(promise_fn, "resolve", |iso, _, args| {
        let v = args.first().cloned().unwrap_or(JsValue::Undefined);
        let pid = iso.heap.alloc(ObjectKind::Promise(PromiseState::Fulfilled(v)), None)?;
        Ok(JsValue::Object(pid))
    })?;
    iso.define_native_method(promise_fn, "reject", |iso, _, args| {
        let v = args.first().cloned().unwrap_or(JsValue::Undefined);
        let pid = iso.heap.alloc(ObjectKind::Promise(PromiseState::Rejected(v)), None)?;
        Ok(JsValue::Object(pid))
    })?;
    iso.set_global("Promise", JsValue::Object(promise_fn));

    let date_obj = iso.register_native("Date", |_iso, _this, _args| {
        let ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis() as f64)
            .unwrap_or(0.0);
        Ok(JsValue::from_f64(ms))
    })?;
    iso.define_native_method(date_obj, "now", |_, _, _| {
        let ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis() as f64)
            .unwrap_or(0.0);
        Ok(JsValue::from_f64(ms))
    })?;
    iso.set_global("Date", JsValue::Object(date_obj));

    let perf_obj = iso.alloc_object()?;
    iso.define_native_method(perf_obj, "now", |_, _, _| {
        let ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs_f64() * 1000.0)
            .unwrap_or(0.0);
        Ok(JsValue::from_f64(ms))
    })?;
    iso.set_global("performance", JsValue::Object(perf_obj));

    // TypedArrays & ArrayBuffer (backing WebGL / Canvas2D binary geometry & pixel buffers)
    for (name, bpe) in [
        ("Float32Array", 4usize),
        ("Uint8Array", 1usize),
        ("Uint8ClampedArray", 1usize),
        ("Int8Array", 1usize),
        ("Uint16Array", 2usize),
        ("Int16Array", 2usize),
        ("Uint32Array", 4usize),
        ("Int32Array", 4usize),
        ("Float64Array", 8usize),
    ] {
        let ta_name = name.to_string();
        let ta_ctor = iso.register_native(name, move |iso, _this, args| {
            let elems: Vec<JsValue> = match args.first() {
                Some(JsValue::Object(oid)) => match iso.heap.get(*oid).map(|o| &o.kind).cloned() {
                    Some(ObjectKind::Array(v)) => v,
                    _ => Vec::new(),
                },
                Some(v) => {
                    let n = v.to_i32().clamp(0, 1_000_000) as usize;
                    vec![JsValue::Smi(0); n]
                }
                None => Vec::new(),
            };
            let byte_len = elems.len() * bpe;
            let oid = iso.heap.alloc(ObjectKind::Array(elems), None)?;
            iso.heap.set_property(oid, "__typedArray", JsValue::Str(ta_name.clone()));
            iso.heap.set_property(oid, "BYTES_PER_ELEMENT", JsValue::Smi(bpe as i32));
            iso.heap.set_property(oid, "byteLength", JsValue::Smi(byte_len as i32));
            iso.heap.set_property(oid, "byteOffset", JsValue::Smi(0));
            Ok(JsValue::Object(oid))
        })?;
        iso.heap.set_property(ta_ctor, "BYTES_PER_ELEMENT", JsValue::Smi(bpe as i32));
        iso.set_global(name, JsValue::Object(ta_ctor));
    }
    let ab_ctor = iso.register_native("ArrayBuffer", |iso, _this, args| {
        let n = args.first().map(|v| v.to_i32().clamp(0, 4_000_000) as usize).unwrap_or(0);
        let oid = iso.heap.alloc(ObjectKind::Array(vec![JsValue::Smi(0); n]), None)?;
        iso.heap.set_property(oid, "byteLength", JsValue::Smi(n as i32));
        Ok(JsValue::Object(oid))
    })?;
    iso.set_global("ArrayBuffer", JsValue::Object(ab_ctor));

    iso.set_global("NaN", JsValue::Number(f64::NAN));
    iso.set_global("Infinity", JsValue::Number(f64::INFINITY));
    iso.set_global("undefined", JsValue::Undefined);
    iso.set_global("globalThis", JsValue::Object(global));

    Ok(())
}

fn arg_f64(args: &[JsValue], idx: usize) -> f64 {
    args.get(idx).map(|v| v.to_f64()).unwrap_or(f64::NAN)
}

/// Dispatch built-in methods on primitive Strings, Arrays, Maps, Sets, Promises, RegExps, Numbers.
pub fn dispatch_builtin_method(
    iso: &mut Isolate,
    receiver: &JsValue,
    method: &str,
    args: &[JsValue],
) -> Result<Option<JsValue>, V8Error> {
    // String prototype methods
    if let JsValue::Str(s) = receiver {
        let s = s.clone();
        let res = match method {
            "toUpperCase" => JsValue::Str(s.to_uppercase()),
            "toLowerCase" => JsValue::Str(s.to_lowercase()),
            "trim" => JsValue::Str(s.trim().to_string()),
            "trimStart" => JsValue::Str(s.trim_start().to_string()),
            "trimEnd" => JsValue::Str(s.trim_end().to_string()),
            "includes" => {
                let needle = args.first().map(|v| iso.to_string(v)).unwrap_or_default();
                JsValue::Bool(s.contains(&needle))
            }
            "startsWith" => {
                let needle = args.first().map(|v| iso.to_string(v)).unwrap_or_default();
                JsValue::Bool(s.starts_with(&needle))
            }
            "endsWith" => {
                let needle = args.first().map(|v| iso.to_string(v)).unwrap_or_default();
                JsValue::Bool(s.ends_with(&needle))
            }
            "indexOf" => {
                let needle = args.first().map(|v| iso.to_string(v)).unwrap_or_default();
                let pos = s
                    .find(&needle)
                    .map(|byte_idx| s[..byte_idx].chars().count() as i32)
                    .unwrap_or(-1);
                JsValue::Smi(pos)
            }
            "charAt" => {
                let idx = args.first().map(|v| v.to_i32()).unwrap_or(0);
                let ch = if idx >= 0 {
                    s.chars().nth(idx as usize).map(|c| c.to_string()).unwrap_or_default()
                } else {
                    String::new()
                };
                JsValue::Str(ch)
            }
            "charCodeAt" => {
                let idx = args.first().map(|v| v.to_i32()).unwrap_or(0);
                let code = if idx >= 0 {
                    s.chars().nth(idx as usize).map(|c| c as i32)
                } else {
                    None
                };
                match code {
                    Some(c) => JsValue::Smi(c),
                    None => JsValue::Number(f64::NAN),
                }
            }
            "substr" => {
                let chars: Vec<char> = s.chars().collect();
                let len = chars.len() as i32;
                let mut start = args.first().map(|v| v.to_i32()).unwrap_or(0);
                if start < 0 {
                    start = (len + start).max(0);
                }
                let a = start.min(len) as usize;
                let count = args
                    .get(1)
                    .map(|v| v.to_i32().max(0) as usize)
                    .unwrap_or(chars.len().saturating_sub(a));
                let b = (a + count).min(chars.len());
                JsValue::Str(chars[a..b].iter().collect())
            }
            "slice" | "substring" => {
                let chars: Vec<char> = s.chars().collect();
                let len = chars.len() as i32;
                let mut start = args.first().map(|v| v.to_i32()).unwrap_or(0);
                let mut end = args.get(1).map(|v| v.to_i32()).unwrap_or(len);
                if method == "slice" {
                    if start < 0 { start = (len + start).max(0); }
                    if end < 0 { end = (len + end).max(0); }
                } else {
                    start = start.max(0);
                    end = end.max(0);
                    if start > end { std::mem::swap(&mut start, &mut end); }
                }
                let a = (start.min(len)) as usize;
                let b = (end.min(len)).max(start.min(len)) as usize;
                JsValue::Str(chars[a..b].iter().collect())
            }
            "split" => {
                let sep = args.first().map(|v| iso.to_string(v));
                let parts: Vec<JsValue> = match sep.as_deref() {
                    None => vec![JsValue::Str(s)],
                    Some("") => s.chars().map(|c| JsValue::Str(c.to_string())).collect(),
                    Some(sep) => s.split(sep).map(|p| JsValue::Str(p.to_string())).collect(),
                };
                let arr = iso.heap.alloc(ObjectKind::Array(parts), None)?;
                JsValue::Object(arr)
            }
            "replace" => {
                let to = args.get(1).map(|v| iso.to_string(v)).unwrap_or_default();
                if let Some(JsValue::Object(re_id)) = args.first() {
                    if let Some(ObjectKind::RegExp { pattern, flags }) =
                        iso.heap.get(*re_id).map(|o| &o.kind).cloned()
                    {
                        let pat = pattern.replace("\\/", "/");
                        if flags.contains('g') {
                            return Ok(Some(JsValue::Str(s.replace(&pat, &to))));
                        } else {
                            return Ok(Some(JsValue::Str(s.replacen(&pat, &to, 1))));
                        }
                    }
                }
                let from = args.first().map(|v| iso.to_string(v)).unwrap_or_default();
                JsValue::Str(s.replacen(&from, &to, 1))
            }
            "replaceAll" => {
                let from = args.first().map(|v| iso.to_string(v)).unwrap_or_default();
                let to = args.get(1).map(|v| iso.to_string(v)).unwrap_or_default();
                JsValue::Str(s.replace(&from, &to))
            }
            "repeat" => {
                let n = args.first().map(|v| v.to_i32().clamp(0, 100_000) as usize).unwrap_or(0);
                JsValue::Str(s.repeat(n))
            }
            "padStart" => {
                let target = args.first().map(|v| v.to_i32().max(0) as usize).unwrap_or(0);
                let pad = args.get(1).map(|v| iso.to_string(v)).unwrap_or_else(|| " ".into());
                let cur = s.chars().count();
                if cur >= target || pad.is_empty() {
                    JsValue::Str(s)
                } else {
                    let need = target - cur;
                    let prefix: String = pad.chars().cycle().take(need).collect();
                    JsValue::Str(format!("{prefix}{s}"))
                }
            }
            "padEnd" => {
                let target = args.first().map(|v| v.to_i32().max(0) as usize).unwrap_or(0);
                let pad = args.get(1).map(|v| iso.to_string(v)).unwrap_or_else(|| " ".into());
                let cur = s.chars().count();
                if cur >= target || pad.is_empty() {
                    JsValue::Str(s)
                } else {
                    let need = target - cur;
                    let suffix: String = pad.chars().cycle().take(need).collect();
                    JsValue::Str(format!("{s}{suffix}"))
                }
            }
            "toString" => JsValue::Str(s),
            _ => return Ok(None),
        };
        return Ok(Some(res));
    }

    // Number methods
    if matches!(receiver, JsValue::Smi(_) | JsValue::Number(_)) {
        let n = receiver.to_f64();
        let res = match method {
            "toFixed" => {
                let digits = args.first().map(|v| v.to_i32().clamp(0, 20) as usize).unwrap_or(0);
                JsValue::Str(format!("{n:.digits$}"))
            }
            "toString" => {
                let radix = args.first().map(|v| v.to_i32()).unwrap_or(10);
                if radix == 16 && n.is_finite() {
                    JsValue::Str(format!("{:x}", n as i64))
                } else {
                    JsValue::Str(JsValue::format_number(n))
                }
            }
            _ => return Ok(None),
        };
        return Ok(Some(res));
    }

    let JsValue::Object(oid) = *receiver else {
        return Ok(None);
    };

    let kind_tag = match iso.heap.get(oid).map(|o| &o.kind) {
        Some(ObjectKind::Array(_)) => 1,
        Some(ObjectKind::Map(_)) => 2,
        Some(ObjectKind::Set(_)) => 3,
        Some(ObjectKind::Promise(_)) => 4,
        Some(ObjectKind::RegExp { .. }) => 5,
        _ => 0,
    };

    match kind_tag {
        1 => dispatch_array_method(iso, oid, method, args),
        2 => dispatch_map_method(iso, oid, method, args),
        3 => dispatch_set_method(iso, oid, method, args),
        4 => dispatch_promise_method(iso, oid, method, args),
        5 => dispatch_regexp_method(iso, oid, method, args),
        _ => {
            if method == "hasOwnProperty" {
                let key = args.first().map(|v| iso.to_string(v)).unwrap_or_default();
                Ok(Some(JsValue::Bool(iso.heap.get_own_property(oid, &key).is_some())))
            } else if method == "toString" {
                Ok(Some(JsValue::Str(iso.to_string(receiver))))
            } else {
                Ok(None)
            }
        }
    }
}

fn dispatch_array_method(
    iso: &mut Isolate,
    oid: ObjId,
    method: &str,
    args: &[JsValue],
) -> Result<Option<JsValue>, V8Error> {
    match method {
        "push" => {
            if let Some(ObjectKind::Array(elems)) = iso.heap.get_mut(oid).map(|o| &mut o.kind) {
                elems.extend_from_slice(args);
                return Ok(Some(JsValue::Smi(elems.len() as i32)));
            }
        }
        "pop" => {
            if let Some(ObjectKind::Array(elems)) = iso.heap.get_mut(oid).map(|o| &mut o.kind) {
                return Ok(Some(elems.pop().unwrap_or(JsValue::Undefined)));
            }
        }
        "shift" => {
            if let Some(ObjectKind::Array(elems)) = iso.heap.get_mut(oid).map(|o| &mut o.kind) {
                let v = if elems.is_empty() { JsValue::Undefined } else { elems.remove(0) };
                return Ok(Some(v));
            }
        }
        "unshift" => {
            if let Some(ObjectKind::Array(elems)) = iso.heap.get_mut(oid).map(|o| &mut o.kind) {
                for (i, a) in args.iter().enumerate() {
                    elems.insert(i, a.clone());
                }
                return Ok(Some(JsValue::Smi(elems.len() as i32)));
            }
        }
        "join" => {
            let sep = args.first().map(|v| iso.to_string(v)).unwrap_or_else(|| ",".into());
            let elems = match iso.heap.get(oid).map(|o| &o.kind) {
                Some(ObjectKind::Array(v)) => v.clone(),
                _ => Vec::new(),
            };
            let joined = elems
                .iter()
                .map(|v| if v.is_nullish() { String::new() } else { iso.to_string(v) })
                .collect::<Vec<_>>()
                .join(&sep);
            return Ok(Some(JsValue::Str(joined)));
        }
        "slice" => {
            let elems = match iso.heap.get(oid).map(|o| &o.kind) {
                Some(ObjectKind::Array(v)) => v.clone(),
                _ => Vec::new(),
            };
            let len = elems.len() as i32;
            let mut s = args.first().map(|v| v.to_i32()).unwrap_or(0);
            let mut e = args.get(1).map(|v| v.to_i32()).unwrap_or(len);
            if s < 0 { s = (len + s).max(0); }
            if e < 0 { e = (len + e).max(0); }
            let a = s.min(len) as usize;
            let b = e.min(len).max(s.min(len)) as usize;
            let out = iso.heap.alloc(ObjectKind::Array(elems[a..b].to_vec()), None)?;
            return Ok(Some(JsValue::Object(out)));
        }
        "splice" => {
            let mut removed = Vec::new();
            if let Some(ObjectKind::Array(elems)) = iso.heap.get_mut(oid).map(|o| &mut o.kind) {
                let len = elems.len() as i32;
                let mut start = args.first().map(|v| v.to_i32()).unwrap_or(0);
                if start < 0 { start = (len + start).max(0); }
                let start = (start.min(len)) as usize;
                let del_count = args
                    .get(1)
                    .map(|v| v.to_i32().max(0) as usize)
                    .unwrap_or(elems.len() - start)
                    .min(elems.len() - start);
                removed.extend(elems.drain(start..start + del_count));
                for (i, item) in args.iter().skip(2).enumerate() {
                    elems.insert(start + i, item.clone());
                }
            }
            let out = iso.heap.alloc(ObjectKind::Array(removed), None)?;
            return Ok(Some(JsValue::Object(out)));
        }
        "reverse" => {
            if let Some(ObjectKind::Array(elems)) = iso.heap.get_mut(oid).map(|o| &mut o.kind) {
                elems.reverse();
            }
            return Ok(Some(JsValue::Object(oid)));
        }
        "includes" => {
            let needle = args.first().cloned().unwrap_or(JsValue::Undefined);
            let found = match iso.heap.get(oid).map(|o| &o.kind) {
                Some(ObjectKind::Array(v)) => v.iter().any(|x| x.strict_eq(&needle)),
                _ => false,
            };
            return Ok(Some(JsValue::Bool(found)));
        }
        "indexOf" => {
            let needle = args.first().cloned().unwrap_or(JsValue::Undefined);
            let pos = match iso.heap.get(oid).map(|o| &o.kind) {
                Some(ObjectKind::Array(v)) => v
                    .iter()
                    .position(|x| x.strict_eq(&needle))
                    .map(|i| i as i32)
                    .unwrap_or(-1),
                _ => -1,
            };
            return Ok(Some(JsValue::Smi(pos)));
        }
        "concat" => {
            let mut out = match iso.heap.get(oid).map(|o| &o.kind) {
                Some(ObjectKind::Array(v)) => v.clone(),
                _ => Vec::new(),
            };
            for a in args {
                if let JsValue::Object(aid) = a {
                    if let Some(ObjectKind::Array(v)) = iso.heap.get(*aid).map(|o| &o.kind).cloned() {
                        out.extend(v);
                        continue;
                    }
                }
                out.push(a.clone());
            }
            let arr = iso.heap.alloc(ObjectKind::Array(out), None)?;
            return Ok(Some(JsValue::Object(arr)));
        }
        "map" | "filter" | "forEach" | "find" | "some" | "every" => {
            let cb = args.first().cloned().unwrap_or(JsValue::Undefined);
            let elems = match iso.heap.get(oid).map(|o| &o.kind) {
                Some(ObjectKind::Array(v)) => v.clone(),
                _ => Vec::new(),
            };
            let mut out = Vec::new();
            for (i, el) in elems.into_iter().enumerate() {
                let r = iso.call_value(
                    cb.clone(),
                    JsValue::Undefined,
                    &[el.clone(), JsValue::Smi(i as i32), JsValue::Object(oid)],
                )?;
                match method {
                    "map" => out.push(r),
                    "filter" => {
                        if r.to_bool() {
                            out.push(el);
                        }
                    }
                    "forEach" => {}
                    "find" => {
                        if r.to_bool() {
                            return Ok(Some(el));
                        }
                    }
                    "some" => {
                        if r.to_bool() {
                            return Ok(Some(JsValue::Bool(true)));
                        }
                    }
                    "every" => {
                        if !r.to_bool() {
                            return Ok(Some(JsValue::Bool(false)));
                        }
                    }
                    _ => {}
                }
            }
            return Ok(Some(match method {
                "map" | "filter" => {
                    let arr = iso.heap.alloc(ObjectKind::Array(out), None)?;
                    JsValue::Object(arr)
                }
                "forEach" | "find" => JsValue::Undefined,
                "some" => JsValue::Bool(false),
                "every" => JsValue::Bool(true),
                _ => JsValue::Undefined,
            }));
        }
        "reduce" => {
            let cb = args.first().cloned().unwrap_or(JsValue::Undefined);
            let elems = match iso.heap.get(oid).map(|o| &o.kind) {
                Some(ObjectKind::Array(v)) => v.clone(),
                _ => Vec::new(),
            };
            let (mut acc, start) = if args.len() >= 2 {
                (args[1].clone(), 0)
            } else if !elems.is_empty() {
                (elems[0].clone(), 1)
            } else {
                return Err(V8Error::TypeError("Reduce of empty array with no initial value".into()));
            };
            for (i, el) in elems.into_iter().enumerate().skip(start) {
                acc = iso.call_value(
                    cb.clone(),
                    JsValue::Undefined,
                    &[acc, el, JsValue::Smi(i as i32), JsValue::Object(oid)],
                )?;
            }
            return Ok(Some(acc));
        }
        "sort" => {
            let cmp = args.first().cloned();
            let mut elems = match iso.heap.get(oid).map(|o| &o.kind) {
                Some(ObjectKind::Array(v)) => v.clone(),
                _ => Vec::new(),
            };
            // Simple insertion/selection sort supporting JS comparator callbacks
            for i in 1..elems.len() {
                let mut j = i;
                while j > 0 {
                    let swap = if let Some(ref cb) = cmp {
                        let r = iso.call_value(
                            cb.clone(),
                            JsValue::Undefined,
                            &[elems[j - 1].clone(), elems[j].clone()],
                        )?;
                        r.to_f64() > 0.0
                    } else {
                        iso.to_string(&elems[j - 1]) > iso.to_string(&elems[j])
                    };
                    if swap {
                        elems.swap(j - 1, j);
                        j -= 1;
                    } else {
                        break;
                    }
                }
            }
            if let Some(ObjectKind::Array(slot)) = iso.heap.get_mut(oid).map(|o| &mut o.kind) {
                *slot = elems;
            }
            return Ok(Some(JsValue::Object(oid)));
        }
        _ => {}
    }
    Ok(None)
}

fn dispatch_map_method(
    iso: &mut Isolate,
    oid: ObjId,
    method: &str,
    args: &[JsValue],
) -> Result<Option<JsValue>, V8Error> {
    let key = args.first().map(|v| iso.to_string(v)).unwrap_or_default();
    match method {
        "set" => {
            let val = args.get(1).cloned().unwrap_or(JsValue::Undefined);
            if let Some(ObjectKind::Map(entries)) = iso.heap.get_mut(oid).map(|o| &mut o.kind) {
                if let Some((_, slot)) = entries.iter_mut().find(|(k, _)| *k == key) {
                    *slot = val;
                } else {
                    entries.push((key, val));
                }
            }
            Ok(Some(JsValue::Object(oid)))
        }
        "get" => {
            let val = match iso.heap.get(oid).map(|o| &o.kind) {
                Some(ObjectKind::Map(entries)) => entries
                    .iter()
                    .find(|(k, _)| *k == key)
                    .map(|(_, v)| v.clone())
                    .unwrap_or(JsValue::Undefined),
                _ => JsValue::Undefined,
            };
            Ok(Some(val))
        }
        "has" => {
            let found = match iso.heap.get(oid).map(|o| &o.kind) {
                Some(ObjectKind::Map(entries)) => entries.iter().any(|(k, _)| *k == key),
                _ => false,
            };
            Ok(Some(JsValue::Bool(found)))
        }
        "delete" => {
            let mut removed = false;
            if let Some(ObjectKind::Map(entries)) = iso.heap.get_mut(oid).map(|o| &mut o.kind) {
                if let Some(pos) = entries.iter().position(|(k, _)| *k == key) {
                    entries.remove(pos);
                    removed = true;
                }
            }
            Ok(Some(JsValue::Bool(removed)))
        }
        "clear" => {
            if let Some(ObjectKind::Map(entries)) = iso.heap.get_mut(oid).map(|o| &mut o.kind) {
                entries.clear();
            }
            Ok(Some(JsValue::Undefined))
        }
        _ => Ok(None),
    }
}

fn dispatch_set_method(
    iso: &mut Isolate,
    oid: ObjId,
    method: &str,
    args: &[JsValue],
) -> Result<Option<JsValue>, V8Error> {
    let val = args.first().cloned().unwrap_or(JsValue::Undefined);
    match method {
        "add" => {
            if let Some(ObjectKind::Set(items)) = iso.heap.get_mut(oid).map(|o| &mut o.kind) {
                if !items.iter().any(|x| x.strict_eq(&val)) {
                    items.push(val);
                }
            }
            Ok(Some(JsValue::Object(oid)))
        }
        "has" => {
            let found = match iso.heap.get(oid).map(|o| &o.kind) {
                Some(ObjectKind::Set(items)) => items.iter().any(|x| x.strict_eq(&val)),
                _ => false,
            };
            Ok(Some(JsValue::Bool(found)))
        }
        "delete" => {
            let mut removed = false;
            if let Some(ObjectKind::Set(items)) = iso.heap.get_mut(oid).map(|o| &mut o.kind) {
                if let Some(pos) = items.iter().position(|x| x.strict_eq(&val)) {
                    items.remove(pos);
                    removed = true;
                }
            }
            Ok(Some(JsValue::Bool(removed)))
        }
        "clear" => {
            if let Some(ObjectKind::Set(items)) = iso.heap.get_mut(oid).map(|o| &mut o.kind) {
                items.clear();
            }
            Ok(Some(JsValue::Undefined))
        }
        _ => Ok(None),
    }
}

fn dispatch_promise_method(
    iso: &mut Isolate,
    oid: ObjId,
    method: &str,
    args: &[JsValue],
) -> Result<Option<JsValue>, V8Error> {
    if method != "then" && method != "catch" {
        return Ok(None);
    }
    let on_ful = if method == "then" { args.first().cloned() } else { None };
    let on_rej = if method == "then" { args.get(1).cloned() } else { args.first().cloned() };
    let next_p = iso.heap.alloc(
        ObjectKind::Promise(PromiseState::Pending {
            on_fulfilled: Vec::new(),
            on_rejected: Vec::new(),
        }),
        None,
    )?;
    let state = match iso.heap.get(oid).map(|o| &o.kind).cloned() {
        Some(ObjectKind::Promise(st)) => st,
        _ => return Ok(Some(JsValue::Object(next_p))),
    };
    match state {
        PromiseState::Fulfilled(v) => {
            if let Some(JsValue::Object(cb)) = on_ful {
                iso.enqueue_microtask_with_promise(cb, v, next_p);
            } else {
                iso.resolve_promise(next_p, v);
            }
        }
        PromiseState::Rejected(e) => {
            if let Some(JsValue::Object(cb)) = on_rej {
                iso.enqueue_microtask_with_promise(cb, e, next_p);
            } else {
                iso.reject_promise(next_p, e);
            }
        }
        PromiseState::Pending { .. } => {
            if let Some(ObjectKind::Promise(PromiseState::Pending {
                on_fulfilled,
                on_rejected,
            })) = iso.heap.get_mut(oid).map(|o| &mut o.kind)
            {
                if let Some(JsValue::Object(cb)) = on_ful {
                    on_fulfilled.push(cb);
                }
                if let Some(JsValue::Object(cb)) = on_rej {
                    on_rejected.push(cb);
                }
            }
        }
    }
    Ok(Some(JsValue::Object(next_p)))
}

fn dispatch_regexp_method(
    iso: &mut Isolate,
    oid: ObjId,
    method: &str,
    args: &[JsValue],
) -> Result<Option<JsValue>, V8Error> {
    let (pattern, flags) = match iso.heap.get(oid).map(|o| &o.kind) {
        Some(ObjectKind::RegExp { pattern, flags }) => (pattern.clone(), flags.clone()),
        _ => return Ok(None),
    };
    if method == "test" {
        let input = args.first().map(|v| iso.to_string(v)).unwrap_or_default();
        let ci = flags.contains('i');
        let matched = simple_regex_match(&pattern, &input, ci);
        return Ok(Some(JsValue::Bool(matched)));
    }
    Ok(None)
}

fn simple_regex_match(pattern: &str, input: &str, case_insensitive: bool) -> bool {
    let pat = if case_insensitive { pattern.to_lowercase() } else { pattern.to_string() };
    let inp = if case_insensitive { input.to_lowercase() } else { input.to_string() };
    if let Some(inner) = pat.strip_prefix('^').and_then(|s| s.strip_suffix('$')) {
        return inp == inner;
    }
    if let Some(inner) = pat.strip_prefix('^') {
        return inp.starts_with(inner);
    }
    if let Some(inner) = pat.strip_suffix('$') {
        return inp.ends_with(inner);
    }
    inp.contains(&pat)
}

// ============================================================================
// Pure-Rust Zero-Dependency JSON.stringify & JSON.parse
// ============================================================================

pub fn json_stringify(heap: &Heap, val: &JsValue) -> String {
    json_stringify_depth(heap, val, 0)
}

fn escape_json_str(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn json_stringify_depth(heap: &Heap, val: &JsValue, depth: usize) -> String {
    if depth > 32 {
        return "null".to_string();
    }
    match val {
        JsValue::Undefined | JsValue::Null => "null".to_string(),
        JsValue::Bool(b) => if *b { "true" } else { "false" }.to_string(),
        JsValue::Smi(i) => i.to_string(),
        JsValue::Number(n) => {
            if n.is_finite() {
                JsValue::format_number(*n)
            } else {
                "null".to_string()
            }
        }
        JsValue::Str(s) => escape_json_str(s),
        JsValue::Object(id) => {
            let Some(obj) = heap.get(*id) else {
                return "null".to_string();
            };
            match &obj.kind {
                ObjectKind::Array(elems) => {
                    let items: Vec<String> = elems
                        .iter()
                        .map(|e| json_stringify_depth(heap, e, depth + 1))
                        .collect();
                    format!("[{}]", items.join(","))
                }
                ObjectKind::Function(_) | ObjectKind::NativeFunction { .. } => "null".to_string(),
                _ => {
                    let keys = heap.own_keys(*id);
                    let mut parts = Vec::new();
                    for k in keys {
                        if let Some(v) = heap.get_own_property(*id, &k) {
                            if !matches!(v, JsValue::Undefined) {
                                parts.push(format!(
                                    "{}:{}",
                                    escape_json_str(&k),
                                    json_stringify_depth(heap, &v, depth + 1)
                                ));
                            }
                        }
                    }
                    format!("{{{}}}", parts.join(","))
                }
            }
        }
    }
}

pub fn json_parse(heap: &mut Heap, input: &str) -> Result<JsValue, V8Error> {
    let mut p = JsonParser {
        bytes: input.as_bytes(),
        pos: 0,
    };
    let v = p.parse_val(heap)?;
    p.skip_ws();
    if p.pos != p.bytes.len() {
        return Err(V8Error::SyntaxError("unexpected trailing JSON token".into()));
    }
    Ok(v)
}

struct JsonParser<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> JsonParser<'a> {
    fn skip_ws(&mut self) {
        while self.pos < self.bytes.len() && self.bytes[self.pos].is_ascii_whitespace() {
            self.pos += 1;
        }
    }

    fn peek(&self) -> Option<u8> {
        self.bytes.get(self.pos).copied()
    }

    fn parse_val(&mut self, heap: &mut Heap) -> Result<JsValue, V8Error> {
        self.skip_ws();
        match self.peek() {
            Some(b'"') => Ok(JsValue::Str(self.parse_str()?)),
            Some(b'{') => self.parse_obj(heap),
            Some(b'[') => self.parse_arr(heap),
            Some(b't') if self.bytes[self.pos..].starts_with(b"true") => {
                self.pos += 4;
                Ok(JsValue::Bool(true))
            }
            Some(b'f') if self.bytes[self.pos..].starts_with(b"false") => {
                self.pos += 5;
                Ok(JsValue::Bool(false))
            }
            Some(b'n') if self.bytes[self.pos..].starts_with(b"null") => {
                self.pos += 4;
                Ok(JsValue::Null)
            }
            Some(b'-' | b'0'..=b'9') => self.parse_num(),
            _ => Err(V8Error::SyntaxError("unexpected token in JSON.parse".into())),
        }
    }

    fn parse_str(&mut self) -> Result<String, V8Error> {
        self.pos += 1; // opening "
        let mut out = String::new();
        while self.pos < self.bytes.len() {
            let b = self.bytes[self.pos];
            if b == b'"' {
                self.pos += 1;
                return Ok(out);
            }
            if b == b'\\' {
                self.pos += 1;
                if self.pos >= self.bytes.len() {
                    return Err(V8Error::SyntaxError("unterminated escape in JSON".into()));
                }
                match self.bytes[self.pos] {
                    b'"' => out.push('"'),
                    b'\\' => out.push('\\'),
                    b'/' => out.push('/'),
                    b'n' => out.push('\n'),
                    b'r' => out.push('\r'),
                    b't' => out.push('\t'),
                    b'b' => out.push('\x08'),
                    b'f' => out.push('\x0c'),
                    b'u' if self.pos + 5 <= self.bytes.len() => {
                        let hex = std::str::from_utf8(&self.bytes[self.pos + 1..self.pos + 5])
                            .unwrap_or("0");
                        if let Ok(code) = u32::from_str_radix(hex, 16) {
                            if let Some(c) = char::from_u32(code) {
                                out.push(c);
                            }
                        }
                        self.pos += 4;
                    }
                    other => out.push(other as char),
                }
                self.pos += 1;
                continue;
            }
            let s = std::str::from_utf8(&self.bytes[self.pos..])
                .map_err(|_| V8Error::SyntaxError("invalid UTF-8 in JSON".into()))?;
            let ch = s.chars().next().unwrap();
            out.push(ch);
            self.pos += ch.len_utf8();
        }
        Err(V8Error::SyntaxError("unterminated JSON string".into()))
    }

    fn parse_num(&mut self) -> Result<JsValue, V8Error> {
        let start = self.pos;
        if self.peek() == Some(b'-') {
            self.pos += 1;
        }
        while self.peek().map(|b| b.is_ascii_digit()).unwrap_or(false) {
            self.pos += 1;
        }
        if self.peek() == Some(b'.') {
            self.pos += 1;
            while self.peek().map(|b| b.is_ascii_digit()).unwrap_or(false) {
                self.pos += 1;
            }
        }
        if matches!(self.peek(), Some(b'e' | b'E')) {
            self.pos += 1;
            if matches!(self.peek(), Some(b'+' | b'-')) {
                self.pos += 1;
            }
            while self.peek().map(|b| b.is_ascii_digit()).unwrap_or(false) {
                self.pos += 1;
            }
        }
        let s = std::str::from_utf8(&self.bytes[start..self.pos]).unwrap_or("0");
        let n = s
            .parse::<f64>()
            .map_err(|_| V8Error::SyntaxError(format!("invalid JSON number '{s}'")))?;
        Ok(JsValue::from_f64(n))
    }

    fn parse_arr(&mut self, heap: &mut Heap) -> Result<JsValue, V8Error> {
        self.pos += 1; // [
        let mut elems = Vec::new();
        self.skip_ws();
        if self.peek() == Some(b']') {
            self.pos += 1;
            let id = heap.alloc(ObjectKind::Array(elems), None)?;
            return Ok(JsValue::Object(id));
        }
        loop {
            elems.push(self.parse_val(heap)?);
            self.skip_ws();
            match self.peek() {
                Some(b',') => self.pos += 1,
                Some(b']') => {
                    self.pos += 1;
                    break;
                }
                _ => return Err(V8Error::SyntaxError("expected ',' or ']' in JSON array".into())),
            }
        }
        let id = heap.alloc(ObjectKind::Array(elems), None)?;
        Ok(JsValue::Object(id))
    }

    fn parse_obj(&mut self, heap: &mut Heap) -> Result<JsValue, V8Error> {
        self.pos += 1; // {
        let id = heap.alloc(ObjectKind::Ordinary, None)?;
        self.skip_ws();
        if self.peek() == Some(b'}') {
            self.pos += 1;
            return Ok(JsValue::Object(id));
        }
        loop {
            self.skip_ws();
            if self.peek() != Some(b'"') {
                return Err(V8Error::SyntaxError("expected string key in JSON object".into()));
            }
            let k = self.parse_str()?;
            self.skip_ws();
            if self.peek() != Some(b':') {
                return Err(V8Error::SyntaxError("expected ':' in JSON object".into()));
            }
            self.pos += 1;
            let v = self.parse_val(heap)?;
            heap.set_property(id, &k, v);
            self.skip_ws();
            match self.peek() {
                Some(b',') => self.pos += 1,
                Some(b'}') => {
                    self.pos += 1;
                    break;
                }
                _ => return Err(V8Error::SyntaxError("expected ',' or '}' in JSON object".into())),
            }
        }
        Ok(JsValue::Object(id))
    }
}
