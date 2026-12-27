//! V8 Ignition Bytecode Virtual Machine, Inline Cache (`FeedbackVector`), Microtasks & Isolate.

use crate::builtins::{dispatch_builtin_method, register_builtins};
use crate::bytecode::{compile_program, BytecodeChunk, ConstVal, Op};
use crate::heap::{Heap, HeapStats, JsClosure, ObjectKind, PromiseState, UpvalueCell};
use crate::parser::parse_program;
use crate::value::{JsValue, MapId, ObjId, V8Error};
use std::cell::RefCell;
use std::collections::VecDeque;
use std::rc::Rc;

/// Native host callback signature (used by standard builtins & Blink DOM bindings).
pub type NativeFn = Box<dyn Fn(&mut Isolate, JsValue, &[JsValue]) -> Result<JsValue, V8Error>>;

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
            max_fuel: 5_000_000,
            max_heap_objects: 65_536,
            max_heap_bytes: 32 * 1024 * 1024,
            max_call_depth: 128,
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

/// V8 Inline Cache feedback vector for a single call frame's chunk execution.
#[derive(Default)]
struct FeedbackVector {
    /// Monomorphic property IC: `(cached_map_id, slot_index)`
    slots: Vec<Option<(MapId, usize)>>,
}

struct CallFrame {
    chunk: Rc<BytecodeChunk>,
    regs: Vec<UpvalueCell>,
    this_val: JsValue,
    upvalues: Vec<UpvalueCell>,
    feedback: FeedbackVector,
    try_stack: Vec<(u32, u16)>,
    pc: usize,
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
    call_depth: usize,
    rng_state: u64,
}

