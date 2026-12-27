//! Zero-dependency pure-Rust ARM64 (Apple Silicon) Native JIT Compiler for `solid-v8`.
//!
//! Compiles hot Ignition `BytecodeChunk`s (after 64 warmup calls populate monomorphic ICs)
//! directly to executable AArch64 machine code using macOS `mmap(MAP_JIT)` +
//! `pthread_jit_write_protect_np` + `sys_icache_invalidate`.
//!
//! Values inside JIT frames use 64-bit NaN-boxed `JVal`:
//! - `< TAG_BASE` (`0xFFF9_0000_0000_0000`): raw IEEE-754 `f64` (including all `Smi`s & hardware `±qNaN`)
//! - `0xFFF9_0000_0000_0000`: `undefined`
//! - `0xFFFA_0000_0000_0000`: `null`
//! - `0xFFFB_0000_0000_0000`: `false`
//! - `0xFFFC_0000_0000_0000`: `true`
//! - `0xFFFD_0000_0000_0000 | oid`: `Object(ObjId(oid))`
//! - `0xFFFE_0000_0000_0000`: error sentinel (exception/fuel/interrupt stored on `Isolate`)
//! - `0xFFFF_0000_0000_0000`: deopt sentinel (seamlessly resumes in Ignition at exact `pc`)

use crate::bytecode::{BytecodeChunk, ConstVal, IcEntry, MathUnaryOp, Op, REG_THIS};
use crate::heap::{JitEnv, ObjectKind, UpvalueCell};
use crate::value::{JsValue, ObjId, V8Error};
use crate::vm::Isolate;
use std::cell::RefCell;
use std::ptr;
use std::rc::Rc;

const OFF_ENV_ISO: u32 = 0;
const OFF_ENV_META_PTR: u32 = 16;
const OFF_ENV_META_LEN: u32 = 24;
const OFF_ENV_TA_PTR: u32 = 32;
const OFF_ENV_FN_PTR: u32 = 40;
const OFF_ENV_DEPTH: u32 = 48;
const OFF_ENV_MAX_DEPTH: u32 = 56;

pub const TAG_BASE: u64 = 0xFFF9_0000_0000_0000;
pub const TAG_UNDEF: u64 = 0xFFF9_0000_0000_0000;
pub const TAG_NULL: u64 = 0xFFFA_0000_0000_0000;
pub const TAG_FALSE: u64 = 0xFFFB_0000_0000_0000;
pub const TAG_TRUE: u64 = 0xFFFC_0000_0000_0000;
pub const TAG_OBJ: u64 = 0xFFFD_0000_0000_0000;
pub const TAG_ERROR: u64 = 0xFFFE_0000_0000_0000;
pub const TAG_DEOPT: u64 = 0xFFFF_0000_0000_0000;
pub const TAG_MASK: u64 = 0xFFFF_0000_0000_0000;

/// Hot-function call count threshold before tiering up to ARM64 native code.
pub const JIT_WARMUP_THRESHOLD: u32 = 16;

#[inline(always)]
pub fn jsval_to_jval(v: &JsValue) -> Option<u64> {
    match v {
        JsValue::Undefined => Some(TAG_UNDEF),
        JsValue::Null => Some(TAG_NULL),
        JsValue::Bool(false) => Some(TAG_FALSE),
        JsValue::Bool(true) => Some(TAG_TRUE),
        JsValue::Smi(i) => Some((*i as f64).to_bits()),
        JsValue::Number(n) => {
            let bits = n.to_bits();
            if bits >= TAG_BASE {
                Some(0x7FF8_0000_0000_0000)
            } else {
                Some(bits)
            }
        }
        JsValue::Object(oid) => Some(TAG_OBJ | (oid.0 as u64)),
        JsValue::Str(_) => None,
    }
}

#[inline(always)]
pub fn jval_to_jsval(j: u64) -> JsValue {
    if j < TAG_BASE {
        JsValue::from_f64(f64::from_bits(j))
    } else {
        match j & TAG_MASK {
            TAG_UNDEF => JsValue::Undefined,
            TAG_NULL => JsValue::Null,
            TAG_FALSE => JsValue::Bool(false),
            TAG_TRUE => JsValue::Bool(true),
            TAG_OBJ => JsValue::Object(ObjId(j as u32)),
            _ => JsValue::Undefined,
        }
    }
}

/// Native ARM64 JIT function entry point signature (`x0` = `*mut JitEnv`).
pub type JitEntryFn = unsafe extern "C" fn(
    env: *mut JitEnv,
    chunk: *const BytecodeChunk,
    upvals: *const UpvalueCell,
    this_jval: u64,
    args_ptr: *const u64,
    argc: usize,
    helpers: *const JitHelpers,
) -> u64;

/// Table of `extern "C"` runtime helper pointers passed in `x24`.
#[repr(C)]
pub struct JitHelpers {
    pub get_prop_ic:
        unsafe extern "C" fn(*mut Isolate, *const BytecodeChunk, u64, usize, usize) -> u64,
    pub set_prop_ic:
        unsafe extern "C" fn(*mut Isolate, *const BytecodeChunk, u64, usize, usize, u64) -> u64,
    pub get_keyed: unsafe extern "C" fn(*mut Isolate, u64, u64) -> u64,
    pub set_keyed: unsafe extern "C" fn(*mut Isolate, u64, u64, u64) -> u64,
    pub get_upvalue: unsafe extern "C" fn(*const UpvalueCell, usize) -> u64,
    pub set_upvalue: unsafe extern "C" fn(*const UpvalueCell, usize, u64) -> u64,
    pub call_fn: unsafe extern "C" fn(*mut Isolate, u64, u64, *const u64, usize) -> u64,
    pub call_direct: unsafe extern "C" fn(
        *mut Isolate,
        *const BytecodeChunk,
        usize,
        *const UpvalueCell,
        *const u64,
        usize,
    ) -> u64,
    pub deopt_resume: unsafe extern "C" fn(
        *mut Isolate,
        *const BytecodeChunk,
        *const UpvalueCell,
        u64,
        *const u64,
        usize,
        u64,
        usize,
    ) -> u64,
    pub check_interrupt: unsafe extern "C" fn(*mut Isolate) -> u64,
}

const OFF_GET_PROP_IC: u32 = 0;
const OFF_SET_PROP_IC: u32 = 8;
const OFF_GET_KEYED: u32 = 16;
const OFF_SET_KEYED: u32 = 24;
const OFF_GET_UPVAL: u32 = 32;
const OFF_SET_UPVAL: u32 = 40;
const OFF_CALL_FN: u32 = 48;
const OFF_CALL_DIRECT: u32 = 56;
const OFF_DEOPT_RESUME: u32 = 64;
const OFF_CHECK_INT: u32 = 72;

pub static JIT_HELPERS: JitHelpers = JitHelpers {
    get_prop_ic: helper_get_prop_ic,
    set_prop_ic: helper_set_prop_ic,
    get_keyed: helper_get_keyed,
    set_keyed: helper_set_keyed,
    get_upvalue: helper_get_upvalue,
    set_upvalue: helper_set_upvalue,
    call_fn: helper_call_fn,
    call_direct: helper_call_direct,
    deopt_resume: helper_deopt_resume,
    check_interrupt: helper_check_interrupt,
};

// ── Runtime helpers invoked from ARM64 JIT code ────────────────────────────

#[inline(always)]
fn convert_ret(iso: &Isolate, v: &JsValue) -> u64 {
    if iso.heap.has_bigint {
        if let JsValue::Object(vid) = v {
            if matches!(iso.heap.get(*vid).map(|x| &x.kind), Some(ObjectKind::BigInt(_))) {
                return TAG_DEOPT;
            }
        }
    }
    jsval_to_jval(v).unwrap_or(TAG_DEOPT)
}

unsafe extern "C" fn helper_get_prop_ic(
    iso_ptr: *mut Isolate,
    chunk_ptr: *const BytecodeChunk,
    obj: u64,
    name_const: usize,
    ic_slot: usize,
) -> u64 {
    if (obj & TAG_MASK) != TAG_OBJ {
        return TAG_DEOPT;
    }
    let iso = unsafe { &mut *iso_ptr };
    let chunk = unsafe { &*chunk_ptr };
    let oid = ObjId(obj as u32);
    let Some(cell) = chunk.feedback.get(ic_slot) else {
        return TAG_DEOPT;
    };
    if let Some(o) = iso.heap.get(oid) {
        if !matches!(o.kind, ObjectKind::Proxy { .. }) {
            match cell.get() {
                IcEntry::Own { map, slot } if o.map_id == map => {
                    if let Some(v) = o.slots.get(slot) {
                        return convert_ret(iso, v);
                    }
                }
                IcEntry::Own2 { map1, slot1, map2, slot2 } => {
                    let hit = if o.map_id == map1 {
                        Some(slot1)
                    } else if o.map_id == map2 {
                        Some(slot2)
                    } else {
                        None
                    };
                    if let Some(s) = hit {
                        if let Some(v) = o.slots.get(s) {
                            return convert_ret(iso, v);
                        }
                    }
                }
                IcEntry::Proto {
                    recv_map,
                    recv_proto,
                    holder,
                    holder_map,
                    slot,
                } if o.map_id == recv_map && o.prototype == recv_proto => {
                    if let Some(h) = iso.heap.get(holder) {
                        if h.map_id == holder_map {
                            if let Some(v) = h.slots.get(slot) {
                                return convert_ret(iso, v);
                            }
                        }
                    }
                }
                IcEntry::Proto2 {
                    recv_map1,
                    recv_proto1,
                    recv_map2,
                    recv_proto2,
                    holder,
                    holder_map,
                    slot,
                } if (o.map_id == recv_map1 && o.prototype == recv_proto1)
                    || (o.map_id == recv_map2 && o.prototype == recv_proto2) =>
                {
                    if let Some(h) = iso.heap.get(holder) {
                        if h.map_id == holder_map {
                            if let Some(v) = h.slots.get(slot) {
                                return convert_ret(iso, v);
                            }
                        }
                    }
                }
                IcEntry::Missing {
                    recv_map,
                    recv_proto,
                    proto_map,
                } if o.map_id == recv_map && o.prototype == recv_proto => {
                    let proto_ok = match recv_proto {
                        None => true,
                        Some(p) => iso.heap.get(p).map(|po| po.map_id == proto_map).unwrap_or(false),
                    };
                    if proto_ok {
                        return TAG_UNDEF;
                    }
                }
                _ => {}
            }
            // IC miss: update IC dynamically (Own, Own2, Proto, Proto2, or Missing) without deopting!
            let prop_name: &str = match chunk.constants.get(name_const) {
                Some(ConstVal::Str(s)) => s.as_str(),
                _ => return TAG_DEOPT,
            };
            if let Some((holder, holder_map, slot)) = iso.heap.find_cacheable_slot(oid, prop_name) {
                if holder == oid {
                    let next = match cell.get() {
                        IcEntry::Own { map: m1, slot: s1 } if m1 != holder_map => IcEntry::Own2 {
                            map1: m1,
                            slot1: s1,
                            map2: holder_map,
                            slot2: slot,
                        },
                        IcEntry::Own2 { map1, slot1, .. } if map1 != holder_map => IcEntry::Own2 {
                            map1,
                            slot1,
                            map2: holder_map,
                            slot2: slot,
                        },
                        _ => IcEntry::Own { map: holder_map, slot },
                    };
                    cell.set(next);
                } else {
                    let next = match cell.get() {
                        IcEntry::Proto {
                            recv_map: rm1,
                            recv_proto: rp1,
                            holder: h1,
                            holder_map: hm1,
                            slot: s1,
                        } if h1 == holder && hm1 == holder_map && s1 == slot
                            && (rm1 != o.map_id || rp1 != o.prototype) =>
                        {
                            IcEntry::Proto2 {
                                recv_map1: rm1,
                                recv_proto1: rp1,
                                recv_map2: o.map_id,
                                recv_proto2: o.prototype,
                                holder,
                                holder_map,
                                slot,
                            }
                        }
                        _ => IcEntry::Proto {
                            recv_map: o.map_id,
                            recv_proto: o.prototype,
                            holder,
                            holder_map,
                            slot,
                        },
                    };
                    cell.set(next);
                }
                if let Some(v) = iso.heap.get(holder).and_then(|h| h.slots.get(slot)) {
                    return convert_ret(iso, v);
                }
            }
            if matches!(o.kind, ObjectKind::Ordinary)
                && iso.heap.find_accessor(oid, prop_name).is_none()
            {
                let recv_map = o.map_id;
                let recv_proto = o.prototype;
                let val = iso.get_property_value(JsValue::Object(oid), prop_name);
                if matches!(val, JsValue::Undefined) {
                    let proto_map = recv_proto
                        .and_then(|p| iso.heap.get(p).map(|po| po.map_id))
                        .unwrap_or(crate::value::MapId(0));
                    cell.set(IcEntry::Missing {
                        recv_map,
                        recv_proto,
                        proto_map,
                    });
                    return TAG_UNDEF;
                }
                return convert_ret(iso, &val);
            }
        }
    }
    let prop_name: &str = match chunk.constants.get(name_const) {
        Some(ConstVal::Str(s)) => s.as_str(),
        _ => return TAG_DEOPT,
    };
    let val = iso.get_property_value(JsValue::Object(oid), prop_name);
    convert_ret(iso, &val)
}

