//! V8 Ignition Bytecode Virtual Machine, Inline Cache (`FeedbackVector`), Microtasks & Isolate.

use crate::bigint::JsBigInt;
use crate::builtins::{dispatch_builtin_method, register_builtins};
use crate::bytecode::{compile_program, BytecodeChunk, ConstVal, IcEntry, MathUnaryOp, Op, REG_THIS};
use crate::heap::{Heap, HeapStats, JsClosure, ObjectKind, PromiseState, UpvalueCell};
use crate::parser::parse_program;
use crate::value::{JsValue, ObjId, V8Error};
use std::cell::RefCell;
use std::collections::VecDeque;
use std::rc::Rc;

/// Native host callback signature (used by standard builtins & Blink DOM bindings).
pub type NativeFn = Rc<dyn Fn(&mut Isolate, JsValue, &[JsValue]) -> Result<JsValue, V8Error>>;

/// Dynamic property interceptor for embedder HostData objects (e.g., DOM Element.innerHTML / style).
pub type HostPropGetter = Box<dyn Fn(&mut Isolate, u32, u64, &str) -> Option<JsValue>>;
pub type HostPropSetter = Box<dyn Fn(&mut Isolate, u32, u64, &str, JsValue) -> bool>;

/// Configuration limits enforced per V8 Isolate (aligned with Solid metering).
#[derive(Debug, Clone)]
pub struct IsolateConfig {
    pub max_fuel: u64,
    pub max_heap_objects: usize,
    pub max_heap_bytes: usize,
    pub max_call_depth: usize,
}

impl Default for IsolateConfig {
    fn default() -> Self {
        Self {
            max_fuel: 20_000_000_000,
            max_heap_objects: 4_000_000,
            max_heap_bytes: 512 * 1024 * 1024,
            max_call_depth: 256,
        }
    }
}

struct Microtask {
    callback: ObjId,
    arg: JsValue,
    chained_promise: Option<ObjId>,
}

struct TimerEntry {
    id: u32,
    callback: JsValue,
    _delay_ms: u64,
    cancelled: bool,
}

enum RegStore {
    /// Zero-boxing flat register array for functions without nested closures (recycled via `Isolate::reg_pool`).
    Flat(Vec<JsValue>),
    /// Boxed upvalue cells only for functions that create nested closures.
    Boxed(Vec<UpvalueCell>),
}

impl RegStore {
    #[inline(always)]
    fn get(&self, r: u16) -> JsValue {
        match self {
            Self::Flat(v) => v[r as usize].clone(),
            Self::Boxed(v) => v[r as usize].borrow().clone(),
        }
    }

    #[inline(always)]
    fn get_f64(&self, r: u16) -> f64 {
        match self {
            Self::Flat(v) => v[r as usize].to_f64(),
            Self::Boxed(v) => v[r as usize].borrow().to_f64(),
        }
    }

    #[inline(always)]
    fn get_i32(&self, r: u16) -> i32 {
        match self {
            Self::Flat(v) => v[r as usize].to_i32(),
            Self::Boxed(v) => v[r as usize].borrow().to_i32(),
        }
    }

    #[inline(always)]
    fn get_u32(&self, r: u16) -> u32 {
        match self {
            Self::Flat(v) => v[r as usize].to_u32(),
            Self::Boxed(v) => v[r as usize].borrow().to_u32(),
        }
    }

    #[inline(always)]
    fn get_oid(&self, r: u16) -> Option<ObjId> {
        match self {
            Self::Flat(v) => match v[r as usize] {
                JsValue::Object(oid) => Some(oid),
                _ => None,
            },
            Self::Boxed(v) => match *v[r as usize].borrow() {
                JsValue::Object(oid) => Some(oid),
                _ => None,
            },
        }
    }

    #[inline(always)]
    fn set(&mut self, r: u16, val: JsValue) {
        match self {
            Self::Flat(v) => v[r as usize] = val,
            Self::Boxed(v) => *v[r as usize].borrow_mut() = val,
        }
    }

    #[inline(always)]
    fn get_cell(&self, r: u16) -> UpvalueCell {
        match self {
            Self::Boxed(v) => v[r as usize].clone(),
            Self::Flat(v) => Rc::new(RefCell::new(v[r as usize].clone())),
        }
    }
}

enum FrameOutcome {
    Returned(JsValue),
    Suspended(ObjId),
}

struct CallFrame {
    chunk: Rc<BytecodeChunk>,
    regs: RegStore,
    this_val: JsValue,
    upvalues: Rc<[UpvalueCell]>,
    try_stack: Vec<(u32, u16)>,
    pc: usize,
}

impl CallFrame {
    #[inline(always)]
    fn reg_oid(&self, r: u16) -> Option<ObjId> {
        if r == REG_THIS {
            match self.this_val {
                JsValue::Object(oid) => Some(oid),
                _ => None,
            }
        } else {
            self.regs.get_oid(r)
        }
    }

    #[inline(always)]
    fn reg_val(&self, r: u16) -> JsValue {
        if r == REG_THIS {
            self.this_val.clone()
        } else {
            self.regs.get(r)
        }
    }

    fn code_hint(&self, pc: usize) -> String {
        let start = pc.saturating_sub(16);
        let mut hints = Vec::new();
        for op in &self.chunk.code[start..pc.min(self.chunk.code.len())] {
            match *op {
                Op::LdaGlobal { name: c, .. }
                | Op::GetNamedProp { name: c, .. }
                | Op::SetNamedProp { name: c, .. }
                | Op::LdaConst(c) => {
                    if let Some(ConstVal::Str(s)) = self.chunk.constants.get(c as usize) {
                        if s.len() <= 32 {
                            hints.push(s.clone());
                        }
                    }
                }
                _ => {}
            }
        }
        hints.join("->")
    }
}

/// Isolated V8 JavaScript runtime instance with metered execution, Hidden Classes, and GC.
pub struct Isolate {
    pub heap: Heap,
    pub config: IsolateConfig,
    global: ObjId,
    natives: Vec<NativeFn>,
    host_getter: Option<HostPropGetter>,
    host_setter: Option<HostPropSetter>,
    console_log: Vec<String>,
    microtasks: VecDeque<Microtask>,
    timers: Vec<TimerEntry>,
    next_timer_id: u32,
    instructions_executed: u64,
    fuel_remaining: u64,
    next_check: u64,
    call_depth: usize,
    rng_state: u64,
    last_thrown: Option<JsValue>,
    jit_error: Option<V8Error>,
    jit_deopt_acc: Option<JsValue>,
    reg_pool: Vec<Vec<JsValue>>,
    debug_js: u8,
    interrupt_hook: Option<Rc<dyn Fn() -> bool>>,
}

impl Isolate {
    pub fn new(config: IsolateConfig) -> Result<Self, V8Error> {
        let mut heap = Heap::new(config.max_heap_objects, config.max_heap_bytes);
        let global = heap.alloc(ObjectKind::Ordinary, None)?;
        let fuel = config.max_fuel;
        let debug_js = match std::env::var("HONEYCOMB_DEBUG_JS").as_deref() {
            Ok("2") => 2,
            Ok(_) => 1,
            Err(_) => 0,
        };
        let mut iso = Self {
            heap,
            config,
            global,
            natives: Vec::new(),
            host_getter: None,
            host_setter: None,
            console_log: Vec::new(),
            microtasks: VecDeque::new(),
            timers: Vec::new(),
            next_timer_id: 1,
            instructions_executed: 0,
            fuel_remaining: fuel,
            next_check: fuel.min(0x2_0000),
            call_depth: 0,
            rng_state: 0x9E37_79B9_7F4A_7C15,
            last_thrown: None,
            jit_error: None,
            jit_deopt_acc: None,
            reg_pool: Vec::with_capacity(64),
            debug_js,
            interrupt_hook: None,
        };
        register_builtins(&mut iso)?;
        Ok(iso)
    }

    pub fn global_object(&self) -> ObjId {
        self.global
    }

    pub fn set_global(&mut self, name: &str, value: JsValue) {
        self.heap.set_property(self.global, name, value);
    }

    pub fn get_global(&self, name: &str) -> JsValue {
        self.heap
            .get_property(self.global, name)
            .unwrap_or(JsValue::Undefined)
    }

    pub fn set_host_property_hooks(
        &mut self,
        getter: HostPropGetter,
        setter: HostPropSetter,
    ) {
        self.host_getter = Some(getter);
        self.host_setter = Some(setter);
    }

    /// Installs a periodic host callback invoked every ~131K VM instructions.
    /// Returning `false` cleanly interrupts JS execution (`V8Error::Interrupted`),
    /// allowing desktop event loops to stay responsive during heavy scripts.
    pub fn set_interrupt_hook(&mut self, hook: Option<Rc<dyn Fn() -> bool>>) {
        self.interrupt_hook = hook;
    }

    pub fn alloc_object(&mut self) -> Result<ObjId, V8Error> {
        self.heap.alloc(ObjectKind::Ordinary, None)
    }

    pub fn alloc_host_object(&mut self, tag: u32, handle: u64) -> Result<ObjId, V8Error> {
        self.heap.alloc(ObjectKind::HostData { tag, handle }, None)
    }

    pub fn register_native<F>(&mut self, name: &str, func: F) -> Result<ObjId, V8Error>
    where
        F: Fn(&mut Isolate, JsValue, &[JsValue]) -> Result<JsValue, V8Error> + 'static,
    {
        let id = self.natives.len() as u32;
        self.natives.push(Rc::new(func));
        self.heap.alloc(
            ObjectKind::NativeFunction {
                name: name.to_string(),
                id,
            },
            None,
        )
    }

    pub fn define_native_method<F>(
        &mut self,
        target: ObjId,
        name: &str,
        func: F,
    ) -> Result<(), V8Error>
    where
        F: Fn(&mut Isolate, JsValue, &[JsValue]) -> Result<JsValue, V8Error> + 'static,
    {
        let fn_id = self.register_native(name, func)?;
        self.heap.set_property(target, name, JsValue::Object(fn_id));
        Ok(())
    }

    pub fn refill_fuel(&mut self, amount: u64) {
        self.fuel_remaining = amount;
        self.next_check = self.instructions_executed.saturating_add(amount.min(0x2_0000));
    }

    pub fn instructions_executed(&self) -> u64 {
        self.instructions_executed
    }

    pub fn console_output(&self) -> &[String] {
        &self.console_log
    }

    pub fn take_console_output(&mut self) -> Vec<String> {
        std::mem::take(&mut self.console_log)
    }

    pub fn push_console_line(&mut self, line: String) {
        self.console_log.push(line);
    }

    pub fn next_random(&mut self) -> f64 {
        let mut x = self.rng_state;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.rng_state = x;
        ((x >> 11) as f64) / ((1u64 << 53) as f64)
    }

    pub fn schedule_timer(&mut self, callback: JsValue, delay_ms: u64) -> u32 {
        let id = self.next_timer_id;
        self.next_timer_id += 1;
        self.timers.push(TimerEntry {
            id,
            callback,
            _delay_ms: delay_ms,
            cancelled: false,
        });
        id
    }

    pub fn cancel_timer(&mut self, id: u32) {
        for t in &mut self.timers {
            if t.id == id {
                t.cancelled = true;
            }
        }
    }

    pub fn enqueue_microtask(&mut self, callback: ObjId, arg: JsValue) {
        self.microtasks.push_back(Microtask {
            callback,
            arg,
            chained_promise: None,
        });
    }

    pub fn enqueue_microtask_with_promise(
        &mut self,
        callback: ObjId,
        arg: JsValue,
        chained_promise: ObjId,
    ) {
        self.microtasks.push_back(Microtask {
            callback,
            arg,
            chained_promise: Some(chained_promise),
        });
    }

