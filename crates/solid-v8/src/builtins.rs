//! V8 Standard Library Builtins (`Object`, `Array`, `String`, `Number`, `Math`, `JSON`,
//! `Date`, `Map`, `Set`, `Error`, `Promise`, `RegExp`, `console`, timers) for `solid-v8`.

use crate::heap::{Heap, ObjectKind, PromiseState, TypedArrayKind};
use crate::value::{JsValue, ObjId, V8Error};
use crate::vm::Isolate;
use std::cell::RefCell;
use std::rc::Rc;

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
    iso.define_native_method(global, "setInterval", |iso, _this, args| {
        let cb = args.first().cloned().unwrap_or(JsValue::Undefined);
        let delay = args.get(1).map(|v| v.to_f64().max(0.0) as u64).unwrap_or(16);
        let id = iso.schedule_timer(cb, delay);
        Ok(JsValue::Smi(id as i32))
    })?;
    iso.define_native_method(global, "clearInterval", |iso, _this, args| {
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
            if std::env::var("HONEYCOMB_DEBUG_JS").is_ok() {
                eprintln!("[console] {line}");
            }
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
    iso.heap.set_property(math, "LN10", JsValue::Number(std::f64::consts::LN_10));
    iso.heap.set_property(math, "LOG2E", JsValue::Number(std::f64::consts::LOG2_E));
    iso.heap.set_property(math, "LOG10E", JsValue::Number(std::f64::consts::LOG10_E));
    iso.heap.set_property(math, "SQRT2", JsValue::Number(std::f64::consts::SQRT_2));
    iso.heap.set_property(math, "SQRT1_2", JsValue::Number(std::f64::consts::FRAC_1_SQRT_2));
    iso.define_native_method(math, "abs", |_, _, a| Ok(JsValue::from_f64(arg_f64(a, 0).abs())))?;
    iso.define_native_method(math, "floor", |_, _, a| Ok(JsValue::from_f64(arg_f64(a, 0).floor())))?;
    iso.define_native_method(math, "ceil", |_, _, a| Ok(JsValue::from_f64(arg_f64(a, 0).ceil())))?;
    iso.define_native_method(math, "round", |_, _, a| Ok(JsValue::from_f64(arg_f64(a, 0).round())))?;
    iso.define_native_method(math, "trunc", |_, _, a| Ok(JsValue::from_f64(arg_f64(a, 0).trunc())))?;
    iso.define_native_method(math, "sqrt", |_, _, a| Ok(JsValue::from_f64(arg_f64(a, 0).sqrt())))?;
    iso.define_native_method(math, "cbrt", |_, _, a| Ok(JsValue::from_f64(arg_f64(a, 0).cbrt())))?;
    iso.define_native_method(math, "sin", |_, _, a| Ok(JsValue::from_f64(arg_f64(a, 0).sin())))?;
    iso.define_native_method(math, "cos", |_, _, a| Ok(JsValue::from_f64(arg_f64(a, 0).cos())))?;
    iso.define_native_method(math, "tan", |_, _, a| Ok(JsValue::from_f64(arg_f64(a, 0).tan())))?;
    iso.define_native_method(math, "asin", |_, _, a| Ok(JsValue::from_f64(arg_f64(a, 0).asin())))?;
    iso.define_native_method(math, "acos", |_, _, a| Ok(JsValue::from_f64(arg_f64(a, 0).acos())))?;
    iso.define_native_method(math, "atan", |_, _, a| Ok(JsValue::from_f64(arg_f64(a, 0).atan())))?;
    iso.define_native_method(math, "atan2", |_, _, a| Ok(JsValue::from_f64(arg_f64(a, 0).atan2(arg_f64(a, 1)))))?;
    iso.define_native_method(math, "exp", |_, _, a| Ok(JsValue::from_f64(arg_f64(a, 0).exp())))?;
    iso.define_native_method(math, "log", |_, _, a| Ok(JsValue::from_f64(arg_f64(a, 0).ln())))?;
    iso.define_native_method(math, "log2", |_, _, a| Ok(JsValue::from_f64(arg_f64(a, 0).log2())))?;
    iso.define_native_method(math, "log10", |_, _, a| Ok(JsValue::from_f64(arg_f64(a, 0).log10())))?;
    iso.define_native_method(math, "hypot", |_, _, a| {
        let sum: f64 = a.iter().map(|v| { let n = v.to_f64(); n * n }).sum();
        Ok(JsValue::from_f64(sum.sqrt()))
    })?;
    iso.define_native_method(math, "fround", |_, _, a| Ok(JsValue::from_f64((arg_f64(a, 0) as f32) as f64)))?;
    iso.define_native_method(math, "clz32", |_, _, a| {
        let n = a.first().map(|v| v.to_u32()).unwrap_or(0);
        Ok(JsValue::Smi(n.leading_zeros() as i32))
    })?;
    iso.define_native_method(math, "imul", |_, _, a| {
        let x = a.first().map(|v| v.to_i32()).unwrap_or(0);
        let y = a.get(1).map(|v| v.to_i32()).unwrap_or(0);
        Ok(JsValue::Smi(x.wrapping_mul(y)))
    })?;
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
    let object_ctor = iso.register_native("Object", |iso, _, args| {
        match args.first() {
            Some(JsValue::Object(id)) => Ok(JsValue::Object(*id)),
            _ => Ok(JsValue::Object(iso.alloc_object()?)),
        }
    })?;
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
    iso.define_native_method(object_ctor, "defineProperty", |iso, _, args| {
        if let (Some(JsValue::Object(target)), Some(key_v), Some(JsValue::Object(desc))) =
            (args.first(), args.get(1), args.get(2))
        {
            let key = iso.to_string(key_v);
            let getter = match iso.heap.get_property(*desc, "get") {
                Some(JsValue::Object(gid)) => Some(gid),
                _ => None,
            };
            let setter = match iso.heap.get_property(*desc, "set") {
                Some(JsValue::Object(sid)) => Some(sid),
                _ => None,
            };
            if getter.is_some() || setter.is_some() {
                iso.heap.define_accessor(*target, &key, getter, setter);
            } else if let Some(val) = iso.heap.get_property(*desc, "value") {
                iso.heap.set_property(*target, &key, val);
            }
            return Ok(JsValue::Object(*target));
        }
        Ok(args.first().cloned().unwrap_or(JsValue::Undefined))
    })?;
    iso.define_native_method(object_ctor, "defineProperties", |iso, _, args| {
        if let (Some(JsValue::Object(target)), Some(JsValue::Object(props))) =
            (args.first(), args.get(1))
        {
            let keys = iso.heap.own_keys(*props);
            for k in keys {
                if let Some(JsValue::Object(desc)) = iso.heap.get_property(*props, &k) {
                    let getter = match iso.heap.get_property(desc, "get") {
                        Some(JsValue::Object(gid)) => Some(gid),
                        _ => None,
                    };
                    let setter = match iso.heap.get_property(desc, "set") {
                        Some(JsValue::Object(sid)) => Some(sid),
                        _ => None,
                    };
                    if getter.is_some() || setter.is_some() {
                        iso.heap.define_accessor(*target, &k, getter, setter);
                    } else if let Some(val) = iso.heap.get_property(desc, "value") {
                        iso.heap.set_property(*target, &k, val);
                    }
                }
            }
            return Ok(JsValue::Object(*target));
        }
        Ok(args.first().cloned().unwrap_or(JsValue::Undefined))
    })?;
    iso.define_native_method(object_ctor, "getPrototypeOf", |iso, _, args| {
        match args.first() {
            Some(JsValue::Object(id)) => Ok(iso
                .heap
                .get(*id)
                .and_then(|o| o.prototype)
                .map(JsValue::Object)
                .unwrap_or(JsValue::Null)),
            _ => Ok(JsValue::Null),
        }
    })?;
    iso.define_native_method(object_ctor, "setPrototypeOf", |iso, _, args| {
        if let Some(JsValue::Object(id)) = args.first() {
            let proto = match args.get(1) {
                Some(JsValue::Object(p)) => Some(*p),
                _ => None,
            };
            iso.heap.set_prototype(*id, proto);
            return Ok(JsValue::Object(*id));
        }
        Ok(args.first().cloned().unwrap_or(JsValue::Undefined))
    })?;
    iso.define_native_method(object_ctor, "getOwnPropertyNames", |iso, _, args| {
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
    iso.define_native_method(object_ctor, "getOwnPropertySymbols", |iso, _, _| {
        let arr = iso.heap.alloc(ObjectKind::Array(Vec::new()), None)?;
        Ok(JsValue::Object(arr))
    })?;
    iso.define_native_method(object_ctor, "getOwnPropertyDescriptor", |iso, _, args| {
        if let (Some(JsValue::Object(id)), Some(kv)) = (args.first(), args.get(1)) {
            let k = iso.to_string(kv);
            if let Some(v) = iso.heap.get_own_property(*id, &k) {
                let desc = iso.alloc_object()?;
                iso.heap.set_property(desc, "value", v);
                iso.heap.set_property(desc, "writable", JsValue::Bool(true));
                iso.heap.set_property(desc, "enumerable", JsValue::Bool(true));
                iso.heap.set_property(desc, "configurable", JsValue::Bool(true));
                return Ok(JsValue::Object(desc));
            }
        }
        Ok(JsValue::Undefined)
    })?;
    iso.define_native_method(object_ctor, "seal", |_, _, args| {
        Ok(args.first().cloned().unwrap_or(JsValue::Undefined))
    })?;
    iso.define_native_method(object_ctor, "freeze", |_, _, args| {
        Ok(args.first().cloned().unwrap_or(JsValue::Undefined))
    })?;
    iso.define_native_method(object_ctor, "hasOwn", |iso, _, args| {
        let has = match (args.first(), args.get(1)) {
            (Some(JsValue::Object(id)), Some(kv)) => {
                let k = iso.to_string(kv);
                iso.heap.get_own_property(*id, &k).is_some()
                    || iso.heap.get(*id).and_then(|o| o.accessors.as_ref()).map(|a| a.contains_key(&k)).unwrap_or(false)
            }
            _ => false,
        };
        Ok(JsValue::Bool(has))
    })?;
    iso.define_native_method(object_ctor, "is", |_, _, args| {
        let a = args.first().cloned().unwrap_or(JsValue::Undefined);
        let b = args.get(1).cloned().unwrap_or(JsValue::Undefined);
        let same = match (&a, &b) {
            (JsValue::Number(x), JsValue::Number(y)) if x.is_nan() && y.is_nan() => true,
            _ => a.strict_eq(&b),
        };
        Ok(JsValue::Bool(same))
    })?;
    let obj_proto = iso.alloc_object()?;
    iso.define_native_method(obj_proto, "hasOwnProperty", |iso, this, args| {
        let key = args.first().map(|v| iso.to_string(v)).unwrap_or_default();
        let has = match this {
            JsValue::Object(id) => {
                iso.heap.get_own_property(id, &key).is_some()
                    || iso.heap.get(id).and_then(|o| o.accessors.as_ref()).map(|a| a.contains_key(&key)).unwrap_or(false)
            }
            _ => false,
        };
        Ok(JsValue::Bool(has))
    })?;
    iso.define_native_method(obj_proto, "toString", |iso, this, _| {
        let tag = match &this {
            JsValue::Undefined => "[object Undefined]".into(),
            JsValue::Null => "[object Null]".into(),
            JsValue::Bool(_) => "[object Boolean]".into(),
            JsValue::Smi(_) | JsValue::Number(_) => "[object Number]".into(),
            JsValue::Str(_) => "[object String]".into(),
            JsValue::Object(id) => match iso.heap.get(*id).map(|o| &o.kind) {
                Some(ObjectKind::Array(_)) => "[object Array]".into(),
                Some(ObjectKind::ArrayBuffer(_)) => "[object ArrayBuffer]".into(),
                Some(ObjectKind::TypedArray { kind, .. }) => format!("[object {}]", kind.name()),
                Some(ObjectKind::DataView { .. }) => "[object DataView]".into(),
                Some(ObjectKind::Function(_) | ObjectKind::NativeFunction { .. } | ObjectKind::BoundFunction { .. }) => "[object Function]".into(),
                Some(ObjectKind::RegExp { .. }) => "[object RegExp]".into(),
                Some(ObjectKind::Map(_)) => "[object Map]".into(),
                Some(ObjectKind::Set(_)) => "[object Set]".into(),
                Some(ObjectKind::Promise(_)) => "[object Promise]".into(),
                Some(ObjectKind::Error { .. }) => "[object Error]".into(),
                Some(ObjectKind::BigInt(_)) => "[object BigInt]".into(),
                _ => "[object Object]".into(),
            },
        };
        Ok(JsValue::Str(tag))
    })?;
    iso.heap.set_property(object_ctor, "prototype", JsValue::Object(obj_proto));
    iso.set_global("Object", JsValue::Object(object_ctor));

    // Array
    let array_ctor = iso.register_native("Array", |iso, _, args| {
        let elems = if args.len() == 1 {
            match &args[0] {
                JsValue::Smi(n) if *n >= 0 => vec![JsValue::Undefined; (*n as usize).min(4_000_000)],
                JsValue::Number(n) if *n >= 0.0 && n.fract() == 0.0 && *n <= 4_000_000.0 => {
                    vec![JsValue::Undefined; *n as usize]
                }
                v => vec![v.clone()],
            }
        } else {
            args.to_vec()
        };
        let arr = iso.heap.alloc(ObjectKind::Array(elems), None)?;
        Ok(JsValue::Object(arr))
    })?;
    iso.define_native_method(array_ctor, "of", |iso, _, args| {
        let arr = iso.heap.alloc(ObjectKind::Array(args.to_vec()), None)?;
        Ok(JsValue::Object(arr))
    })?;
    iso.define_native_method(array_ctor, "isArray", |iso, _, args| {
        let is = match args.first() {
            Some(JsValue::Object(id)) => matches!(iso.heap.get(*id).map(|o| &o.kind), Some(ObjectKind::Array(_))),
            _ => false,
        };
        Ok(JsValue::Bool(is))
    })?;
    iso.define_native_method(array_ctor, "from", |iso, _, args| {
        let mut elems = match args.first() {
            Some(JsValue::Object(id)) => match iso.heap.get(*id).map(|o| &o.kind).cloned() {
                Some(ObjectKind::Array(v)) => v,
                Some(ObjectKind::Set(v)) => v,
                Some(ObjectKind::TypedArray { kind, buffer, byte_offset, length }) => {
                    if let Some(ObjectKind::ArrayBuffer(buf)) = iso.heap.get(buffer).map(|o| &o.kind) {
                        let b = buf.borrow();
                        (0..length).map(|i| kind.read(&b, byte_offset, i)).collect()
                    } else {
                        Vec::new()
                    }
                }
                _ => {
                    // Array-like object: e.g. `{ length: 24000 }`
                    let len = iso
                        .get_property_value(JsValue::Object(*id), "length")
                        .to_i32()
                        .clamp(0, 2_000_000) as usize;
                    let mut out = Vec::with_capacity(len);
                    for i in 0..len {
                        let v = iso
                            .heap
                            .get_own_property(*id, &i.to_string())
                            .unwrap_or(JsValue::Undefined);
                        out.push(v);
                    }
                    out
                }
            },
            Some(JsValue::Str(s)) => s.chars().map(|c| JsValue::Str(c.to_string())).collect(),
            _ => Vec::new(),
        };
        if let Some(map_fn) = args.get(1).filter(|v| !v.is_nullish()).cloned() {
            let this_arg = args.get(2).cloned().unwrap_or(JsValue::Undefined);
            let mut mapped = Vec::with_capacity(elems.len());
            for (i, el) in elems.into_iter().enumerate() {
                let r = iso.call_value(
                    map_fn.clone(),
                    this_arg.clone(),
                    &[el, JsValue::Smi(i as i32)],
                )?;
                mapped.push(r);
            }
            elems = mapped;
        }
        let arr = iso.heap.alloc(ObjectKind::Array(elems), None)?;
        Ok(JsValue::Object(arr))
    })?;
    let array_proto = iso.alloc_object()?;
    for m in [
        "slice", "push", "pop", "shift", "unshift", "splice", "concat", "map", "filter",
        "forEach", "indexOf", "lastIndexOf", "join", "includes", "every", "some", "find",
        "findIndex", "reduce", "reduceRight", "fill", "reverse", "sort", "at", "flat",
        "flatMap", "keys", "values", "entries",
    ] {
        let mn = m.to_string();
        iso.define_native_method(array_proto, m, move |iso, this, args| {
            Ok(dispatch_builtin_method(iso, &this, &mn, args)?.unwrap_or(JsValue::Undefined))
        })?;
    }
    iso.heap.set_property(array_ctor, "prototype", JsValue::Object(array_proto));
    iso.set_global("Array", JsValue::Object(array_ctor));

    // RegExp constructor
    let regexp_fn = iso.register_native("RegExp", |iso, _, args| {
        let pattern = args.first().map(|v| iso.to_string(v)).unwrap_or_default();
        let flags = args.get(1).map(|v| iso.to_string(v)).unwrap_or_default();
        let id = iso.heap.alloc(ObjectKind::RegExp { pattern, flags }, None)?;
        Ok(JsValue::Object(id))
    })?;
    let regexp_proto = iso.alloc_object()?;
    iso.define_native_method(regexp_proto, "test", |iso, this, args| {
        Ok(dispatch_builtin_method(iso, &this, "test", args)?.unwrap_or(JsValue::Bool(false)))
    })?;
    iso.define_native_method(regexp_proto, "exec", |iso, this, args| {
        Ok(dispatch_builtin_method(iso, &this, "exec", args)?.unwrap_or(JsValue::Null))
    })?;
    iso.heap.set_property(regexp_fn, "prototype", JsValue::Object(regexp_proto));
    iso.set_global("RegExp", JsValue::Object(regexp_fn));

    // Number / String / Boolean / Error / Date / Map / Set / Promise constructors
    let num_fn = iso.register_native("Number", |iso, _this, args| {
        let v = match args.first() {
            Some(JsValue::Object(oid)) => match iso.heap.get(*oid).map(|o| &o.kind) {
                Some(ObjectKind::BigInt(bi)) => bi.to_f64(),
                _ => JsValue::Object(*oid).to_f64(),
            },
            Some(other) => other.to_f64(),
            None => 0.0,
        };
        Ok(JsValue::from_f64(v))
    })?;
    iso.define_native_method(num_fn, "isInteger", |_, _, a| {
        let ok = match a.first() {
            Some(JsValue::Smi(_)) => true,
            Some(JsValue::Number(n)) => n.is_finite() && n.fract() == 0.0,
            _ => false,
        };
        Ok(JsValue::Bool(ok))
    })?;
    iso.define_native_method(num_fn, "isSafeInteger", |_, _, a| {
        let ok = match a.first() {
            Some(JsValue::Smi(_)) => true,
            Some(JsValue::Number(n)) => {
                n.is_finite() && n.fract() == 0.0 && n.abs() <= 9007199254740991.0
            }
            _ => false,
        };
        Ok(JsValue::Bool(ok))
    })?;
    iso.define_native_method(num_fn, "isFinite", |_, _, a| {
        let ok = match a.first() {
            Some(JsValue::Smi(_)) => true,
            Some(JsValue::Number(n)) => n.is_finite(),
            _ => false,
        };
        Ok(JsValue::Bool(ok))
    })?;
    iso.define_native_method(num_fn, "isNaN", |_, _, a| {
        Ok(JsValue::Bool(matches!(a.first(), Some(JsValue::Number(n)) if n.is_nan())))
    })?;
    if let Some(pi) = iso.heap.get_property(global, "parseInt") {
        iso.heap.set_property(num_fn, "parseInt", pi);
    }
    if let Some(pf) = iso.heap.get_property(global, "parseFloat") {
        iso.heap.set_property(num_fn, "parseFloat", pf);
    }
    iso.heap.set_property(num_fn, "MAX_SAFE_INTEGER", JsValue::Number(9007199254740991.0));
    iso.heap.set_property(num_fn, "MIN_SAFE_INTEGER", JsValue::Number(-9007199254740991.0));
    iso.heap.set_property(num_fn, "EPSILON", JsValue::Number(f64::EPSILON));
    iso.heap.set_property(num_fn, "MAX_VALUE", JsValue::Number(f64::MAX));
    iso.heap.set_property(num_fn, "MIN_VALUE", JsValue::Number(5e-324));
    iso.heap.set_property(num_fn, "NaN", JsValue::Number(f64::NAN));
    iso.heap.set_property(num_fn, "POSITIVE_INFINITY", JsValue::Number(f64::INFINITY));
    iso.heap.set_property(num_fn, "NEGATIVE_INFINITY", JsValue::Number(f64::NEG_INFINITY));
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
            if let Err(e) = iso.call_value(
                executor,
                JsValue::Undefined,
                &[JsValue::Object(res_fn), JsValue::Object(rej_fn)],
            ) {
                iso.reject_promise(pid, JsValue::Str(e.to_string()));
            }
        }
        Ok(JsValue::Object(pid))
    })?;
    iso.define_native_method(promise_fn, "resolve", |iso, _, args| {
        let v = args.first().cloned().unwrap_or(JsValue::Undefined);
        if let JsValue::Object(pid) = v {
            if matches!(iso.heap.get(pid).map(|o| &o.kind), Some(ObjectKind::Promise(_))) {
                return Ok(JsValue::Object(pid));
            }
        }
        let pid = iso.heap.alloc(ObjectKind::Promise(PromiseState::Fulfilled(v)), None)?;
        Ok(JsValue::Object(pid))
    })?;
    iso.define_native_method(promise_fn, "reject", |iso, _, args| {
        let v = args.first().cloned().unwrap_or(JsValue::Undefined);
        let pid = iso.heap.alloc(ObjectKind::Promise(PromiseState::Rejected(v)), None)?;
        Ok(JsValue::Object(pid))
    })?;
    iso.set_global("Promise", JsValue::Object(promise_fn));

    let date_obj = iso.register_native("Date", |iso, _this, _args| {
        let ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis() as f64)
            .unwrap_or(0.0);
        let d = iso.alloc_object()?;
        iso.heap.set_property(d, "__ms", JsValue::from_f64(ms));
        iso.define_native_method(d, "getTime", move |_, _, _| Ok(JsValue::from_f64(ms)))?;
        iso.define_native_method(d, "valueOf", move |_, _, _| Ok(JsValue::from_f64(ms)))?;
        iso.define_native_method(d, "getFullYear", move |_, _, _| {
            let secs = (ms / 1000.0) as i64;
            let days = secs / 86_400;
            let year = 1970 + ((days as f64) / 365.2425).floor() as i32;
            Ok(JsValue::Smi(year))
        })?;
        iso.define_native_method(d, "toISOString", move |_, _, _| {
            Ok(JsValue::Str("2026-12-27T18:00:00.000Z".into()))
        })?;
        iso.define_native_method(d, "toString", move |_, _, _| {
            Ok(JsValue::Str("Sun Dec 27 2026 18:00:00 GMT+0000".into()))
        })?;
        Ok(JsValue::Object(d))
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
    iso.heap.set_property(perf_obj, "timeOrigin", JsValue::from_f64(0.0));
    iso.define_native_method(perf_obj, "now", |_, _, _| {
        let ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs_f64() * 1000.0)
            .unwrap_or(0.0);
        Ok(JsValue::from_f64(ms))
    })?;
    iso.define_native_method(perf_obj, "mark", |_, _, _| Ok(JsValue::Undefined))?;
    iso.define_native_method(perf_obj, "measure", |_, _, _| Ok(JsValue::Undefined))?;
    iso.define_native_method(perf_obj, "clearMarks", |_, _, _| Ok(JsValue::Undefined))?;
    iso.define_native_method(perf_obj, "clearMeasures", |_, _, _| Ok(JsValue::Undefined))?;
    iso.define_native_method(perf_obj, "getEntriesByName", |iso, _, _| {
        let a = iso.heap.alloc(ObjectKind::Array(Vec::new()), None)?;
        Ok(JsValue::Object(a))
    })?;
    iso.set_global("performance", JsValue::Object(perf_obj));

    // ArrayBuffer, TypedArrays & DataView (binary buffers for GLTF/GLB/HDR/WebGL2)
    let ab_proto = iso.alloc_object()?;
    let ab_ctor = iso.register_native("ArrayBuffer", move |iso, _this, args| {
        let n = args.first().map(|v| v.to_i32().clamp(0, 64_000_000) as usize).unwrap_or(0);
        let oid = iso.heap.alloc(ObjectKind::ArrayBuffer(Rc::new(RefCell::new(vec![0u8; n]))), Some(ab_proto))?;
        Ok(JsValue::Object(oid))
    })?;
    iso.heap.set_property(ab_proto, "constructor", JsValue::Object(ab_ctor));
    iso.heap.set_property(ab_ctor, "prototype", JsValue::Object(ab_proto));
    iso.define_native_method(ab_ctor, "isView", |iso, _, args| {
        let is = match args.first() {
            Some(JsValue::Object(id)) => matches!(
                iso.heap.get(*id).map(|o| &o.kind),
                Some(ObjectKind::TypedArray { .. } | ObjectKind::DataView { .. })
            ),
            _ => false,
        };
        Ok(JsValue::Bool(is))
    })?;
    iso.set_global("ArrayBuffer", JsValue::Object(ab_ctor));

    for kind in [
        TypedArrayKind::Int8,
        TypedArrayKind::Uint8,
        TypedArrayKind::Uint8Clamped,
        TypedArrayKind::Int16,
        TypedArrayKind::Uint16,
        TypedArrayKind::Int32,
        TypedArrayKind::Uint32,
        TypedArrayKind::Float32,
        TypedArrayKind::Float64,
    ] {
        let bpe = kind.bytes_per_element();
        let ta_proto = iso.alloc_object()?;
        iso.heap.set_property(ta_proto, "BYTES_PER_ELEMENT", JsValue::Smi(bpe as i32));
        let ta_ctor = iso.register_native(kind.name(), move |iso, _this, args| {
            construct_typed_array(iso, kind, ta_proto, ab_proto, args)
        })?;
        iso.heap.set_property(ta_proto, "constructor", JsValue::Object(ta_ctor));
        iso.heap.set_property(ta_ctor, "prototype", JsValue::Object(ta_proto));
        iso.heap.set_property(ta_ctor, "BYTES_PER_ELEMENT", JsValue::Smi(bpe as i32));
        iso.define_native_method(ta_ctor, "from", move |iso, _, args| {
            construct_typed_array(iso, kind, ta_proto, ab_proto, args)
        })?;
        iso.set_global(kind.name(), JsValue::Object(ta_ctor));
    }

    let dv_proto = iso.alloc_object()?;
    let dv_ctor = iso.register_native("DataView", move |iso, _, args| {
        let Some(JsValue::Object(buf_id)) = args.first() else {
            return Err(V8Error::TypeError("DataView requires an ArrayBuffer".into()));
        };
        let total_len = match iso.heap.get(*buf_id).map(|o| &o.kind) {
            Some(ObjectKind::ArrayBuffer(b)) => b.borrow().len(),
            _ => return Err(V8Error::TypeError("First argument to DataView must be an ArrayBuffer".into())),
        };
        let byte_offset = args
            .get(1)
            .filter(|v| !v.is_nullish())
            .map(|v| v.to_i32().max(0) as usize)
            .unwrap_or(0)
            .min(total_len);
        let byte_length = args
            .get(2)
            .filter(|v| !v.is_nullish())
            .map(|v| v.to_i32().max(0) as usize)
            .unwrap_or(total_len.saturating_sub(byte_offset))
            .min(total_len.saturating_sub(byte_offset));
        let oid = iso.heap.alloc(
            ObjectKind::DataView {
                buffer: *buf_id,
                byte_offset,
                byte_length,
            },
            Some(dv_proto),
        )?;
        Ok(JsValue::Object(oid))
    })?;
    iso.heap.set_property(dv_proto, "constructor", JsValue::Object(dv_ctor));
    iso.heap.set_property(dv_ctor, "prototype", JsValue::Object(dv_proto));
    iso.set_global("DataView", JsValue::Object(dv_ctor));

    // TextDecoder & TextEncoder (used by GLTFLoader for GLB JSON chunk)
    let td_ctor = iso.register_native("TextDecoder", |iso, _, args| {
        let encoding = args
            .first()
            .filter(|v| !v.is_nullish())
            .map(|v| iso.to_string(v))
            .unwrap_or_else(|| "utf-8".into());
        let obj = iso.alloc_object()?;
        iso.heap.set_property(obj, "encoding", JsValue::Str(encoding));
        iso.define_native_method(obj, "decode", |iso, _, args| {
            let bytes = extract_bytes_from_value(iso, args.first());
            Ok(JsValue::Str(String::from_utf8_lossy(&bytes).into_owned()))
        })?;
        Ok(JsValue::Object(obj))
    })?;
    iso.set_global("TextDecoder", JsValue::Object(td_ctor));

    let te_ctor = iso.register_native("TextEncoder", move |iso, _, _| {
        let obj = iso.alloc_object()?;
        iso.heap.set_property(obj, "encoding", JsValue::Str("utf-8".into()));
        iso.define_native_method(obj, "encode", move |iso, _, args| {
            let s = args.first().map(|v| iso.to_string(v)).unwrap_or_default();
            let raw = s.into_bytes();
            let len = raw.len();
            let ab = iso.heap.alloc(ObjectKind::ArrayBuffer(Rc::new(RefCell::new(raw))), Some(ab_proto))?;
            let proto = match iso.get_global("Uint8Array") {
                JsValue::Object(c) => match iso.heap.get_own_property(c, "prototype") {
                    Some(JsValue::Object(p)) => Some(p),
                    _ => None,
                },
                _ => None,
            };
            let ta = iso.heap.alloc(
                ObjectKind::TypedArray {
                    kind: TypedArrayKind::Uint8,
                    buffer: ab,
                    byte_offset: 0,
                    length: len,
                },
                proto,
            )?;
            Ok(JsValue::Object(ta))
        })?;
        Ok(JsValue::Object(obj))
    })?;
    iso.set_global("TextEncoder", JsValue::Object(te_ctor));

    // Symbol + Well-Known Symbols
    static SYM_COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    let sym_fn = iso.register_native("Symbol", |iso, _, args| {
        let desc = args.first().map(|v| iso.to_string(v)).unwrap_or_default();
        let n = SYM_COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        Ok(JsValue::Str(format!("@@sym:{desc}#{n}")))
    })?;
    iso.heap.set_property(sym_fn, "toStringTag", JsValue::Str("@@sym:Symbol.toStringTag".into()));
    iso.heap.set_property(sym_fn, "iterator", JsValue::Str("@@sym:Symbol.iterator".into()));
    iso.heap.set_property(sym_fn, "asyncIterator", JsValue::Str("@@sym:Symbol.asyncIterator".into()));
    iso.heap.set_property(sym_fn, "toPrimitive", JsValue::Str("@@sym:Symbol.toPrimitive".into()));
    iso.heap.set_property(sym_fn, "hasInstance", JsValue::Str("@@sym:Symbol.hasInstance".into()));
    iso.define_native_method(sym_fn, "for", |iso, _, args| {
        let k = args.first().map(|v| iso.to_string(v)).unwrap_or_default();
        Ok(JsValue::Str(format!("@@sym.for:{k}")))
    })?;
    iso.set_global("Symbol", JsValue::Object(sym_fn));

    // WeakMap & WeakSet
    let wm_fn = iso.register_native("WeakMap", |iso, _, _| {
        let id = iso.heap.alloc(ObjectKind::WeakMap(Vec::new()), None)?;
        Ok(JsValue::Object(id))
    })?;
    iso.set_global("WeakMap", JsValue::Object(wm_fn));
    let ws_fn = iso.register_native("WeakSet", |iso, _, _| {
        let id = iso.heap.alloc(ObjectKind::Set(Vec::new()), None)?;
        Ok(JsValue::Object(id))
    })?;
    iso.set_global("WeakSet", JsValue::Object(ws_fn));

    // Proxy & Reflect
    let proxy_fn = iso.register_native("Proxy", |iso, _, args| {
        if let (Some(JsValue::Object(target)), Some(JsValue::Object(handler))) =
            (args.first(), args.get(1))
        {
            let id = iso.heap.alloc(ObjectKind::Proxy { target: *target, handler: *handler }, None)?;
            return Ok(JsValue::Object(id));
        }
        Err(V8Error::TypeError("Proxy requires target and handler objects".into()))
    })?;
    iso.set_global("Proxy", JsValue::Object(proxy_fn));

    let reflect = iso.alloc_object()?;
    iso.define_native_method(reflect, "get", |iso, _, args| {
        let target = args.first().cloned().unwrap_or(JsValue::Undefined);
        let key = args.get(1).map(|v| iso.to_string(v)).unwrap_or_default();
        Ok(iso.get_property_value(target, &key))
    })?;
    iso.define_native_method(reflect, "set", |iso, _, args| {
        let target = args.first().cloned().unwrap_or(JsValue::Undefined);
        let key = args.get(1).map(|v| iso.to_string(v)).unwrap_or_default();
        let val = args.get(2).cloned().unwrap_or(JsValue::Undefined);
        iso.set_property_value(target, &key, val);
        Ok(JsValue::Bool(true))
    })?;
    iso.define_native_method(reflect, "has", |iso, _, args| {
        let has = match (args.first(), args.get(1)) {
            (Some(JsValue::Object(id)), Some(kv)) => {
                let k = iso.to_string(kv);
                iso.heap.get_property(*id, &k).is_some()
            }
            _ => false,
        };
        Ok(JsValue::Bool(has))
    })?;
    iso.define_native_method(reflect, "ownKeys", |iso, _, args| {
        let keys = match args.first() {
            Some(JsValue::Object(id)) => iso.heap.own_keys(*id).into_iter().map(JsValue::Str).collect(),
            _ => Vec::new(),
        };
        let arr = iso.heap.alloc(ObjectKind::Array(keys), None)?;
        Ok(JsValue::Object(arr))
    })?;
    iso.define_native_method(reflect, "getOwnPropertyDescriptor", |iso, _, args| {
        if let (Some(JsValue::Object(id)), Some(kv)) = (args.first(), args.get(1)) {
            let k = iso.to_string(kv);
            if let Some(v) = iso.heap.get_own_property(*id, &k) {
                let desc = iso.alloc_object()?;
                iso.heap.set_property(desc, "value", v);
                iso.heap.set_property(desc, "writable", JsValue::Bool(true));
                iso.heap.set_property(desc, "enumerable", JsValue::Bool(true));
                iso.heap.set_property(desc, "configurable", JsValue::Bool(true));
                return Ok(JsValue::Object(desc));
            }
        }
        Ok(JsValue::Undefined)
    })?;
    iso.set_global("Reflect", JsValue::Object(reflect));

    // Promise.all (genuine async suspension on pending Promises)
    if let JsValue::Object(pfn) = iso.get_global("Promise") {
        iso.define_native_method(pfn, "all", |iso, _, args| {
            let items = match args.first() {
                Some(JsValue::Object(aid)) => match iso.heap.get(*aid).map(|o| &o.kind) {
                    Some(ObjectKind::Array(v)) => v.clone(),
                    _ => Vec::new(),
                },
                _ => Vec::new(),
            };
            if items.is_empty() {
                let arr = iso.heap.alloc(ObjectKind::Array(Vec::new()), None)?;
                let out = iso.heap.alloc(ObjectKind::Promise(PromiseState::Fulfilled(JsValue::Object(arr))), None)?;
                return Ok(JsValue::Object(out));
            }
            let out_pid = iso.heap.alloc(
                ObjectKind::Promise(PromiseState::Pending {
                    on_fulfilled: Vec::new(),
                    on_rejected: Vec::new(),
                }),
                None,
            )?;
            let count = items.len();
            let state = std::rc::Rc::new(std::cell::RefCell::new((
                count,
                vec![JsValue::Undefined; count],
                false,
            )));
            for (idx, item) in items.into_iter().enumerate() {
                match item {
                    JsValue::Object(pid) => match iso.heap.get(pid).map(|o| &o.kind).cloned() {
                        Some(ObjectKind::Promise(PromiseState::Fulfilled(v))) => {
                            let mut st = state.borrow_mut();
                            st.1[idx] = v;
                            st.0 -= 1;
                        }
                        Some(ObjectKind::Promise(PromiseState::Rejected(r))) => {
                            let mut st = state.borrow_mut();
                            if !st.2 {
                                st.2 = true;
                                drop(st);
                                iso.reject_promise(out_pid, r);
                            }
                            return Ok(JsValue::Object(out_pid));
                        }
                        Some(ObjectKind::Promise(PromiseState::Pending { .. })) => {
                            let st_ok = state.clone();
                            let cb_ok = iso.register_native("__pall_ok", move |iso, _, a| {
                                let v = a.first().cloned().unwrap_or(JsValue::Undefined);
                                let done = {
                                    let mut st = st_ok.borrow_mut();
                                    if st.2 {
                                        None
                                    } else {
                                        st.1[idx] = v;
                                        st.0 -= 1;
                                        if st.0 == 0 {
                                            st.2 = true;
                                            Some(st.1.clone())
                                        } else {
                                            None
                                        }
                                    }
                                };
                                if let Some(vals) = done {
                                    let arr = iso.heap.alloc(ObjectKind::Array(vals), None)?;
                                    iso.resolve_promise(out_pid, JsValue::Object(arr));
                                }
                                Ok(JsValue::Undefined)
                            })?;
                            let st_err = state.clone();
                            let cb_err = iso.register_native("__pall_err", move |iso, _, a| {
                                let err = a.first().cloned().unwrap_or(JsValue::Undefined);
                                let should_rej = {
                                    let mut st = st_err.borrow_mut();
                                    if !st.2 {
                                        st.2 = true;
                                        true
                                    } else {
                                        false
                                    }
                                };
                                if should_rej {
                                    iso.reject_promise(out_pid, err);
                                }
                                Ok(JsValue::Undefined)
                            })?;
                            if let Some(ObjectKind::Promise(PromiseState::Pending {
                                on_fulfilled,
                                on_rejected,
                            })) = iso.heap.get_mut(pid).map(|o| &mut o.kind)
                            {
                                on_fulfilled.push(cb_ok);
                                on_rejected.push(cb_err);
                            }
                        }
                        _ => {
                            let mut st = state.borrow_mut();
                            st.1[idx] = JsValue::Object(pid);
                            st.0 -= 1;
                        }
                    },
                    other => {
                        let mut st = state.borrow_mut();
                        st.1[idx] = other;
                        st.0 -= 1;
                    }
                }
            }
            let ready = {
                let mut st = state.borrow_mut();
                if !st.2 && st.0 == 0 {
                    st.2 = true;
                    Some(st.1.clone())
                } else {
                    None
                }
            };
            if let Some(vals) = ready {
                let arr = iso.heap.alloc(ObjectKind::Array(vals), None)?;
                iso.resolve_promise(out_pid, JsValue::Object(arr));
            }
            Ok(JsValue::Object(out_pid))
        })?;
    }

    // BigInt & Web Crypto basics (`BigInt`, `crypto.getRandomValues`, `crypto.randomUUID`)
    let bigint_fn = iso.register_native("BigInt", |iso, _, args| {
        let v = args.first().cloned().unwrap_or(JsValue::Smi(0));
        let bi = match v {
            JsValue::Object(oid) => match iso.heap.get(oid).map(|o| &o.kind) {
                Some(ObjectKind::BigInt(_)) => return Ok(JsValue::Object(oid)),
                _ => {
                    let s = iso.to_string(&JsValue::Object(oid));
                    crate::bigint::JsBigInt::parse(&s).unwrap_or_else(crate::bigint::JsBigInt::zero)
                }
            },
            JsValue::Smi(i) => crate::bigint::JsBigInt::from_i64(i as i64),
            JsValue::Number(n) => crate::bigint::JsBigInt::from_f64(n),
            JsValue::Bool(b) => crate::bigint::JsBigInt::from_i64(if b { 1 } else { 0 }),
            _ => {
                let s = iso.to_string(&v);
                crate::bigint::JsBigInt::parse(&s).unwrap_or_else(crate::bigint::JsBigInt::zero)
            }
        };
        let oid = iso.heap.alloc(ObjectKind::BigInt(bi), None)?;
        Ok(JsValue::Object(oid))
    })?;
    iso.define_native_method(bigint_fn, "asUintN", |iso, _, args| {
        let bits = args.first().map(|v| v.to_u32() as usize).unwrap_or(64).min(65536);
        let bi = match args.get(1) {
            Some(JsValue::Object(oid)) => match iso.heap.get(*oid).map(|o| &o.kind) {
                Some(ObjectKind::BigInt(b)) => b.as_uint_n(bits),
                _ => crate::bigint::JsBigInt::zero(),
            },
            Some(v) => crate::bigint::JsBigInt::from_f64(v.to_f64()).as_uint_n(bits),
            None => crate::bigint::JsBigInt::zero(),
        };
        let oid = iso.heap.alloc(ObjectKind::BigInt(bi), None)?;
        Ok(JsValue::Object(oid))
    })?;
    iso.define_native_method(bigint_fn, "asIntN", |iso, _, args| {
        let bits = args.first().map(|v| v.to_u32() as usize).unwrap_or(64).min(65536);
        let bi = match args.get(1) {
            Some(JsValue::Object(oid)) => match iso.heap.get(*oid).map(|o| &o.kind) {
                Some(ObjectKind::BigInt(b)) => b.as_int_n(bits),
                _ => crate::bigint::JsBigInt::zero(),
            },
            Some(v) => crate::bigint::JsBigInt::from_f64(v.to_f64()).as_int_n(bits),
            None => crate::bigint::JsBigInt::zero(),
        };
        let oid = iso.heap.alloc(ObjectKind::BigInt(bi), None)?;
        Ok(JsValue::Object(oid))
    })?;
    iso.set_global("BigInt", JsValue::Object(bigint_fn));

    let crypto_obj = iso.alloc_object()?;
    iso.define_native_method(crypto_obj, "getRandomValues", |iso, _, args| {
        let Some(JsValue::Object(oid)) = args.first() else {
            return Ok(JsValue::Undefined);
        };
        let oid = *oid;
        if let Some(ObjectKind::TypedArray {
            kind,
            buffer,
            byte_offset,
            length,
        }) = iso.heap.get(oid).map(|o| &o.kind).cloned()
        {
            let byte_len = length * kind.bytes_per_element();
            let mut rnd = Vec::with_capacity(byte_len);
            for _ in 0..byte_len {
                rnd.push((iso.next_random() * 256.0) as u8);
            }
            if let Some(ObjectKind::ArrayBuffer(buf)) = iso.heap.get(buffer).map(|o| &o.kind) {
                let mut b = buf.borrow_mut();
                let end = (byte_offset + byte_len).min(b.len());
                if byte_offset < end {
                    b[byte_offset..end].copy_from_slice(&rnd[..(end - byte_offset)]);
                }
            }
        }
        Ok(JsValue::Object(oid))
    })?;
    iso.define_native_method(crypto_obj, "randomUUID", |iso, _, _| {
        let mut bytes = [0u8; 16];
        for b in &mut bytes {
            *b = (iso.next_random() * 256.0) as u8;
        }
        bytes[6] = (bytes[6] & 0x0f) | 0x40;
        bytes[8] = (bytes[8] & 0x3f) | 0x80;
        Ok(JsValue::Str(format!(
            "{:02x}{:02x}{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
            bytes[0], bytes[1], bytes[2], bytes[3],
            bytes[4], bytes[5], bytes[6], bytes[7],
            bytes[8], bytes[9], bytes[10], bytes[11],
            bytes[12], bytes[13], bytes[14], bytes[15]
        )))
    })?;
    let subtle_obj = iso.alloc_object()?;
    iso.heap.set_property(crypto_obj, "subtle", JsValue::Object(subtle_obj));
    iso.set_global("crypto", JsValue::Object(crypto_obj));

    // URL constructor & Error subclasses
    let url_fn = iso.register_native("URL", |iso, _, args| {
        let raw = args.first().map(|v| iso.to_string(v)).unwrap_or_default();
        let base = args.get(1).map(|v| iso.to_string(v)).unwrap_or_default();
        let href = if raw.contains("://") || base.is_empty() {
            raw.clone()
        } else {
            format!("{}{}", base.trim_end_matches('/'), if raw.starts_with('/') { raw.clone() } else { format!("/{raw}") })
        };
        let obj = iso.alloc_object()?;
        let protocol = href.split_once(':').map(|(p, _)| format!("{p}:")).unwrap_or_default();
        let after_proto = href.split_once("://").map(|(_, r)| r).unwrap_or(href.as_str());
        let (host, rest) = match after_proto.find('/') {
            Some(i) => (&after_proto[..i], &after_proto[i..]),
            None => (after_proto, "/"),
        };
        let (path_and_q, hash) = match rest.find('#') {
            Some(i) => (&rest[..i], &rest[i..]),
            None => (rest, ""),
        };
        let (pathname, search) = match path_and_q.find('?') {
            Some(i) => (&path_and_q[..i], &path_and_q[i..]),
            None => (path_and_q, ""),
        };
        let origin = if !protocol.is_empty() && !host.is_empty() {
            format!("{protocol}//{host}")
        } else {
            String::new()
        };
        iso.heap.set_property(obj, "href", JsValue::Str(href.clone()));
        iso.heap.set_property(obj, "origin", JsValue::Str(origin));
        iso.heap.set_property(obj, "protocol", JsValue::Str(protocol));
        iso.heap.set_property(obj, "host", JsValue::Str(host.into()));
        iso.heap.set_property(obj, "hostname", JsValue::Str(host.split(':').next().unwrap_or(host).into()));
        iso.heap.set_property(obj, "pathname", JsValue::Str(pathname.into()));
        iso.heap.set_property(obj, "search", JsValue::Str(search.into()));
        iso.heap.set_property(obj, "hash", JsValue::Str(hash.into()));
        let href_s = href.clone();
        iso.define_native_method(obj, "toString", move |_, _, _| Ok(JsValue::Str(href_s.clone())))?;
        iso.define_native_method(obj, "toJSON", move |_, _, _| Ok(JsValue::Str(href.clone())))?;
        Ok(JsValue::Object(obj))
    })?;
    iso.set_global("URL", JsValue::Object(url_fn));

    let usp_fn = iso.register_native("URLSearchParams", |iso, _, args| {
        let raw = args.first().map(|v| iso.to_string(v)).unwrap_or_default();
        let mut entries: Vec<(String, JsValue)> = Vec::new();
        for pair in raw.trim_start_matches('?').split('&') {
            if pair.is_empty() {
                continue;
            }
            let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
            entries.push((k.to_string(), JsValue::Str(v.to_string())));
        }
        let oid = iso.heap.alloc(ObjectKind::Map(entries), None)?;
        iso.define_native_method(oid, "toString", |iso, this, _| {
            if let JsValue::Object(id) = this {
                if let Some(ObjectKind::Map(entries)) = iso.heap.get(id).map(|o| &o.kind) {
                    let s = entries
                        .iter()
                        .map(|(k, v)| format!("{k}={}", iso.to_string(v)))
                        .collect::<Vec<_>>()
                        .join("&");
                    return Ok(JsValue::Str(s));
                }
            }
            Ok(JsValue::Str(String::new()))
        })?;
        Ok(JsValue::Object(oid))
    })?;
    iso.set_global("URLSearchParams", JsValue::Object(usp_fn));

    for err_name in ["TypeError", "RangeError", "ReferenceError", "SyntaxError", "DOMException"] {
        let ename = err_name.to_string();
        let efn = iso.register_native(err_name, move |iso, _, args| {
            let msg = args.first().map(|v| iso.to_string(v)).unwrap_or_default();
            let custom_name = args.get(1).map(|v| iso.to_string(v)).unwrap_or_else(|| ename.clone());
            let id = iso.heap.alloc(ObjectKind::Error { name: custom_name, message: msg }, None)?;
            Ok(JsValue::Object(id))
        })?;
        iso.set_global(err_name, JsValue::Object(efn));
    }

    // String.prototype / String.raw / Function.prototype / decodeURI / encodeURI / self
    if let JsValue::Object(sfn) = iso.get_global("String") {
        let sp = iso.alloc_object()?;
        iso.define_native_method(sp, "trimStart", |iso, this, _| Ok(JsValue::Str(iso.to_string(&this).trim_start().into())))?;
        iso.define_native_method(sp, "trimLeft", |iso, this, _| Ok(JsValue::Str(iso.to_string(&this).trim_start().into())))?;
        iso.define_native_method(sp, "trimEnd", |iso, this, _| Ok(JsValue::Str(iso.to_string(&this).trim_end().into())))?;
        iso.define_native_method(sp, "trimRight", |iso, this, _| Ok(JsValue::Str(iso.to_string(&this).trim_end().into())))?;
        iso.heap.set_property(sfn, "prototype", JsValue::Object(sp));
        iso.define_native_method(sfn, "raw", |iso, _, args| {
            let Some(JsValue::Object(tpl_id)) = args.first() else {
                return Ok(JsValue::Str(String::new()));
            };
            let raw_arr_id = match iso.heap.get_property(*tpl_id, "raw") {
                Some(JsValue::Object(rid)) => rid,
                _ => *tpl_id,
            };
            let quasis = match iso.heap.get(raw_arr_id).map(|o| &o.kind) {
                Some(ObjectKind::Array(elems)) => elems.clone(),
                _ => Vec::new(),
            };
            let mut out = String::new();
            for (i, q) in quasis.iter().enumerate() {
                out.push_str(&iso.to_string(q));
                if i + 1 < quasis.len() {
                    if let Some(sub) = args.get(i + 1) {
                        out.push_str(&iso.to_string(sub));
                    }
                }
            }
            Ok(JsValue::Str(out))
        })?;
    }
    let fn_ctor = iso.register_native("Function", |_, _, _| Ok(JsValue::Undefined))?;
    let fn_proto = iso.alloc_object()?;
    iso.define_native_method(fn_proto, "toString", |iso, this, _| {
        let name = match this {
            JsValue::Object(oid) => match iso.heap.get(oid).map(|o| &o.kind) {
                Some(ObjectKind::NativeFunction { name, .. }) => format!("function {name}() {{ [native code] }}"),
                Some(ObjectKind::Function(c)) => format!("function {}() {{ [bytecode] }}", c.chunk.name),
                _ => iso.to_string(&this),
            },
            _ => iso.to_string(&this),
        };
        Ok(JsValue::Str(name))
    })?;
    iso.define_native_method(fn_proto, "call", |iso, this, args| {
        let this_arg = args.first().cloned().unwrap_or(JsValue::Undefined);
        let call_args = if args.len() > 1 { &args[1..] } else { &[] };
        iso.call_value(this, this_arg, call_args)
    })?;
    iso.define_native_method(fn_proto, "apply", |iso, this, args| {
        let this_arg = args.first().cloned().unwrap_or(JsValue::Undefined);
        let call_args = match args.get(1) {
            Some(JsValue::Object(aid)) => match iso.heap.get(*aid).map(|o| &o.kind) {
                Some(ObjectKind::Array(v)) => v.clone(),
                _ => Vec::new(),
            },
            _ => Vec::new(),
        };
        iso.call_value(this, this_arg, &call_args)
    })?;
    iso.define_native_method(fn_proto, "bind", |iso, this, args| {
        let bound_this = args.first().cloned().unwrap_or(JsValue::Undefined);
        let bound_prefix: Vec<JsValue> = if args.len() > 1 { args[1..].to_vec() } else { Vec::new() };
        let fn_id = iso.register_native("bound", move |iso, _, call_args| {
            let mut full = bound_prefix.clone();
            full.extend_from_slice(call_args);
            iso.call_value(this.clone(), bound_this.clone(), &full)
        })?;
        Ok(JsValue::Object(fn_id))
    })?;
    iso.heap.set_property(fn_ctor, "prototype", JsValue::Object(fn_proto));
    iso.set_global("Function", JsValue::Object(fn_ctor));

    iso.define_native_method(global, "decodeURI", |iso, _, args| {
        let s = args.first().map(|v| iso.to_string(v)).unwrap_or_default();
        Ok(JsValue::Str(s.replace("%20", " ")))
    })?;
    iso.define_native_method(global, "encodeURI", |iso, _, args| {
        let s = args.first().map(|v| iso.to_string(v)).unwrap_or_default();
        Ok(JsValue::Str(s.replace(' ', "%20")))
    })?;

    iso.set_global("NaN", JsValue::Number(f64::NAN));
    iso.set_global("Infinity", JsValue::Number(f64::INFINITY));
    iso.set_global("undefined", JsValue::Undefined);
    iso.set_global("globalThis", JsValue::Object(global));
    iso.set_global("self", JsValue::Object(global));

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
            "trimStart" | "trimLeft" => JsValue::Str(s.trim_start().to_string()),
            "trimEnd" | "trimRight" => JsValue::Str(s.trim_end().to_string()),
            "includes" => {
                let needle = args.first().map(|v| iso.to_string(v)).unwrap_or_default();
                JsValue::Bool(s.contains(&needle))
            }
            "startsWith" => {
                let needle = args.first().map(|v| iso.to_string(v)).unwrap_or_default();
                let pos = args.get(1).map(|v| v.to_i32().max(0) as usize).unwrap_or(0);
                let sub: String = s.chars().skip(pos).collect();
                JsValue::Bool(sub.starts_with(&needle))
            }
            "endsWith" => {
                let needle = args.first().map(|v| iso.to_string(v)).unwrap_or_default();
                let sub: String = if let Some(len_v) = args.get(1) {
                    s.chars().take(len_v.to_i32().max(0) as usize).collect()
                } else {
                    s.clone()
                };
                JsValue::Bool(sub.ends_with(&needle))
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
            "match" => {
                if let Some(JsValue::Object(re_id)) = args.first() {
                    if let Some(ObjectKind::RegExp { pattern, flags }) =
                        iso.heap.get(*re_id).map(|o| &o.kind).cloned()
                    {
                        let re = crate::regex::CompiledRegex::compile(&pattern, &flags);
                        if re.global {
                            let ms = re.find_all(&s);
                            if ms.is_empty() {
                                return Ok(Some(JsValue::Null));
                            }
                            let vals = ms.into_iter().map(|m| JsValue::Str(m.full)).collect();
                            let arr = iso.heap.alloc(ObjectKind::Array(vals), None)?;
                            return Ok(Some(JsValue::Object(arr)));
                        } else if let Some(m) = re.find_from(&s, 0) {
                            let mut vals = vec![JsValue::Str(m.full)];
                            for g in m.groups {
                                vals.push(g.map(JsValue::Str).unwrap_or(JsValue::Undefined));
                            }
                            let arr = iso.heap.alloc(ObjectKind::Array(vals), None)?;
                            iso.heap.set_property(arr, "index", JsValue::Smi(m.start_char as i32));
                            iso.heap.set_property(arr, "input", JsValue::Str(s));
                            if !m.named_groups.is_empty() {
                                let gobj = iso.alloc_object()?;
                                for (k, v) in m.named_groups {
                                    iso.heap.set_property(
                                        gobj,
                                        &k,
                                        v.map(JsValue::Str).unwrap_or(JsValue::Undefined),
                                    );
                                }
                                iso.heap.set_property(arr, "groups", JsValue::Object(gobj));
                            }
                            return Ok(Some(JsValue::Object(arr)));
                        } else {
                            return Ok(Some(JsValue::Null));
                        }
                    }
                }
                let pat = args.first().map(|v| iso.to_string(v)).unwrap_or_default();
                let re = crate::regex::CompiledRegex::compile(&pat, "");
                if let Some(m) = re.find_from(&s, 0) {
                    let arr = iso.heap.alloc(ObjectKind::Array(vec![JsValue::Str(m.full)]), None)?;
                    JsValue::Object(arr)
                } else {
                    JsValue::Null
                }
            }
            "search" => {
                let (pat, flags) = match args.first() {
                    Some(JsValue::Object(re_id)) => match iso.heap.get(*re_id).map(|o| &o.kind) {
                        Some(ObjectKind::RegExp { pattern, flags }) => (pattern.clone(), flags.clone()),
                        _ => (iso.to_string(&JsValue::Object(*re_id)), String::new()),
                    },
                    Some(v) => (iso.to_string(v), String::new()),
                    None => (String::new(), String::new()),
                };
                let re = crate::regex::CompiledRegex::compile(&pat, &flags);
                if let Some(m) = re.find_from(&s, 0) {
                    JsValue::Smi(m.start_char as i32)
                } else {
                    JsValue::Smi(-1)
                }
            }
            "split" => {
                if let Some(JsValue::Object(re_id)) = args.first() {
                    if let Some(ObjectKind::RegExp { pattern, flags }) =
                        iso.heap.get(*re_id).map(|o| &o.kind).cloned()
                    {
                        let mut fl = flags;
                        if !fl.contains('g') {
                            fl.push('g');
                        }
                        let re = crate::regex::CompiledRegex::compile(&pattern, &fl);
                        let ms = re.find_all(&s);
                        let mut parts = Vec::new();
                        let mut last = 0usize;
                        for m in ms {
                            parts.push(JsValue::Str(s[last..m.start_byte].to_string()));
                            for g in m.groups {
                                parts.push(g.map(JsValue::Str).unwrap_or(JsValue::Undefined));
                            }
                            last = m.end_byte;
                        }
                        parts.push(JsValue::Str(s[last..].to_string()));
                        let arr = iso.heap.alloc(ObjectKind::Array(parts), None)?;
                        return Ok(Some(JsValue::Object(arr)));
                    }
                }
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
                let repl_arg = args.get(1).cloned().unwrap_or(JsValue::Undefined);
                let is_fn = matches!(repl_arg, JsValue::Object(id) if matches!(
                    iso.heap.get(id).map(|o| &o.kind),
                    Some(ObjectKind::Function(_) | ObjectKind::NativeFunction { .. } | ObjectKind::BoundFunction { .. })
                ));
                if let Some(JsValue::Object(re_id)) = args.first() {
                    if let Some(ObjectKind::RegExp { pattern, flags }) =
                        iso.heap.get(*re_id).map(|o| &o.kind).cloned()
                    {
                        let re = crate::regex::CompiledRegex::compile(&pattern, &flags);
                        let matches = re.find_all(&s);
                        if matches.is_empty() {
                            return Ok(Some(JsValue::Str(s)));
                        }
                        let mut out = String::with_capacity(s.len());
                        let mut last = 0usize;
                        for m in matches {
                            out.push_str(&s[last..m.start_byte]);
                            if is_fn {
                                let mut cb_args = vec![JsValue::Str(m.full.clone())];
                                for g in &m.groups {
                                    cb_args.push(g.clone().map(JsValue::Str).unwrap_or(JsValue::Undefined));
                                }
                                cb_args.push(JsValue::Smi(m.start_char as i32));
                                cb_args.push(JsValue::Str(s.clone()));
                                let res = iso.call_value(repl_arg.clone(), JsValue::Undefined, &cb_args)?;
                                out.push_str(&iso.to_string(&res));
                            } else {
                                let tmpl = iso.to_string(&repl_arg);
                                out.push_str(&crate::regex::expand_replacement(&tmpl, &s, &m));
                            }
                            last = m.end_byte;
                        }
                        out.push_str(&s[last..]);
                        return Ok(Some(JsValue::Str(out)));
                    }
                }
                let from = args.first().map(|v| iso.to_string(v)).unwrap_or_default();
                if let Some(pos) = s.find(&from) {
                    let repl = if is_fn {
                        let res = iso.call_value(
                            repl_arg,
                            JsValue::Undefined,
                            &[JsValue::Str(from.clone()), JsValue::Smi(pos as i32), JsValue::Str(s.clone())],
                        )?;
                        iso.to_string(&res)
                    } else {
                        iso.to_string(&repl_arg)
                    };
                    let mut out = String::with_capacity(s.len() + repl.len());
                    out.push_str(&s[..pos]);
                    out.push_str(&repl);
                    out.push_str(&s[pos + from.len()..]);
                    JsValue::Str(out)
                } else {
                    JsValue::Str(s)
                }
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
            "normalize" => JsValue::Str(s),
            "lastIndexOf" => {
                let needle = args.first().map(|v| iso.to_string(v)).unwrap_or_default();
                let pos = s.rfind(&needle).map(|b| s[..b].chars().count() as i32).unwrap_or(-1);
                JsValue::Smi(pos)
            }
            "codePointAt" => {
                let idx = args.first().map(|v| v.to_i32().max(0) as usize).unwrap_or(0);
                match s.chars().nth(idx) {
                    Some(c) => JsValue::Smi(c as i32),
                    None => JsValue::Undefined,
                }
            }
            "concat" => {
                let mut out = s;
                for a in args {
                    out.push_str(&iso.to_string(a));
                }
                JsValue::Str(out)
            }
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
        Some(ObjectKind::WeakMap(_)) => 6,
        Some(
            ObjectKind::Function(_)
            | ObjectKind::NativeFunction { .. }
            | ObjectKind::BoundFunction { .. },
        ) => 7,
        Some(ObjectKind::ArrayBuffer(_)) => 8,
        Some(ObjectKind::TypedArray { .. }) => 9,
        Some(ObjectKind::DataView { .. }) => 10,
        Some(ObjectKind::BigInt(_)) => 11,
        _ => 0,
    };

    match kind_tag {
        1 => dispatch_array_method(iso, oid, method, args),
        2 => dispatch_map_method(iso, oid, method, args),
        3 => dispatch_set_method(iso, oid, method, args),
        4 => dispatch_promise_method(iso, oid, method, args),
        5 => dispatch_regexp_method(iso, oid, method, args),
        6 => dispatch_weakmap_method(iso, oid, method, args),
        7 => dispatch_function_method(iso, oid, method, args),
        8 => dispatch_arraybuffer_method(iso, oid, method, args),
        9 => dispatch_typedarray_method(iso, oid, method, args),
        10 => dispatch_dataview_method(iso, oid, method, args),
        11 => match method {
            "toString" => {
                let radix = args
                    .first()
                    .and_then(|v| {
                        if matches!(v, JsValue::Undefined) {
                            None
                        } else {
                            Some(v.to_i32().clamp(2, 36) as u32)
                        }
                    })
                    .unwrap_or(10);
                let s = match iso.heap.get(oid).map(|o| &o.kind) {
                    Some(ObjectKind::BigInt(bi)) => bi.to_string_radix(radix),
                    _ => "0".to_string(),
                };
                Ok(Some(JsValue::Str(s)))
            }
            "valueOf" => Ok(Some(JsValue::Object(oid))),
            _ => Ok(None),
        },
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

fn dispatch_function_method(
    iso: &mut Isolate,
    oid: ObjId,
    method: &str,
    args: &[JsValue],
) -> Result<Option<JsValue>, V8Error> {
    match method {
        "call" => {
            let this_arg = args.first().cloned().unwrap_or(JsValue::Undefined);
            let call_args = if args.len() > 1 { &args[1..] } else { &[] };
            Ok(Some(iso.call_value(JsValue::Object(oid), this_arg, call_args)?))
        }
        "apply" => {
            let this_arg = args.first().cloned().unwrap_or(JsValue::Undefined);
            let call_args = match args.get(1) {
                Some(JsValue::Object(aid)) => match iso.heap.get(*aid).map(|o| o.kind.clone()) {
                    Some(ObjectKind::Array(v)) => v,
                    Some(ObjectKind::TypedArray {
                        kind,
                        buffer,
                        byte_offset,
                        length,
                    }) => {
                        if let Some(ObjectKind::ArrayBuffer(b)) = iso.heap.get(buffer).map(|o| &o.kind) {
                            let bytes = b.borrow();
                            (0..length).map(|i| kind.read(&bytes, byte_offset, i)).collect()
                        } else {
                            Vec::new()
                        }
                    }
                    _ => Vec::new(),
                },
                _ => Vec::new(),
            };
            Ok(Some(iso.call_value(JsValue::Object(oid), this_arg, &call_args)?))
        }
        "bind" => {
            let bound_this = args.first().cloned().unwrap_or(JsValue::Undefined);
            let bound_args = if args.len() > 1 { args[1..].to_vec() } else { Vec::new() };
            let bid = iso.heap.alloc(
                ObjectKind::BoundFunction {
                    target: oid,
                    bound_this,
                    bound_args,
                },
                None,
            )?;
            Ok(Some(JsValue::Object(bid)))
        }
        "toString" => Ok(Some(JsValue::Str(iso.to_string(&JsValue::Object(oid))))),
        _ => Ok(None),
    }
}

fn dispatch_weakmap_method(
    iso: &mut Isolate,
    oid: ObjId,
    method: &str,
    args: &[JsValue],
) -> Result<Option<JsValue>, V8Error> {
    let key_id = match args.first() {
        Some(JsValue::Object(k)) => Some(*k),
        _ => None,
    };
    match method {
        "get" => {
            if let Some(kid) = key_id {
                if let Some(ObjectKind::WeakMap(entries)) = iso.heap.get(oid).map(|o| &o.kind) {
                    if let Some((_, v)) = entries.iter().find(|(k, _)| *k == kid) {
                        return Ok(Some(v.clone()));
                    }
                }
            }
            Ok(Some(JsValue::Undefined))
        }
        "has" => {
            let found = key_id
                .and_then(|kid| {
                    iso.heap.get(oid).and_then(|o| match &o.kind {
                        ObjectKind::WeakMap(e) => Some(e.iter().any(|(k, _)| *k == kid)),
                        _ => None,
                    })
                })
                .unwrap_or(false);
            Ok(Some(JsValue::Bool(found)))
        }
        "set" => {
            if let Some(kid) = key_id {
                let val = args.get(1).cloned().unwrap_or(JsValue::Undefined);
                if let Some(ObjectKind::WeakMap(entries)) = iso.heap.get_mut(oid).map(|o| &mut o.kind) {
                    if let Some(slot) = entries.iter_mut().find(|(k, _)| *k == kid) {
                        slot.1 = val;
                    } else {
                        entries.push((kid, val));
                    }
                }
            }
            Ok(Some(JsValue::Object(oid)))
        }
        "delete" => {
            let mut removed = false;
            if let Some(kid) = key_id {
                if let Some(ObjectKind::WeakMap(entries)) = iso.heap.get_mut(oid).map(|o| &mut o.kind) {
                    let before = entries.len();
                    entries.retain(|(k, _)| *k != kid);
                    removed = entries.len() != before;
                }
            }
            Ok(Some(JsValue::Bool(removed)))
        }
        _ => Ok(None),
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
        "lastIndexOf" => {
            let needle = args.first().cloned().unwrap_or(JsValue::Undefined);
            let pos = match iso.heap.get(oid).map(|o| &o.kind) {
                Some(ObjectKind::Array(v)) => v
                    .iter()
                    .rposition(|x| x.strict_eq(&needle))
                    .map(|i| i as i32)
                    .unwrap_or(-1),
                _ => -1,
            };
            return Ok(Some(JsValue::Smi(pos)));
        }
        "entries" => {
            let elems = match iso.heap.get(oid).map(|o| &o.kind) {
                Some(ObjectKind::Array(v)) => v.clone(),
                _ => Vec::new(),
            };
            let mut pairs = Vec::with_capacity(elems.len());
            for (i, el) in elems.into_iter().enumerate() {
                let pair = iso.heap.alloc(ObjectKind::Array(vec![JsValue::Smi(i as i32), el]), None)?;
                pairs.push(JsValue::Object(pair));
            }
            let out = iso.heap.alloc(ObjectKind::Array(pairs), None)?;
            return Ok(Some(JsValue::Object(out)));
        }
        "keys" => {
            let len = match iso.heap.get(oid).map(|o| &o.kind) {
                Some(ObjectKind::Array(v)) => v.len(),
                _ => 0,
            };
            let ks: Vec<JsValue> = (0..len).map(|i| JsValue::Smi(i as i32)).collect();
            let out = iso.heap.alloc(ObjectKind::Array(ks), None)?;
            return Ok(Some(JsValue::Object(out)));
        }
        "values" => {
            let elems = match iso.heap.get(oid).map(|o| &o.kind) {
                Some(ObjectKind::Array(v)) => v.clone(),
                _ => Vec::new(),
            };
            let out = iso.heap.alloc(ObjectKind::Array(elems), None)?;
            return Ok(Some(JsValue::Object(out)));
        }
        "fill" => {
            let val = args.first().cloned().unwrap_or(JsValue::Undefined);
            if let Some(ObjectKind::Array(elems)) = iso.heap.get_mut(oid).map(|o| &mut o.kind) {
                let len = elems.len() as i32;
                let mut s = args.get(1).filter(|v| !v.is_nullish()).map(|v| v.to_i32()).unwrap_or(0);
                let mut e = args.get(2).filter(|v| !v.is_nullish()).map(|v| v.to_i32()).unwrap_or(len);
                if s < 0 { s = (len + s).max(0); }
                if e < 0 { e = (len + e).max(0); }
                let a = s.min(len) as usize;
                let b = e.min(len).max(s.min(len)) as usize;
                for slot in &mut elems[a..b] {
                    *slot = val.clone();
                }
            }
            return Ok(Some(JsValue::Object(oid)));
        }
        "at" => {
            let idx = args.first().map(|v| v.to_i32()).unwrap_or(0);
            let val = match iso.heap.get(oid).map(|o| &o.kind) {
                Some(ObjectKind::Array(v)) => {
                    let len = v.len() as i32;
                    let i = if idx < 0 { len + idx } else { idx };
                    if i >= 0 && i < len { v[i as usize].clone() } else { JsValue::Undefined }
                }
                _ => JsValue::Undefined,
            };
            return Ok(Some(val));
        }
        "findIndex" => {
            let cb = args.first().cloned().unwrap_or(JsValue::Undefined);
            let elems = match iso.heap.get(oid).map(|o| &o.kind) {
                Some(ObjectKind::Array(v)) => v.clone(),
                _ => Vec::new(),
            };
            for (i, el) in elems.into_iter().enumerate() {
                let r = iso.call_value(
                    cb.clone(),
                    JsValue::Undefined,
                    &[el, JsValue::Smi(i as i32), JsValue::Object(oid)],
                )?;
                if r.to_bool() {
                    return Ok(Some(JsValue::Smi(i as i32)));
                }
            }
            return Ok(Some(JsValue::Smi(-1)));
        }
        "flat" => {
            let elems = match iso.heap.get(oid).map(|o| &o.kind) {
                Some(ObjectKind::Array(v)) => v.clone(),
                _ => Vec::new(),
            };
            let mut out = Vec::new();
            for el in elems {
                if let JsValue::Object(aid) = el {
                    if let Some(ObjectKind::Array(sub)) = iso.heap.get(aid).map(|o| &o.kind).cloned() {
                        out.extend(sub);
                        continue;
                    }
                }
                out.push(el);
            }
            let arr = iso.heap.alloc(ObjectKind::Array(out), None)?;
            return Ok(Some(JsValue::Object(arr)));
        }
        "flatMap" => {
            let cb = args.first().cloned().unwrap_or(JsValue::Undefined);
            let elems = match iso.heap.get(oid).map(|o| &o.kind) {
                Some(ObjectKind::Array(v)) => v.clone(),
                _ => Vec::new(),
            };
            let mut out = Vec::new();
            for (i, el) in elems.into_iter().enumerate() {
                let r = iso.call_value(cb.clone(), JsValue::Undefined, &[el, JsValue::Smi(i as i32), JsValue::Object(oid)])?;
                if let JsValue::Object(aid) = r {
                    if let Some(ObjectKind::Array(sub)) = iso.heap.get(aid).map(|o| &o.kind).cloned() {
                        out.extend(sub);
                        continue;
                    }
                }
                out.push(r);
            }
            let arr = iso.heap.alloc(ObjectKind::Array(out), None)?;
            return Ok(Some(JsValue::Object(arr)));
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
        "reduceRight" => {
            let cb = args.first().cloned().unwrap_or(JsValue::Undefined);
            let elems = match iso.heap.get(oid).map(|o| &o.kind) {
                Some(ObjectKind::Array(v)) => v.clone(),
                _ => Vec::new(),
            };
            let (mut acc, end) = if args.len() >= 2 {
                (args[1].clone(), elems.len())
            } else if !elems.is_empty() {
                (elems[elems.len() - 1].clone(), elems.len() - 1)
            } else {
                return Err(V8Error::TypeError("Reduce of empty array with no initial value".into()));
            };
            for i in (0..end).rev() {
                acc = iso.call_value(
                    cb.clone(),
                    JsValue::Undefined,
                    &[acc, elems[i].clone(), JsValue::Smi(i as i32), JsValue::Object(oid)],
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
        "forEach" => {
            let cb = args.first().cloned().unwrap_or(JsValue::Undefined);
            let this_arg = args.get(1).cloned().unwrap_or(JsValue::Undefined);
            let entries = match iso.heap.get(oid).map(|o| &o.kind) {
                Some(ObjectKind::Map(e)) => e.clone(),
                _ => Vec::new(),
            };
            for (k, v) in entries {
                iso.call_value(cb.clone(), this_arg.clone(), &[v, JsValue::Str(k), JsValue::Object(oid)])?;
            }
            Ok(Some(JsValue::Undefined))
        }
        "keys" => {
            let ks: Vec<JsValue> = match iso.heap.get(oid).map(|o| &o.kind) {
                Some(ObjectKind::Map(e)) => e.iter().map(|(k, _)| JsValue::Str(k.clone())).collect(),
                _ => Vec::new(),
            };
            let arr = iso.heap.alloc(ObjectKind::Array(ks), None)?;
            Ok(Some(JsValue::Object(arr)))
        }
        "values" => {
            let vs: Vec<JsValue> = match iso.heap.get(oid).map(|o| &o.kind) {
                Some(ObjectKind::Map(e)) => e.iter().map(|(_, v)| v.clone()).collect(),
                _ => Vec::new(),
            };
            let arr = iso.heap.alloc(ObjectKind::Array(vs), None)?;
            Ok(Some(JsValue::Object(arr)))
        }
        "entries" => {
            let entries = match iso.heap.get(oid).map(|o| &o.kind) {
                Some(ObjectKind::Map(e)) => e.clone(),
                _ => Vec::new(),
            };
            let mut pairs = Vec::with_capacity(entries.len());
            for (k, v) in entries {
                let p = iso.heap.alloc(ObjectKind::Array(vec![JsValue::Str(k), v]), None)?;
                pairs.push(JsValue::Object(p));
            }
            let arr = iso.heap.alloc(ObjectKind::Array(pairs), None)?;
            Ok(Some(JsValue::Object(arr)))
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
        "forEach" => {
            let cb = args.first().cloned().unwrap_or(JsValue::Undefined);
            let this_arg = args.get(1).cloned().unwrap_or(JsValue::Undefined);
            let items = match iso.heap.get(oid).map(|o| &o.kind) {
                Some(ObjectKind::Set(v)) => v.clone(),
                _ => Vec::new(),
            };
            for item in items {
                iso.call_value(cb.clone(), this_arg.clone(), &[item.clone(), item, JsValue::Object(oid)])?;
            }
            Ok(Some(JsValue::Undefined))
        }
        "values" | "keys" => {
            let items = match iso.heap.get(oid).map(|o| &o.kind) {
                Some(ObjectKind::Set(v)) => v.clone(),
                _ => Vec::new(),
            };
            let arr = iso.heap.alloc(ObjectKind::Array(items), None)?;
            Ok(Some(JsValue::Object(arr)))
        }
        "entries" => {
            let items = match iso.heap.get(oid).map(|o| &o.kind) {
                Some(ObjectKind::Set(v)) => v.clone(),
                _ => Vec::new(),
            };
            let mut pairs = Vec::with_capacity(items.len());
            for item in items {
                let p = iso.heap.alloc(ObjectKind::Array(vec![item.clone(), item]), None)?;
                pairs.push(JsValue::Object(p));
            }
            let arr = iso.heap.alloc(ObjectKind::Array(pairs), None)?;
            Ok(Some(JsValue::Object(arr)))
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
    if method != "then" && method != "catch" && method != "finally" {
        return Ok(None);
    }
    let on_ful = if method == "then" {
        args.first().cloned()
    } else if method == "finally" {
        args.first().cloned()
    } else {
        None
    };
    let on_rej = if method == "then" {
        args.get(1).cloned()
    } else {
        args.first().cloned()
    };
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
            let ful_cb = match on_ful {
                Some(JsValue::Object(cb)) => iso.register_native("__then_f", move |iso, _, a| {
                    let v = a.first().cloned().unwrap_or(JsValue::Undefined);
                    match iso.call_value(JsValue::Object(cb), JsValue::Undefined, &[v]) {
                        Ok(res) => iso.resolve_promise(next_p, res),
                        Err(err) => iso.reject_promise(next_p, JsValue::Str(err.to_string())),
                    }
                    Ok(JsValue::Undefined)
                })?,
                _ => iso.register_native("__then_f_pass", move |iso, _, a| {
                    iso.resolve_promise(next_p, a.first().cloned().unwrap_or(JsValue::Undefined));
                    Ok(JsValue::Undefined)
                })?,
            };
            let rej_cb = match on_rej {
                Some(JsValue::Object(cb)) => iso.register_native("__then_r", move |iso, _, a| {
                    let e = a.first().cloned().unwrap_or(JsValue::Undefined);
                    match iso.call_value(JsValue::Object(cb), JsValue::Undefined, &[e]) {
                        Ok(res) => iso.resolve_promise(next_p, res),
                        Err(err) => iso.reject_promise(next_p, JsValue::Str(err.to_string())),
                    }
                    Ok(JsValue::Undefined)
                })?,
                _ => iso.register_native("__then_r_pass", move |iso, _, a| {
                    iso.reject_promise(next_p, a.first().cloned().unwrap_or(JsValue::Undefined));
                    Ok(JsValue::Undefined)
                })?,
            };
            if let Some(ObjectKind::Promise(PromiseState::Pending {
                on_fulfilled,
                on_rejected,
            })) = iso.heap.get_mut(oid).map(|o| &mut o.kind)
            {
                on_fulfilled.push(ful_cb);
                on_rejected.push(rej_cb);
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
    let input = args.first().map(|v| iso.to_string(v)).unwrap_or_default();
    let re = crate::regex::CompiledRegex::compile(&pattern, &flags);
    let last_idx = if re.global {
        iso.heap
            .get_own_property(oid, "lastIndex")
            .map(|v| v.to_i32().max(0) as usize)
            .unwrap_or(0)
    } else {
        0
    };
    if method == "test" {
        if let Some(m) = re.find_from(&input, last_idx) {
            if re.global {
                iso.heap.set_property(oid, "lastIndex", JsValue::Smi(m.end_char as i32));
            }
            return Ok(Some(JsValue::Bool(true)));
        }
        if re.global {
            iso.heap.set_property(oid, "lastIndex", JsValue::Smi(0));
        }
        return Ok(Some(JsValue::Bool(false)));
    }
    if method == "exec" {
        if let Some(m) = re.find_from(&input, last_idx) {
            if re.global {
                iso.heap.set_property(oid, "lastIndex", JsValue::Smi(m.end_char as i32));
            }
            let mut vals = vec![JsValue::Str(m.full)];
            for g in m.groups {
                vals.push(g.map(JsValue::Str).unwrap_or(JsValue::Undefined));
            }
            let arr = iso.heap.alloc(ObjectKind::Array(vals), None)?;
            iso.heap.set_property(arr, "index", JsValue::Smi(m.start_char as i32));
            iso.heap.set_property(arr, "input", JsValue::Str(input));
            if !m.named_groups.is_empty() {
                let gobj = iso.alloc_object()?;
                for (k, v) in m.named_groups {
                    iso.heap.set_property(
                        gobj,
                        &k,
                        v.map(JsValue::Str).unwrap_or(JsValue::Undefined),
                    );
                }
                iso.heap.set_property(arr, "groups", JsValue::Object(gobj));
            }
            return Ok(Some(JsValue::Object(arr)));
        }
        if re.global {
            iso.heap.set_property(oid, "lastIndex", JsValue::Smi(0));
        }
        return Ok(Some(JsValue::Null));
    }
    Ok(None)
}

fn construct_typed_array(
    iso: &mut Isolate,
    kind: TypedArrayKind,
    ta_proto: ObjId,
    ab_proto: ObjId,
    args: &[JsValue],
) -> Result<JsValue, V8Error> {
    let bpe = kind.bytes_per_element();
    match args.first() {
        Some(JsValue::Object(src_id)) => match iso.heap.get(*src_id).map(|o| o.kind.clone()) {
            Some(ObjectKind::ArrayBuffer(buf)) => {
                let total = buf.borrow().len();
                let byte_offset = args
                    .get(1)
                    .filter(|v| !v.is_nullish())
                    .map(|v| v.to_i32().max(0) as usize)
                    .unwrap_or(0)
                    .min(total);
                let avail = total.saturating_sub(byte_offset) / bpe;
                let length = args
                    .get(2)
                    .filter(|v| !v.is_nullish())
                    .map(|v| (v.to_i32().max(0) as usize).min(avail))
                    .unwrap_or(avail);
                let oid = iso.heap.alloc(
                    ObjectKind::TypedArray {
                        kind,
                        buffer: *src_id,
                        byte_offset,
                        length,
                    },
                    Some(ta_proto),
                )?;
                return Ok(JsValue::Object(oid));
            }
            Some(ObjectKind::TypedArray {
                kind: src_kind,
                buffer: src_buf_id,
                byte_offset: src_off,
                length: src_len,
            }) => {
                let mut raw = vec![0u8; src_len * bpe];
                if let Some(ObjectKind::ArrayBuffer(sb)) = iso.heap.get(src_buf_id).map(|o| &o.kind) {
                    let sbytes = sb.borrow();
                    if src_kind == kind {
                        let copy_len = (src_len * bpe).min(sbytes.len().saturating_sub(src_off));
                        raw[..copy_len].copy_from_slice(&sbytes[src_off..src_off + copy_len]);
                    } else {
                        for i in 0..src_len {
                            let v = src_kind.read(&sbytes, src_off, i);
                            kind.write(&mut raw, 0, i, &v);
                        }
                    }
                }
                let ab = iso.heap.alloc(ObjectKind::ArrayBuffer(Rc::new(RefCell::new(raw))), Some(ab_proto))?;
                let oid = iso.heap.alloc(
                    ObjectKind::TypedArray {
                        kind,
                        buffer: ab,
                        byte_offset: 0,
                        length: src_len,
                    },
                    Some(ta_proto),
                )?;
                return Ok(JsValue::Object(oid));
            }
            Some(ObjectKind::Array(elems)) => {
                let len = elems.len();
                let mut raw = vec![0u8; len * bpe];
                for (i, v) in elems.iter().enumerate() {
                    kind.write(&mut raw, 0, i, v);
                }
                let ab = iso.heap.alloc(ObjectKind::ArrayBuffer(Rc::new(RefCell::new(raw))), Some(ab_proto))?;
                let oid = iso.heap.alloc(
                    ObjectKind::TypedArray {
                        kind,
                        buffer: ab,
                        byte_offset: 0,
                        length: len,
                    },
                    Some(ta_proto),
                )?;
                return Ok(JsValue::Object(oid));
            }
            _ => {
                let len = iso.get_property_value(JsValue::Object(*src_id), "length").to_i32().clamp(0, 16_000_000) as usize;
                let mut raw = vec![0u8; len * bpe];
                for i in 0..len {
                    let v = iso.get_property_value(JsValue::Object(*src_id), &i.to_string());
                    kind.write(&mut raw, 0, i, &v);
                }
                let ab = iso.heap.alloc(ObjectKind::ArrayBuffer(Rc::new(RefCell::new(raw))), Some(ab_proto))?;
                let oid = iso.heap.alloc(
                    ObjectKind::TypedArray {
                        kind,
                        buffer: ab,
                        byte_offset: 0,
                        length: len,
                    },
                    Some(ta_proto),
                )?;
                return Ok(JsValue::Object(oid));
            }
        },
        Some(v) if !v.is_nullish() => {
            let len = v.to_i32().clamp(0, 16_000_000) as usize;
            let raw = vec![0u8; len * bpe];
            let ab = iso.heap.alloc(ObjectKind::ArrayBuffer(Rc::new(RefCell::new(raw))), Some(ab_proto))?;
            let oid = iso.heap.alloc(
                ObjectKind::TypedArray {
                    kind,
                    buffer: ab,
                    byte_offset: 0,
                    length: len,
                },
                Some(ta_proto),
            )?;
            return Ok(JsValue::Object(oid));
        }
        _ => {
            let ab = iso.heap.alloc(ObjectKind::ArrayBuffer(Rc::new(RefCell::new(Vec::new()))), Some(ab_proto))?;
            let oid = iso.heap.alloc(
                ObjectKind::TypedArray {
                    kind,
                    buffer: ab,
                    byte_offset: 0,
                    length: 0,
                },
                Some(ta_proto),
            )?;
            return Ok(JsValue::Object(oid));
        }
    }
}

pub fn extract_bytes_from_value(iso: &Isolate, val: Option<&JsValue>) -> Vec<u8> {
    let Some(JsValue::Object(oid)) = val else {
        return Vec::new();
    };
    match iso.heap.get(*oid).map(|o| &o.kind) {
        Some(ObjectKind::ArrayBuffer(b)) => b.borrow().clone(),
        Some(ObjectKind::TypedArray { kind, buffer, byte_offset, length }) => {
            let blen = *length * kind.bytes_per_element();
            if let Some(ObjectKind::ArrayBuffer(b)) = iso.heap.get(*buffer).map(|o| &o.kind) {
                let bytes = b.borrow();
                let end = (*byte_offset + blen).min(bytes.len());
                if *byte_offset <= end {
                    return bytes[*byte_offset..end].to_vec();
                }
            }
            Vec::new()
        }
        Some(ObjectKind::DataView { buffer, byte_offset, byte_length }) => {
            if let Some(ObjectKind::ArrayBuffer(b)) = iso.heap.get(*buffer).map(|o| &o.kind) {
                let bytes = b.borrow();
                let end = (*byte_offset + *byte_length).min(bytes.len());
                if *byte_offset <= end {
                    return bytes[*byte_offset..end].to_vec();
                }
            }
            Vec::new()
        }
        Some(ObjectKind::Array(elems)) => elems.iter().map(|v| v.to_u32() as u8).collect(),
        _ => Vec::new(),
    }
}

fn dispatch_arraybuffer_method(
    iso: &mut Isolate,
    oid: ObjId,
    method: &str,
    args: &[JsValue],
) -> Result<Option<JsValue>, V8Error> {
    if method == "slice" {
        let sliced = if let Some(ObjectKind::ArrayBuffer(b)) = iso.heap.get(oid).map(|o| &o.kind) {
            let bytes = b.borrow();
            let len = bytes.len() as i32;
            let mut start = args.first().map(|v| v.to_i32()).unwrap_or(0);
            let mut end = args
                .get(1)
                .filter(|v| !v.is_nullish())
                .map(|v| v.to_i32())
                .unwrap_or(len);
            if start < 0 { start = (len + start).max(0); }
            if end < 0 { end = (len + end).max(0); }
            let a = (start.min(len)) as usize;
            let b_idx = (end.min(len)).max(start.min(len)) as usize;
            bytes[a..b_idx].to_vec()
        } else {
            Vec::new()
        };
        let proto = iso.heap.get(oid).and_then(|o| o.prototype);
        let out = iso.heap.alloc(ObjectKind::ArrayBuffer(Rc::new(RefCell::new(sliced))), proto)?;
        return Ok(Some(JsValue::Object(out)));
    }
    Ok(None)
}

fn dispatch_typedarray_method(
    iso: &mut Isolate,
    oid: ObjId,
    method: &str,
    args: &[JsValue],
) -> Result<Option<JsValue>, V8Error> {
    let Some(ObjectKind::TypedArray {
        kind,
        buffer,
        byte_offset,
        length,
    }) = iso.heap.get(oid).map(|o| o.kind.clone())
    else {
        return Ok(None);
    };
    let proto = iso.heap.get(oid).and_then(|o| o.prototype);
    let bpe = kind.bytes_per_element();
    match method {
        "set" => {
            let offset = args.get(1).map(|v| v.to_i32().max(0) as usize).unwrap_or(0);
            let vals: Vec<JsValue> = match args.first() {
                Some(JsValue::Object(sid)) => match iso.heap.get(*sid).map(|o| o.kind.clone()) {
                    Some(ObjectKind::Array(v)) => v,
                    Some(ObjectKind::TypedArray {
                        kind: sk,
                        buffer: sb,
                        byte_offset: soff,
                        length: slen,
                    }) => {
                        if let Some(ObjectKind::ArrayBuffer(sbuf)) = iso.heap.get(sb).map(|o| &o.kind) {
                            let sbytes = sbuf.borrow();
                            (0..slen).map(|i| sk.read(&sbytes, soff, i)).collect()
                        } else {
                            Vec::new()
                        }
                    }
                    _ => Vec::new(),
                },
                _ => Vec::new(),
            };
            if let Some(ObjectKind::ArrayBuffer(dbuf)) = iso.heap.get(buffer).map(|o| &o.kind) {
                let mut dbytes = dbuf.borrow_mut();
                for (i, v) in vals.iter().enumerate() {
                    if offset + i < length {
                        kind.write(&mut dbytes, byte_offset, offset + i, v);
                    }
                }
            }
            return Ok(Some(JsValue::Undefined));
        }
        "subarray" => {
            let len = length as i32;
            let mut s = args.first().map(|v| v.to_i32()).unwrap_or(0);
            let mut e = args.get(1).filter(|v| !v.is_nullish()).map(|v| v.to_i32()).unwrap_or(len);
            if s < 0 { s = (len + s).max(0); }
            if e < 0 { e = (len + e).max(0); }
            let a = s.min(len) as usize;
            let b = e.min(len).max(s.min(len)) as usize;
            let out = iso.heap.alloc(
                ObjectKind::TypedArray {
                    kind,
                    buffer,
                    byte_offset: byte_offset + a * bpe,
                    length: b - a,
                },
                proto,
            )?;
            return Ok(Some(JsValue::Object(out)));
        }
        "slice" => {
            let len = length as i32;
            let mut s = args.first().map(|v| v.to_i32()).unwrap_or(0);
            let mut e = args.get(1).filter(|v| !v.is_nullish()).map(|v| v.to_i32()).unwrap_or(len);
            if s < 0 { s = (len + s).max(0); }
            if e < 0 { e = (len + e).max(0); }
            let a = s.min(len) as usize;
            let b = e.min(len).max(s.min(len)) as usize;
            let new_len = b - a;
            let mut raw = vec![0u8; new_len * bpe];
            if let Some(ObjectKind::ArrayBuffer(buf)) = iso.heap.get(buffer).map(|o| &o.kind) {
                let bytes = buf.borrow();
                let start = byte_offset + a * bpe;
                let end = (start + new_len * bpe).min(bytes.len());
                if start <= end {
                    raw[..end - start].copy_from_slice(&bytes[start..end]);
                }
            }
            let ab = iso.heap.alloc(ObjectKind::ArrayBuffer(Rc::new(RefCell::new(raw))), None)?;
            let out = iso.heap.alloc(
                ObjectKind::TypedArray {
                    kind,
                    buffer: ab,
                    byte_offset: 0,
                    length: new_len,
                },
                proto,
            )?;
            return Ok(Some(JsValue::Object(out)));
        }
        "fill" => {
            let val = args.first().cloned().unwrap_or(JsValue::Smi(0));
            let len = length as i32;
            let mut s = args.get(1).filter(|v| !v.is_nullish()).map(|v| v.to_i32()).unwrap_or(0);
            let mut e = args.get(2).filter(|v| !v.is_nullish()).map(|v| v.to_i32()).unwrap_or(len);
            if s < 0 { s = (len + s).max(0); }
            if e < 0 { e = (len + e).max(0); }
            let a = s.min(len) as usize;
            let b = e.min(len).max(s.min(len)) as usize;
            if let Some(ObjectKind::ArrayBuffer(buf)) = iso.heap.get(buffer).map(|o| &o.kind) {
                let mut bytes = buf.borrow_mut();
                for i in a..b {
                    kind.write(&mut bytes, byte_offset, i, &val);
                }
            }
            return Ok(Some(JsValue::Object(oid)));
        }
        "reverse" => {
            if let Some(ObjectKind::ArrayBuffer(buf)) = iso.heap.get(buffer).map(|o| &o.kind) {
                let mut bytes = buf.borrow_mut();
                for i in 0..(length / 2) {
                    let j = length - 1 - i;
                    let a = byte_offset + i * bpe;
                    let b = byte_offset + j * bpe;
                    if b + bpe <= bytes.len() {
                        for k in 0..bpe {
                            bytes.swap(a + k, b + k);
                        }
                    }
                }
            }
            return Ok(Some(JsValue::Object(oid)));
        }
        "every" | "some" | "reduce" => {
            let cb = args.first().cloned().unwrap_or(JsValue::Undefined);
            let vals: Vec<JsValue> = if let Some(ObjectKind::ArrayBuffer(buf)) =
                iso.heap.get(buffer).map(|o| &o.kind)
            {
                let bytes = buf.borrow();
                (0..length).map(|i| kind.read(&bytes, byte_offset, i)).collect()
            } else {
                Vec::new()
            };
            if method == "every" {
                for (i, v) in vals.into_iter().enumerate() {
                    let r = iso.call_value(cb.clone(), JsValue::Undefined, &[v, JsValue::Smi(i as i32), JsValue::Object(oid)])?;
                    if !r.to_bool() {
                        return Ok(Some(JsValue::Bool(false)));
                    }
                }
                return Ok(Some(JsValue::Bool(true)));
            } else if method == "some" {
                for (i, v) in vals.into_iter().enumerate() {
                    let r = iso.call_value(cb.clone(), JsValue::Undefined, &[v, JsValue::Smi(i as i32), JsValue::Object(oid)])?;
                    if r.to_bool() {
                        return Ok(Some(JsValue::Bool(true)));
                    }
                }
                return Ok(Some(JsValue::Bool(false)));
            } else {
                let (mut acc, start) = if args.len() >= 2 {
                    (args[1].clone(), 0)
                } else if !vals.is_empty() {
                    (vals[0].clone(), 1)
                } else {
                    return Err(V8Error::TypeError("Reduce of empty TypedArray".into()));
                };
                for (i, v) in vals.into_iter().enumerate().skip(start) {
                    acc = iso.call_value(cb.clone(), JsValue::Undefined, &[acc, v, JsValue::Smi(i as i32), JsValue::Object(oid)])?;
                }
                return Ok(Some(acc));
            }
        }
        "copyWithin" => {
            let len = length as i32;
            let mut target = args.first().map(|v| v.to_i32()).unwrap_or(0);
            let mut start = args.get(1).map(|v| v.to_i32()).unwrap_or(0);
            let mut end = args.get(2).filter(|v| !v.is_nullish()).map(|v| v.to_i32()).unwrap_or(len);
            if target < 0 { target = (len + target).max(0); }
            if start < 0 { start = (len + start).max(0); }
            if end < 0 { end = (len + end).max(0); }
            let t = target.min(len) as usize;
            let s = start.min(len) as usize;
            let e = end.min(len).max(start.min(len)) as usize;
            let count = (e - s).min(length.saturating_sub(t));
            if let Some(ObjectKind::ArrayBuffer(buf)) = iso.heap.get(buffer).map(|o| &o.kind) {
                let mut bytes = buf.borrow_mut();
                let src_start = byte_offset + s * bpe;
                let dst_start = byte_offset + t * bpe;
                let copy_bytes = count * bpe;
                if src_start + copy_bytes <= bytes.len() && dst_start + copy_bytes <= bytes.len() {
                    bytes.copy_within(src_start..src_start + copy_bytes, dst_start);
                }
            }
            return Ok(Some(JsValue::Object(oid)));
        }
        "join" => {
            let sep = args.first().filter(|v| !v.is_nullish()).map(|v| iso.to_string(v)).unwrap_or_else(|| ",".into());
            let mut parts = Vec::with_capacity(length);
            if let Some(ObjectKind::ArrayBuffer(buf)) = iso.heap.get(buffer).map(|o| &o.kind) {
                let bytes = buf.borrow();
                for i in 0..length {
                    parts.push(iso.to_string(&kind.read(&bytes, byte_offset, i)));
                }
            }
            return Ok(Some(JsValue::Str(parts.join(&sep))));
        }
        "indexOf" | "includes" => {
            let needle = args.first().map(|v| v.to_f64()).unwrap_or(f64::NAN);
            let mut found = -1i32;
            if let Some(ObjectKind::ArrayBuffer(buf)) = iso.heap.get(buffer).map(|o| &o.kind) {
                let bytes = buf.borrow();
                for i in 0..length {
                    if kind.read(&bytes, byte_offset, i).to_f64() == needle {
                        found = i as i32;
                        break;
                    }
                }
            }
            return Ok(Some(if method == "includes" {
                JsValue::Bool(found >= 0)
            } else {
                JsValue::Smi(found)
            }));
        }
        "forEach" | "map" => {
            let cb = args.first().cloned().unwrap_or(JsValue::Undefined);
            let elems: Vec<JsValue> = if let Some(ObjectKind::ArrayBuffer(buf)) = iso.heap.get(buffer).map(|o| &o.kind) {
                let bytes = buf.borrow();
                (0..length).map(|i| kind.read(&bytes, byte_offset, i)).collect()
            } else {
                Vec::new()
            };
            let mut raw = if method == "map" { vec![0u8; length * bpe] } else { Vec::new() };
            for (i, el) in elems.into_iter().enumerate() {
                let r = iso.call_value(cb.clone(), JsValue::Undefined, &[el, JsValue::Smi(i as i32), JsValue::Object(oid)])?;
                if method == "map" {
                    kind.write(&mut raw, 0, i, &r);
                }
            }
            if method == "map" {
                let ab = iso.heap.alloc(ObjectKind::ArrayBuffer(Rc::new(RefCell::new(raw))), None)?;
                let out = iso.heap.alloc(ObjectKind::TypedArray { kind, buffer: ab, byte_offset: 0, length }, proto)?;
                return Ok(Some(JsValue::Object(out)));
            }
            return Ok(Some(JsValue::Undefined));
        }
        "entries" => {
            let vals: Vec<JsValue> = if let Some(ObjectKind::ArrayBuffer(buf)) = iso.heap.get(buffer).map(|o| &o.kind) {
                let bytes = buf.borrow();
                (0..length).map(|i| kind.read(&bytes, byte_offset, i)).collect()
            } else {
                Vec::new()
            };
            let mut pairs = Vec::with_capacity(vals.len());
            for (i, v) in vals.into_iter().enumerate() {
                let pair = iso.heap.alloc(ObjectKind::Array(vec![JsValue::Smi(i as i32), v]), None)?;
                pairs.push(JsValue::Object(pair));
            }
            let out = iso.heap.alloc(ObjectKind::Array(pairs), None)?;
            return Ok(Some(JsValue::Object(out)));
        }
        "keys" => {
            let ks: Vec<JsValue> = (0..length).map(|i| JsValue::Smi(i as i32)).collect();
            let out = iso.heap.alloc(ObjectKind::Array(ks), None)?;
            return Ok(Some(JsValue::Object(out)));
        }
        "values" => {
            let vals: Vec<JsValue> = if let Some(ObjectKind::ArrayBuffer(buf)) = iso.heap.get(buffer).map(|o| &o.kind) {
                let bytes = buf.borrow();
                (0..length).map(|i| kind.read(&bytes, byte_offset, i)).collect()
            } else {
                Vec::new()
            };
            let out = iso.heap.alloc(ObjectKind::Array(vals), None)?;
            return Ok(Some(JsValue::Object(out)));
        }
        _ => {}
    }
    Ok(None)
}

fn dispatch_dataview_method(
    iso: &mut Isolate,
    oid: ObjId,
    method: &str,
    args: &[JsValue],
) -> Result<Option<JsValue>, V8Error> {
    let Some(ObjectKind::DataView {
        buffer,
        byte_offset,
        byte_length,
    }) = iso.heap.get(oid).map(|o| o.kind.clone())
    else {
        return Ok(None);
    };
    let Some(ObjectKind::ArrayBuffer(buf)) = iso.heap.get(buffer).map(|o| o.kind.clone()) else {
        return Ok(None);
    };
    let rel = args.first().map(|v| v.to_i32().max(0) as usize).unwrap_or(0);
    let off = byte_offset + rel;
    let le = |idx: usize| args.get(idx).map(|v| v.to_bool()).unwrap_or(false);
    let bytes = buf.borrow();
    let check = |sz: usize| rel + sz <= byte_length && off + sz <= bytes.len();
    let res = match method {
        "getInt8" if check(1) => Some(JsValue::Smi(bytes[off] as i8 as i32)),
        "getUint8" if check(1) => Some(JsValue::Smi(bytes[off] as i32)),
        "getInt16" if check(2) => {
            let b = [bytes[off], bytes[off + 1]];
            let v = if le(1) { i16::from_le_bytes(b) } else { i16::from_be_bytes(b) };
            Some(JsValue::Smi(v as i32))
        }
        "getUint16" if check(2) => {
            let b = [bytes[off], bytes[off + 1]];
            let v = if le(1) { u16::from_le_bytes(b) } else { u16::from_be_bytes(b) };
            Some(JsValue::Smi(v as i32))
        }
        "getInt32" if check(4) => {
            let b = [bytes[off], bytes[off + 1], bytes[off + 2], bytes[off + 3]];
            let v = if le(1) { i32::from_le_bytes(b) } else { i32::from_be_bytes(b) };
            Some(JsValue::Smi(v))
        }
        "getUint32" if check(4) => {
            let b = [bytes[off], bytes[off + 1], bytes[off + 2], bytes[off + 3]];
            let v = if le(1) { u32::from_le_bytes(b) } else { u32::from_be_bytes(b) };
            Some(JsValue::from_f64(v as f64))
        }
        "getFloat32" if check(4) => {
            let b = [bytes[off], bytes[off + 1], bytes[off + 2], bytes[off + 3]];
            let v = if le(1) { f32::from_le_bytes(b) } else { f32::from_be_bytes(b) };
            Some(JsValue::from_f64(v as f64))
        }
        "getFloat64" if check(8) => {
            let b = [
                bytes[off], bytes[off + 1], bytes[off + 2], bytes[off + 3],
                bytes[off + 4], bytes[off + 5], bytes[off + 6], bytes[off + 7],
            ];
            let v = if le(1) { f64::from_le_bytes(b) } else { f64::from_be_bytes(b) };
            Some(JsValue::from_f64(v))
        }
        _ => None,
    };
    drop(bytes);
    if let Some(v) = res {
        return Ok(Some(v));
    }
    let val = args.get(1).map(|v| v.to_f64()).unwrap_or(0.0);
    let little = le(2);
    let mut bmut = buf.borrow_mut();
    let check_m = |sz: usize, len: usize| rel + sz <= byte_length && off + sz <= len;
    let blen = bmut.len();
    match method {
        "setInt8" if check_m(1, blen) => { bmut[off] = (val as i32 as i8) as u8; return Ok(Some(JsValue::Undefined)); }
        "setUint8" if check_m(1, blen) => { bmut[off] = val as i32 as u8; return Ok(Some(JsValue::Undefined)); }
        "setInt16" if check_m(2, blen) => {
            let b = if little { (val as i32 as i16).to_le_bytes() } else { (val as i32 as i16).to_be_bytes() };
            bmut[off..off + 2].copy_from_slice(&b);
            return Ok(Some(JsValue::Undefined));
        }
        "setUint16" if check_m(2, blen) => {
            let b = if little { (val as i32 as u16).to_le_bytes() } else { (val as i32 as u16).to_be_bytes() };
            bmut[off..off + 2].copy_from_slice(&b);
            return Ok(Some(JsValue::Undefined));
        }
        "setInt32" if check_m(4, blen) => {
            let b = if little { (val as i64 as i32).to_le_bytes() } else { (val as i64 as i32).to_be_bytes() };
            bmut[off..off + 4].copy_from_slice(&b);
            return Ok(Some(JsValue::Undefined));
        }
        "setUint32" if check_m(4, blen) => {
            let b = if little { (val as i64 as u32).to_le_bytes() } else { (val as i64 as u32).to_be_bytes() };
            bmut[off..off + 4].copy_from_slice(&b);
            return Ok(Some(JsValue::Undefined));
        }
        "setFloat32" if check_m(4, blen) => {
            let b = if little { (val as f32).to_le_bytes() } else { (val as f32).to_be_bytes() };
            bmut[off..off + 4].copy_from_slice(&b);
            return Ok(Some(JsValue::Undefined));
        }
        "setFloat64" if check_m(8, blen) => {
            let b = if little { val.to_le_bytes() } else { val.to_be_bytes() };
            bmut[off..off + 8].copy_from_slice(&b);
            return Ok(Some(JsValue::Undefined));
        }
        _ => {}
    }
    Ok(None)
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