unsafe extern "C" fn helper_set_prop_ic(
    iso_ptr: *mut Isolate,
    chunk_ptr: *const BytecodeChunk,
    obj: u64,
    name_const: usize,
    ic_slot: usize,
    val: u64,
) -> u64 {
    if (obj & TAG_MASK) != TAG_OBJ {
        return 1;
    }
    let iso = unsafe { &mut *iso_ptr };
    let chunk = unsafe { &*chunk_ptr };
    let oid = ObjId(obj as u32);
    if let Some(cell) = chunk.feedback.get(ic_slot) {
        if let IcEntry::Own { map, slot } = cell.get() {
            if iso.heap.write_slot_jval(oid, map, slot, jval_to_jsval(val), val) {
                return 0;
            }
        }
    }
    let prop_name: &str = match chunk.constants.get(name_const) {
        Some(ConstVal::Str(s)) => s.as_str(),
        _ => return 1,
    };
    let is_plain = iso
        .heap
        .get(oid)
        .map(|o| {
            matches!(o.kind, ObjectKind::Ordinary)
                && iso.heap.find_accessor(oid, prop_name).is_none()
        })
        .unwrap_or(false);
    if is_plain {
        if let Some((new_map, slot)) = iso.heap.set_property(oid, prop_name, jval_to_jsval(val)) {
            if let Some(cell) = chunk.feedback.get(ic_slot) {
                cell.set(IcEntry::Own { map: new_map, slot });
            }
            return 0;
        }
    }
    1
}

unsafe extern "C" fn helper_get_keyed(iso_ptr: *mut Isolate, obj: u64, key: u64) -> u64 {
    if (obj & TAG_MASK) != TAG_OBJ || key >= TAG_BASE {
        return TAG_DEOPT;
    }
    let n = f64::from_bits(key);
    if !(n >= 0.0 && n.fract() == 0.0 && n < 1e9) {
        return TAG_DEOPT;
    }
    let idx = n as usize;
    let iso = unsafe { &*iso_ptr };
    let oid = ObjId(obj as u32);
    match iso.heap.get(oid).map(|o| &o.kind) {
        Some(ObjectKind::TypedArray {
            kind,
            buffer,
            byte_offset,
            length,
        }) => {
            if idx >= *length {
                return TAG_UNDEF;
            }
            if let Some(ObjectKind::ArrayBuffer(buf)) = iso.heap.get(*buffer).map(|o| &o.kind) {
                let b = buf.borrow();
                match kind.read_f64(&b, *byte_offset, idx) {
                    Some(n) => {
                        let bits = n.to_bits();
                        if bits >= TAG_BASE { 0x7FF8_0000_0000_0000 } else { bits }
                    }
                    None => TAG_UNDEF,
                }
            } else {
                TAG_UNDEF
            }
        }
        Some(ObjectKind::Array(elems)) => match elems.get(idx) {
            Some(v) => jsval_to_jval(v).unwrap_or(TAG_DEOPT),
            None => TAG_UNDEF,
        },
        _ => TAG_DEOPT,
    }
}

unsafe extern "C" fn helper_set_keyed(
    iso_ptr: *mut Isolate,
    obj: u64,
    key: u64,
    val: u64,
) -> u64 {
    if (obj & TAG_MASK) != TAG_OBJ || key >= TAG_BASE {
        return 1;
    }
    let n = f64::from_bits(key);
    if !(n >= 0.0 && n.fract() == 0.0 && n < 1e9) {
        return 1;
    }
    let idx = n as usize;
    let iso = unsafe { &mut *iso_ptr };
    let oid = ObjId(obj as u32);
    match iso.heap.get(oid).map(|o| &o.kind) {
        Some(ObjectKind::TypedArray {
            kind,
            buffer,
            byte_offset,
            length,
        }) => {
            let (kind, buffer, byte_offset, length) = (*kind, *buffer, *byte_offset, *length);
            if idx < length {
                if let Some(ObjectKind::ArrayBuffer(buf)) = iso.heap.get(buffer).map(|o| &o.kind) {
                    let js_v = jval_to_jsval(val);
                    kind.write(&mut buf.borrow_mut(), byte_offset, idx, &js_v);
                }
            }
            0
        }
        Some(ObjectKind::Array(_)) => {
            if let Some(ObjectKind::Array(elems)) = iso.heap.get_mut(oid).map(|o| &mut o.kind) {
                if idx >= elems.len() {
                    elems.resize(idx + 1, JsValue::Undefined);
                }
                elems[idx] = jval_to_jsval(val);
            }
            0
        }
        _ => 1,
    }
}

unsafe extern "C" fn helper_get_upvalue(upvals: *const UpvalueCell, idx: usize) -> u64 {
    if upvals.is_null() {
        return TAG_DEOPT;
    }
    let cell = unsafe { &*upvals.add(idx) };
    jsval_to_jval(&cell.borrow()).unwrap_or(TAG_DEOPT)
}

unsafe extern "C" fn helper_set_upvalue(
    upvals: *const UpvalueCell,
    idx: usize,
    val: u64,
) -> u64 {
    if upvals.is_null() {
        return 1;
    }
    let cell = unsafe { &*upvals.add(idx) };
    *cell.borrow_mut() = jval_to_jsval(val);
    0
}

unsafe extern "C" fn helper_call_fn(
    iso_ptr: *mut Isolate,
    callee: u64,
    recv: u64,
    args_ptr: *const u64,
    argc: usize,
) -> u64 {
    let iso = unsafe { &mut *iso_ptr };
    if (callee & TAG_MASK) == TAG_OBJ {
        let cid = ObjId(callee as u32);
        // Ultra-fast JIT-to-JIT direct call path (zero Vec/Rc alloc when upvalues empty!)
        let fast_target: Option<(Rc<BytecodeChunk>, Option<Rc<[UpvalueCell]>>, usize)> =
            match iso.heap.get(cid).map(|o| &o.kind) {
                Some(ObjectKind::Function(cl)) if cl.bound_this.is_none() => {
                    let st = cl.chunk.jit_state.get();
                    if st == 1 {
                        let up = if cl.upvalues.is_empty() {
                            None
                        } else {
                            Some(cl.upvalues.clone())
                        };
                        Some((cl.chunk.clone(), up, cl.chunk.jit_fn.get()))
                    } else if st == 0 {
                        let c = cl.chunk.call_count.get().wrapping_add(1);
                        cl.chunk.call_count.set(c);
                        if c == JIT_WARMUP_THRESHOLD {
                            if let Some(ptr) = compile_chunk(&cl.chunk, iso.global_object()) {
                                let up = if cl.upvalues.is_empty() {
                                    None
                                } else {
                                    Some(cl.upvalues.clone())
                                };
                                Some((cl.chunk.clone(), up, ptr))
                            } else {
                                None
                            }
                        } else {
                            None
                        }
                    } else {
                        None
                    }
                }
                _ => None,
            };

        if let Some((chunk, upvals, fn_addr)) = fast_target {
            iso.heap.update_fast_fn(cid, fn_addr);
            if iso.jit_enter_depth() {
                let env_ptr: *mut JitEnv = &mut *iso.heap.jit_env;
                let entry: JitEntryFn = unsafe { std::mem::transmute(fn_addr) };
                let up_ptr = match &upvals {
                    Some(u) => u.as_ptr(),
                    None => ptr::null(),
                };
                let res = unsafe {
                    entry(
                        env_ptr,
                        Rc::as_ptr(&chunk),
                        up_ptr,
                        recv,
                        args_ptr,
                        argc,
                        &JIT_HELPERS,
                    )
                };
                iso.jit_leave_depth();
                return res;
            }
        }
    }

    // Fallback: call via interpreter (with exact `jit_deopt_acc` if result is a String)
    let mut call_args = Vec::with_capacity(argc);
    for i in 0..argc {
        call_args.push(jval_to_jsval(unsafe { *args_ptr.add(i) }));
    }
    match iso.call_value(jval_to_jsval(callee), jval_to_jsval(recv), &call_args) {
        Ok(val) => match jsval_to_jval(&val) {
            Some(j) => j,
            None => {
                iso.set_jit_deopt_acc(val);
                TAG_DEOPT
            }
        },
        Err(e) => {
            iso.set_jit_error(e);
            TAG_ERROR
        }
    }
}