impl Isolate {
    pub fn new(config: IsolateConfig) -> Result<Self, V8Error> {
        let mut heap = Heap::new(config.max_heap_objects, config.max_heap_bytes);
        let global = heap.alloc(ObjectKind::Ordinary, None)?;
        let fuel = config.max_fuel;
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
            call_depth: 0,
            rng_state: 0x9E37_79B9_7F4A_7C15,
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
        self.natives.push(Box::new(func));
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
            }
        }
        Ok(())
    }

    pub fn run_pending_timers(&mut self) -> Result<(), V8Error> {
        let pending = std::mem::take(&mut self.timers);
        for t in pending {
            if !t.cancelled {
                let _ = self.call_value(t.callback, JsValue::Undefined, &[]);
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
        let res = self.exec_chunk(chunk, JsValue::Object(self.global), &[], Vec::new())?;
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
                        ObjectKind::Map(entries) if key == "size" => {
                            return JsValue::Smi(entries.len() as i32);
                        }
                        ObjectKind::Set(items) if key == "size" => {
                            return JsValue::Smi(items.len() as i32);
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
                self.heap
                    .get_property(oid, key)
                    .unwrap_or(JsValue::Undefined)
            }
            _ => JsValue::Undefined,
        }
    }

    pub fn set_property_value(&mut self, obj: JsValue, key: &str, val: JsValue) {
        if let JsValue::Object(oid) = obj {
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
        let kind = self
            .heap
            .get(cid)
            .map(|o| o.kind.clone())
            .ok_or_else(|| V8Error::TypeError("dangling function handle".into()))?;
        match kind {
            ObjectKind::Function(cl) => {
                let effective_this = cl.bound_this.unwrap_or(receiver);
                self.exec_chunk(cl.chunk, effective_this, args, cl.upvalues)
            }
            ObjectKind::NativeFunction { id, .. } => {
                // Temporarily swap callback out to satisfy borrow checker
                let func = std::mem::replace(
                    &mut self.natives[id as usize],
                    Box::new(|_, _, _| Ok(JsValue::Undefined)),
                );
                let res = func(self, receiver, args);
                self.natives[id as usize] = func;
                res
            }
            _ => Err(V8Error::TypeError("value is not a function".into())),
        }
    }

    fn exec_chunk(
        &mut self,
        chunk: Rc<BytecodeChunk>,
        this_val: JsValue,
        args: &[JsValue],
        upvalues: Vec<UpvalueCell>,
    ) -> Result<JsValue, V8Error> {
        if self.call_depth >= self.config.max_call_depth {
            return Err(V8Error::StackOverflow(self.config.max_call_depth));
        }
        self.call_depth += 1;

        let regs: Vec<UpvalueCell> = (0..chunk.register_count as usize)
            .map(|_| Rc::new(RefCell::new(JsValue::Undefined)))
            .collect();

        // Populate parameters (supporting ...rest param)
        let pcount = chunk.param_count as usize;
        if chunk.has_rest_param && pcount > 0 {
            let fixed = pcount - 1;
            for i in 0..fixed {
                let v = args.get(i).cloned().unwrap_or(JsValue::Undefined);
                *regs[i].borrow_mut() = v;
            }
            let rest = if args.len() > fixed {
                args[fixed..].to_vec()
            } else {
                Vec::new()
            };
            let rest_arr = self.heap.alloc(ObjectKind::Array(rest), None)?;
            *regs[fixed].borrow_mut() = JsValue::Object(rest_arr);
        } else {
            for i in 0..pcount {
                let v = args.get(i).cloned().unwrap_or(JsValue::Undefined);
                *regs[i].borrow_mut() = v;
            }
        }

        let mut frame = CallFrame {
            feedback: FeedbackVector {
                slots: vec![None; chunk.feedback_slots as usize],
            },
            chunk,
            regs,
            this_val,
            upvalues,
            try_stack: Vec::new(),
            pc: 0,
        };

        let mut acc = JsValue::Undefined;
        let result = loop {
            if self.fuel_remaining == 0 {
                break Err(V8Error::FuelExhausted(self.config.max_fuel));
            }
            self.fuel_remaining -= 1;
            self.instructions_executed += 1;

            if frame.pc >= frame.chunk.code.len() {
                break Ok(acc);
            }
            let op = frame.chunk.code[frame.pc].clone();
            frame.pc += 1;

            let step: Result<Option<JsValue>, V8Error> = (|| {
                match op {
                    Op::LdaUndefined => acc = JsValue::Undefined,
                    Op::LdaNull => acc = JsValue::Null,
                    Op::LdaTrue => acc = JsValue::Bool(true),
                    Op::LdaFalse => acc = JsValue::Bool(false),
                    Op::LdaSmi(i) => acc = JsValue::Smi(i),
                    Op::LdaConst(c) => match &frame.chunk.constants[c as usize] {
                        ConstVal::Number(n) => acc = JsValue::from_f64(*n),
                        ConstVal::Str(s) => acc = JsValue::Str(s.clone()),
                        ConstVal::Function(_) => acc = JsValue::Undefined,
                    },
                    Op::LdaThis => acc = frame.this_val.clone(),
                    Op::Star(r) => *frame.regs[r as usize].borrow_mut() = acc.clone(),
                    Op::Ldar(r) => acc = frame.regs[r as usize].borrow().clone(),
                    Op::LdaGlobal(c) => {
                        if let ConstVal::Str(name) = &frame.chunk.constants[c as usize] {
                            acc = self.get_global(name);
                        }
                    }
                    Op::StaGlobal(c) | Op::DefGlobal(c) => {
                        if let ConstVal::Str(name) = &frame.chunk.constants[c as usize] {
                            let n = name.clone();
                            self.set_global(&n, acc.clone());
                        }
                    }
                    Op::LdaUpvalue(u) => {
                        acc = frame.upvalues[u as usize].borrow().clone();
                    }
                    Op::StaUpvalue(u) => {
                        *frame.upvalues[u as usize].borrow_mut() = acc.clone();
                    }

                    // Binary operations: acc = reg OP acc
                    Op::Add(r) => {
                        let lhs = frame.regs[r as usize].borrow().clone();
                        if matches!(lhs, JsValue::Str(_)) || matches!(acc, JsValue::Str(_)) {
                            let ls = self.to_string(&lhs);
                            let rs = self.to_string(&acc);
                            acc = JsValue::Str(format!("{ls}{rs}"));
                        } else if let (JsValue::Smi(a), JsValue::Smi(b)) = (&lhs, &acc) {
                            if let Some(sum) = a.checked_add(*b) {
                                acc = JsValue::Smi(sum);
                            } else {
                                acc = JsValue::from_f64((*a as f64) + (*b as f64));
                            }
                        } else {
                            acc = JsValue::from_f64(lhs.to_f64() + acc.to_f64());
                        }
                    }
                    Op::Sub(r) => {
                        let lhs = frame.regs[r as usize].borrow().clone();
                        acc = JsValue::from_f64(lhs.to_f64() - acc.to_f64());
                    }
                    Op::Mul(r) => {
                        let lhs = frame.regs[r as usize].borrow().clone();
                        acc = JsValue::from_f64(lhs.to_f64() * acc.to_f64());
                    }
                    Op::Div(r) => {
                        let lhs = frame.regs[r as usize].borrow().clone();
                        acc = JsValue::from_f64(lhs.to_f64() / acc.to_f64());
                    }
                    Op::Mod(r) => {
                        let lhs = frame.regs[r as usize].borrow().clone();
                        acc = JsValue::from_f64(lhs.to_f64() % acc.to_f64());
                    }
                    Op::Pow(r) => {
                        let lhs = frame.regs[r as usize].borrow().clone();
                        acc = JsValue::from_f64(lhs.to_f64().powf(acc.to_f64()));
                    }
                    Op::BitAnd(r) => {
                        let lhs = frame.regs[r as usize].borrow().clone();
                        acc = JsValue::Smi(lhs.to_i32() & acc.to_i32());
                    }
                    Op::BitOr(r) => {
                        let lhs = frame.regs[r as usize].borrow().clone();
                        acc = JsValue::Smi(lhs.to_i32() | acc.to_i32());
                    }
                    Op::BitXor(r) => {
                        let lhs = frame.regs[r as usize].borrow().clone();
                        acc = JsValue::Smi(lhs.to_i32() ^ acc.to_i32());
                    }
                    Op::Shl(r) => {
                        let lhs = frame.regs[r as usize].borrow().clone();
                        acc = JsValue::Smi(lhs.to_i32().wrapping_shl(acc.to_u32() & 0x1f));
                    }
                    Op::Shr(r) => {
                        let lhs = frame.regs[r as usize].borrow().clone();
                        acc = JsValue::Smi(lhs.to_i32().wrapping_shr(acc.to_u32() & 0x1f));
                    }
                    Op::Ushr(r) => {
                        let lhs = frame.regs[r as usize].borrow().clone();
                        acc = JsValue::from_f64((lhs.to_u32().wrapping_shr(acc.to_u32() & 0x1f)) as f64);
                    }
                    Op::Eq(r) => {
                        let lhs = frame.regs[r as usize].borrow().clone();
                        acc = JsValue::Bool(lhs.loose_eq(&acc));
                    }
                    Op::Neq(r) => {
                        let lhs = frame.regs[r as usize].borrow().clone();
                        acc = JsValue::Bool(!lhs.loose_eq(&acc));
                    }
                    Op::StrictEq(r) => {
                        let lhs = frame.regs[r as usize].borrow().clone();
                        acc = JsValue::Bool(lhs.strict_eq(&acc));
                    }
                    Op::StrictNeq(r) => {
                        let lhs = frame.regs[r as usize].borrow().clone();
                        acc = JsValue::Bool(!lhs.strict_eq(&acc));
                    }
                    Op::Lt(r) => {
                        let lhs = frame.regs[r as usize].borrow().clone();
                        acc = JsValue::Bool(match (&lhs, &acc) {
                            (JsValue::Str(a), JsValue::Str(b)) => a < b,
                            _ => lhs.to_f64() < acc.to_f64(),
                        });
                    }
                    Op::Le(r) => {
                        let lhs = frame.regs[r as usize].borrow().clone();
                        acc = JsValue::Bool(match (&lhs, &acc) {
                            (JsValue::Str(a), JsValue::Str(b)) => a <= b,
                            _ => lhs.to_f64() <= acc.to_f64(),
                        });
                    }
                    Op::Gt(r) => {
                        let lhs = frame.regs[r as usize].borrow().clone();
                        acc = JsValue::Bool(match (&lhs, &acc) {
                            (JsValue::Str(a), JsValue::Str(b)) => a > b,
                            _ => lhs.to_f64() > acc.to_f64(),
                        });
                    }
                    Op::Ge(r) => {
                        let lhs = frame.regs[r as usize].borrow().clone();
                        acc = JsValue::Bool(match (&lhs, &acc) {
                            (JsValue::Str(a), JsValue::Str(b)) => a >= b,
                            _ => lhs.to_f64() >= acc.to_f64(),
                        });
                    }
                    Op::In(r) => {
                        let lhs = frame.regs[r as usize].borrow().clone();
                        let key = self.to_string(&lhs);
                        let has = match &acc {
                            JsValue::Object(oid) => self.heap.get_property(*oid, &key).is_some(),
                            _ => false,
                        };
                        acc = JsValue::Bool(has);
                    }
                    Op::Instanceof(r) => {
                        let lhs = frame.regs[r as usize].borrow().clone();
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
                    Op::Neg => acc = JsValue::from_f64(-acc.to_f64()),
                    Op::Pos => acc = JsValue::from_f64(acc.to_f64()),
                    Op::LogicalNot => acc = JsValue::Bool(!acc.to_bool()),
                    Op::BitNot => acc = JsValue::Smi(!acc.to_i32()),
                    Op::Typeof => {
                        let t = match &acc {
                            JsValue::Object(oid) => match self.heap.get(*oid).map(|o| &o.kind) {
                                Some(ObjectKind::Function(_) | ObjectKind::NativeFunction { .. }) => "function",
                                _ => "object",
                            },
                            _ => acc.typeof_str(),
                        };
                        acc = JsValue::Str(t.to_string());
                    }

                    // Jumps
                    Op::Jump(t) => frame.pc = t as usize,
                    Op::JumpIfFalse(t) => {
                        if !acc.to_bool() {
                            frame.pc = t as usize;
                        }
                    }
                    Op::JumpIfTrue(t) => {
                        if acc.to_bool() {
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
                            elems.push(frame.regs[(base + i) as usize].borrow().clone());
                        }
                        let id = self.heap.alloc(ObjectKind::Array(elems), None)?;
                        acc = JsValue::Object(id);
                    }
                    Op::ArrayPush(arr_reg) => {
                        if let JsValue::Object(oid) = *frame.regs[arr_reg as usize].borrow() {
                            if let Some(ObjectKind::Array(elems)) =
                                self.heap.get_mut(oid).map(|o| &mut o.kind)
                            {
                                elems.push(acc.clone());
                            }
                        }
                    }
                    Op::ArraySpread(arr_reg) => {
                        let src_elems = match &acc {
                            JsValue::Object(sid) => match self.heap.get(*sid).map(|o| &o.kind) {
                                Some(ObjectKind::Array(v)) => v.clone(),
                                Some(ObjectKind::Set(v)) => v.clone(),
                                _ => Vec::new(),
                            },
                            JsValue::Str(s) => {
                                s.chars().map(|c| JsValue::Str(c.to_string())).collect()
                            }
                            _ => Vec::new(),
                        };
                        if let JsValue::Object(oid) = *frame.regs[arr_reg as usize].borrow() {
                            if let Some(ObjectKind::Array(elems)) =
                                self.heap.get_mut(oid).map(|o| &mut o.kind)
                            {
                                elems.extend(src_elems);
                            }
                        }
                    }
                    Op::ObjectSpread(obj_reg) => {
                        if let (JsValue::Object(dst), JsValue::Object(src)) =
                            (frame.regs[obj_reg as usize].borrow().clone(), acc.clone())
                        {
                            let keys = self.heap.own_keys(src);
                            for k in keys {
                                let v = self.get_property_value(JsValue::Object(src), &k);
                                self.heap.set_property(dst, &k, v);
                            }
                        }
                    }
                    Op::GetNamedProp { obj, name, ic_slot } => {
                        let obj_val = frame.regs[obj as usize].borrow().clone();
                        let prop_name = match &frame.chunk.constants[name as usize] {
                            ConstVal::Str(s) => s.clone(),
                            _ => String::new(),
                        };
                        // V8 Monomorphic Inline Cache fast path!
                        let mut hit = None;
                        if let JsValue::Object(oid) = obj_val {
                            if let Some((cached_map, slot)) =
                                frame.feedback.slots.get(ic_slot as usize).and_then(|s| *s)
                            {
                                if let Some(o) = self.heap.get(oid) {
                                    if o.map_id == cached_map {
                                        hit = o.slots.get(slot).cloned();
                                    }
                                }
                            }
                            if hit.is_none() {
                                if let Some(o) = self.heap.get(oid) {
                                    if let Some(slot) = self.heap.own_slot(o.map_id, &prop_name) {
                                        if let Some(ic_entry) = frame.feedback.slots.get_mut(ic_slot as usize) {
                                            *ic_entry = Some((o.map_id, slot));
                                        }
                                        hit = o.slots.get(slot).cloned();
                                    }
                                }
                            }
                        }
                        acc = match hit {
                            Some(v) => v,
                            None => self.get_property_value(obj_val, &prop_name),
                        };
                    }
                    Op::SetNamedProp { obj, name, ic_slot } => {
                        let obj_val = frame.regs[obj as usize].borrow().clone();
                        let prop_name = match &frame.chunk.constants[name as usize] {
                            ConstVal::Str(s) => s.clone(),
                            _ => String::new(),
                        };
                        if let JsValue::Object(oid) = obj_val {
                            let is_ordinary = matches!(
                                self.heap.get(oid).map(|o| &o.kind),
                                Some(ObjectKind::Ordinary)
                            );
                            if is_ordinary {
                                if let Some((new_map, slot)) =
                                    self.heap.set_property(oid, &prop_name, acc.clone())
                                {
                                    if let Some(ic_entry) = frame.feedback.slots.get_mut(ic_slot as usize) {
                                        *ic_entry = Some((new_map, slot));
                                    }
                                }
                            } else {
                                self.set_property_value(obj_val, &prop_name, acc.clone());
                            }
                        }
                    }
                    Op::GetKeyedProp { obj, key } => {
                        let obj_val = frame.regs[obj as usize].borrow().clone();
                        let key_val = frame.regs[key as usize].borrow().clone();
                        let k = self.to_string(&key_val);
                        acc = self.get_property_value(obj_val, &k);
                    }
                    Op::SetKeyedProp { obj, key } => {
                        let obj_val = frame.regs[obj as usize].borrow().clone();
                        let key_val = frame.regs[key as usize].borrow().clone();
                        let k = self.to_string(&key_val);
                        self.set_property_value(obj_val, &k, acc.clone());
                    }
                    Op::DeleteProp { obj, key } => {
                        let obj_val = frame.regs[obj as usize].borrow().clone();
                        let key_val = frame.regs[key as usize].borrow().clone();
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
                                captured.push(frame.regs[uv.index as usize].clone());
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
                            upvalues: captured,
                            bound_this,
                        };
                        let id = self.heap.alloc(ObjectKind::Function(cl), None)?;
                        acc = JsValue::Object(id);
                    }
                    Op::Call {
                        callee,
                        receiver,
                        first_arg,
                        arg_count,
                        method_name,
                    } => {
                        let callee_val = frame.regs[callee as usize].borrow().clone();
                        let recv_val = frame.regs[receiver as usize].borrow().clone();
                        let mut call_args = Vec::with_capacity(arg_count as usize);
                        for i in 0..arg_count {
                            call_args.push(frame.regs[(first_arg + i) as usize].borrow().clone());
                        }
                        if matches!(callee_val, JsValue::Undefined) && !recv_val.is_nullish() {
                            if let Some(midx) = method_name {
                                if let Some(ConstVal::Str(mname)) = frame.chunk.constants.get(midx as usize) {
                                    let mn = mname.clone();
                                    if let Some(v) = dispatch_builtin_method(self, &recv_val, &mn, &call_args)? {
                                        acc = v;
                                        return Ok(None);
                                    }
                                }
                            }
                        }
                        acc = self.call_value(callee_val, recv_val, &call_args)?;
                    }
                    Op::CallSpread {
                        callee,
                        receiver,
                        args_arr,
                        method_name,
                    } => {
                        let callee_val = frame.regs[callee as usize].borrow().clone();
                        let recv_val = frame.regs[receiver as usize].borrow().clone();
                        let call_args = match *frame.regs[args_arr as usize].borrow() {
                            JsValue::Object(aid) => match self.heap.get(aid).map(|o| &o.kind) {
                                Some(ObjectKind::Array(v)) => v.clone(),
                                _ => Vec::new(),
                            },
                            _ => Vec::new(),
                        };
                        if matches!(callee_val, JsValue::Undefined) && !recv_val.is_nullish() {
                            if let Some(midx) = method_name {
                                if let Some(ConstVal::Str(mname)) = frame.chunk.constants.get(midx as usize) {
                                    let mn = mname.clone();
                                    if let Some(v) = dispatch_builtin_method(self, &recv_val, &mn, &call_args)? {
                                        acc = v;
                                        return Ok(None);
                                    }
                                }
                            }
                        }
                        acc = self.call_value(callee_val, recv_val, &call_args)?;
                    }
                    Op::Construct {
                        callee,
                        first_arg,
                        arg_count,
                    } => {
                        let callee_val = frame.regs[callee as usize].borrow().clone();
                        let mut call_args = Vec::with_capacity(arg_count as usize);
                        for i in 0..arg_count {
                            call_args.push(frame.regs[(first_arg + i) as usize].borrow().clone());
                        }
                        let proto = match &callee_val {
                            JsValue::Object(cid) => match self.heap.get_property(*cid, "prototype") {
                                Some(JsValue::Object(pid)) => Some(pid),
                                _ => None,
                            },
                            _ => None,
                        };
                        let instance = self.heap.alloc(ObjectKind::Ordinary, proto)?;
                        let ret = self.call_value(callee_val, JsValue::Object(instance), &call_args)?;
                        acc = match ret {
                            JsValue::Object(_) => ret,
                            _ => JsValue::Object(instance),
                        };
                    }
                    Op::Return => return Ok(Some(acc.clone())),

                    // Exceptions
                    Op::PushTry {
                        catch_pc,
                        catch_reg,
                    } => frame.try_stack.push((catch_pc, catch_reg)),
                    Op::PopTry => {
                        frame.try_stack.pop();
                    }
                    Op::Throw => return Err(V8Error::Thrown(self.to_string(&acc))),
                }
                Ok(None)
            })();

            match step {
                Ok(Some(ret)) => break Ok(ret),
                Ok(None) => {}
                Err(err) => {
                    if let Some((catch_pc, catch_reg)) = frame.try_stack.pop() {
                        *frame.regs[catch_reg as usize].borrow_mut() =
                            JsValue::Str(err.to_string());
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