    pub fn resolve_promise(&mut self, pid: ObjId, value: JsValue) {
        if let JsValue::Object(inner_pid) = value {
            if inner_pid != pid {
                match self.heap.get(inner_pid).map(|o| &o.kind).cloned() {
                    Some(ObjectKind::Promise(PromiseState::Fulfilled(v))) => {
                        self.resolve_promise(pid, v);
                        return;
                    }
                    Some(ObjectKind::Promise(PromiseState::Rejected(e))) => {
                        self.reject_promise(pid, e);
                        return;
                    }
                    Some(ObjectKind::Promise(PromiseState::Pending { .. })) => {
                        let res_cb = self.register_native("__p_res", move |iso, _, args| {
                            iso.resolve_promise(pid, args.first().cloned().unwrap_or(JsValue::Undefined));
                            Ok(JsValue::Undefined)
                        });
                        let rej_cb = self.register_native("__p_rej", move |iso, _, args| {
                            iso.reject_promise(pid, args.first().cloned().unwrap_or(JsValue::Undefined));
                            Ok(JsValue::Undefined)
                        });
                        if let (Ok(rc), Ok(jc)) = (res_cb, rej_cb) {
                            if let Some(ObjectKind::Promise(PromiseState::Pending {
                                on_fulfilled,
                                on_rejected,
                            })) = self.heap.get_mut(inner_pid).map(|o| &mut o.kind)
                            {
                                on_fulfilled.push(rc);
                                on_rejected.push(jc);
                            }
                        }
                        return;
                    }
                    _ => {}
                }
            }
        }
        let cbs = match self.heap.get_mut(pid).map(|o| &mut o.kind) {
            Some(ObjectKind::Promise(st)) => match st {
                PromiseState::Pending { on_fulfilled, .. } => {
                    let list = std::mem::take(on_fulfilled);
                    *st = PromiseState::Fulfilled(value.clone());
                    list
                }
                _ => return,
            },
            _ => return,
        };
        for cb in cbs {
            self.enqueue_microtask(cb, value.clone());
        }
    }

    pub fn reject_promise(&mut self, pid: ObjId, err: JsValue) {
        if self.debug_js >= 2 {
            eprintln!("[reject promise {:?}] {}", pid, self.to_string(&err));
        }
        let cbs = match self.heap.get_mut(pid).map(|o| &mut o.kind) {
            Some(ObjectKind::Promise(st)) => match st {
                PromiseState::Pending { on_rejected, .. } => {
                    let list = std::mem::take(on_rejected);
                    *st = PromiseState::Rejected(err.clone());
                    list
                }
                _ => return,
            },
            _ => return,
        };
        for cb in cbs {
            self.enqueue_microtask(cb, err.clone());
        }
    }

    pub fn drain_microtasks(&mut self) -> Result<(), V8Error> {
        let mut guard = 0;
        while let Some(task) = self.microtasks.pop_front() {
            guard += 1;
            if guard > 10_000 {
                break;
            }
            let res = self.call_value(
                JsValue::Object(task.callback),
                JsValue::Undefined,
                &[task.arg],
            );
            if let Some(next_p) = task.chained_promise {
                match res {
                    Ok(v) => self.resolve_promise(next_p, v),
                    Err(e) => self.reject_promise(next_p, JsValue::Str(e.to_string())),
                }
            } else if let Err(e) = res {
                if self.debug_js > 0 {
                    eprintln!("[microtask err] {e}");
                }
            }
        }
        Ok(())
    }

    pub fn run_pending_timers(&mut self) -> Result<(), V8Error> {
        self.run_due_timers(u64::MAX)
    }

    pub fn run_due_timers(&mut self, max_delay_ms: u64) -> Result<(), V8Error> {
        let mut due = Vec::new();
        let mut later = Vec::new();
        for t in std::mem::take(&mut self.timers) {
            if t.cancelled {
                continue;
            }
            if t._delay_ms <= max_delay_ms {
                due.push(t);
            } else {
                later.push(t);
            }
        }
        self.timers = later;
        for t in due {
            if let Err(e) = self.call_value(t.callback, JsValue::Undefined, &[]) {
                if self.debug_js > 0 {
                    eprintln!("[timer err] {e}");
                }
            }
        }
        self.drain_microtasks()
    }

    pub fn collect_garbage(&mut self) -> HeapStats {
        let mut roots = vec![JsValue::Object(self.global)];
        for m in &self.microtasks {
            roots.push(JsValue::Object(m.callback));
            roots.push(m.arg.clone());
            if let Some(p) = m.chained_promise {
                roots.push(JsValue::Object(p));
            }
        }
        for t in &self.timers {
            if !t.cancelled {
                roots.push(t.callback.clone());
            }
        }
        self.heap.collect_garbage(&roots);
        self.heap.stats()
    }

    pub fn heap_stats(&self) -> HeapStats {
        self.heap.stats()
    }

    /// Compile and execute a JavaScript source string on this Isolate.
    pub fn eval(&mut self, source: &str, filename: &str) -> Result<JsValue, V8Error> {
        let program = parse_program(source)?;
        let chunk = compile_program(&program, filename)?;
        let res = self.exec_chunk(chunk, JsValue::Object(self.global), &[], Rc::from([]), None)?;
        self.drain_microtasks()?;
        Ok(res)
    }

    pub fn to_string(&self, val: &JsValue) -> String {
        match val {
            JsValue::Object(id) => match self.heap.get(*id).map(|o| &o.kind) {
                Some(ObjectKind::Array(elems)) => elems
                    .iter()
                    .map(|e| if e.is_nullish() { String::new() } else { self.to_string(e) })
                    .collect::<Vec<_>>()
                    .join(","),
                Some(ObjectKind::Function(cl)) => format!("[Function: {}]", cl.name),
                Some(ObjectKind::NativeFunction { name, .. }) => format!("[Function: {name}]"),
                Some(ObjectKind::Error { name, message }) => {
                    if message.is_empty() {
                        name.clone()
                    } else {
                        format!("{name}: {message}")
                    }
                }
                Some(ObjectKind::RegExp { pattern, flags }) => format!("/{pattern}/{flags}"),
                Some(ObjectKind::BigInt(bi)) => bi.to_string_radix(10),
                _ => "[object Object]".to_string(),
            },
            _ => val.to_string_primitive(),
        }
    }

    pub fn get_property_value(&mut self, obj: JsValue, key: &str) -> JsValue {
        match obj {
            JsValue::Str(ref s) => {
                if key == "length" {
                    return JsValue::Smi(s.chars().count() as i32);
                }
                if let Ok(idx) = key.parse::<usize>() {
                    return s
                        .chars()
                        .nth(idx)
                        .map(|c| JsValue::Str(c.to_string()))
                        .unwrap_or(JsValue::Undefined);
                }
                JsValue::Undefined
            }
            JsValue::Object(oid) => {
                // 1. Proxy trap
                if let Some(ObjectKind::Proxy { target, handler }) =
                    self.heap.get(oid).map(|o| o.kind.clone())
                {
                    let trap = self.get_property_value(JsValue::Object(handler), "get");
                    if !trap.is_nullish() {
                        if let Ok(v) = self.call_value(
                            trap,
                            JsValue::Object(handler),
                            &[
                                JsValue::Object(target),
                                JsValue::Str(key.to_string()),
                                JsValue::Object(oid),
                            ],
                        ) {
                            return v;
                        }
                    }
                    return self.get_property_value(JsValue::Object(target), key);
                }

                // 2. Accessor getter along prototype chain
                if let Some((Some(getter_id), _)) = self.heap.find_accessor(oid, key) {
                    if let Ok(v) = self.call_value(JsValue::Object(getter_id), JsValue::Object(oid), &[]) {
                        return v;
                    }
                }

                // 3. Specialized object properties
                if let Some(o) = self.heap.get(oid) {
                    match &o.kind {
                        ObjectKind::Array(elems) => {
                            if key == "length" {
                                return JsValue::Smi(elems.len() as i32);
                            }
                            if let Ok(idx) = key.parse::<usize>() {
                                return elems.get(idx).cloned().unwrap_or(JsValue::Undefined);
                            }
                        }
                        ObjectKind::ArrayBuffer(buf) => {
                            if key == "byteLength" {
                                return JsValue::Smi(buf.borrow().len() as i32);
                            }
                        }
                        ObjectKind::TypedArray {
                            kind,
                            buffer,
                            byte_offset,
                            length,
                        } => {
                            let (kind, buffer, byte_offset, length) =
                                (*kind, *buffer, *byte_offset, *length);
                            match key {
                                "length" => return JsValue::Smi(length as i32),
                                "byteOffset" => return JsValue::Smi(byte_offset as i32),
                                "byteLength" => {
                                    return JsValue::Smi((length * kind.bytes_per_element()) as i32);
                                }
                                "BYTES_PER_ELEMENT" => {
                                    return JsValue::Smi(kind.bytes_per_element() as i32);
                                }
                                "buffer" => return JsValue::Object(buffer),
                                _ => {
                                    if let Ok(idx) = key.parse::<usize>() {
                                        if idx < length {
                                            if let Some(ObjectKind::ArrayBuffer(buf)) =
                                                self.heap.get(buffer).map(|o| &o.kind)
                                            {
                                                return kind.read(&buf.borrow(), byte_offset, idx);
                                            }
                                        }
                                        return JsValue::Undefined;
                                    }
                                }
                            }
                        }
                        ObjectKind::DataView {
                            buffer,
                            byte_offset,
                            byte_length,
                        } => match key {
                            "buffer" => return JsValue::Object(*buffer),
                            "byteOffset" => return JsValue::Smi(*byte_offset as i32),
                            "byteLength" => return JsValue::Smi(*byte_length as i32),
                            _ => {}
                        },
                        ObjectKind::Map(entries) if key == "size" => {
                            return JsValue::Smi(entries.len() as i32);
                        }
                        ObjectKind::Set(items) if key == "size" => {
                            return JsValue::Smi(items.len() as i32);
                        }
                        ObjectKind::Function(cl) => {
                            if key == "name" {
                                if let Some(v) = self.heap.get_own_property(oid, "name") {
                                    return v;
                                }
                                return JsValue::Str(cl.name.clone());
                            }
                            if key == "length" {
                                return JsValue::Smi(cl.chunk.param_count as i32);
                            }
                            if key == "prototype" {
                                if let Some(v) = self.heap.get_own_property(oid, "prototype") {
                                    return v;
                                }
                                if let Ok(proto) = self.heap.alloc(ObjectKind::Ordinary, None) {
                                    self.heap.set_property(proto, "constructor", JsValue::Object(oid));
                                    self.heap.set_property(oid, "prototype", JsValue::Object(proto));
                                    return JsValue::Object(proto);
                                }
                            }
                        }
                        ObjectKind::NativeFunction { name, .. } => {
                            if key == "name" {
                                return JsValue::Str(name.clone());
                            }
                            if key == "prototype" {
                                if let Some(v) = self.heap.get_own_property(oid, "prototype") {
                                    return v;
                                }
                                if let Ok(proto) = self.heap.alloc(ObjectKind::Ordinary, None) {
                                    self.heap.set_property(oid, "prototype", JsValue::Object(proto));
                                    return JsValue::Object(proto);
                                }
                            }
                        }
                        ObjectKind::RegExp { pattern, flags } => match key {
                            "source" => return JsValue::Str(pattern.clone()),
                            "flags" => return JsValue::Str(flags.clone()),
                            "global" => return JsValue::Bool(flags.contains('g')),
                            "ignoreCase" => return JsValue::Bool(flags.contains('i')),
                            "multiline" => return JsValue::Bool(flags.contains('m')),
                            "dotAll" => return JsValue::Bool(flags.contains('s')),
                            "unicode" => return JsValue::Bool(flags.contains('u')),
                            "sticky" => return JsValue::Bool(flags.contains('y')),
                            "lastIndex" => {
                                return self
                                    .heap
                                    .get_own_property(oid, "lastIndex")
                                    .unwrap_or(JsValue::Smi(0));
                            }
                            _ => {}
                        },
                        ObjectKind::Error { name, message } => {
                            if key == "name" {
                                return self
                                    .heap
                                    .get_own_property(oid, "name")
                                    .unwrap_or_else(|| JsValue::Str(name.clone()));
                            }
                            if key == "message" {
                                return self
                                    .heap
                                    .get_own_property(oid, "message")
                                    .unwrap_or_else(|| JsValue::Str(message.clone()));
                            }
                            if key == "stack" {
                                return self
                                    .heap
                                    .get_own_property(oid, "stack")
                                    .unwrap_or_else(|| JsValue::Str(format!("{name}: {message}\n    at <honeycomb>")));
                            }
                        }
                        ObjectKind::HostData { tag, handle } => {
                            let (t, h) = (*tag, *handle);
                            if let Some(v) = self.heap.get_property(oid, key) {
                                return v;
                            }
                            if let Some(hook) = self.host_getter.take() {
                                let res = hook(self, t, h, key);
                                self.host_getter = Some(hook);
                                if let Some(v) = res {
                                    return v;
                                }
                            }
                            return JsValue::Undefined;
                        }
                        _ => {}
                    }
                }
                if let Some(v) = self.heap.get_property(oid, key) {
                    return v;
                }
                // Synthesize tear-off builtin methods when referenced as a property (e.g., `x.set.bind(x, ...)`)
                if let Some(kind) = self.heap.get(oid).map(|o| &o.kind) {
                    let is_tearoff = match kind {
                        ObjectKind::Map(_) | ObjectKind::WeakMap(_) => {
                            matches!(key, "get" | "set" | "has" | "delete" | "clear" | "forEach" | "keys" | "values" | "entries")
                        }
                        ObjectKind::Set(_) => {
                            matches!(key, "add" | "has" | "delete" | "clear" | "forEach" | "values")
                        }
                        ObjectKind::Array(_) => {
                            matches!(key, "push" | "pop" | "shift" | "unshift" | "slice" | "splice" | "map" | "filter" | "forEach" | "includes" | "indexOf" | "join" | "every" | "some" | "find" | "reduce" | "concat")
                        }
                        ObjectKind::Promise(_) => matches!(key, "then" | "catch" | "finally"),
                        _ => false,
                    };
                    if is_tearoff {
                        let mname = key.to_string();
                        if let Ok(fn_id) = self.register_native(key, move |iso, this, args| {
                            let target = if this.is_nullish() { JsValue::Object(oid) } else { this };
                            Ok(dispatch_builtin_method(iso, &target, &mname, args)?
                                .unwrap_or(JsValue::Undefined))
                        }) {
                            return JsValue::Object(fn_id);
                        }
                    }
                }
                JsValue::Undefined
            }
            _ => JsValue::Undefined,
        }
    }