unsafe extern "C" fn helper_call_direct(
    iso_ptr: *mut Isolate,
    parent_chunk_ptr: *const BytecodeChunk,
    func_const: usize,
    parent_upvals: *const UpvalueCell,
    args_ptr: *const u64,
    argc: usize,
) -> u64 {
    let iso = unsafe { &mut *iso_ptr };
    let parent_chunk = unsafe { &*parent_chunk_ptr };
    let fn_chunk = match parent_chunk.constants.get(func_const) {
        Some(ConstVal::Function(c)) => c.clone(),
        _ => {
            iso.set_jit_error(V8Error::TypeError("invalid direct call constant".into()));
            return TAG_ERROR;
        }
    };
    let uv_len = fn_chunk.upvalues.len();
    let mut fn_addr = if fn_chunk.jit_state.get() == 1 {
        fn_chunk.jit_fn.get()
    } else {
        0
    };
    if fn_addr == 0 && fn_chunk.jit_state.get() == 0 {
        let c = fn_chunk.call_count.get().wrapping_add(1);
        fn_chunk.call_count.set(c);
        if c == JIT_WARMUP_THRESHOLD {
            if let Some(p) = compile_chunk(&fn_chunk, iso.global_object()) {
                fn_addr = p;
            }
        }
    }
    if fn_addr != 0 && iso.jit_enter_depth() {
        let env_ptr: *mut JitEnv = &mut *iso.heap.jit_env;
        let entry: JitEntryFn = unsafe { std::mem::transmute(fn_addr) };
        // Zero-allocation stack upvalue array for <= 8 captured outer upvalues!
        let res = if uv_len == 0 {
            unsafe {
                entry(
                    env_ptr,
                    Rc::as_ptr(&fn_chunk),
                    ptr::null(),
                    TAG_UNDEF,
                    args_ptr,
                    argc,
                    &JIT_HELPERS,
                )
            }
        } else if uv_len <= 8 && !parent_upvals.is_null() {
            let mut stack_uv: [std::mem::MaybeUninit<UpvalueCell>; 8] =
                unsafe { std::mem::MaybeUninit::uninit().assume_init() };
            for (i, uv) in fn_chunk.upvalues.iter().enumerate() {
                if uv.is_local {
                    for j in 0..i {
                        unsafe { stack_uv[j].assume_init_drop() };
                    }
                    iso.jit_leave_depth();
                    iso.set_jit_error(V8Error::TypeError("unexpected local capture in JIT".into()));
                    return TAG_ERROR;
                }
                stack_uv[i].write(unsafe { (&*parent_upvals.add(uv.index as usize)).clone() });
            }
            let r = unsafe {
                entry(
                    env_ptr,
                    Rc::as_ptr(&fn_chunk),
                    stack_uv.as_ptr() as *const UpvalueCell,
                    TAG_UNDEF,
                    args_ptr,
                    argc,
                    &JIT_HELPERS,
                )
            };
            for j in 0..uv_len {
                unsafe { stack_uv[j].assume_init_drop() };
            }
            r
        } else {
            let mut captured: Vec<UpvalueCell> = Vec::with_capacity(uv_len);
            for uv in &fn_chunk.upvalues {
                if uv.is_local || parent_upvals.is_null() {
                    iso.jit_leave_depth();
                    iso.set_jit_error(V8Error::TypeError("unexpected local capture in JIT".into()));
                    return TAG_ERROR;
                }
                captured.push(unsafe { (&*parent_upvals.add(uv.index as usize)).clone() });
            }
            unsafe {
                entry(
                    env_ptr,
                    Rc::as_ptr(&fn_chunk),
                    captured.as_ptr(),
                    TAG_UNDEF,
                    args_ptr,
                    argc,
                    &JIT_HELPERS,
                )
            }
        };
        iso.jit_leave_depth();
        return res;
    }

    let mut captured: Vec<UpvalueCell> = Vec::with_capacity(uv_len);
    for uv in &fn_chunk.upvalues {
        if uv.is_local || parent_upvals.is_null() {
            iso.set_jit_error(V8Error::TypeError("unexpected local capture in JIT".into()));
            return TAG_ERROR;
        }
        captured.push(unsafe { (&*parent_upvals.add(uv.index as usize)).clone() });
    }
    let upvals: Rc<[UpvalueCell]> = Rc::from(captured);

    let mut call_args = Vec::with_capacity(argc);
    for i in 0..argc {
        call_args.push(jval_to_jsval(unsafe { *args_ptr.add(i) }));
    }
    match iso.exec_chunk_rc_upvals(fn_chunk, JsValue::Undefined, &call_args, upvals) {
        Ok(val) => match jsval_to_jval(&val) {
            Some(j) => j,
            None => {
                iso.set_jit_deopt_acc(val);
                TAG_DEOPT
            }
        },
        Err(e) => {
            iso.set_jit_error(e);
            TAG_ERROR
        }
    }
}

unsafe extern "C" fn helper_deopt_resume(
    iso_ptr: *mut Isolate,
    chunk_ptr: *const BytecodeChunk,
    upvals_ptr: *const UpvalueCell,
    this_jval: u64,
    regs_ptr: *const u64,
    reg_count: usize,
    acc_jval: u64,
    pc: usize,
) -> u64 {
    let iso = unsafe { &mut *iso_ptr };
    // Clone Rc<BytecodeChunk> safely by bumping strong count without dropping
    let chunk: Rc<BytecodeChunk> = unsafe {
        Rc::increment_strong_count(chunk_ptr);
        Rc::from_raw(chunk_ptr)
    };
    let uv_len = chunk.upvalues.len();
    let upvals: Rc<[UpvalueCell]> = if uv_len == 0 || upvals_ptr.is_null() {
        Rc::from([])
    } else {
        let slice = unsafe { std::slice::from_raw_parts(upvals_ptr, uv_len) };
        Rc::from(slice.to_vec())
    };
    let mut regs = Vec::with_capacity(reg_count);
    for i in 0..reg_count {
        regs.push(jval_to_jsval(unsafe { *regs_ptr.add(i) }));
    }
    let acc = iso
        .take_jit_deopt_acc()
        .unwrap_or_else(|| jval_to_jsval(acc_jval));
    let this_val = jval_to_jsval(this_jval);
    match iso.resume_from_jit(chunk, upvals, this_val, regs, acc, pc) {
        Ok(val) => match jsval_to_jval(&val) {
            Some(j) => j,
            None => {
                iso.set_jit_deopt_acc(val);
                TAG_DEOPT
            }
        },
        Err(e) => {
            iso.set_jit_error(e);
            TAG_ERROR
        }
    }
}

unsafe extern "C" fn helper_check_interrupt(iso_ptr: *mut Isolate) -> u64 {
    let iso = unsafe { &mut *iso_ptr };
    match iso.jit_tick_fuel(16384) {
        Ok(()) => 0,
        Err(e) => {
            iso.set_jit_error(e);
            1
        }
    }
}

// ── Executable MAP_JIT Code Pool (macOS Apple Silicon) ─────────────────────

const PROT_READ: i32 = 1;
const PROT_WRITE: i32 = 2;
const PROT_EXEC: i32 = 4;
const MAP_PRIVATE: i32 = 0x0002;
const MAP_ANON: i32 = 0x1000;
const MAP_JIT: i32 = 0x0800;

extern "C" {
    fn mmap(
        addr: *mut u8,
        len: usize,
        prot: i32,
        flags: i32,
        fd: i32,
        offset: i64,
    ) -> *mut u8;
    fn pthread_jit_write_protect_np(enabled: i32);
    fn sys_icache_invalidate(start: *const u8, len: usize);
}

struct JitPool {
    base: *mut u8,
    cap: usize,
    used: usize,
}

impl JitPool {
    fn new() -> Self {
        Self {
            base: ptr::null_mut(),
            cap: 0,
            used: 0,
        }
    }

    fn alloc_code(&mut self, words: &[u32]) -> Option<usize> {
        let byte_len = words.len() * 4;
        let aligned = (byte_len + 15) & !15;
        if self.base.is_null() || self.used + aligned > self.cap {
            let chunk_size = (4 * 1024 * 1024).max(aligned + 4096);
            let p = unsafe {
                mmap(
                    ptr::null_mut(),
                    chunk_size,
                    PROT_READ | PROT_WRITE | PROT_EXEC,
                    MAP_PRIVATE | MAP_ANON | MAP_JIT,
                    -1,
                    0,
                )
            };
            if p.is_null() || p as usize == usize::MAX {
                return None;
            }
            self.base = p;
            self.cap = chunk_size;
            self.used = 0;
        }
        let dst = unsafe { self.base.add(self.used) };
        unsafe {
            pthread_jit_write_protect_np(0);
            ptr::copy_nonoverlapping(words.as_ptr() as *const u8, dst, byte_len);
            pthread_jit_write_protect_np(1);
            sys_icache_invalidate(dst, byte_len);
        }
        self.used += aligned;
        Some(dst as usize)
    }
}

thread_local! {
    static JIT_POOL: RefCell<JitPool> = RefCell::new(JitPool::new());
}

// ── AArch64 Assembler ──────────────────────────────────────────────────────

const COND_EQ: u32 = 0;
const COND_NE: u32 = 1;
const COND_HS: u32 = 2; // unsigned >=
const COND_LO: u32 = 3; // unsigned <
const COND_MI: u32 = 4; // FP < (NaN -> false)
const COND_VS: u32 = 6; // FP unordered (NaN)
const COND_LS: u32 = 9; // FP <= (NaN -> false)
const COND_GE: u32 = 10; // FP >= (NaN -> false)
const COND_GT: u32 = 12; // FP > (NaN -> false)

#[derive(Clone, Copy)]
enum FixupKind {
    B,
    BCond(u32),
    Cbz(u32),
    Cbnz(u32),
}

struct Asm {
    code: Vec<u32>,
    bc_offsets: Vec<usize>,
    bc_fixups: Vec<(usize, FixupKind, usize)>,
    epilogue_fixups: Vec<(usize, FixupKind)>,
    err_epilogue_fixups: Vec<(usize, FixupKind)>,
    deopt_sites: Vec<(usize, FixupKind, usize)>, // (insn_idx, kind, bc_pc)
}

impl Asm {
    fn new(bc_len: usize) -> Self {
        Self {
            code: Vec::with_capacity(bc_len * 6 + 128),
            bc_offsets: vec![0; bc_len + 1],
            bc_fixups: Vec::new(),
            epilogue_fixups: Vec::new(),
            err_epilogue_fixups: Vec::new(),
            deopt_sites: Vec::new(),
        }
    }

    #[inline]
    fn pos(&self) -> usize {
        self.code.len()
    }

    #[inline]
    fn emit(&mut self, insn: u32) {
        self.code.push(insn);
    }

    fn stp_pre(&mut self, rt: u32, rt2: u32) {
        self.emit(0xA9BF_03E0 | (rt2 << 10) | rt);
    }

    fn ldp_post(&mut self, rt: u32, rt2: u32) {
        self.emit(0xA8C1_03E0 | (rt2 << 10) | rt);
    }

    fn mov_reg(&mut self, rd: u32, rn: u32) {
        self.emit(0xAA00_03E0 | (rn << 16) | rd);
    }

    fn mov_imm64(&mut self, rd: u32, val: u64) {
        let p0 = (val & 0xFFFF) as u32;
        let p1 = ((val >> 16) & 0xFFFF) as u32;
        let p2 = ((val >> 32) & 0xFFFF) as u32;
        let p3 = ((val >> 48) & 0xFFFF) as u32;
        if val == 0 {
            self.emit(0xD280_0000 | rd);
            return;
        }
        let mut first = true;
        for (shift, part) in [(0u32, p0), (1, p1), (2, p2), (3, p3)] {
            if part != 0 {
                if first {
                    self.emit(0xD280_0000 | (shift << 21) | (part << 5) | rd);
                    first = false;
                } else {
                    self.emit(0xF280_0000 | (shift << 21) | (part << 5) | rd);
                }
            }
        }
    }

    fn add_imm(&mut self, rd: u32, rn: u32, imm12: u32) {
        debug_assert!(imm12 < 4096);
        self.emit(0x9100_0000 | (imm12 << 10) | (rn << 5) | rd);
    }

    fn sub_imm(&mut self, rd: u32, rn: u32, imm12: u32) {
        debug_assert!(imm12 < 4096);
        self.emit(0xD100_0000 | (imm12 << 10) | (rn << 5) | rd);
    }

    fn subs_imm(&mut self, rd: u32, rn: u32, imm12: u32) {
        debug_assert!(imm12 < 4096);
        self.emit(0xF100_0000 | (imm12 << 10) | (rn << 5) | rd);
    }

    fn cmp_reg(&mut self, rn: u32, rm: u32) {
        self.emit(0xEB00_001F | (rm << 16) | (rn << 5));
    }

    fn ldr_uoff(&mut self, rt: u32, rn: u32, byte_off: u32) {
        debug_assert!(byte_off % 8 == 0 && byte_off < 32768);
        self.emit(0xF940_0000 | ((byte_off / 8) << 10) | (rn << 5) | rt);
    }