    pub fn set_property_value(&mut self, obj: JsValue, key: &str, val: JsValue) {
        if let JsValue::Object(oid) = obj {
            // 1. Proxy trap
            if let Some(ObjectKind::Proxy { target, handler }) =
                self.heap.get(oid).map(|o| o.kind.clone())
            {
                let trap = self.get_property_value(JsValue::Object(handler), "set");
                if !trap.is_nullish() {
                    let _ = self.call_value(
                        trap,
                        JsValue::Object(handler),
                        &[
                            JsValue::Object(target),
                            JsValue::Str(key.to_string()),
                            val,
                            JsValue::Object(oid),
                        ],
                    );
                    return;
                }
                self.set_property_value(JsValue::Object(target), key, val);
                return;
            }
            // 2. Setter accessor
            if let Some((_, Some(setter_id))) = self.heap.find_accessor(oid, key) {
                let _ = self.call_value(JsValue::Object(setter_id), JsValue::Object(oid), &[val]);
                return;
            }
            if let Some(ObjectKind::HostData { tag, handle }) =
                self.heap.get(oid).map(|o| &o.kind).cloned()
            {
                if let Some(hook) = self.host_setter.take() {
                    let handled = hook(self, tag, handle, key, val.clone());
                    self.host_setter = Some(hook);
                    if handled {
                        return;
                    }
                }
            }
            if let Some(ObjectKind::TypedArray {
                kind,
                buffer,
                byte_offset,
                length,
            }) = self.heap.get(oid).map(|o| o.kind.clone())
            {
                if let Ok(idx) = key.parse::<usize>() {
                    if idx < length {
                        if let Some(ObjectKind::ArrayBuffer(buf)) =
                            self.heap.get(buffer).map(|o| &o.kind)
                        {
                            kind.write(&mut buf.borrow_mut(), byte_offset, idx, &val);
                        }
                    }
                    return;
                }
            }
            if let Some(ObjectKind::Array(elems)) = self.heap.get_mut(oid).map(|o| &mut o.kind) {
                if key == "length" {
                    let new_len = val.to_u32() as usize;
                    elems.resize(new_len, JsValue::Undefined);
                    return;
                }
                if let Ok(idx) = key.parse::<usize>() {
                    if idx >= elems.len() {
                        elems.resize(idx + 1, JsValue::Undefined);
                    }
                    elems[idx] = val;
                    return;
                }
            }
            self.heap.set_property(oid, key, val);
        }
    }

    pub fn call_value(
        &mut self,
        callee: JsValue,
        receiver: JsValue,
        args: &[JsValue],
    ) -> Result<JsValue, V8Error> {
        let JsValue::Object(cid) = callee else {
            return Err(V8Error::TypeError(format!(
                "{} is not a function",
                self.to_string(&callee)
            )));
        };
        // Borrow without cloning JsClosure (avoids String + Vec alloc on every hot call!)
        enum Dispatch {
            Js {
                chunk: Rc<BytecodeChunk>,
                bound_this: Option<JsValue>,
                upvalues: Rc<[UpvalueCell]>,
            },
            Native(u32),
            Bound {
                target: ObjId,
                bound_this: JsValue,
                bound_args: Vec<JsValue>,
            },
        }
        let disp = match self.heap.get(cid).map(|o| &o.kind) {
            Some(ObjectKind::Function(cl)) => Dispatch::Js {
                chunk: cl.chunk.clone(),
                bound_this: cl.bound_this.clone(),
                upvalues: cl.upvalues.clone(),
            },
            Some(ObjectKind::NativeFunction { id, .. }) => Dispatch::Native(*id),
            Some(ObjectKind::BoundFunction {
                target,
                bound_this,
                bound_args,
            }) => Dispatch::Bound {
                target: *target,
                bound_this: bound_this.clone(),
                bound_args: bound_args.clone(),
            },
            Some(_) => return Err(V8Error::TypeError("value is not a function".into())),
            None => return Err(V8Error::TypeError("dangling function handle".into())),
        };
        match disp {
            Dispatch::Js {
                chunk,
                bound_this,
                upvalues,
            } => {
                let effective_this = bound_this.unwrap_or(receiver);
                if chunk.is_async {
                    let pid = self.heap.alloc(
                        ObjectKind::Promise(PromiseState::Pending {
                            on_fulfilled: Vec::new(),
                            on_rejected: Vec::new(),
                        }),
                        None,
                    )?;
                    let frame = self.make_frame(chunk, effective_this, args, upvalues, Some(cid))?;
                    self.run_async_frame(frame, pid, JsValue::Undefined, None);
                    Ok(JsValue::Object(pid))
                } else {
                    self.exec_chunk(chunk, effective_this, args, upvalues, Some(cid))
                }
            }
            Dispatch::Native(id) => {
                let func = self.natives[id as usize].clone();
                func(self, receiver, args)
            }
            Dispatch::Bound {
                target,
                bound_this,
                bound_args,
            } => {
                let mut combined = bound_args;
                combined.extend_from_slice(args);
                self.call_value(JsValue::Object(target), bound_this, &combined)
            }
        }
    }

    fn make_frame(
        &mut self,
        chunk: Rc<BytecodeChunk>,
        this_val: JsValue,
        args: &[JsValue],
        upvalues: Rc<[UpvalueCell]>,
        callee_oid: Option<ObjId>,
    ) -> Result<CallFrame, V8Error> {
        let reg_count = chunk.register_count as usize;
        let mut regs = if !chunk.has_closures {
            let mut v = self.reg_pool.pop().unwrap_or_default();
            v.clear();
            v.resize(reg_count, JsValue::Undefined);
            RegStore::Flat(v)
        } else {
            RegStore::Boxed(
                (0..reg_count)
                    .map(|_| Rc::new(RefCell::new(JsValue::Undefined)))
                    .collect(),
            )
        };
        if let (Some(sr), Some(coid)) = (chunk.self_reg, callee_oid) {
            regs.set(sr, JsValue::Object(coid));
        }
        if let Some(ar) = chunk.arguments_reg {
            let args_arr = self.heap.alloc(ObjectKind::Array(args.to_vec()), None)?;
            regs.set(ar, JsValue::Object(args_arr));
        }
        let pcount = chunk.param_count as usize;
        if chunk.has_rest_param && pcount > 0 {
            let fixed = pcount - 1;
            for i in 0..fixed {
                let v = args.get(i).cloned().unwrap_or(JsValue::Undefined);
                regs.set(i as u16, v);
            }
            let rest = if args.len() > fixed {
                args[fixed..].to_vec()
            } else {
                Vec::new()
            };
            let rest_arr = self.heap.alloc(ObjectKind::Array(rest), None)?;
            regs.set(fixed as u16, JsValue::Object(rest_arr));
        } else {
            let n = pcount.min(args.len());
            for i in 0..n {
                regs.set(i as u16, args[i].clone());
            }
        }
        Ok(CallFrame {
            chunk,
            regs,
            this_val,
            upvalues,
            try_stack: Vec::new(),
            pc: 0,
        })
    }

    #[inline(always)]
    fn recycle_frame(&mut self, frame: CallFrame) {
        if let RegStore::Flat(mut v) = frame.regs {
            if self.reg_pool.len() < 128 {
                v.clear();
                self.reg_pool.push(v);
            }
        }
    }

    fn run_async_frame(
        &mut self,
        mut frame: CallFrame,
        result_pid: ObjId,
        initial_acc: JsValue,
        initial_err: Option<V8Error>,
    ) {
        let dbg = self.debug_js >= 2;
        if dbg {
            eprintln!("[async enter] {} pc={}", frame.chunk.name, frame.pc);
        }
        match self.exec_frame_inner(&mut frame, initial_acc, initial_err, true) {
            Ok(FrameOutcome::Returned(val)) => {
                if dbg {
                    eprintln!("[async ret] {} -> {}", frame.chunk.name, self.to_string(&val));
                }
                self.recycle_frame(frame);
                self.resolve_promise(result_pid, val);
            }
            Ok(FrameOutcome::Suspended(awaited_pid)) => {
                if dbg {
                    eprintln!("[async suspend] {} pc={} awaiting {:?}", frame.chunk.name, frame.pc, awaited_pid);
                }
                let saved = Rc::new(RefCell::new(Some(frame)));
                let s1 = saved.clone();
                let res_cb = self.register_native("__await_res", move |iso, _, args| {
                    if let Some(f) = s1.borrow_mut().take() {
                        let v = args.first().cloned().unwrap_or(JsValue::Undefined);
                        iso.run_async_frame(f, result_pid, v, None);
                    }
                    Ok(JsValue::Undefined)
                });
                let s2 = saved;
                let rej_cb = self.register_native("__await_rej", move |iso, _, args| {
                    if let Some(f) = s2.borrow_mut().take() {
                        let msg = args.first().map(|v| iso.to_string(v)).unwrap_or_default();
                        iso.run_async_frame(f, result_pid, JsValue::Undefined, Some(V8Error::Thrown(msg)));
                    }
                    Ok(JsValue::Undefined)
                });
                if let (Ok(rc), Ok(jc)) = (res_cb, rej_cb) {
                    if let Some(ObjectKind::Promise(PromiseState::Pending {
                        on_fulfilled,
                        on_rejected,
                    })) = self.heap.get_mut(awaited_pid).map(|o| &mut o.kind)
                    {
                        on_fulfilled.push(rc);
                        on_rejected.push(jc);
                    }
                }
            }
            Err(e) => {
                self.recycle_frame(frame);
                self.reject_promise(result_pid, JsValue::Str(e.to_string()));
            }
        }
    }

    fn exec_chunk(
        &mut self,
        chunk: Rc<BytecodeChunk>,
        this_val: JsValue,
        args: &[JsValue],
        upvalues: Rc<[UpvalueCell]>,
        callee_oid: Option<ObjId>,
    ) -> Result<JsValue, V8Error> {
        #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
        if let Some(res) = self.try_exec_jit(&chunk, &this_val, args, &upvalues) {
            return res;
        }
        let mut frame = self.make_frame(chunk, this_val, args, upvalues, callee_oid)?;
        let res = self.exec_frame_inner(&mut frame, JsValue::Undefined, None, false);
        self.recycle_frame(frame);
        match res? {
            FrameOutcome::Returned(v) => Ok(v),
            FrameOutcome::Suspended(_) => Ok(JsValue::Undefined),
        }
    }

    #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
    pub(crate) fn jit_enter_depth(&mut self) -> bool {
        if self.call_depth >= self.config.max_call_depth {
            self.jit_error = Some(V8Error::StackOverflow(self.config.max_call_depth));
            return false;
        }
        self.call_depth += 1;
        true
    }

    #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
    pub(crate) fn jit_leave_depth(&mut self) {
        self.call_depth = self.call_depth.saturating_sub(1);
    }

    #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
    pub(crate) fn set_jit_error(&mut self, e: V8Error) {
        self.jit_error = Some(e);
    }

    #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
    pub(crate) fn set_jit_deopt_acc(&mut self, v: JsValue) {
        self.jit_deopt_acc = Some(v);
    }

    #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
    pub(crate) fn take_jit_deopt_acc(&mut self) -> Option<JsValue> {
        self.jit_deopt_acc.take()
    }

    #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
    pub(crate) fn jit_tick_fuel(&mut self, ops: u64) -> Result<(), V8Error> {
        self.instructions_executed = self.instructions_executed.wrapping_add(ops);
        if self.instructions_executed >= self.config.max_fuel {
            return Err(V8Error::FuelExhausted(self.config.max_fuel));
        }
        if let Some(ref hook) = self.interrupt_hook {
            let h = hook.clone();
            if !h() {
                return Err(V8Error::Interrupted);
            }
        }
        Ok(())
    }

    #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
    pub(crate) fn exec_chunk_rc_upvals(
        &mut self,
        chunk: Rc<BytecodeChunk>,
        this_val: JsValue,
        args: &[JsValue],
        upvalues: Rc<[UpvalueCell]>,
    ) -> Result<JsValue, V8Error> {
        self.exec_chunk(chunk, this_val, args, upvalues, None)
    }

    #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
    pub(crate) fn resume_from_jit(
        &mut self,
        chunk: Rc<BytecodeChunk>,
        upvalues: Rc<[UpvalueCell]>,
        this_val: JsValue,
        regs: Vec<JsValue>,
        acc: JsValue,
        pc: usize,
    ) -> Result<JsValue, V8Error> {
        let mut frame = CallFrame {
            chunk,
            regs: RegStore::Flat(regs),
            this_val,
            upvalues,
            try_stack: Vec::new(),
            pc,
        };
        let res = self.exec_frame_inner(&mut frame, acc, None, false);
        self.recycle_frame(frame);
        match res? {
            FrameOutcome::Returned(v) => Ok(v),
            FrameOutcome::Suspended(_) => Ok(JsValue::Undefined),
        }
    }

    #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
    fn try_exec_jit(
        &mut self,
        chunk: &Rc<BytecodeChunk>,
        this_val: &JsValue,
        args: &[JsValue],
        upvalues: &Rc<[UpvalueCell]>,
    ) -> Option<Result<JsValue, V8Error>> {
        use crate::jit_arm64::{
            compile_chunk, jsval_to_jval, jval_to_jsval, JitEntryFn, JIT_HELPERS,
            JIT_WARMUP_THRESHOLD, TAG_DEOPT, TAG_ERROR,
        };
        let st = chunk.jit_state.get();
        let fn_addr = if st == 1 {
            chunk.jit_fn.get()
        } else if st == 0 {
            let c = chunk.call_count.get().wrapping_add(1);
            chunk.call_count.set(c);
            if c == JIT_WARMUP_THRESHOLD {
                compile_chunk(chunk, self.global)?
            } else {
                return None;
            }
        } else {
            return None;
        };
        // Reject BigInt inputs at JIT boundary (so BigInt(0n) falsiness stays exact in interpreter)
        let check_bi = self.heap.has_bigint;
        let is_bigint = |v: &JsValue| {
            check_bi
                && matches!(v, JsValue::Object(oid) if matches!(self.heap.get(*oid).map(|o| &o.kind), Some(ObjectKind::BigInt(_))))
        };
        if is_bigint(this_val) {
            return None;
        }
        let this_j = jsval_to_jval(this_val)?;
        let mut jargs = [0u64; 16];
        let mut jargs_vec: Vec<u64> = Vec::new();
        let args_ptr = if args.len() <= 16 {
            for (i, a) in args.iter().enumerate() {
                if is_bigint(a) {
                    return None;
                }
                jargs[i] = jsval_to_jval(a)?;
            }
            jargs.as_ptr()
        } else {
            jargs_vec.reserve(args.len());
            for a in args {
                if is_bigint(a) {
                    return None;
                }
                jargs_vec.push(jsval_to_jval(a)?);
            }
            jargs_vec.as_ptr()
        };
        let iso_ptr = self as *mut Isolate;
        let max_depth = self.config.max_call_depth;
        let cur_depth = self.call_depth;
        self.heap.jit_env.iso = iso_ptr as *mut u8;
        self.heap.jit_env.helpers = (&JIT_HELPERS as *const crate::jit_arm64::JitHelpers) as *const u8;
        self.heap.jit_env.depth = cur_depth;
        self.heap.jit_env.max_depth = max_depth;
        let env_ptr: *mut crate::heap::JitEnv = &mut *self.heap.jit_env;
        let up_ptr = if upvalues.is_empty() {
            std::ptr::null()
        } else {
            upvalues.as_ptr()
        };
        let entry: JitEntryFn = unsafe { std::mem::transmute(fn_addr) };
        let raw = unsafe {
            entry(
                env_ptr,
                Rc::as_ptr(chunk),
                up_ptr,
                this_j,
                args_ptr,
                args.len(),
                &JIT_HELPERS,
            )
        };
        self.call_depth = cur_depth;
        if raw == TAG_ERROR {
            return Some(Err(self.jit_error.take().unwrap_or(V8Error::Interrupted)));
        }
        if raw == TAG_DEOPT {
            if let Some(v) = self.jit_deopt_acc.take() {
                return Some(Ok(v));
            }
            return None;
        }
        Some(Ok(jval_to_jsval(raw)))
    }

    #[inline(always)]
    fn is_truthy(&self, v: &JsValue) -> bool {
        match v {
            JsValue::Object(oid) => match self.heap.get(*oid).map(|o| &o.kind) {
                Some(ObjectKind::BigInt(bi)) => !bi.is_zero(),
                _ => true,
            },
            _ => v.to_bool(),
        }
    }

    #[cold]
    fn get_bigint(&self, v: &JsValue) -> Option<&JsBigInt> {
        if let JsValue::Object(oid) = v {
            if let Some(ObjectKind::BigInt(bi)) = self.heap.get(*oid).map(|o| &o.kind) {
                return Some(bi);
            }
        }
        None
    }

    #[cold]
    fn to_bigint_coerced(&self, v: &JsValue) -> JsBigInt {
        match v {
            JsValue::Object(oid) => match self.heap.get(*oid).map(|o| &o.kind) {
                Some(ObjectKind::BigInt(bi)) => bi.clone(),
                _ => JsBigInt::zero(),
            },
            JsValue::Smi(i) => JsBigInt::from_i64(*i as i64),
            JsValue::Number(n) => JsBigInt::from_f64(*n),
            JsValue::Bool(b) => JsBigInt::from_i64(if *b { 1 } else { 0 }),
            JsValue::Str(s) => JsBigInt::parse(s).unwrap_or_else(JsBigInt::zero),
            _ => JsBigInt::zero(),
        }
    }

    #[cold]
    fn bigint_binop(&mut self, lhs: &JsValue, rhs: &JsValue, op: u8) -> Result<JsValue, V8Error> {
        let a = self.to_bigint_coerced(lhs);
        let b = self.to_bigint_coerced(rhs);
        let res = match op {
            0 => a.add(&b),
            1 => a.sub(&b),
            2 => a.mul(&b),
            3 => a.div_rem(&b).ok_or_else(|| V8Error::RangeError("Division by zero".into()))?.0,
            4 => a.div_rem(&b).ok_or_else(|| V8Error::RangeError("Division by zero".into()))?.1,
            5 => a.pow(&b),
            6 => a.bitand(&b),
            7 => a.bitor(&b),
            8 => a.bitxor(&b),
            9 => a.shl(&b),
            10 => a.shr(&b),
            _ => JsBigInt::zero(),
        };
        let oid = self.heap.alloc(ObjectKind::BigInt(res), None)?;
        Ok(JsValue::Object(oid))
    }

    #[cold]
    fn bigint_cmp(&self, lhs: &JsValue, rhs: &JsValue) -> std::cmp::Ordering {
        let a = self.to_bigint_coerced(lhs);
        let b = self.to_bigint_coerced(rhs);
        a.cmp(&b)
    }

    #[cold]
    fn bigint_loose_eq(&self, lhs: &JsValue, rhs: &JsValue) -> bool {
        let (bi, other) = if let Some(a) = self.get_bigint(lhs) {
            (a, rhs)
        } else if let Some(b) = self.get_bigint(rhs) {
            (b, lhs)
        } else {
            return false;
        };
        match other {
            JsValue::Undefined | JsValue::Null => false,
            JsValue::Bool(b) => *bi == JsBigInt::from_i64(if *b { 1 } else { 0 }),
            JsValue::Smi(i) => *bi == JsBigInt::from_i64(*i as i64),
            JsValue::Number(n) => {
                if !n.is_finite() || n.fract() != 0.0 {
                    false
                } else {
                    *bi == JsBigInt::from_f64(*n)
                }
            }
            JsValue::Str(s) => JsBigInt::parse(s).map(|b| b == *bi).unwrap_or(false),
            JsValue::Object(oid) => match self.heap.get(*oid).map(|o| &o.kind) {
                Some(ObjectKind::BigInt(b)) => bi == b,
                _ => false,
            },
        }
    }

    #[cold]
    fn check_periodic(&mut self, frame: &CallFrame) -> Result<(), V8Error> {
        if self.instructions_executed >= self.config.max_fuel || self.fuel_remaining == 0 {
            if self.debug_js >= 1 {
                eprintln!(
                    "[fuel] exhausted in {} pc={} hint={}",
                    frame.chunk.name,
                    frame.pc,
                    frame.code_hint(frame.pc)
                );
            }
            return Err(V8Error::FuelExhausted(self.config.max_fuel));
        }
        if let Some(ref hook) = self.interrupt_hook {
            let h = hook.clone();
            if !h() {
                return Err(V8Error::Interrupted);
            }
        }
        if self.debug_js >= 2 && (self.instructions_executed & 0x0FFF_FFFF) < 0x2_0000 {
            eprintln!(
                "[vm {}M ops] in {} pc={} live_objs={}",
                self.instructions_executed / 1_000_000,
                frame.chunk.name,
                frame.pc,
                self.heap.live_count
            );
        }
        let step = self.fuel_remaining.min(0x2_0000);
        self.fuel_remaining = self.fuel_remaining.saturating_sub(step);
        self.next_check = self.instructions_executed.saturating_add(step.max(1));
        Ok(())
    }