    fn str_uoff(&mut self, rt: u32, rn: u32, byte_off: u32) {
        debug_assert!(byte_off % 8 == 0 && byte_off < 32768);
        self.emit(0xF900_0000 | ((byte_off / 8) << 10) | (rn << 5) | rt);
    }

    fn blr(&mut self, rn: u32) {
        self.emit(0xD63F_0000 | (rn << 5));
    }

    fn ret(&mut self) {
        self.emit(0xD65F_03C0);
    }

    fn csel_x(&mut self, rd: u32, rn: u32, rm: u32, cond: u32) {
        self.emit(0x9A80_0000 | (rm << 16) | (cond << 12) | (rn << 5) | rd);
    }

    // Floating-point (`f64` in `d0..d7`)
    fn fmov_d_from_x(&mut self, dd: u32, xn: u32) {
        self.emit(0x9E67_0000 | (xn << 5) | dd);
    }
    fn fmov_x_from_d(&mut self, xd: u32, dn: u32) {
        self.emit(0x9E66_0000 | (dn << 5) | xd);
    }
    fn fadd_d(&mut self, dd: u32, dn: u32, dm: u32) {
        self.emit(0x1E60_2800 | (dm << 16) | (dn << 5) | dd);
    }
    fn fsub_d(&mut self, dd: u32, dn: u32, dm: u32) {
        self.emit(0x1E60_3800 | (dm << 16) | (dn << 5) | dd);
    }
    fn fmul_d(&mut self, dd: u32, dn: u32, dm: u32) {
        self.emit(0x1E60_0800 | (dm << 16) | (dn << 5) | dd);
    }
    fn fdiv_d(&mut self, dd: u32, dn: u32, dm: u32) {
        self.emit(0x1E60_1800 | (dm << 16) | (dn << 5) | dd);
    }
    fn fneg_d(&mut self, dd: u32, dn: u32) {
        self.emit(0x1E61_4000 | (dn << 5) | dd);
    }
    fn fabs_d(&mut self, dd: u32, dn: u32) {
        self.emit(0x1E60_C000 | (dn << 5) | dd);
    }
    fn fsqrt_d(&mut self, dd: u32, dn: u32) {
        self.emit(0x1E61_C000 | (dn << 5) | dd);
    }
    fn frintm_d(&mut self, dd: u32, dn: u32) {
        self.emit(0x1E65_4000 | (dn << 5) | dd);
    }
    fn frintp_d(&mut self, dd: u32, dn: u32) {
        self.emit(0x1E64_C000 | (dn << 5) | dd);
    }
    fn frintz_d(&mut self, dd: u32, dn: u32) {
        self.emit(0x1E65_C000 | (dn << 5) | dd);
    }
    fn mvn_w(&mut self, rd: u32, rm: u32) {
        self.emit(0x2A20_03E0 | (rm << 16) | rd);
    }
    fn fcmp_d(&mut self, dn: u32, dm: u32) {
        self.emit(0x1E60_2000 | (dm << 16) | (dn << 5));
    }
    fn fcmp_d_zero(&mut self, dn: u32) {
        self.emit(0x1E60_2008 | (dn << 5));
    }
    /// Convert `f64` -> 64-bit signed integer (`fcvtzs Xd, Dn`) so low 32 bits match JS `ToInt32`
    /// without saturating at `2^31 - 1` for values in `[2^31, 2^53]`.
    fn fcvtzs_x_d(&mut self, xd: u32, dn: u32) {
        self.emit(0x9E78_0000 | (dn << 5) | xd);
    }
    fn scvtf_d_w(&mut self, dd: u32, wn: u32) {
        self.emit(0x1E62_0000 | (wn << 5) | dd);
    }
    fn and_w(&mut self, rd: u32, rn: u32, rm: u32) {
        self.emit(0x0A00_0000 | (rm << 16) | (rn << 5) | rd);
    }
    fn orr_w(&mut self, rd: u32, rn: u32, rm: u32) {
        self.emit(0x2A00_0000 | (rm << 16) | (rn << 5) | rd);
    }
    fn eor_w(&mut self, rd: u32, rn: u32, rm: u32) {
        self.emit(0x4A00_0000 | (rm << 16) | (rn << 5) | rd);
    }
    fn lslv_w(&mut self, rd: u32, rn: u32, rm: u32) {
        self.emit(0x1AC0_2000 | (rm << 16) | (rn << 5) | rd);
    }
    fn asrv_w(&mut self, rd: u32, rn: u32, rm: u32) {
        self.emit(0x1AC0_2800 | (rm << 16) | (rn << 5) | rd);
    }
    fn lsrv_w(&mut self, rd: u32, rn: u32, rm: u32) {
        self.emit(0x1AC0_2400 | (rm << 16) | (rn << 5) | rd);
    }
    fn ucvtf_d_w(&mut self, dd: u32, wn: u32) {
        self.emit(0x1E63_0000 | (wn << 5) | dd);
    }
    fn scvtf_d_x(&mut self, dd: u32, xn: u32) {
        self.emit(0x9E62_0000 | (xn << 5) | dd);
    }
    fn lsr_imm(&mut self, rd: u32, rn: u32, shift: u32) {
        self.emit(0xD340_FC00 | ((shift & 63) << 16) | (rn << 5) | rd);
    }
    fn mov_w_zext(&mut self, rd: u32, rn: u32) {
        self.emit(0x2A00_03E0 | (rn << 16) | rd);
    }
    fn add_lsl(&mut self, rd: u32, rn: u32, rm: u32, shift: u32) {
        self.emit(0x8B00_0000 | (rm << 16) | ((shift & 63) << 10) | (rn << 5) | rd);
    }
    fn ldr_w_uoff(&mut self, rt: u32, rn: u32, byte_off: u32) {
        debug_assert!(byte_off % 4 == 0 && byte_off < 16384);
        self.emit(0xB940_0000 | ((byte_off / 4) << 10) | (rn << 5) | rt);
    }
    fn cmp_w_reg(&mut self, rn: u32, rm: u32) {
        self.emit(0x6B00_001F | (rm << 16) | (rn << 5));
    }
    fn stp_uoff(&mut self, rt: u32, rt2: u32, rn: u32, byte_off: u32) {
        debug_assert!(byte_off % 8 == 0 && byte_off <= 504);
        self.emit(0xA900_0000 | (((byte_off / 8) & 0x7F) << 15) | (rt2 << 10) | (rn << 5) | rt);
    }
    fn ldr_s_reg_lsl2(&mut self, sd: u32, rn: u32, rm: u32) {
        self.emit(0xBC60_7800 | (rm << 16) | (rn << 5) | sd);
    }
    fn fcvt_d_s(&mut self, dd: u32, sn: u32) {
        self.emit(0x1E22_C000 | (sn << 5) | dd);
    }
    fn ldrh_w_reg_lsl1(&mut self, wt: u32, rn: u32, rm: u32) {
        self.emit(0x7860_7800 | (rm << 16) | (rn << 5) | wt);
    }
    fn ldr_w_reg_lsl2(&mut self, wt: u32, rn: u32, rm: u32) {
        self.emit(0xB860_7800 | (rm << 16) | (rn << 5) | wt);
    }
    fn ldr_d_reg_lsl3(&mut self, dd: u32, rn: u32, rm: u32) {
        self.emit(0xFC60_7800 | (rm << 16) | (rn << 5) | dd);
    }

    // Patchable branch helpers
    fn encode_branch(kind: FixupKind, rel: i32) -> u32 {
        match kind {
            FixupKind::B => 0x1400_0000 | ((rel as u32) & 0x03FF_FFFF),
            FixupKind::BCond(c) => 0x5400_0000 | (((rel as u32) & 0x0007_FFFF) << 5) | c,
            FixupKind::Cbz(rt) => 0xB400_0000 | (((rel as u32) & 0x0007_FFFF) << 5) | rt,
            FixupKind::Cbnz(rt) => 0xB500_0000 | (((rel as u32) & 0x0007_FFFF) << 5) | rt,
        }
    }

    fn emit_b_bc(&mut self, kind: FixupKind, target_bc: usize) {
        let idx = self.pos();
        self.emit(0);
        self.bc_fixups.push((idx, kind, target_bc));
    }

    fn emit_b_epilogue(&mut self, kind: FixupKind) {
        let idx = self.pos();
        self.emit(0);
        self.epilogue_fixups.push((idx, kind));
    }

    fn emit_b_err(&mut self, kind: FixupKind) {
        let idx = self.pos();
        self.emit(0);
        self.err_epilogue_fixups.push((idx, kind));
    }

    fn emit_deopt(&mut self, kind: FixupKind, bc_pc: usize) {
        let idx = self.pos();
        self.emit(0);
        self.deopt_sites.push((idx, kind, bc_pc));
    }

    fn patch_here(&mut self, insn_idx: usize, kind: FixupKind) {
        let rel = (self.pos() as isize - insn_idx as isize) as i32;
        self.code[insn_idx] = Self::encode_branch(kind, rel);
    }

    /// Loads register `r` (or `REG_THIS` -> `x21`) into `dst_reg`.
    fn load_jreg(&mut self, dst: u32, r: u16) {
        if r == REG_THIS {
            self.mov_reg(dst, 21);
        } else {
            self.ldr_uoff(dst, 20, (r as u32) * 8);
        }
    }

    /// Emits a call to runtime helper at `[x24, #off]`.
    fn call_helper(&mut self, off: u32) {
        self.ldr_uoff(16, 24, off);
        self.blr(16);
    }
}

// ── Bytecode -> ARM64 Compiler ─────────────────────────────────────────────