    fn exec_frame_inner(
        &mut self,
        frame: &mut CallFrame,
        initial_acc: JsValue,
        initial_err: Option<V8Error>,
        allow_suspend: bool,
    ) -> Result<FrameOutcome, V8Error> {
        if self.call_depth >= self.config.max_call_depth {
            return Err(V8Error::StackOverflow(self.config.max_call_depth));
        }
        self.call_depth += 1;

        let mut acc = initial_acc;
        if let Some(err) = initial_err {
            if let Some((catch_pc, catch_reg)) = frame.try_stack.pop() {
                frame.regs.set(catch_reg, JsValue::Str(err.to_string()));
                frame.pc = catch_pc as usize;
            } else {
                self.call_depth -= 1;
                return Err(err);
            }
        }

        let result: Result<FrameOutcome, V8Error> = loop {
            self.instructions_executed += 1;
            if self.instructions_executed >= self.next_check {
                if let Err(e) = self.check_periodic(frame) {
                    break Err(e);
                }
            }

            if frame.pc >= frame.chunk.code.len() {
                break Ok(FrameOutcome::Returned(acc));
            }
            let op = frame.chunk.code[frame.pc];
            frame.pc += 1;

            let step: Result<Option<FrameOutcome>, V8Error> = (|| {
                match op {
                    Op::LdaUndefined => acc = JsValue::Undefined,
                    Op::LdaNull => acc = JsValue::Null,
                    Op::LdaTrue => acc = JsValue::Bool(true),
                    Op::LdaFalse => acc = JsValue::Bool(false),
                    Op::LdaSmi(i) => acc = JsValue::Smi(i),
                    Op::LdaConst(c) => match &frame.chunk.constants[c as usize] {
                        ConstVal::Number(n) => acc = JsValue::from_f64(*n),
                        ConstVal::Str(s) => acc = JsValue::Str(s.clone()),
                        ConstVal::BigInt(bi) => {
                            let oid = self.heap.alloc(ObjectKind::BigInt(bi.clone()), None)?;
                            acc = JsValue::Object(oid);
                        }
                        ConstVal::Function(_) => acc = JsValue::Undefined,
                    },
                    Op::LdaBigInt(c) => {
                        if let ConstVal::BigInt(bi) = &frame.chunk.constants[c as usize] {
                            let oid = self.heap.alloc(ObjectKind::BigInt(bi.clone()), None)?;
                            acc = JsValue::Object(oid);
                        }
                    }
                    Op::LdaThis => acc = frame.this_val.clone(),
                    Op::Star(r) => frame.regs.set(r, acc.clone()),
                    Op::Ldar(r) => acc = frame.regs.get(r),
                    Op::LdaGlobal { name: c, ic_slot } => {
                        if let Some(cell) = frame.chunk.feedback.get(ic_slot as usize) {
                            if let Some(g) = self.heap.get(self.global) {
                                if let IcEntry::Own { map, slot } = cell.get() {
                                    if g.map_id == map {
                                        if let Some(v) = g.slots.get(slot) {
                                            acc = v.clone();
                                            return Ok(None);
                                        }
                                    }
                                }
                                if let ConstVal::Str(name) = &frame.chunk.constants[c as usize] {
                                    if let Some(slot) = self.heap.own_slot(g.map_id, name) {
                                        cell.set(IcEntry::Own { map: g.map_id, slot });
                                        if let Some(v) = g.slots.get(slot) {
                                            acc = v.clone();
                                            return Ok(None);
                                        }
                                    }
                                    acc = self.get_global(name);
                                    return Ok(None);
                                }
                            }
                        }
                        if let ConstVal::Str(name) = &frame.chunk.constants[c as usize] {
                            acc = self.get_global(name);
                        }
                    }
                    Op::StaGlobal(c) | Op::DefGlobal(c) => {
                        if let ConstVal::Str(name) = &frame.chunk.constants[c as usize] {
                            self.set_global(name, acc.clone());
                        }
                    }
                    Op::LdaUpvalue(u) => {
                        acc = frame.upvalues[u as usize].borrow().clone();
                    }
                    Op::StaUpvalue(u) => {
                        *frame.upvalues[u as usize].borrow_mut() = acc.clone();
                    }

                    // Binary operations: acc = reg OP acc (compact zero-clone Flat helpers + BigInt)
                    Op::Add(r) => {
                        let lhs = frame.regs.get(r);
                        if matches!(lhs, JsValue::Str(_)) || matches!(acc, JsValue::Str(_)) {
                            let ls = self.to_string(&lhs);
                            let rs = self.to_string(&acc);
                            acc = JsValue::Str(format!("{ls}{rs}"));
                        } else if self.get_bigint(&lhs).is_some() || self.get_bigint(&acc).is_some() {
                            acc = self.bigint_binop(&lhs, &acc, 0)?;
                        } else if let (JsValue::Smi(a), JsValue::Smi(b)) = (&lhs, &acc) {
                            acc = match a.checked_add(*b) {
                                Some(sum) => JsValue::Smi(sum),
                                None => JsValue::from_f64((*a as f64) + (*b as f64)),
                            };
                        } else {
                            acc = JsValue::from_f64(lhs.to_f64() + acc.to_f64());
                        }
                    }
                    Op::Sub(r) => {
                        if matches!(acc, JsValue::Object(_)) || frame.regs.get_oid(r).is_some() {
                            let lhs = frame.regs.get(r);
                            if self.get_bigint(&lhs).is_some() || self.get_bigint(&acc).is_some() {
                                acc = self.bigint_binop(&lhs, &acc, 1)?;
                                return Ok(None);
                            }
                        }
                        acc = JsValue::from_f64(frame.regs.get_f64(r) - acc.to_f64());
                    }
                    Op::Mul(r) => {
                        if matches!(acc, JsValue::Object(_)) || frame.regs.get_oid(r).is_some() {
                            let lhs = frame.regs.get(r);
                            if self.get_bigint(&lhs).is_some() || self.get_bigint(&acc).is_some() {
                                acc = self.bigint_binop(&lhs, &acc, 2)?;
                                return Ok(None);
                            }
                        }
                        acc = JsValue::from_f64(frame.regs.get_f64(r) * acc.to_f64());
                    }
                    Op::Div(r) => {
                        if matches!(acc, JsValue::Object(_)) || frame.regs.get_oid(r).is_some() {
                            let lhs = frame.regs.get(r);
                            if self.get_bigint(&lhs).is_some() || self.get_bigint(&acc).is_some() {
                                acc = self.bigint_binop(&lhs, &acc, 3)?;
                                return Ok(None);
                            }
                        }
                        acc = JsValue::from_f64(frame.regs.get_f64(r) / acc.to_f64());
                    }
                    Op::Mod(r) => {
                        if matches!(acc, JsValue::Object(_)) || frame.regs.get_oid(r).is_some() {
                            let lhs = frame.regs.get(r);
                            if self.get_bigint(&lhs).is_some() || self.get_bigint(&acc).is_some() {
                                acc = self.bigint_binop(&lhs, &acc, 4)?;
                                return Ok(None);
                            }
                        }
                        acc = JsValue::from_f64(frame.regs.get_f64(r) % acc.to_f64());
                    }
                    Op::Pow(r) => {
                        if matches!(acc, JsValue::Object(_)) || frame.regs.get_oid(r).is_some() {
                            let lhs = frame.regs.get(r);
                            if self.get_bigint(&lhs).is_some() || self.get_bigint(&acc).is_some() {
                                acc = self.bigint_binop(&lhs, &acc, 5)?;
                                return Ok(None);
                            }
                        }
                        acc = JsValue::from_f64(frame.regs.get_f64(r).powf(acc.to_f64()));
                    }
                    Op::BitAnd(r) => {
                        if matches!(acc, JsValue::Object(_)) || frame.regs.get_oid(r).is_some() {
                            let lhs = frame.regs.get(r);
                            if self.get_bigint(&lhs).is_some() || self.get_bigint(&acc).is_some() {
                                acc = self.bigint_binop(&lhs, &acc, 6)?;
                                return Ok(None);
                            }
                        }
                        acc = JsValue::Smi(frame.regs.get_i32(r) & acc.to_i32());
                    }
                    Op::BitOr(r) => {
                        if matches!(acc, JsValue::Object(_)) || frame.regs.get_oid(r).is_some() {
                            let lhs = frame.regs.get(r);
                            if self.get_bigint(&lhs).is_some() || self.get_bigint(&acc).is_some() {
                                acc = self.bigint_binop(&lhs, &acc, 7)?;
                                return Ok(None);
                            }
                        }
                        acc = JsValue::Smi(frame.regs.get_i32(r) | acc.to_i32());
                    }
                    Op::BitXor(r) => {
                        if matches!(acc, JsValue::Object(_)) || frame.regs.get_oid(r).is_some() {
                            let lhs = frame.regs.get(r);
                            if self.get_bigint(&lhs).is_some() || self.get_bigint(&acc).is_some() {
                                acc = self.bigint_binop(&lhs, &acc, 8)?;
                                return Ok(None);
                            }
                        }
                        acc = JsValue::Smi(frame.regs.get_i32(r) ^ acc.to_i32());
                    }
                    Op::Shl(r) => {
                        if matches!(acc, JsValue::Object(_)) || frame.regs.get_oid(r).is_some() {
                            let lhs = frame.regs.get(r);
                            if self.get_bigint(&lhs).is_some() || self.get_bigint(&acc).is_some() {
                                acc = self.bigint_binop(&lhs, &acc, 9)?;
                                return Ok(None);
                            }
                        }
                        acc = JsValue::Smi(frame.regs.get_i32(r).wrapping_shl(acc.to_u32() & 0x1f));
                    }
                    Op::Shr(r) => {
                        if matches!(acc, JsValue::Object(_)) || frame.regs.get_oid(r).is_some() {
                            let lhs = frame.regs.get(r);
                            if self.get_bigint(&lhs).is_some() || self.get_bigint(&acc).is_some() {
                                acc = self.bigint_binop(&lhs, &acc, 10)?;
                                return Ok(None);
                            }
                        }
                        acc = JsValue::Smi(frame.regs.get_i32(r).wrapping_shr(acc.to_u32() & 0x1f));
                    }
                    Op::Ushr(r) => {
                        acc = JsValue::from_f64((frame.regs.get_u32(r).wrapping_shr(acc.to_u32() & 0x1f)) as f64);
                    }
                    Op::Eq(r) => {
                        let lhs = frame.regs.get(r);
                        let eq = if matches!(lhs, JsValue::Object(_)) || matches!(acc, JsValue::Object(_)) {
                            if self.get_bigint(&lhs).is_some() || self.get_bigint(&acc).is_some() {
                                self.bigint_loose_eq(&lhs, &acc)
                            } else {
                                lhs.loose_eq(&acc)
                            }
                        } else {
                            lhs.loose_eq(&acc)
                        };
                        acc = JsValue::Bool(eq);
                    }
                    Op::Neq(r) => {
                        let lhs = frame.regs.get(r);
                        let eq = if matches!(lhs, JsValue::Object(_)) || matches!(acc, JsValue::Object(_)) {
                            if self.get_bigint(&lhs).is_some() || self.get_bigint(&acc).is_some() {
                                self.bigint_loose_eq(&lhs, &acc)
                            } else {
                                lhs.loose_eq(&acc)
                            }
                        } else {
                            lhs.loose_eq(&acc)
                        };
                        acc = JsValue::Bool(!eq);
                    }
                    Op::StrictEq(r) => {
                        let lhs = frame.regs.get(r);
                        let eq = if let (Some(a), Some(b)) = (self.get_bigint(&lhs), self.get_bigint(&acc)) {
                            a == b
                        } else {
                            lhs.strict_eq(&acc)
                        };
                        acc = JsValue::Bool(eq);
                    }
                    Op::StrictNeq(r) => {
                        let lhs = frame.regs.get(r);
                        let eq = if let (Some(a), Some(b)) = (self.get_bigint(&lhs), self.get_bigint(&acc)) {
                            a == b
                        } else {
                            lhs.strict_eq(&acc)
                        };
                        acc = JsValue::Bool(!eq);
                    }
                    Op::Lt(r) => {
                        if matches!(acc, JsValue::Object(_)) || frame.regs.get_oid(r).is_some() {
                            let lhs = frame.regs.get(r);
                            if self.get_bigint(&lhs).is_some() || self.get_bigint(&acc).is_some() {
                                acc = JsValue::Bool(self.bigint_cmp(&lhs, &acc) == std::cmp::Ordering::Less);
                                return Ok(None);
                            }
                        }
                        acc = JsValue::Bool(if matches!(acc, JsValue::Str(_)) {
                            let lhs = frame.regs.get(r);
                            match (&lhs, &acc) {
                                (JsValue::Str(a), JsValue::Str(b)) => a < b,
                                _ => lhs.to_f64() < acc.to_f64(),
                            }
                        } else {
                            frame.regs.get_f64(r) < acc.to_f64()
                        });
                    }
                    Op::Le(r) => {
                        if matches!(acc, JsValue::Object(_)) || frame.regs.get_oid(r).is_some() {
                            let lhs = frame.regs.get(r);
                            if self.get_bigint(&lhs).is_some() || self.get_bigint(&acc).is_some() {
                                acc = JsValue::Bool(self.bigint_cmp(&lhs, &acc) != std::cmp::Ordering::Greater);
                                return Ok(None);
                            }
                        }
                        acc = JsValue::Bool(if matches!(acc, JsValue::Str(_)) {
                            let lhs = frame.regs.get(r);
                            match (&lhs, &acc) {
                                (JsValue::Str(a), JsValue::Str(b)) => a <= b,
                                _ => lhs.to_f64() <= acc.to_f64(),
                            }
                        } else {
                            frame.regs.get_f64(r) <= acc.to_f64()
                        });
                    }
                    Op::Gt(r) => {
                        if matches!(acc, JsValue::Object(_)) || frame.regs.get_oid(r).is_some() {
                            let lhs = frame.regs.get(r);
                            if self.get_bigint(&lhs).is_some() || self.get_bigint(&acc).is_some() {
                                acc = JsValue::Bool(self.bigint_cmp(&lhs, &acc) == std::cmp::Ordering::Greater);
                                return Ok(None);
                            }
                        }
                        acc = JsValue::Bool(if matches!(acc, JsValue::Str(_)) {
                            let lhs = frame.regs.get(r);
                            match (&lhs, &acc) {
                                (JsValue::Str(a), JsValue::Str(b)) => a > b,
                                _ => lhs.to_f64() > acc.to_f64(),
                            }
                        } else {
                            frame.regs.get_f64(r) > acc.to_f64()
                        });
                    }
                    Op::Ge(r) => {
                        if matches!(acc, JsValue::Object(_)) || frame.regs.get_oid(r).is_some() {
                            let lhs = frame.regs.get(r);
                            if self.get_bigint(&lhs).is_some() || self.get_bigint(&acc).is_some() {
                                acc = JsValue::Bool(self.bigint_cmp(&lhs, &acc) != std::cmp::Ordering::Less);
                                return Ok(None);
                            }
                        }
                        acc = JsValue::Bool(if matches!(acc, JsValue::Str(_)) {
                            let lhs = frame.regs.get(r);
                            match (&lhs, &acc) {
                                (JsValue::Str(a), JsValue::Str(b)) => a >= b,
                                _ => lhs.to_f64() >= acc.to_f64(),
                            }
                        } else {
                            frame.regs.get_f64(r) >= acc.to_f64()
                        });
                    }
                    Op::In(r) => {
                        let lhs = frame.regs.get(r);
                        let key = self.to_string(&lhs);
                        let has = match &acc {
                            JsValue::Object(oid) => self.heap.get_property(*oid, &key).is_some(),
                            _ => false,
                        };
                        acc = JsValue::Bool(has);
                    }
                    Op::Instanceof(r) => {
                        let lhs = frame.regs.get(r);
                        let res = match (&lhs, &acc) {
                            (JsValue::Object(oid), JsValue::Object(ctor)) => {
                                let proto = self.heap.get_property(*ctor, "prototype");
                                if let Some(JsValue::Object(pid)) = proto {
                                    let mut cur = self.heap.get(*oid).and_then(|o| o.prototype);
                                    let mut found = false;
                                    while let Some(p) = cur {
                                        if p == pid {
                                            found = true;
                                            break;
                                        }
                                        cur = self.heap.get(p).and_then(|o| o.prototype);
                                    }
                                    found
                                } else {
                                    false
                                }
                            }
                            _ => false,
                        };
                        acc = JsValue::Bool(res);
                    }

                    // Unary
                    Op::Neg => {
                        if let Some(bi) = self.get_bigint(&acc).cloned() {
                            let oid = self.heap.alloc(ObjectKind::BigInt(bi.neg()), None)?;
                            acc = JsValue::Object(oid);
                        } else {
                            acc = JsValue::from_f64(-acc.to_f64());
                        }
                    }
                    Op::Pos => acc = JsValue::from_f64(acc.to_f64()),
                    Op::LogicalNot => acc = JsValue::Bool(!self.is_truthy(&acc)),
                    Op::BitNot => {
                        if let Some(bi) = self.get_bigint(&acc).cloned() {
                            let oid = self.heap.alloc(ObjectKind::BigInt(bi.bitnot()), None)?;
                            acc = JsValue::Object(oid);
                        } else {
                            acc = JsValue::Smi(!acc.to_i32());
                        }
                    }
                    Op::Typeof => {
                        let t = match &acc {
                            JsValue::Str(s) if s.starts_with("@@sym") => "symbol",
                            JsValue::Object(oid) => match self.heap.get(*oid).map(|o| &o.kind) {
                                Some(
                                    ObjectKind::Function(_)
                                    | ObjectKind::NativeFunction { .. }
                                    | ObjectKind::BoundFunction { .. },
                                ) => "function",
                                Some(ObjectKind::BigInt(_)) => "bigint",
                                _ => "object",
                            },
                            _ => acc.typeof_str(),
                        };
                        acc = JsValue::Str(t.to_string());
                    }
                    Op::MathUnary(mop) => {
                        let x = acc.to_f64();
                        let res = match mop {
                            MathUnaryOp::Abs => x.abs(),
                            MathUnaryOp::Sqrt => x.sqrt(),
                            MathUnaryOp::Floor => x.floor(),
                            MathUnaryOp::Ceil => x.ceil(),
                            MathUnaryOp::Round => x.round(),
                            MathUnaryOp::Sin => x.sin(),
                            MathUnaryOp::Cos => x.cos(),
                        };
                        acc = JsValue::from_f64(res);
                    }

                    // Jumps
                    Op::Jump(t) => frame.pc = t as usize,
                    Op::JumpIfFalse(t) => {
                        if !self.is_truthy(&acc) {
                            frame.pc = t as usize;
                        }
                    }
                    Op::JumpIfTrue(t) => {
                        if self.is_truthy(&acc) {
                            frame.pc = t as usize;
                        }
                    }
                    Op::JumpIfNullish(t) => {
                        if acc.is_nullish() {
                            frame.pc = t as usize;
                        }
                    }
                    Op::JumpIfNotNullish(t) => {
                        if !acc.is_nullish() {
                            frame.pc = t as usize;
                        }
                    }

                    // Objects & Arrays
                    Op::CreateEmptyObject => {
                        let id = self.heap.alloc(ObjectKind::Ordinary, None)?;
                        acc = JsValue::Object(id);
                    }
                    Op::CreateArray(base, count) => {
                        let mut elems = Vec::with_capacity(count as usize);
                        for i in 0..count {
                            elems.push(frame.regs.get(base + i));
                        }
                        let id = self.heap.alloc(ObjectKind::Array(elems), None)?;
                        acc = JsValue::Object(id);
                    }
                    Op::ArrayPush(arr_reg) => {
                        if let JsValue::Object(oid) = frame.regs.get(arr_reg) {
                            if let Some(ObjectKind::Array(elems)) =
                                self.heap.get_mut(oid).map(|o| &mut o.kind)
                            {
                                elems.push(acc.clone());
                            }
                        }
                    }
                    Op::ArraySpread(arr_reg) => {
                        let src_elems = match &acc {
                            JsValue::Object(sid) => match self.heap.get(*sid).map(|o| &o.kind).cloned() {
                                Some(ObjectKind::Array(v)) => v,
                                Some(ObjectKind::Set(v)) => v,
                                Some(ObjectKind::TypedArray { kind, buffer, byte_offset, length }) => {
                                    if let Some(ObjectKind::ArrayBuffer(buf)) =
                                        self.heap.get(buffer).map(|o| &o.kind)
                                    {
                                        let b = buf.borrow();
                                        (0..length).map(|i| kind.read(&b, byte_offset, i)).collect()
                                    } else {
                                        Vec::new()
                                    }
                                }
                                _ => Vec::new(),
                            },
                            JsValue::Str(s) => {
                                s.chars().map(|c| JsValue::Str(c.to_string())).collect()
                            }
                            _ => Vec::new(),
                        };
                        if let JsValue::Object(oid) = frame.regs.get(arr_reg) {
                            if let Some(ObjectKind::Array(elems)) =
                                self.heap.get_mut(oid).map(|o| &mut o.kind)
                            {
                                elems.extend(src_elems);
                            }
                        }
                    }
                    Op::ObjectSpread(obj_reg) => {
                        if let (JsValue::Object(dst), JsValue::Object(src)) =
                            (frame.regs.get(obj_reg), acc.clone())
                        {
                            let keys = self.heap.own_keys(src);
                            for k in keys {
                                let v = self.get_property_value(JsValue::Object(src), &k);
                                self.heap.set_property(dst, &k, v);
                            }
                        }
                    }
                    Op::SetPrototype(obj_reg) => {
                        if let JsValue::Object(dst) = frame.regs.get(obj_reg) {
                            let proto = match acc {
                                JsValue::Object(p) => Some(p),
                                _ => None,
                            };
                            self.heap.set_prototype(dst, proto);
                        }
                    }
                    Op::GetNamedProp { obj, name, ic_slot } => {
                        // Persistent V8 Monomorphic Inline Cache fast path (zero-clone Flat reg / REG_THIS!)
                        if let Some(oid) = frame.reg_oid(obj) {
                            if let Some(o) = self.heap.get(oid) {
                                if !matches!(o.kind, ObjectKind::Proxy { .. }) {
                                    if let Some(cell) = frame.chunk.feedback.get(ic_slot as usize) {
                                        match cell.get() {
                                            IcEntry::Own { map, slot } if o.map_id == map => {
                                                if let Some(v) = o.slots.get(slot) {
                                                    acc = v.clone();
                                                    return Ok(None);
                                                }
                                            }
                                            IcEntry::Own2 { map1, slot1, map2, slot2 } => {
                                                let hit_slot = if o.map_id == map1 {
                                                    Some(slot1)
                                                } else if o.map_id == map2 {
                                                    Some(slot2)
                                                } else {
                                                    None
                                                };
                                                if let Some(s) = hit_slot {
                                                    if let Some(v) = o.slots.get(s) {
                                                        acc = v.clone();
                                                        return Ok(None);
                                                    }
                                                }
                                            }
                                            IcEntry::Proto { recv_map, recv_proto, holder, holder_map, slot }
                                                if o.map_id == recv_map && o.prototype == recv_proto =>
                                            {
                                                if let Some(h) = self.heap.get(holder) {
                                                    if h.map_id == holder_map {
                                                        if let Some(v) = h.slots.get(slot) {
                                                            acc = v.clone();
                                                            return Ok(None);
                                                        }
                                                    }
                                                }
                                            }
                                            IcEntry::Proto2 {
                                                recv_map1, recv_proto1, recv_map2, recv_proto2,
                                                holder, holder_map, slot,
                                            } if (o.map_id == recv_map1 && o.prototype == recv_proto1)
                                                || (o.map_id == recv_map2 && o.prototype == recv_proto2) =>
                                            {
                                                if let Some(h) = self.heap.get(holder) {
                                                    if h.map_id == holder_map {
                                                        if let Some(v) = h.slots.get(slot) {
                                                            acc = v.clone();
                                                            return Ok(None);
                                                        }
                                                    }
                                                }
                                            }
                                            _ => {}
                                        }
                                        let prop_name: &str = match &frame.chunk.constants[name as usize] {
                                            ConstVal::Str(s) => s.as_str(),
                                            _ => "",
                                        };
                                        if let Some((holder, holder_map, slot)) =
                                            self.heap.find_cacheable_slot(oid, prop_name)
                                        {
                                            if holder == oid {
                                                let next = match cell.get() {
                                                    IcEntry::Own { map: m1, slot: s1 } if m1 != holder_map => {
                                                        IcEntry::Own2 { map1: m1, slot1: s1, map2: holder_map, slot2: slot }
                                                    }
                                                    _ => IcEntry::Own { map: holder_map, slot },
                                                };
                                                cell.set(next);
                                            } else {
                                                let next = match cell.get() {
                                                    IcEntry::Proto {
                                                        recv_map: rm1, recv_proto: rp1,
                                                        holder: h1, holder_map: hm1, slot: s1,
                                                    } if h1 == holder && hm1 == holder_map && s1 == slot
                                                        && (rm1 != o.map_id || rp1 != o.prototype) =>
                                                    {
                                                        IcEntry::Proto2 {
                                                            recv_map1: rm1, recv_proto1: rp1,
                                                            recv_map2: o.map_id, recv_proto2: o.prototype,
                                                            holder, holder_map, slot,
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
                                            if let Some(v) = self.heap.get(holder).and_then(|h| h.slots.get(slot)) {
                                                acc = v.clone();
                                                return Ok(None);
                                            }
                                        }
                                        acc = self.get_property_value(JsValue::Object(oid), prop_name);
                                        return Ok(None);
                                    }
                                }
                            }
                            let prop_name: &str = match &frame.chunk.constants[name as usize] {
                                ConstVal::Str(s) => s.as_str(),
                                _ => "",
                            };
                            acc = self.get_property_value(JsValue::Object(oid), prop_name);
                            return Ok(None);
                        }
                        let obj_val = frame.reg_val(obj);
                        let prop_name: &str = match &frame.chunk.constants[name as usize] {
                            ConstVal::Str(s) => s.as_str(),
                            _ => "",
                        };
                        acc = self.get_property_value(obj_val, prop_name);
                    }
                    Op::SetNamedProp { obj, name, ic_slot } => {
                        if let Some(oid) = frame.reg_oid(obj) {
                            // Persistent Monomorphic IC fast write path (O(1) direct slot overwrite!)
                            if let Some(cell) = frame.chunk.feedback.get(ic_slot as usize) {
                                if let IcEntry::Own { map, slot } = cell.get() {
                                    if self.heap.write_slot_fast(oid, map, slot, acc.clone()) {
                                        return Ok(None);
                                    }
                                }
                            }
                            let prop_name: &str = match &frame.chunk.constants[name as usize] {
                                ConstVal::Str(s) => s.as_str(),
                                _ => "",
                            };
                            let is_plain = self
                                .heap
                                .get(oid)
                                .map(|o| {
                                    matches!(o.kind, ObjectKind::Ordinary)
                                        && self.heap.find_accessor(oid, prop_name).is_none()
                                })
                                .unwrap_or(false);
                            if is_plain {
                                if let Some((new_map, slot)) =
                                    self.heap.set_property(oid, prop_name, acc.clone())
                                {
                                    if let Some(cell) = frame.chunk.feedback.get(ic_slot as usize) {
                                        cell.set(IcEntry::Own { map: new_map, slot });
                                    }
                                }
                            } else {
                                self.set_property_value(JsValue::Object(oid), prop_name, acc.clone());
                            }
                        }
                    }
                    Op::DefineAccessor {
                        obj,
                        name,
                        is_setter,
                    } => {
                        let obj_val = frame.regs.get(obj);
                        let prop_name: &str = match &frame.chunk.constants[name as usize] {
                            ConstVal::Str(s) => s.as_str(),
                            _ => "",
                        };
                        if let (JsValue::Object(oid), JsValue::Object(fn_id)) = (obj_val, acc.clone()) {
                            if is_setter {
                                self.heap.define_accessor(oid, prop_name, None, Some(fn_id));
                            } else {
                                self.heap.define_accessor(oid, prop_name, Some(fn_id), None);
                            }
                        }
                    }
                    Op::GetKeyedProp { obj, key } => {
                        // Fast numeric index path for Array and TypedArray (zero clone, zero String alloc!)
                        let fast_idx = match &frame.regs {
                            RegStore::Flat(v) => match v[key as usize] {
                                JsValue::Smi(i) if i >= 0 => Some(i as usize),
                                JsValue::Number(n) if n >= 0.0 && n.fract() == 0.0 && n < 1e9 => Some(n as usize),
                                _ => None,
                            },
                            RegStore::Boxed(v) => match *v[key as usize].borrow() {
                                JsValue::Smi(i) if i >= 0 => Some(i as usize),
                                JsValue::Number(n) if n >= 0.0 && n.fract() == 0.0 && n < 1e9 => Some(n as usize),
                                _ => None,
                            },
                        };
                        if let (Some(oid), Some(idx)) = (frame.reg_oid(obj), fast_idx) {
                            match self.heap.get(oid).map(|o| &o.kind) {
                                Some(ObjectKind::Array(elems)) => {
                                    acc = elems.get(idx).cloned().unwrap_or(JsValue::Undefined);
                                    return Ok(None);
                                }
                                Some(ObjectKind::TypedArray {
                                    kind,
                                    buffer,
                                    byte_offset,
                                    length,
                                }) => {
                                    let (kind, buffer, byte_offset, length) =
                                        (*kind, *buffer, *byte_offset, *length);
                                    acc = if idx < length {
                                        if let Some(ObjectKind::ArrayBuffer(buf)) =
                                            self.heap.get(buffer).map(|o| &o.kind)
                                        {
                                            kind.read(&buf.borrow(), byte_offset, idx)
                                        } else {
                                            JsValue::Undefined
                                        }
                                    } else {
                                        JsValue::Undefined
                                    };
                                    return Ok(None);
                                }
                                _ => {}
                            }
                        }
                        let obj_val = frame.reg_val(obj);
                        let key_val = frame.reg_val(key);
                        let k = self.to_string(&key_val);
                        acc = self.get_property_value(obj_val, &k);
                    }
                    Op::SetKeyedProp { obj, key } => {
                        let obj_val = frame.reg_val(obj);
                        let key_val = frame.reg_val(key);
                        let fast_idx = match key_val {
                            JsValue::Smi(i) if i >= 0 => Some(i as usize),
                            JsValue::Number(n) if n >= 0.0 && n.fract() == 0.0 && n < 1e9 => {
                                Some(n as usize)
                            }
                            _ => None,
                        };
                        if let (JsValue::Object(oid), Some(idx)) = (&obj_val, fast_idx) {
                            match self.heap.get(*oid).map(|o| &o.kind) {
                                Some(ObjectKind::TypedArray {
                                    kind,
                                    buffer,
                                    byte_offset,
                                    length,
                                }) => {
                                    let (kind, buffer, byte_offset, length) =
                                        (*kind, *buffer, *byte_offset, *length);
                                    if idx < length {
                                        if let Some(ObjectKind::ArrayBuffer(buf)) =
                                            self.heap.get(buffer).map(|o| &o.kind)
                                        {
                                            kind.write(&mut buf.borrow_mut(), byte_offset, idx, &acc);
                                        }
                                    }
                                    return Ok(None);
                                }
                                Some(ObjectKind::Array(_)) => {
                                    if let Some(ObjectKind::Array(elems)) =
                                        self.heap.get_mut(*oid).map(|o| &mut o.kind)
                                    {
                                        if idx >= elems.len() {
                                            elems.resize(idx + 1, JsValue::Undefined);
                                        }
                                        elems[idx] = acc.clone();
                                    }
                                    return Ok(None);
                                }
                                _ => {}
                            }
                        }
                        let k = self.to_string(&key_val);
                        self.set_property_value(obj_val, &k, acc.clone());
                    }
                    Op::DeleteProp { obj, key } => {
                        let obj_val = frame.regs.get(obj);
                        let key_val = frame.regs.get(key);
                        let k = self.to_string(&key_val);
                        let ok = match obj_val {
                            JsValue::Object(oid) => self.heap.delete_property(oid, &k),
                            _ => true,
                        };
                        acc = JsValue::Bool(ok);
                    }
                    Op::OwnKeys => {
                        let keys = match &acc {
                            JsValue::Object(oid) => self
                                .heap
                                .own_keys(*oid)
                                .into_iter()
                                .map(JsValue::Str)
                                .collect(),
                            _ => Vec::new(),
                        };
                        let arr = self.heap.alloc(ObjectKind::Array(keys), None)?;
                        acc = JsValue::Object(arr);
                    }
                    Op::CreateRegex(pc, fc) => {
                        let pat = match &frame.chunk.constants[pc as usize] {
                            ConstVal::Str(s) => s.clone(),
                            _ => String::new(),
                        };
                        let flags = match &frame.chunk.constants[fc as usize] {
                            ConstVal::Str(s) => s.clone(),
                            _ => String::new(),
                        };
                        let id = self
                            .heap
                            .alloc(ObjectKind::RegExp { pattern: pat, flags }, None)?;
                        acc = JsValue::Object(id);
                    }

                    // Closures & Calls
                    Op::CreateClosure(cidx) => {
                        let fn_chunk = match &frame.chunk.constants[cidx as usize] {
                            ConstVal::Function(c) => c.clone(),
                            _ => return Err(V8Error::TypeError("invalid closure constant".into())),
                        };
                        let mut captured = Vec::with_capacity(fn_chunk.upvalues.len());
                        for uv in &fn_chunk.upvalues {
                            if uv.is_local {
                                captured.push(frame.regs.get_cell(uv.index));
                            } else {
                                captured.push(frame.upvalues[uv.index as usize].clone());
                            }
                        }
                        let bound_this = if fn_chunk.is_arrow {
                            Some(frame.this_val.clone())
                        } else {
                            None
                        };
                        let cl = JsClosure {
                            name: fn_chunk.name.clone(),
                            chunk: fn_chunk,
                            upvalues: Rc::from(captured),
                            bound_this,
                        };
                        let id = self.heap.alloc(ObjectKind::Function(cl), None)?;
                        acc = JsValue::Object(id);
                    }
                    Op::CallDirect {
                        func_const,
                        first_arg,
                        arg_count,
                    } => {
                        let fn_chunk = match &frame.chunk.constants[func_const as usize] {
                            ConstVal::Function(c) => c.clone(),
                            _ => return Err(V8Error::TypeError("invalid direct call constant".into())),
                        };
                        let mut stack_args: [JsValue; 8] = [
                            JsValue::Undefined,
                            JsValue::Undefined,
                            JsValue::Undefined,
                            JsValue::Undefined,
                            JsValue::Undefined,
                            JsValue::Undefined,
                            JsValue::Undefined,
                            JsValue::Undefined,
                        ];
                        let mut heap_args: Vec<JsValue> = Vec::new();
                        let call_args: &[JsValue] = if (arg_count as usize) <= 8 {
                            for i in 0..arg_count {
                                stack_args[i as usize] = frame.regs.get(first_arg + i);
                            }
                            &stack_args[..arg_count as usize]
                        } else {
                            heap_args.reserve(arg_count as usize);
                            for i in 0..arg_count {
                                heap_args.push(frame.regs.get(first_arg + i));
                            }
                            &heap_args
                        };
                        let mut captured = Vec::with_capacity(fn_chunk.upvalues.len());
                        for uv in &fn_chunk.upvalues {
                            if uv.is_local {
                                captured.push(frame.regs.get_cell(uv.index));
                            } else {
                                captured.push(frame.upvalues[uv.index as usize].clone());
                            }
                        }
                        acc = self.exec_chunk(fn_chunk, JsValue::Undefined, call_args, Rc::from(captured), None)?;
                    }
                    Op::Call {
                        callee,
                        receiver,
                        first_arg,
                        arg_count,
                        method_name,
                    } => {
                        // Ultra-fast direct JS method call path (with ARM64 JIT tier-up + Rc upvalues!)
                        if let Some(cid) = frame.regs.get_oid(callee) {
                            let fast_target = match self.heap.get(cid).map(|o| &o.kind) {
                                Some(ObjectKind::Function(cl))
                                    if !cl.chunk.is_async
                                        && cl.bound_this.is_none()
                                        && !cl.chunk.has_closures
                                        && !cl.chunk.has_rest_param
                                        && cl.chunk.self_reg.is_none()
                                        && cl.chunk.arguments_reg.is_none() =>
                                {
                                    Some((cl.chunk.clone(), cl.upvalues.clone()))
                                }
                                _ => None,
                            };
                            if let Some((chunk, upvalues)) = fast_target {
                                let recv_val = frame.reg_val(receiver);
                                #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
                                {
                                    let mut stack_a: [JsValue; 10] = [
                                        JsValue::Undefined, JsValue::Undefined, JsValue::Undefined,
                                        JsValue::Undefined, JsValue::Undefined, JsValue::Undefined,
                                        JsValue::Undefined, JsValue::Undefined, JsValue::Undefined,
                                        JsValue::Undefined,
                                    ];
                                    let n = arg_count as usize;
                                    if n <= 10 && chunk.jit_state.get() != 2 {
                                        for i in 0..n {
                                            stack_a[i] = frame.regs.get(first_arg + i as u16);
                                        }
                                        if let Some(jit_res) =
                                            self.try_exec_jit(&chunk, &recv_val, &stack_a[..n], &upvalues)
                                        {
                                            acc = jit_res?;
                                            return Ok(None);
                                        }
                                    }
                                }
                                let reg_count = chunk.register_count as usize;
                                let mut v = self.reg_pool.pop().unwrap_or_default();
                                v.clear();
                                v.resize(reg_count, JsValue::Undefined);
                                let n = (chunk.param_count as usize).min(arg_count as usize);
                                match &frame.regs {
                                    RegStore::Flat(parent_v) => {
                                        let base = first_arg as usize;
                                        for i in 0..n {
                                            v[i] = parent_v[base + i].clone();
                                        }
                                    }
                                    RegStore::Boxed(parent_v) => {
                                        let base = first_arg as usize;
                                        for i in 0..n {
                                            v[i] = parent_v[base + i].borrow().clone();
                                        }
                                    }
                                }
                                let mut sub_frame = CallFrame {
                                    chunk,
                                    regs: RegStore::Flat(v),
                                    this_val: recv_val,
                                    upvalues,
                                    try_stack: Vec::new(),
                                    pc: 0,
                                };
                                let outcome = self.exec_frame_inner(
                                    &mut sub_frame,
                                    JsValue::Undefined,
                                    None,
                                    false,
                                );
                                self.recycle_frame(sub_frame);
                                acc = match outcome? {
                                    FrameOutcome::Returned(val) => val,
                                    FrameOutcome::Suspended(_) => JsValue::Undefined,
                                };
                                return Ok(None);
                            }
                        }
                        let callee_val = frame.regs.get(callee);
                        let recv_val = frame.reg_val(receiver);
                        let mut stack_args: [JsValue; 8] = [
                            JsValue::Undefined,
                            JsValue::Undefined,
                            JsValue::Undefined,
                            JsValue::Undefined,
                            JsValue::Undefined,
                            JsValue::Undefined,
                            JsValue::Undefined,
                            JsValue::Undefined,
                        ];
                        let mut heap_args: Vec<JsValue> = Vec::new();
                        let call_args: &[JsValue] = if (arg_count as usize) <= 8 {
                            for i in 0..arg_count {
                                stack_args[i as usize] = frame.regs.get(first_arg + i);
                            }
                            &stack_args[..arg_count as usize]
                        } else {
                            heap_args.reserve(arg_count as usize);
                            for i in 0..arg_count {
                                heap_args.push(frame.regs.get(first_arg + i));
                            }
                            &heap_args
                        };
                        if matches!(callee_val, JsValue::Undefined) && !recv_val.is_nullish() {
                            if let Some(midx) = method_name {
                                if let Some(ConstVal::Str(mname)) = frame.chunk.constants.get(midx as usize) {
                                    if let Some(v) = dispatch_builtin_method(self, &recv_val, mname, call_args)? {
                                        acc = v;
                                        return Ok(None);
                                    }
                                    return Err(V8Error::TypeError(format!(
                                        "{}.{} is not a function",
                                        self.to_string(&recv_val),
                                        mname
                                    )));
                                }
                            }
                        }
                        acc = self.call_value(callee_val, recv_val, call_args).map_err(|e| {
                            if matches!(e, V8Error::TypeError(_)) {
                                let m = method_name
                                    .and_then(|midx| frame.chunk.constants.get(midx as usize))
                                    .and_then(|c| match c {
                                        ConstVal::Str(s) => Some(s.as_str()),
                                        _ => None,
                                    })
                                    .unwrap_or("<call>");
                                let prev_hint = frame.code_hint(frame.pc.saturating_sub(1));
                                V8Error::TypeError(format!(
                                    "{e} (in {} pc={} method={m} hint={prev_hint})",
                                    frame.chunk.name,
                                    frame.pc,
                                ))
                            } else {
                                e
                            }
                        })?;
                    }
                    Op::CallSpread {
                        callee,
                        receiver,
                        args_arr,
                        method_name,
                    } => {
                        let callee_val = frame.regs.get(callee);
                        let recv_val = frame.reg_val(receiver);
                        let call_args = match frame.regs.get(args_arr) {
                            JsValue::Object(aid) => match self.heap.get(aid).map(|o| &o.kind) {
                                Some(ObjectKind::Array(v)) => v.clone(),
                                _ => Vec::new(),
                            },
                            _ => Vec::new(),
                        };
                        if matches!(callee_val, JsValue::Undefined) && !recv_val.is_nullish() {
                            if let Some(midx) = method_name {
                                if let Some(ConstVal::Str(mname)) = frame.chunk.constants.get(midx as usize) {
                                    if let Some(v) = dispatch_builtin_method(self, &recv_val, mname, &call_args)? {
                                        acc = v;
                                        return Ok(None);
                                    }
                                    return Err(V8Error::TypeError(format!(
                                        "{}.{} is not a function",
                                        self.to_string(&recv_val),
                                        mname
                                    )));
                                }
                            }
                        }
                        acc = self.call_value(callee_val, recv_val, &call_args).map_err(|e| {
                            if matches!(e, V8Error::TypeError(_)) {
                                let m = method_name
                                    .and_then(|midx| frame.chunk.constants.get(midx as usize))
                                    .and_then(|c| match c {
                                        ConstVal::Str(s) => Some(s.as_str()),
                                        _ => None,
                                    })
                                    .unwrap_or("<call>");
                                let prev_hint = frame.code_hint(frame.pc.saturating_sub(1));
                                V8Error::TypeError(format!(
                                    "{e} (in {} pc={} method={m} hint={prev_hint})",
                                    frame.chunk.name,
                                    frame.pc,
                                ))
                            } else {
                                e
                            }
                        })?;
                    }
                    Op::Construct {
                        callee,
                        first_arg,
                        arg_count,
                    } => {
                        let callee_val = frame.regs.get(callee);
                        let mut stack_args: [JsValue; 8] = [
                            JsValue::Undefined,
                            JsValue::Undefined,
                            JsValue::Undefined,
                            JsValue::Undefined,
                            JsValue::Undefined,
                            JsValue::Undefined,
                            JsValue::Undefined,
                            JsValue::Undefined,
                        ];
                        let mut heap_args: Vec<JsValue> = Vec::new();
                        let call_args: &[JsValue] = if (arg_count as usize) <= 8 {
                            for i in 0..arg_count {
                                stack_args[i as usize] = frame.regs.get(first_arg + i);
                            }
                            &stack_args[..arg_count as usize]
                        } else {
                            heap_args.reserve(arg_count as usize);
                            for i in 0..arg_count {
                                heap_args.push(frame.regs.get(first_arg + i));
                            }
                            &heap_args
                        };
                        let proto = match &callee_val {
                            JsValue::Object(cid) => match self.heap.get_property(*cid, "prototype") {
                                Some(JsValue::Object(pid)) => Some(pid),
                                _ => None,
                            },
                            _ => None,
                        };
                        let instance = self.heap.alloc(ObjectKind::Ordinary, proto)?;
                        let ret = self.call_value(callee_val, JsValue::Object(instance), call_args).map_err(|e| {
                            if matches!(e, V8Error::TypeError(_)) {
                                let hint = frame.code_hint(frame.pc.saturating_sub(1));
                                V8Error::TypeError(format!("{e} (new in {} pc={} hint={hint})", frame.chunk.name, frame.pc))
                            } else {
                                e
                            }
                        })?;
                        acc = match ret {
                            JsValue::Object(_) => ret,
                            _ => JsValue::Object(instance),
                        };
                    }
                    Op::ConstructSpread { callee, args_arr } => {
                        let callee_val = frame.regs.get(callee);
                        let call_args = match frame.regs.get(args_arr) {
                            JsValue::Object(aid) => match self.heap.get(aid).map(|o| &o.kind) {
                                Some(ObjectKind::Array(v)) => v.clone(),
                                _ => Vec::new(),
                            },
                            _ => Vec::new(),
                        };
                        let proto = match &callee_val {
                            JsValue::Object(cid) => match self.heap.get_property(*cid, "prototype") {
                                Some(JsValue::Object(pid)) => Some(pid),
                                _ => None,
                            },
                            _ => None,
                        };
                        let instance = self.heap.alloc(ObjectKind::Ordinary, proto)?;
                        let ret = self.call_value(callee_val, JsValue::Object(instance), &call_args).map_err(|e| {
                            if matches!(e, V8Error::TypeError(_)) {
                                let hint = frame.code_hint(frame.pc.saturating_sub(1));
                                V8Error::TypeError(format!("{e} (new... in {} pc={} hint={hint})", frame.chunk.name, frame.pc))
                            } else {
                                e
                            }
                        })?;
                        acc = match ret {
                            JsValue::Object(_) => ret,
                            _ => JsValue::Object(instance),
                        };
                    }
                    Op::Return => return Ok(Some(FrameOutcome::Returned(acc.clone()))),

                    // Exceptions & Async Await
                    Op::PushTry {
                        catch_pc,
                        catch_reg,
                    } => frame.try_stack.push((catch_pc, catch_reg)),
                    Op::PopTry => {
                        frame.try_stack.pop();
                    }
                    Op::Throw => {
                        let msg = if let JsValue::Object(oid) = acc {
                            let name = self
                                .heap
                                .get_property(oid, "name")
                                .map(|v| self.to_string(&v))
                                .filter(|s| !s.is_empty() && s != "undefined");
                            let message = self
                                .heap
                                .get_property(oid, "message")
                                .or_else(|| self.heap.get_property(oid, "shortMessage"))
                                .map(|v| self.to_string(&v))
                                .filter(|s| !s.is_empty() && s != "undefined");
                            match (name, message) {
                                (Some(n), Some(m)) => format!("{n}: {m}"),
                                (None, Some(m)) => m,
                                (Some(n), None) => n,
                                (None, None) => format!(
                                    "{} (in {} pc={} hint={})",
                                    self.to_string(&acc),
                                    frame.chunk.name,
                                    frame.pc,
                                    frame.code_hint(frame.pc)
                                ),
                            }
                        } else {
                            self.to_string(&acc)
                        };
                        self.last_thrown = Some(acc.clone());
                        return Err(V8Error::Thrown(msg));
                    }
                    Op::Await => {
                        if let JsValue::Object(pid) = acc {
                            match self.heap.get(pid).map(|o| &o.kind).cloned() {
                                Some(ObjectKind::Promise(PromiseState::Fulfilled(v))) => {
                                    acc = v;
                                }
                                Some(ObjectKind::Promise(PromiseState::Rejected(e))) => {
                                    return Err(V8Error::Thrown(self.to_string(&e)));
                                }
                                Some(ObjectKind::Promise(PromiseState::Pending { .. })) => {
                                    if allow_suspend {
                                        return Ok(Some(FrameOutcome::Suspended(pid)));
                                    }
                                }
                                _ => {}
                            }
                        }
                    }
                }
                Ok(None)
            })();

            match step {
                Ok(Some(ret)) => break Ok(ret),
                Ok(None) => {}
                Err(err) => {
                    if self.debug_js >= 2 && matches!(err, V8Error::HeapLimitExceeded(_)) {
                        eprintln!(
                            "[heap err] in {} pc={} hint={}",
                            frame.chunk.name,
                            frame.pc,
                            frame.code_hint(frame.pc)
                        );
                    }
                    if let Some((catch_pc, catch_reg)) = frame.try_stack.pop() {
                        if self.debug_js >= 2 {
                            eprintln!(
                                "[caught] in {} pc={}: {err}",
                                frame.chunk.name, frame.pc
                            );
                        }
                        let caught_val = if matches!(err, V8Error::Thrown(_)) {
                            self.last_thrown
                                .take()
                                .unwrap_or_else(|| JsValue::Str(err.to_string()))
                        } else {
                            self.last_thrown = None;
                            JsValue::Str(err.to_string())
                        };
                        frame.regs.set(catch_reg, caught_val);
                        frame.pc = catch_pc as usize;
                    } else {
                        break Err(err);
                    }
                }
            }
        };

        self.call_depth -= 1;
        result
    }
}