pub fn compile_chunk(chunk: &BytecodeChunk, global_oid: ObjId) -> Option<usize> {
    if chunk.jit_state.get() != 0 {
        return if chunk.jit_state.get() == 1 {
            Some(chunk.jit_fn.get())
        } else {
            None
        };
    }

    // Eligibility check: fast flat-frame non-async function without try/catch or local closures
    if chunk.is_async
        || chunk.has_closures
        || chunk.has_rest_param
        || chunk.self_reg.is_some()
        || chunk.arguments_reg.is_some()
        || chunk.code.is_empty()
        || chunk.code.len() > 2048
        || chunk.register_count > 256
        || chunk.code.iter().any(|op| {
            matches!(
                op,
                Op::PushTry { .. } | Op::PopTry | Op::Await | Op::Throw
            )
        })
    {
        chunk.jit_state.set(2);
        return None;
    }

    let reg_count = chunk.register_count as usize;
    let param_count = chunk.param_count as usize;
    let frame_bytes = (((reg_count * 8) + 15) & !15) as u32;

    let mut a = Asm::new(chunk.code.len());

    // ── Prologue ──────────────────────────────────────────────────────────
    // Args: x0=iso, x1=chunk, x2=upvals, x3=this_jval, x4=args_ptr, x5=argc, x6=helpers
    a.stp_pre(29, 30);
    a.stp_pre(19, 20);
    a.stp_pre(21, 22);
    a.stp_pre(23, 24);
    a.stp_pre(25, 26);
    a.stp_pre(27, 28);
    a.add_imm(29, 31, 0); // mov x29, sp

    if frame_bytes > 0 {
        a.sub_imm(31, 31, frame_bytes);
    }
    a.add_imm(20, 31, 0); // x20 = regs base (sp)
    a.mov_reg(19, 0); // x19 = iso
    a.mov_reg(25, 1); // x25 = chunk
    a.mov_reg(23, 2); // x23 = upvals
    a.mov_reg(21, 3); // x21 = this_jval
    a.mov_reg(24, 6); // x24 = helpers
    a.mov_imm64(26, TAG_BASE); // x26 = TAG_BASE / TAG_UNDEF
    a.mov_reg(22, 26); // x22 = acc = undefined
    a.mov_imm64(27, 16384); // x27 = loop interrupt budget
    a.mov_imm64(28, TAG_DEOPT); // x28 = TAG_DEOPT

    // Initialize regs[0..reg_count] = TAG_UNDEF (paired `stp` cuts prologue stores in half!)
    let mut r = 0usize;
    while r + 1 < reg_count && r * 8 <= 504 {
        a.stp_uoff(26, 26, 20, (r as u32) * 8);
        r += 2;
    }
    while r < reg_count {
        a.str_uoff(26, 20, (r as u32) * 8);
        r += 1;
    }
    // Copy arguments 0..min(argc, param_count) into regs[0..param_count]
    for p in 0..param_count {
        a.mov_imm64(9, p as u64);
        a.cmp_reg(5, 9); // cmp argc, p
        let skip = a.pos();
        a.emit(0); // b.ls skip (argc <= p)
        a.ldr_uoff(10, 4, (p as u32) * 8);
        a.str_uoff(10, 20, (p as u32) * 8);
        a.patch_here(skip, FixupKind::BCond(COND_LS));
    }

    // ── Bytecode Body ─────────────────────────────────────────────────────
    for (pc, op) in chunk.code.iter().enumerate() {
        a.bc_offsets[pc] = a.pos();
        match *op {
            Op::LdaUndefined => a.mov_reg(22, 26),
            Op::LdaNull => a.mov_imm64(22, TAG_NULL),
            Op::LdaTrue => a.mov_imm64(22, TAG_TRUE),
            Op::LdaFalse => a.mov_imm64(22, TAG_FALSE),
            Op::LdaSmi(i) => a.mov_imm64(22, (i as f64).to_bits()),
            Op::LdaConst(c) => match chunk.constants.get(c as usize) {
                Some(ConstVal::Number(n)) => {
                    let bits = n.to_bits();
                    a.mov_imm64(22, if bits >= TAG_BASE { 0x7FF8_0000_0000_0000 } else { bits });
                }
                _ => a.emit_deopt(FixupKind::B, pc),
            },
            Op::LdaThis => a.mov_reg(22, 21),
            Op::Ldar(r) => a.ldr_uoff(22, 20, (r as u32) * 8),
            Op::Star(r) => a.str_uoff(22, 20, (r as u32) * 8),

            Op::LdaUpvalue(u) => {
                a.mov_reg(0, 23);
                a.mov_imm64(1, u as u64);
                a.call_helper(OFF_GET_UPVAL);
                a.cmp_reg(0, 28);
                a.emit_deopt(FixupKind::BCond(COND_EQ), pc);
                a.mov_reg(22, 0);
            }
            Op::StaUpvalue(u) => {
                a.mov_reg(0, 23);
                a.mov_imm64(1, u as u64);
                a.mov_reg(2, 22);
                a.call_helper(OFF_SET_UPVAL);
                a.emit_deopt(FixupKind::Cbnz(0), pc);
            }

            Op::LdaGlobal { name, ic_slot } => {
                a.ldr_uoff(0, 19, OFF_ENV_ISO);
                a.mov_reg(1, 25);
                a.mov_imm64(2, TAG_OBJ | (global_oid.0 as u64));
                a.mov_imm64(3, name as u64);
                a.mov_imm64(4, ic_slot as u64);
                a.call_helper(OFF_GET_PROP_IC);
                a.cmp_reg(0, 28);
                a.emit_deopt(FixupKind::BCond(COND_EQ), pc);
                a.mov_reg(22, 0);
            }

            // Arithmetic (inline IEEE-754 f64; deopts cleanly on String/BigInt/Object!)
            Op::Add(r) | Op::Sub(r) | Op::Mul(r) | Op::Div(r) => {
                a.ldr_uoff(0, 20, (r as u32) * 8);
                a.cmp_reg(0, 26);
                a.emit_deopt(FixupKind::BCond(COND_HS), pc);
                a.cmp_reg(22, 26);
                a.emit_deopt(FixupKind::BCond(COND_HS), pc);
                a.fmov_d_from_x(0, 0);
                a.fmov_d_from_x(1, 22);
                match *op {
                    Op::Add(_) => a.fadd_d(0, 0, 1),
                    Op::Sub(_) => a.fsub_d(0, 0, 1),
                    Op::Mul(_) => a.fmul_d(0, 0, 1),
                    Op::Div(_) => a.fdiv_d(0, 0, 1),
                    _ => unreachable!(),
                }
                a.fmov_x_from_d(22, 0);
            }
            Op::Neg => {
                a.cmp_reg(22, 26);
                a.emit_deopt(FixupKind::BCond(COND_HS), pc);
                a.fmov_d_from_x(0, 22);
                a.fneg_d(0, 0);
                a.fmov_x_from_d(22, 0);
            }
            Op::Pos => {
                // For numbers (< TAG_BASE), unary `+x` (also emitted by `i++`/`i--`) is a no-op!
                a.cmp_reg(22, 26);
                a.emit_deopt(FixupKind::BCond(COND_HS), pc);
            }
            Op::BitNot => {
                a.cmp_reg(22, 26);
                a.emit_deopt(FixupKind::BCond(COND_HS), pc);
                a.fmov_d_from_x(0, 22);
                a.fcvtzs_x_d(0, 0);
                a.mvn_w(0, 0);
                a.scvtf_d_w(0, 0);
                a.fmov_x_from_d(22, 0);
            }
            Op::Mod(r) => {
                a.ldr_uoff(0, 20, (r as u32) * 8);
                a.cmp_reg(0, 26);
                a.emit_deopt(FixupKind::BCond(COND_HS), pc);
                a.cmp_reg(22, 26);
                a.emit_deopt(FixupKind::BCond(COND_HS), pc);
                a.fmov_d_from_x(0, 0);
                a.fmov_d_from_x(1, 22);
                a.fdiv_d(2, 0, 1);
                a.frintz_d(2, 2);
                a.fmul_d(2, 2, 1);
                a.fsub_d(0, 0, 2);
                a.fmov_x_from_d(22, 0);
            }
            Op::MathUnary(mop) => match mop {
                MathUnaryOp::Abs | MathUnaryOp::Sqrt | MathUnaryOp::Floor | MathUnaryOp::Ceil => {
                    a.cmp_reg(22, 26);
                    a.emit_deopt(FixupKind::BCond(COND_HS), pc);
                    a.fmov_d_from_x(0, 22);
                    match mop {
                        MathUnaryOp::Abs => a.fabs_d(0, 0),
                        MathUnaryOp::Sqrt => a.fsqrt_d(0, 0),
                        MathUnaryOp::Floor => a.frintm_d(0, 0),
                        MathUnaryOp::Ceil => a.frintp_d(0, 0),
                        _ => unreachable!(),
                    }
                    a.fmov_x_from_d(22, 0);
                }
                _ => a.emit_deopt(FixupKind::B, pc),
            },
            Op::BitAnd(r) | Op::BitOr(r) | Op::BitXor(r) | Op::Shl(r) | Op::Shr(r) | Op::Ushr(r) => {
                a.ldr_uoff(0, 20, (r as u32) * 8);
                a.cmp_reg(0, 26);
                a.emit_deopt(FixupKind::BCond(COND_HS), pc);
                a.cmp_reg(22, 26);
                a.emit_deopt(FixupKind::BCond(COND_HS), pc);
                a.fmov_d_from_x(0, 0);
                a.fmov_d_from_x(1, 22);
                a.fcvtzs_x_d(0, 0);
                a.fcvtzs_x_d(1, 1);
                match *op {
                    Op::BitAnd(_) => {
                        a.and_w(0, 0, 1);
                        a.scvtf_d_w(0, 0);
                    }
                    Op::BitOr(_) => {
                        a.orr_w(0, 0, 1);
                        a.scvtf_d_w(0, 0);
                    }
                    Op::BitXor(_) => {
                        a.eor_w(0, 0, 1);
                        a.scvtf_d_w(0, 0);
                    }
                    Op::Shl(_) => {
                        a.lslv_w(0, 0, 1);
                        a.scvtf_d_w(0, 0);
                    }
                    Op::Shr(_) => {
                        a.asrv_w(0, 0, 1);
                        a.scvtf_d_w(0, 0);
                    }
                    Op::Ushr(_) => {
                        a.lsrv_w(0, 0, 1);
                        a.ucvtf_d_w(0, 0);
                    }
                    _ => unreachable!(),
                }
                a.fmov_x_from_d(22, 0);
            }

            // Comparisons
            Op::Lt(r) | Op::Le(r) | Op::Gt(r) | Op::Ge(r) => {
                a.ldr_uoff(0, 20, (r as u32) * 8);
                a.cmp_reg(0, 26);
                a.emit_deopt(FixupKind::BCond(COND_HS), pc);
                a.cmp_reg(22, 26);
                a.emit_deopt(FixupKind::BCond(COND_HS), pc);
                a.fmov_d_from_x(0, 0);
                a.fmov_d_from_x(1, 22);
                a.fcmp_d(0, 1);
                a.mov_imm64(1, TAG_TRUE);
                a.mov_imm64(2, TAG_FALSE);
                let cond = match *op {
                    Op::Lt(_) => COND_MI,
                    Op::Le(_) => COND_LS,
                    Op::Gt(_) => COND_GT,
                    Op::Ge(_) => COND_GE,
                    _ => unreachable!(),
                };
                a.csel_x(22, 1, 2, cond);
            }
            Op::Eq(r) | Op::Neq(r) => {
                let is_neq = matches!(*op, Op::Neq(_));
                a.ldr_uoff(0, 20, (r as u32) * 8);
                // Fast path when both are numbers (< TAG_BASE)
                a.cmp_reg(0, 26);
                a.emit_deopt(FixupKind::BCond(COND_HS), pc);
                a.cmp_reg(22, 26);
                a.emit_deopt(FixupKind::BCond(COND_HS), pc);
                a.fmov_d_from_x(0, 0);
                a.fmov_d_from_x(1, 22);
                a.fcmp_d(0, 1);
                a.mov_imm64(1, TAG_TRUE);
                a.mov_imm64(2, TAG_FALSE);
                a.csel_x(22, 1, 2, if is_neq { COND_NE } else { COND_EQ });
            }
            Op::StrictEq(r) | Op::StrictNeq(r) => {
                let is_neq = matches!(*op, Op::StrictNeq(_));
                a.ldr_uoff(0, 20, (r as u32) * 8);
                // If both are numbers (< TAG_BASE): FP compare (handles -0.0 === 0.0 & NaN !== NaN)
                a.cmp_reg(0, 26);
                let non_num1 = a.pos();
                a.emit(0);
                a.cmp_reg(22, 26);
                let non_num2 = a.pos();
                a.emit(0);
                // Both numeric
                a.fmov_d_from_x(0, 0);
                a.fmov_d_from_x(1, 22);
                a.fcmp_d(0, 1);
                a.mov_imm64(1, TAG_TRUE);
                a.mov_imm64(2, TAG_FALSE);
                a.csel_x(22, 1, 2, if is_neq { COND_NE } else { COND_EQ });
                let done_j = a.pos();
                a.emit(0);
                // At least one non-number: raw 64-bit tag equality!
                a.patch_here(non_num1, FixupKind::BCond(COND_HS));
                a.patch_here(non_num2, FixupKind::BCond(COND_HS));
                a.cmp_reg(0, 22);
                a.mov_imm64(1, TAG_TRUE);
                a.mov_imm64(2, TAG_FALSE);
                a.csel_x(22, 1, 2, if is_neq { COND_NE } else { COND_EQ });
                a.patch_here(done_j, FixupKind::B);
            }
            Op::LogicalNot => {
                // Falsy if: TAG_UNDEF, TAG_NULL, TAG_FALSE, or numeric (±0.0 or NaN)
                a.mov_imm64(1, TAG_TRUE);
                a.mov_imm64(2, TAG_FALSE);
                a.cmp_reg(22, 26);
                let is_tag = a.pos();
                a.emit(0);
                // Numeric: 0.0 or NaN -> true (not falsy); non-zero -> false
                a.fmov_d_from_x(0, 22);
                a.fcmp_d_zero(0);
                let is_zero = a.pos();
                a.emit(0);
                let is_nan = a.pos();
                a.emit(0);
                a.mov_reg(22, 2); // false
                let done1 = a.pos();
                a.emit(0);
                a.patch_here(is_zero, FixupKind::BCond(COND_EQ));
                a.patch_here(is_nan, FixupKind::BCond(COND_VS));
                a.mov_reg(22, 1); // true
                let done2 = a.pos();
                a.emit(0);
                // Tagged: >= TAG_TRUE -> truthy -> Not => false; < TAG_TRUE -> falsy -> Not => true
                a.patch_here(is_tag, FixupKind::BCond(COND_HS));
                a.cmp_reg(22, 1); // cmp acc, TAG_TRUE
                a.csel_x(22, 2, 1, COND_HS); // if >= TAG_TRUE => false else true
                a.patch_here(done1, FixupKind::B);
                a.patch_here(done2, FixupKind::B);
            }

            // Control Flow (with loop-backedge fuel & interrupt check!)
            Op::Jump(target) => {
                let target_pc = target as usize;
                if target_pc <= pc {
                    emit_loop_check(&mut a);
                }
                a.emit_b_bc(FixupKind::B, target_pc);
            }
            Op::JumpIfFalse(target) => {
                let target_pc = target as usize;
                if target_pc <= pc {
                    emit_loop_check(&mut a);
                }
                // Jump if falsy: (< TAG_BASE && (d == 0.0 || NaN)) || (TAG_BASE <= acc < TAG_TRUE)
                a.cmp_reg(22, 26);
                let is_tag = a.pos();
                a.emit(0);
                a.fmov_d_from_x(0, 22);
                a.fcmp_d_zero(0);
                a.emit_b_bc(FixupKind::BCond(COND_EQ), target_pc);
                a.emit_b_bc(FixupKind::BCond(COND_VS), target_pc);
                let done = a.pos();
                a.emit(0);
                a.patch_here(is_tag, FixupKind::BCond(COND_HS));
                a.mov_imm64(1, TAG_TRUE);
                a.cmp_reg(22, 1);
                a.emit_b_bc(FixupKind::BCond(COND_LO), target_pc);
                a.patch_here(done, FixupKind::B);
            }
            Op::JumpIfTrue(target) => {
                let target_pc = target as usize;
                if target_pc <= pc {
                    emit_loop_check(&mut a);
                }
                a.cmp_reg(22, 26);
                let is_tag = a.pos();
                a.emit(0);
                a.fmov_d_from_x(0, 22);
                a.fcmp_d_zero(0);
                let is_z = a.pos();
                a.emit(0);
                let is_nan = a.pos();
                a.emit(0);
                a.emit_b_bc(FixupKind::B, target_pc);
                a.patch_here(is_tag, FixupKind::BCond(COND_HS));
                a.mov_imm64(1, TAG_TRUE);
                a.cmp_reg(22, 1);
                a.emit_b_bc(FixupKind::BCond(COND_HS), target_pc);
                a.patch_here(is_z, FixupKind::BCond(COND_EQ));
                a.patch_here(is_nan, FixupKind::BCond(COND_VS));
            }
            Op::JumpIfNullish(target) => {
                let target_pc = target as usize;
                a.cmp_reg(22, 26); // TAG_UNDEF
                a.emit_b_bc(FixupKind::BCond(COND_EQ), target_pc);
                a.mov_imm64(1, TAG_NULL);
                a.cmp_reg(22, 1);
                a.emit_b_bc(FixupKind::BCond(COND_EQ), target_pc);
            }
            Op::JumpIfNotNullish(target) => {
                let target_pc = target as usize;
                a.cmp_reg(22, 26);
                let skip1 = a.pos();
                a.emit(0);
                a.mov_imm64(1, TAG_NULL);
                a.cmp_reg(22, 1);
                let skip2 = a.pos();
                a.emit(0);
                a.emit_b_bc(FixupKind::B, target_pc);
                a.patch_here(skip1, FixupKind::BCond(COND_EQ));
                a.patch_here(skip2, FixupKind::BCond(COND_EQ));
            }

            // Property & TypedArray Access (INLINE ARM64 Fast Path + Dynamic IC Fallback!)
            Op::GetNamedProp { obj, name, ic_slot } => {
                let fb = chunk.feedback.get(ic_slot as usize).map(|c| c.get());
                a.load_jreg(2, obj);
                let mut miss_branches: Vec<(usize, FixupKind)> = Vec::new();
                let mut emit_done_jump = false;
                match fb {
                    Some(IcEntry::Own { map, slot }) if (slot as u32) * 8 < 32768 => {
                        emit_done_jump = true;
                        // Check TAG_OBJ
                        a.lsr_imm(9, 2, 48);
                        a.mov_imm64(10, 0xFFFD);
                        a.cmp_reg(9, 10);
                        let m1 = a.pos(); a.emit(0); miss_branches.push((m1, FixupKind::BCond(COND_NE)));
                        a.mov_w_zext(9, 2); // oid
                        a.ldr_uoff(10, 19, OFF_ENV_META_LEN);
                        a.cmp_reg(9, 10);
                        let m2 = a.pos(); a.emit(0); miss_branches.push((m2, FixupKind::BCond(COND_HS)));
                        a.ldr_uoff(11, 19, OFF_ENV_META_PTR);
                        a.add_lsl(10, 11, 9, 4); // &fast_meta[oid]
                        a.ldr_w_uoff(11, 10, 0); // meta.map_id
                        a.mov_imm64(12, map.0 as u64);
                        a.cmp_w_reg(11, 12);
                        let m3 = a.pos(); a.emit(0); miss_branches.push((m3, FixupKind::BCond(COND_NE)));
                        a.ldr_uoff(10, 10, 8); // meta.slots_ptr
                        a.ldr_uoff(11, 10, (slot as u32) * 8); // fast_slots[slot]
                        a.cmp_reg(11, 28); // == TAG_DEOPT (String/BigInt)?
                        let m4 = a.pos(); a.emit(0); miss_branches.push((m4, FixupKind::BCond(COND_EQ)));
                        a.mov_reg(22, 11);
                    }
                    Some(IcEntry::Own2 { map1, slot1, map2, slot2 })
                        if (slot1 as u32) * 8 < 32768 && (slot2 as u32) * 8 < 32768 =>
                    {
                        emit_done_jump = true;
                        a.lsr_imm(9, 2, 48);
                        a.mov_imm64(10, 0xFFFD);
                        a.cmp_reg(9, 10);
                        let m1 = a.pos(); a.emit(0); miss_branches.push((m1, FixupKind::BCond(COND_NE)));
                        a.mov_w_zext(9, 2);
                        a.ldr_uoff(10, 19, OFF_ENV_META_LEN);
                        a.cmp_reg(9, 10);
                        let m2 = a.pos(); a.emit(0); miss_branches.push((m2, FixupKind::BCond(COND_HS)));
                        a.ldr_uoff(11, 19, OFF_ENV_META_PTR);
                        a.add_lsl(10, 11, 9, 4);
                        a.ldr_w_uoff(11, 10, 0); // meta.map_id
                        a.mov_imm64(12, map1.0 as u64);
                        a.cmp_w_reg(11, 12);
                        let try2 = a.pos(); a.emit(0);
                        a.ldr_uoff(10, 10, 8);
                        a.ldr_uoff(11, 10, (slot1 as u32) * 8);
                        let check_deopt = a.pos(); a.emit(0);
                        a.patch_here(try2, FixupKind::BCond(COND_NE));
                        a.mov_imm64(12, map2.0 as u64);
                        a.cmp_w_reg(11, 12);
                        let m3 = a.pos(); a.emit(0); miss_branches.push((m3, FixupKind::BCond(COND_NE)));
                        a.ldr_uoff(10, 10, 8);
                        a.ldr_uoff(11, 10, (slot2 as u32) * 8);
                        a.patch_here(check_deopt, FixupKind::B);
                        a.cmp_reg(11, 28);
                        let m4 = a.pos(); a.emit(0); miss_branches.push((m4, FixupKind::BCond(COND_EQ)));
                        a.mov_reg(22, 11);
                    }
                    Some(IcEntry::Proto2 {
                        recv_map1,
                        recv_proto1,
                        recv_map2,
                        recv_proto2,
                        holder,
                        holder_map,
                        slot,
                    }) if (slot as u32) * 8 < 32768 => {
                        emit_done_jump = true;
                        let rp1 = recv_proto1.map(|p| p.0 + 1).unwrap_or(0);
                        let rp2 = recv_proto2.map(|p| p.0 + 1).unwrap_or(0);
                        a.lsr_imm(9, 2, 48);
                        a.mov_imm64(10, 0xFFFD);
                        a.cmp_reg(9, 10);
                        let m1 = a.pos(); a.emit(0); miss_branches.push((m1, FixupKind::BCond(COND_NE)));
                        a.mov_w_zext(9, 2);
                        a.ldr_uoff(10, 19, OFF_ENV_META_LEN);
                        a.cmp_reg(9, 10);
                        let m2 = a.pos(); a.emit(0); miss_branches.push((m2, FixupKind::BCond(COND_HS)));
                        a.ldr_uoff(11, 19, OFF_ENV_META_PTR);
                        a.add_lsl(12, 11, 9, 4);
                        a.ldr_w_uoff(13, 12, 0); // recv.map_id
                        a.ldr_w_uoff(15, 12, 4); // recv.proto_p1
                        a.mov_imm64(14, recv_map1.0 as u64);
                        a.cmp_w_reg(13, 14);
                        let try2a = a.pos(); a.emit(0);
                        a.mov_imm64(14, rp1 as u64);
                        a.cmp_w_reg(15, 14);
                        let hit1 = a.pos(); a.emit(0);
                        a.patch_here(try2a, FixupKind::BCond(COND_NE));
                        a.mov_imm64(14, recv_map2.0 as u64);
                        a.cmp_w_reg(13, 14);
                        let m3 = a.pos(); a.emit(0); miss_branches.push((m3, FixupKind::BCond(COND_NE)));
                        a.mov_imm64(14, rp2 as u64);
                        a.cmp_w_reg(15, 14);
                        let m4 = a.pos(); a.emit(0); miss_branches.push((m4, FixupKind::BCond(COND_NE)));
                        a.patch_here(hit1, FixupKind::BCond(COND_EQ));
                        a.mov_imm64(9, holder.0 as u64);
                        a.cmp_reg(9, 10);
                        let m5 = a.pos(); a.emit(0); miss_branches.push((m5, FixupKind::BCond(COND_HS)));
                        a.add_lsl(12, 11, 9, 4);
                        a.ldr_w_uoff(13, 12, 0);
                        a.mov_imm64(14, holder_map.0 as u64);
                        a.cmp_w_reg(13, 14);
                        let m6 = a.pos(); a.emit(0); miss_branches.push((m6, FixupKind::BCond(COND_NE)));
                        a.ldr_uoff(12, 12, 8);
                        a.ldr_uoff(11, 12, (slot as u32) * 8);
                        a.cmp_reg(11, 28);
                        let m7 = a.pos(); a.emit(0); miss_branches.push((m7, FixupKind::BCond(COND_EQ)));
                        a.mov_reg(22, 11);
                    }
                    Some(IcEntry::Proto {
                        recv_map,
                        recv_proto,
                        holder,
                        holder_map,
                        slot,
                    }) if (slot as u32) * 8 < 32768 => {
                        emit_done_jump = true;
                        let proto_p1 = recv_proto.map(|p| p.0 + 1).unwrap_or(0);
                        a.lsr_imm(9, 2, 48);
                        a.mov_imm64(10, 0xFFFD);
                        a.cmp_reg(9, 10);
                        let m1 = a.pos(); a.emit(0); miss_branches.push((m1, FixupKind::BCond(COND_NE)));
                        a.mov_w_zext(9, 2);
                        a.ldr_uoff(10, 19, OFF_ENV_META_LEN);
                        a.cmp_reg(9, 10);
                        let m2 = a.pos(); a.emit(0); miss_branches.push((m2, FixupKind::BCond(COND_HS)));
                        a.ldr_uoff(11, 19, OFF_ENV_META_PTR);
                        a.add_lsl(12, 11, 9, 4);
                        a.ldr_w_uoff(13, 12, 0); // recv.map_id
                        a.mov_imm64(14, recv_map.0 as u64);
                        a.cmp_w_reg(13, 14);
                        let m3 = a.pos(); a.emit(0); miss_branches.push((m3, FixupKind::BCond(COND_NE)));
                        a.ldr_w_uoff(13, 12, 4); // recv.proto_p1
                        a.mov_imm64(14, proto_p1 as u64);
                        a.cmp_w_reg(13, 14);
                        let m4 = a.pos(); a.emit(0); miss_branches.push((m4, FixupKind::BCond(COND_NE)));
                        // Check holder
                        a.mov_imm64(9, holder.0 as u64);
                        a.cmp_reg(9, 10); // holder < meta_len
                        let m5 = a.pos(); a.emit(0); miss_branches.push((m5, FixupKind::BCond(COND_HS)));
                        a.add_lsl(12, 11, 9, 4);
                        a.ldr_w_uoff(13, 12, 0); // holder.map_id
                        a.mov_imm64(14, holder_map.0 as u64);
                        a.cmp_w_reg(13, 14);
                        let m6 = a.pos(); a.emit(0); miss_branches.push((m6, FixupKind::BCond(COND_NE)));
                        a.ldr_uoff(12, 12, 8); // holder.slots_ptr
                        a.ldr_uoff(11, 12, (slot as u32) * 8);
                        a.cmp_reg(11, 28);
                        let m7 = a.pos(); a.emit(0); miss_branches.push((m7, FixupKind::BCond(COND_EQ)));
                        a.mov_reg(22, 11);
                    }
                    Some(IcEntry::Missing {
                        recv_map,
                        recv_proto,
                        proto_map,
                    }) => {
                        emit_done_jump = true;
                        let proto_p1 = recv_proto.map(|p| p.0 + 1).unwrap_or(0);
                        a.lsr_imm(9, 2, 48);
                        a.mov_imm64(10, 0xFFFD);
                        a.cmp_reg(9, 10);
                        let m1 = a.pos(); a.emit(0); miss_branches.push((m1, FixupKind::BCond(COND_NE)));
                        a.mov_w_zext(9, 2);
                        a.ldr_uoff(10, 19, OFF_ENV_META_LEN);
                        a.cmp_reg(9, 10);
                        let m2 = a.pos(); a.emit(0); miss_branches.push((m2, FixupKind::BCond(COND_HS)));
                        a.ldr_uoff(11, 19, OFF_ENV_META_PTR);
                        a.add_lsl(12, 11, 9, 4);
                        a.ldr_w_uoff(13, 12, 0);
                        a.mov_imm64(14, recv_map.0 as u64);
                        a.cmp_w_reg(13, 14);
                        let m3 = a.pos(); a.emit(0); miss_branches.push((m3, FixupKind::BCond(COND_NE)));
                        a.ldr_w_uoff(13, 12, 4);
                        a.mov_imm64(14, proto_p1 as u64);
                        a.cmp_w_reg(13, 14);
                        let m4 = a.pos(); a.emit(0); miss_branches.push((m4, FixupKind::BCond(COND_NE)));
                        if let Some(poid) = recv_proto {
                            a.mov_imm64(9, poid.0 as u64);
                            a.cmp_reg(9, 10);
                            let m5 = a.pos(); a.emit(0); miss_branches.push((m5, FixupKind::BCond(COND_HS)));
                            a.add_lsl(12, 11, 9, 4);
                            a.ldr_w_uoff(13, 12, 0);
                            a.mov_imm64(14, proto_map.0 as u64);
                            a.cmp_w_reg(13, 14);
                            let m6 = a.pos(); a.emit(0); miss_branches.push((m6, FixupKind::BCond(COND_NE)));
                        }
                        a.mov_reg(22, 26); // TAG_UNDEF
                    }
                    _ => {}
                }
                let done_j = if emit_done_jump {
                    let j = a.pos();
                    a.emit(0);
                    for (idx, kind) in miss_branches {
                        a.patch_here(idx, kind);
                    }
                    Some(j)
                } else {
                    None
                };
                // Slow path: dynamic IC lookup (still zero deopt on IC miss!)
                a.ldr_uoff(0, 19, OFF_ENV_ISO);
                a.mov_reg(1, 25);
                // x2 already holds obj_jval!
                a.mov_imm64(3, name as u64);
                a.mov_imm64(4, ic_slot as u64);
                a.call_helper(OFF_GET_PROP_IC);
                a.cmp_reg(0, 28);
                a.emit_deopt(FixupKind::BCond(COND_EQ), pc);
                a.mov_reg(22, 0);
                if let Some(j) = done_j {
                    a.patch_here(j, FixupKind::B);
                }
            }
            Op::SetNamedProp { obj, name, ic_slot } => {
                a.ldr_uoff(0, 19, OFF_ENV_ISO);
                a.mov_reg(1, 25);
                a.load_jreg(2, obj);
                a.mov_imm64(3, name as u64);
                a.mov_imm64(4, ic_slot as u64);
                a.mov_reg(5, 22);
                a.call_helper(OFF_SET_PROP_IC);
                a.emit_deopt(FixupKind::Cbnz(0), pc);
            }
            Op::GetKeyedProp { obj, key } => {
                // INLINE ARM64 TypedArray Fast Path (Float32, Uint16, Uint32, Int32, Float64)!
                a.load_jreg(1, obj);
                a.load_jreg(2, key);
                let mut slow_br: Vec<(usize, FixupKind)> = Vec::new();
                // Check obj is TAG_OBJ and key < TAG_BASE
                a.lsr_imm(9, 1, 48);
                a.mov_imm64(10, 0xFFFD);
                a.cmp_reg(9, 10);
                let s1 = a.pos(); a.emit(0); slow_br.push((s1, FixupKind::BCond(COND_NE)));
                a.cmp_reg(2, 26);
                let s2 = a.pos(); a.emit(0); slow_br.push((s2, FixupKind::BCond(COND_HS)));
                // Convert key f64 -> non-negative exact integer index in x10
                a.fmov_d_from_x(0, 2);
                a.fcvtzs_x_d(10, 0);
                a.scvtf_d_x(1, 10);
                a.fcmp_d(0, 1);
                let s3 = a.pos(); a.emit(0); slow_br.push((s3, FixupKind::BCond(COND_NE)));
                // Bounds check oid < meta_len
                a.mov_w_zext(9, 1);
                a.ldr_uoff(11, 19, OFF_ENV_META_LEN);
                a.cmp_reg(9, 11);
                let s4 = a.pos(); a.emit(0); slow_br.push((s4, FixupKind::BCond(COND_HS)));
                a.ldr_uoff(11, 19, OFF_ENV_TA_PTR);
                a.add_lsl(11, 11, 9, 4); // &fast_ta[oid]
                a.ldr_w_uoff(12, 11, 12); // ta.kind
                let s5 = a.pos(); a.emit(0); slow_br.push((s5, FixupKind::Cbz(12)));
                a.ldr_w_uoff(13, 11, 8); // ta.length (zero-extended to x13)
                a.cmp_reg(10, 13); // unsigned idx < length (also rejects negative idx!)
                let s6 = a.pos(); a.emit(0); slow_br.push((s6, FixupKind::BCond(COND_HS)));
                a.ldr_uoff(11, 11, 0); // ta.data_ptr
                // Dispatch kind: 1=Float32, 2=Uint16, 3=Uint32, 4=Int32, 5=Float64
                a.mov_imm64(14, 1);
                a.cmp_w_reg(12, 14);
                let not_f32 = a.pos(); a.emit(0);
                a.ldr_s_reg_lsl2(0, 11, 10);
                a.fcvt_d_s(0, 0);
                a.fmov_x_from_d(22, 0);
                let done1 = a.pos(); a.emit(0);

                a.patch_here(not_f32, FixupKind::BCond(COND_NE));
                a.mov_imm64(14, 2);
                a.cmp_w_reg(12, 14);
                let not_u16 = a.pos(); a.emit(0);
                a.ldrh_w_reg_lsl1(13, 11, 10);
                a.ucvtf_d_w(0, 13);
                a.fmov_x_from_d(22, 0);
                let done2 = a.pos(); a.emit(0);

                a.patch_here(not_u16, FixupKind::BCond(COND_NE));
                a.mov_imm64(14, 3);
                a.cmp_w_reg(12, 14);
                let not_u32 = a.pos(); a.emit(0);
                a.ldr_w_reg_lsl2(13, 11, 10);
                a.ucvtf_d_w(0, 13);
                a.fmov_x_from_d(22, 0);
                let done3 = a.pos(); a.emit(0);

                a.patch_here(not_u32, FixupKind::BCond(COND_NE));
                a.mov_imm64(14, 4);
                a.cmp_w_reg(12, 14);
                let not_i32 = a.pos(); a.emit(0);
                a.ldr_w_reg_lsl2(13, 11, 10);
                a.scvtf_d_w(0, 13);
                a.fmov_x_from_d(22, 0);
                let done4 = a.pos(); a.emit(0);

                a.patch_here(not_i32, FixupKind::BCond(COND_NE));
                a.mov_imm64(14, 5);
                a.cmp_w_reg(12, 14);
                let s7 = a.pos(); a.emit(0); slow_br.push((s7, FixupKind::BCond(COND_NE)));
                a.ldr_d_reg_lsl3(0, 11, 10);
                a.fmov_x_from_d(22, 0);
                let done5 = a.pos(); a.emit(0);

                // Slow fallback (Array, Int8/Uint8, out-of-bounds, string key)
                for (idx, kind) in slow_br {
                    a.patch_here(idx, kind);
                }
                a.ldr_uoff(0, 19, OFF_ENV_ISO);
                // x1=obj, x2=key still intact!
                a.call_helper(OFF_GET_KEYED);
                a.cmp_reg(0, 28);
                a.emit_deopt(FixupKind::BCond(COND_EQ), pc);
                a.mov_reg(22, 0);

                a.patch_here(done1, FixupKind::B);
                a.patch_here(done2, FixupKind::B);
                a.patch_here(done3, FixupKind::B);
                a.patch_here(done4, FixupKind::B);
                a.patch_here(done5, FixupKind::B);
            }
            Op::SetKeyedProp { obj, key } => {
                a.ldr_uoff(0, 19, OFF_ENV_ISO);
                a.load_jreg(1, obj);
                a.load_jreg(2, key);
                a.mov_reg(3, 22);
                a.call_helper(OFF_SET_KEYED);
                a.emit_deopt(FixupKind::Cbnz(0), pc);
            }

            // Direct ARM64-to-ARM64 JIT Calls (skips C helper, Rc::clone, & Rc::drop!)
            Op::Call {
                callee,
                receiver,
                first_arg,
                arg_count,
                ..
            } => {
                a.load_jreg(1, callee);
                // If callee is undefined (e.g. builtin method dispatch on Array/TypedArray), deopt to pc!
                a.cmp_reg(1, 26);
                a.emit_deopt(FixupKind::BCond(COND_EQ), pc);
                a.load_jreg(2, receiver);

                // Inline ARM64-to-ARM64 fast path via `fast_fn[callee_oid]`
                let mut slow_call: Vec<(usize, FixupKind)> = Vec::new();
                a.lsr_imm(9, 1, 48);
                a.mov_imm64(10, 0xFFFD);
                a.cmp_reg(9, 10);
                let sc1 = a.pos(); a.emit(0); slow_call.push((sc1, FixupKind::BCond(COND_NE)));
                a.mov_w_zext(9, 1); // callee_oid
                a.ldr_uoff(10, 19, OFF_ENV_META_LEN);
                a.cmp_reg(9, 10);
                let sc2 = a.pos(); a.emit(0); slow_call.push((sc2, FixupKind::BCond(COND_HS)));
                a.ldr_uoff(11, 19, OFF_ENV_FN_PTR);
                a.add_lsl(10, 11, 9, 5); // &fast_fn[callee_oid] (32 bytes each)
                a.ldr_uoff(16, 10, 0); // fn_meta.jit_fn
                let sc3 = a.pos(); a.emit(0); slow_call.push((sc3, FixupKind::Cbz(16)));
                // Stack depth check
                a.ldr_uoff(11, 19, OFF_ENV_DEPTH);
                a.ldr_uoff(12, 19, OFF_ENV_MAX_DEPTH);
                a.cmp_reg(11, 12);
                let sc4 = a.pos(); a.emit(0); slow_call.push((sc4, FixupKind::BCond(COND_HS)));
                a.add_imm(11, 11, 1);
                a.str_uoff(11, 19, OFF_ENV_DEPTH);
                // Set up JitEntryFn args: x0=env, x1=chunk_ptr, x2=upvals_ptr, x3=recv, x4=args_ptr, x5=argc, x6=helpers
                a.mov_reg(0, 19);
                a.mov_reg(3, 2); // recv (currently in x2)
                a.ldr_uoff(1, 10, 8); // chunk_ptr
                a.ldr_uoff(2, 10, 16); // upvals_ptr
                a.add_imm(4, 20, (first_arg as u32) * 8);
                a.mov_imm64(5, arg_count as u64);
                a.mov_reg(6, 24); // helpers
                a.blr(16);
                // Decrement depth
                a.ldr_uoff(11, 19, OFF_ENV_DEPTH);
                a.sub_imm(11, 11, 1);
                a.str_uoff(11, 19, OFF_ENV_DEPTH);
                let after_call = a.pos();
                a.emit(0);

                // Slow fallback (uncompiled JS, native fn, bound fn, stack overflow)
                for (idx, kind) in slow_call {
                    a.patch_here(idx, kind);
                }
                a.ldr_uoff(0, 19, OFF_ENV_ISO);
                // x1=callee, x2=receiver still intact!
                a.add_imm(3, 20, (first_arg as u32) * 8);
                a.mov_imm64(4, arg_count as u64);
                a.call_helper(OFF_CALL_FN);

                a.patch_here(after_call, FixupKind::B);
                a.mov_imm64(1, TAG_ERROR);
                a.cmp_reg(0, 1);
                a.emit_b_err(FixupKind::BCond(COND_EQ));
                a.cmp_reg(0, 28); // TAG_DEOPT (callee returned a String in jit_deopt_acc -> resume at pc+1!)
                a.emit_deopt(FixupKind::BCond(COND_EQ), pc + 1);
                a.mov_reg(22, 0);
            }
            Op::CallDirect {
                func_const,
                first_arg,
                arg_count,
            } => {
                // Direct ARM64-to-ARM64 `blr` when the IIFE is already JIT-compiled and captures <= 1 outer upvalue!
                let inline_target = match chunk.constants.get(func_const as usize) {
                    Some(ConstVal::Function(fc))
                        if fc.jit_state.get() == 1
                            && fc.upvalues.len() <= 1
                            && fc.upvalues.iter().all(|u| !u.is_local) =>
                    {
                        Some((
                            fc.jit_fn.get(),
                            Rc::as_ptr(fc) as u64,
                            fc.upvalues.first().map(|u| u.index),
                        ))
                    }
                    _ => None,
                };
                if let Some((fn_addr, fc_ptr, uv_idx)) = inline_target {
                    let mut slow_cd: Vec<(usize, FixupKind)> = Vec::new();
                    a.ldr_uoff(11, 19, OFF_ENV_DEPTH);
                    a.ldr_uoff(12, 19, OFF_ENV_MAX_DEPTH);
                    a.cmp_reg(11, 12);
                    let sc = a.pos(); a.emit(0); slow_cd.push((sc, FixupKind::BCond(COND_HS)));
                    a.add_imm(11, 11, 1);
                    a.str_uoff(11, 19, OFF_ENV_DEPTH);
                    a.mov_reg(0, 19);
                    a.mov_imm64(1, fc_ptr);
                    if let Some(u) = uv_idx {
                        a.add_imm(2, 23, (u as u32) * 8);
                    } else {
                        a.mov_imm64(2, 0);
                    }
                    a.mov_reg(3, 26); // this = undefined
                    a.add_imm(4, 20, (first_arg as u32) * 8);
                    a.mov_imm64(5, arg_count as u64);
                    a.mov_reg(6, 24);
                    a.mov_imm64(16, fn_addr as u64);
                    a.blr(16);
                    a.ldr_uoff(11, 19, OFF_ENV_DEPTH);
                    a.sub_imm(11, 11, 1);
                    a.str_uoff(11, 19, OFF_ENV_DEPTH);
                    let after_cd = a.pos();
                    a.emit(0);
                    for (idx, kind) in slow_cd {
                        a.patch_here(idx, kind);
                    }
                    a.ldr_uoff(0, 19, OFF_ENV_ISO);
                    a.mov_reg(1, 25);
                    a.mov_imm64(2, func_const as u64);
                    a.mov_reg(3, 23);
                    a.add_imm(4, 20, (first_arg as u32) * 8);
                    a.mov_imm64(5, arg_count as u64);
                    a.call_helper(OFF_CALL_DIRECT);
                    a.patch_here(after_cd, FixupKind::B);
                } else {
                    a.ldr_uoff(0, 19, OFF_ENV_ISO);
                    a.mov_reg(1, 25);
                    a.mov_imm64(2, func_const as u64);
                    a.mov_reg(3, 23);
                    a.add_imm(4, 20, (first_arg as u32) * 8);
                    a.mov_imm64(5, arg_count as u64);
                    a.call_helper(OFF_CALL_DIRECT);
                }
                a.mov_imm64(1, TAG_ERROR);
                a.cmp_reg(0, 1);
                a.emit_b_err(FixupKind::BCond(COND_EQ));
                a.cmp_reg(0, 28);
                a.emit_deopt(FixupKind::BCond(COND_EQ), pc + 1);
                a.mov_reg(22, 0);
            }

            Op::Return => {
                a.mov_reg(0, 22);
                a.emit_b_epilogue(FixupKind::B);
            }

            // Any other opcode cleanly deopts to Ignition at this exact `pc`
            _ => {
                a.emit_deopt(FixupKind::B, pc);
            }
        }
    }

    // Fallthrough return undefined
    a.bc_offsets[chunk.code.len()] = a.pos();
    a.mov_reg(0, 26); // return undefined

    // ── Epilogue ──────────────────────────────────────────────────────────
    let epilogue_pos = a.pos();
    if frame_bytes > 0 {
        a.add_imm(31, 31, frame_bytes);
    }
    a.ldp_post(27, 28);
    a.ldp_post(25, 26);
    a.ldp_post(23, 24);
    a.ldp_post(21, 22);
    a.ldp_post(19, 20);
    a.ldp_post(29, 30);
    a.ret();

    // Error epilogue (returns TAG_ERROR)
    let err_pos = a.pos();
    a.mov_imm64(0, TAG_ERROR);
    let rel_to_epi = (epilogue_pos as isize - a.pos() as isize) as i32;
    a.emit(Asm::encode_branch(FixupKind::B, rel_to_epi));

    // ── Deopt Trampolines (one per unique `bc_pc`) ────────────────────────
    let mut deopt_trampolines: Vec<(usize, usize)> = Vec::new();
    let sites = std::mem::take(&mut a.deopt_sites);
    for (insn_idx, kind, bc_pc) in sites {
        let tramp_pos = if let Some(&(_, p)) = deopt_trampolines.iter().find(|&&(k, _)| k == bc_pc)
        {
            p
        } else {
            let p = a.pos();
            a.ldr_uoff(0, 19, OFF_ENV_ISO); // iso
            a.mov_reg(1, 25); // chunk
            a.mov_reg(2, 23); // upvals
            a.mov_reg(3, 21); // this_jval
            a.mov_reg(4, 20); // regs_ptr
            a.mov_imm64(5, reg_count as u64);
            a.mov_reg(6, 22); // acc_jval
            a.mov_imm64(7, bc_pc as u64);
            a.call_helper(OFF_DEOPT_RESUME);
            let rel = (epilogue_pos as isize - a.pos() as isize) as i32;
            a.emit(Asm::encode_branch(FixupKind::B, rel));
            deopt_trampolines.push((bc_pc, p));
            p
        };
        let rel = (tramp_pos as isize - insn_idx as isize) as i32;
        a.code[insn_idx] = Asm::encode_branch(kind, rel);
    }

    // Patch bytecode jumps & epilogue jumps
    for (idx, kind, target_bc) in a.bc_fixups {
        let target_pos = a.bc_offsets[target_bc.min(chunk.code.len())];
        let rel = (target_pos as isize - idx as isize) as i32;
        a.code[idx] = Asm::encode_branch(kind, rel);
    }
    for (idx, kind) in a.epilogue_fixups {
        let rel = (epilogue_pos as isize - idx as isize) as i32;
        a.code[idx] = Asm::encode_branch(kind, rel);
    }
    for (idx, kind) in a.err_epilogue_fixups {
        let rel = (err_pos as isize - idx as isize) as i32;
        a.code[idx] = Asm::encode_branch(kind, rel);
    }

    let addr = JIT_POOL.with(|pool| pool.borrow_mut().alloc_code(&a.code));
    if let Some(ptr) = addr {
        chunk.jit_fn.set(ptr);
        chunk.jit_state.set(1);
        Some(ptr)
    } else {
        chunk.jit_state.set(2);
        None
    }
}

fn emit_loop_check(a: &mut Asm) {
    a.subs_imm(27, 27, 1);
    let ok = a.pos();
    a.emit(0); // b.gt ok
    a.ldr_uoff(0, 19, OFF_ENV_ISO);
    a.call_helper(OFF_CHECK_INT);
    a.emit_b_err(FixupKind::Cbnz(0));
    a.mov_imm64(27, 16384);
    a.patch_here(ok, FixupKind::BCond(COND_GT));
}
