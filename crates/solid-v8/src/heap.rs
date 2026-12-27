//! V8-style GC Heap with Hidden Classes (Maps / Shapes), property transition trees,
//! and tracing mark-and-sweep garbage collection.

use crate::bytecode::BytecodeChunk;
use crate::value::{JsValue, MapId, ObjId, V8Error};
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

/// V8 Hidden Class (Map / Shape) describing the fixed slot layout of an object.
#[derive(Debug, Clone)]
pub struct HiddenClass {
    pub id: MapId,
    /// Property name -> dense slot index in `JsObject::slots`.
    pub properties: HashMap<String, usize>,
    /// Ordered property keys for `Object.keys` / `for..in`.
    pub property_order: Vec<String>,
    /// Transition tree: adding property `name` moves from this Map to child Map.
    pub transitions: HashMap<String, MapId>,
}

/// Closure captured environment cell (shared mutable upvalue box).
pub type UpvalueCell = Rc<std::cell::RefCell<JsValue>>;

/// Compiled JS function closure stored on the heap.
#[derive(Debug, Clone)]
pub struct JsClosure {
    pub name: String,
    pub chunk: Rc<BytecodeChunk>,
    pub upvalues: Vec<UpvalueCell>,
    pub bound_this: Option<JsValue>,
}

/// Promise resolution state.
#[derive(Debug, Clone)]
pub enum PromiseState {
    Pending {
        on_fulfilled: Vec<ObjId>,
        on_rejected: Vec<ObjId>,
    },
    Fulfilled(JsValue),
    Rejected(JsValue),
}

/// TypedArray element kind (ES2022).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TypedArrayKind {
    Int8,
    Uint8,
    Uint8Clamped,
    Int16,
    Uint16,
    Int32,
    Uint32,
    Float32,
    Float64,
}

impl TypedArrayKind {
    #[inline]
    pub fn bytes_per_element(self) -> usize {
        match self {
            Self::Int8 | Self::Uint8 | Self::Uint8Clamped => 1,
            Self::Int16 | Self::Uint16 => 2,
            Self::Int32 | Self::Uint32 | Self::Float32 => 4,
            Self::Float64 => 8,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Int8 => "Int8Array",
            Self::Uint8 => "Uint8Array",
            Self::Uint8Clamped => "Uint8ClampedArray",
            Self::Int16 => "Int16Array",
            Self::Uint16 => "Uint16Array",
            Self::Int32 => "Int32Array",
            Self::Uint32 => "Uint32Array",
            Self::Float32 => "Float32Array",
            Self::Float64 => "Float64Array",
        }
    }

    pub fn read(self, bytes: &[u8], byte_offset: usize, idx: usize) -> JsValue {
        let bpe = self.bytes_per_element();
        let off = byte_offset + idx * bpe;
        if off + bpe > bytes.len() {
            return JsValue::Undefined;
        }
        match self {
            Self::Int8 => JsValue::Smi(bytes[off] as i8 as i32),
            Self::Uint8 | Self::Uint8Clamped => JsValue::Smi(bytes[off] as i32),
            Self::Int16 => JsValue::Smi(i16::from_le_bytes([bytes[off], bytes[off + 1]]) as i32),
            Self::Uint16 => JsValue::Smi(u16::from_le_bytes([bytes[off], bytes[off + 1]]) as i32),
            Self::Int32 => JsValue::Smi(i32::from_le_bytes([
                bytes[off],
                bytes[off + 1],
                bytes[off + 2],
                bytes[off + 3],
            ])),
            Self::Uint32 => JsValue::from_f64(u32::from_le_bytes([
                bytes[off],
                bytes[off + 1],
                bytes[off + 2],
                bytes[off + 3],
            ]) as f64),
            Self::Float32 => JsValue::from_f64(f32::from_le_bytes([
                bytes[off],
                bytes[off + 1],
                bytes[off + 2],
                bytes[off + 3],
            ]) as f64),
            Self::Float64 => JsValue::from_f64(f64::from_le_bytes([
                bytes[off],
                bytes[off + 1],
                bytes[off + 2],
                bytes[off + 3],
                bytes[off + 4],
                bytes[off + 5],
                bytes[off + 6],
                bytes[off + 7],
            ])),
        }
    }

    pub fn write(self, bytes: &mut [u8], byte_offset: usize, idx: usize, val: &JsValue) {
        let bpe = self.bytes_per_element();
        let off = byte_offset + idx * bpe;
        if off + bpe > bytes.len() {
            return;
        }
        let n = val.to_f64();
        match self {
            Self::Int8 => bytes[off] = (n as i32 as i8) as u8,
            Self::Uint8 => bytes[off] = n as i32 as u8,
            Self::Uint8Clamped => {
                bytes[off] = if n.is_nan() || n <= 0.0 {
                    0
                } else if n >= 255.0 {
                    255
                } else {
                    n.round() as u8
                };
            }
            Self::Int16 => {
                let b = (n as i32 as i16).to_le_bytes();
                bytes[off..off + 2].copy_from_slice(&b);
            }
            Self::Uint16 => {
                let b = (n as i32 as u16).to_le_bytes();
                bytes[off..off + 2].copy_from_slice(&b);
            }
            Self::Int32 => {
                let b = (n as i64 as i32).to_le_bytes();
                bytes[off..off + 4].copy_from_slice(&b);
            }
            Self::Uint32 => {
                let b = (n as i64 as u32).to_le_bytes();
                bytes[off..off + 4].copy_from_slice(&b);
            }
            Self::Float32 => {
                let b = (n as f32).to_le_bytes();
                bytes[off..off + 4].copy_from_slice(&b);
            }
            Self::Float64 => {
                let b = n.to_le_bytes();
                bytes[off..off + 8].copy_from_slice(&b);
            }
        }
    }
}

/// Specialized object representation on the V8 heap.
#[derive(Debug, Clone)]
pub enum ObjectKind {
    Ordinary,
    Array(Vec<JsValue>),
    ArrayBuffer(Rc<RefCell<Vec<u8>>>),
    TypedArray {
        kind: TypedArrayKind,
        buffer: ObjId,
        byte_offset: usize,
        length: usize,
    },
    DataView {
        buffer: ObjId,
        byte_offset: usize,
        byte_length: usize,
    },
    Function(JsClosure),
    NativeFunction { name: String, id: u32 },
    BoundFunction {
        target: ObjId,
        bound_this: JsValue,
        bound_args: Vec<JsValue>,
    },
    Promise(PromiseState),
    Map(Vec<(String, JsValue)>),
    WeakMap(Vec<(ObjId, JsValue)>),
    Set(Vec<JsValue>),
    Proxy { target: ObjId, handler: ObjId },
    RegExp { pattern: String, flags: String },
    Error { name: String, message: String },
    /// Embedder / Blink DOM host object handle (e.g. Document, Element, Text, Event, Window).
    HostData { tag: u32, handle: u64 },
}

/// Heap-allocated JavaScript object backed by a V8 Hidden Class.
#[derive(Debug, Clone)]
pub struct JsObject {
    pub map_id: MapId,
    pub slots: Vec<JsValue>,
    pub prototype: Option<ObjId>,
    pub accessors: Option<Box<HashMap<String, (Option<ObjId>, Option<ObjId>)>>>,
    pub kind: ObjectKind,
    pub marked: bool,
}

#[derive(Debug, Clone, Default)]
pub struct HeapStats {
    pub live_objects: u32,
    pub live_bytes: usize,
    pub max_bytes: usize,
    pub hidden_classes: u32,
    pub gc_runs: u32,
    pub total_allocations: u64,
}

/// V8-style managed heap with hidden-class transitions, byte+object quotas, and mark-and-sweep GC.
pub struct Heap {
    pub objects: Vec<Option<JsObject>>,
    pub free_list: Vec<u32>,
    pub maps: Vec<HiddenClass>,
    pub root_map: MapId,
    pub max_objects: usize,
    pub max_bytes: usize,
    pub live_count: usize,
    pub live_bytes: usize,
    pub gc_runs: u32,
    pub total_allocations: u64,
}

impl Heap {
    pub fn new(max_objects: usize, max_bytes: usize) -> Self {
        let root_map = MapId(0);
        let root_class = HiddenClass {
            id: root_map,
            properties: HashMap::new(),
            property_order: Vec::new(),
            transitions: HashMap::new(),
        };
        Self {
            objects: Vec::with_capacity(256),
            free_list: Vec::new(),
            maps: vec![root_class],
            root_map,
            max_objects: max_objects.max(1024),
            max_bytes: max_bytes.max(256 * 1024),
            live_count: 0,
            live_bytes: 0,
            gc_runs: 0,
            total_allocations: 0,
        }
    }

    pub fn stats(&self) -> HeapStats {
        HeapStats {
            live_objects: self.live_count as u32,
            live_bytes: self.live_bytes,
            max_bytes: self.max_bytes,
            hidden_classes: self.maps.len() as u32,
            gc_runs: self.gc_runs,
            total_allocations: self.total_allocations,
        }
    }

    fn estimate_value_bytes(val: &JsValue) -> usize {
        match val {
            JsValue::Str(s) => 24 + s.len(),
            _ => 16,
        }
    }

    fn estimate_object_bytes(obj: &JsObject) -> usize {
        let mut bytes = 64 + obj.slots.iter().map(Self::estimate_value_bytes).sum::<usize>();
        bytes += match &obj.kind {
            ObjectKind::Array(v) => 24 + v.iter().map(Self::estimate_value_bytes).sum::<usize>(),
            ObjectKind::ArrayBuffer(buf) => 32 + buf.borrow().len(),
            ObjectKind::TypedArray { .. } | ObjectKind::DataView { .. } => 48,
            ObjectKind::Map(m) => {
                24 + m
                    .iter()
                    .map(|(k, v)| 24 + k.len() + Self::estimate_value_bytes(v))
                    .sum::<usize>()
            }
            ObjectKind::Set(s) => 24 + s.iter().map(Self::estimate_value_bytes).sum::<usize>(),
            ObjectKind::RegExp { pattern, flags } => 48 + pattern.len() + flags.len(),
            ObjectKind::Error { name, message } => 48 + name.len() + message.len(),
            ObjectKind::Function(cl) => 64 + cl.name.len() + cl.upvalues.len() * 24,
            ObjectKind::NativeFunction { name, .. } => 32 + name.len(),
            _ => 0,
        };
        bytes
    }

    pub fn alloc(&mut self, kind: ObjectKind, prototype: Option<ObjId>) -> Result<ObjId, V8Error> {
        if self.live_count >= self.max_objects {
            return Err(V8Error::HeapLimitExceeded(self.max_objects));
        }
        let obj = JsObject {
            map_id: self.root_map,
            slots: Vec::new(),
            prototype,
            accessors: None,
            kind,
            marked: false,
        };
        let obj_bytes = Self::estimate_object_bytes(&obj);
        if self.live_bytes.saturating_add(obj_bytes) > self.max_bytes {
            if std::env::var("HONEYCOMB_DEBUG_JS").is_ok() {
                eprintln!(
                    "[heap bytes exceeded] live_count={} live_bytes={} obj_bytes={} max={}",
                    self.live_count, self.live_bytes, obj_bytes, self.max_bytes
                );
            }
            return Err(V8Error::HeapLimitExceeded(self.max_bytes));
        }
        self.live_count += 1;
        self.live_bytes += obj_bytes;
        self.total_allocations += 1;
        if let Some(idx) = self.free_list.pop() {
            self.objects[idx as usize] = Some(obj);
            Ok(ObjId(idx))
        } else {
            let idx = self.objects.len() as u32;
            self.objects.push(Some(obj));
            Ok(ObjId(idx))
        }
    }

    #[inline]
    pub fn get(&self, id: ObjId) -> Option<&JsObject> {
        self.objects.get(id.0 as usize).and_then(|o| o.as_ref())
    }

    #[inline]
    pub fn get_mut(&mut self, id: ObjId) -> Option<&mut JsObject> {
        self.objects.get_mut(id.0 as usize).and_then(|o| o.as_mut())
    }

    /// Look up own property slot via the object's Hidden Class.
    #[inline]
    pub fn own_slot(&self, map_id: MapId, key: &str) -> Option<usize> {
        self.maps.get(map_id.0 as usize)?.properties.get(key).copied()
    }

    /// Fast monomorphic IC-assisted property read (checks expected `MapId` first).
    #[inline]
    pub fn get_own_property(&self, id: ObjId, key: &str) -> Option<JsValue> {
        let obj = self.get(id)?;
        let slot = self.own_slot(obj.map_id, key)?;
        obj.slots.get(slot).cloned()
    }

    /// Walks the prototype chain to locate a cacheable property slot `(holder_id, holder_map, slot)`
    /// provided no object along the chain has custom accessors or Proxy traps.
    pub fn find_cacheable_slot(&self, id: ObjId, key: &str) -> Option<(ObjId, MapId, usize)> {
        let mut cur = Some(id);
        let mut hops = 0;
        while let Some(oid) = cur {
            if hops > 16 {
                break;
            }
            hops += 1;
            let obj = self.get(oid)?;
            if obj.accessors.is_some() || matches!(obj.kind, ObjectKind::Proxy { .. }) {
                return None;
            }
            if let Some(slot) = self.own_slot(obj.map_id, key) {
                return Some((oid, obj.map_id, slot));
            }
            cur = obj.prototype;
        }
        None
    }

    /// Installs a getter and/or setter accessor on `id` for `key`.
    pub fn define_accessor(
        &mut self,
        id: ObjId,
        key: &str,
        getter: Option<ObjId>,
        setter: Option<ObjId>,
    ) {
        if let Some(obj) = self.get_mut(id) {
            let map = obj.accessors.get_or_insert_with(|| Box::new(HashMap::new()));
            let entry = map.entry(key.to_string()).or_insert((None, None));
            if getter.is_some() {
                entry.0 = getter;
            }
            if setter.is_some() {
                entry.1 = setter;
            }
        }
    }

    /// Walks the prototype chain to find an accessor `(getter, setter)` for `key`.
    pub fn find_accessor(&self, id: ObjId, key: &str) -> Option<(Option<ObjId>, Option<ObjId>)> {
        let mut cur = Some(id);
        let mut hops = 0;
        while let Some(oid) = cur {
            if hops > 32 {
                break;
            }
            hops += 1;
            let obj = self.get(oid)?;
            if let Some(ref accs) = obj.accessors {
                if let Some(&pair) = accs.get(key) {
                    return Some(pair);
                }
            }
            // Own data property shadows any inherited accessor on a parent prototype.
            if self.own_slot(obj.map_id, key).is_some() {
                return None;
            }
            cur = obj.prototype;
        }
        None
    }

    /// Prototype-chain property lookup.
    pub fn get_property(&self, id: ObjId, key: &str) -> Option<JsValue> {
        let mut cur = Some(id);
        let mut hops = 0;
        while let Some(oid) = cur {
            if hops > 32 {
                break;
            }
            hops += 1;
            let obj = self.get(oid)?;
            if let Some(slot) = self.own_slot(obj.map_id, key) {
                if let Some(v) = obj.slots.get(slot) {
                    return Some(v.clone());
                }
            }
            cur = obj.prototype;
        }
        None
    }

    /// Transitions object's Hidden Class when adding a new property and writes the slot.
    pub fn set_property(&mut self, id: ObjId, key: &str, value: JsValue) -> Option<(MapId, usize)> {
        let added_bytes = Self::estimate_value_bytes(&value);
        let map_id = self.get(id)?.map_id;
        if let Some(slot) = self.own_slot(map_id, key) {
            let mut delta_old = 0usize;
            if let Some(obj) = self.get_mut(id) {
                if slot < obj.slots.len() {
                    delta_old = Self::estimate_value_bytes(&obj.slots[slot]);
                    obj.slots[slot] = value;
                }
            }
            self.live_bytes = self
                .live_bytes
                .saturating_sub(delta_old)
                .saturating_add(added_bytes);
            return Some((map_id, slot));
        }

        // Hidden-class transition: reuse existing child Map if another object took this path
        let next_map = if let Some(&child) = self.maps[map_id.0 as usize].transitions.get(key) {
            child
        } else {
            let new_id = MapId(self.maps.len() as u32);
            let mut props = self.maps[map_id.0 as usize].properties.clone();
            let mut order = self.maps[map_id.0 as usize].property_order.clone();
            let slot_idx = order.len();
            props.insert(key.to_string(), slot_idx);
            order.push(key.to_string());
            self.maps.push(HiddenClass {
                id: new_id,
                properties: props,
                property_order: order,
                transitions: HashMap::new(),
            });
            self.maps[map_id.0 as usize]
                .transitions
                .insert(key.to_string(), new_id);
            new_id
        };

        let slot = self.maps[next_map.0 as usize].properties[key];
        if let Some(obj) = self.get_mut(id) {
            obj.map_id = next_map;
            if obj.slots.len() <= slot {
                obj.slots.resize(slot + 1, JsValue::Undefined);
            }
            obj.slots[slot] = value;
            self.live_bytes = self.live_bytes.saturating_add(added_bytes);
        }
        Some((next_map, slot))
    }

    pub fn delete_property(&mut self, id: ObjId, key: &str) -> bool {
        let Some(map_id) = self.get(id).map(|o| o.map_id) else {
            return false;
        };
        let Some(slot) = self.own_slot(map_id, key) else {
            return true;
        };
        // Rebuild a fresh map without the deleted key (dictionary-like transition)
        let mut new_props = HashMap::new();
        let mut new_order = Vec::new();
        let mut new_slots = Vec::new();
        let old_order = self.maps[map_id.0 as usize].property_order.clone();
        let old_slots = self.get(id).unwrap().slots.clone();
        for (i, k) in old_order.into_iter().enumerate() {
            if i == slot {
                continue;
            }
            let new_i = new_order.len();
            new_props.insert(k.clone(), new_i);
            new_order.push(k);
            new_slots.push(old_slots.get(i).cloned().unwrap_or(JsValue::Undefined));
        }
        let new_id = MapId(self.maps.len() as u32);
        self.maps.push(HiddenClass {
            id: new_id,
            properties: new_props,
            property_order: new_order,
            transitions: HashMap::new(),
        });
        if let Some(obj) = self.get_mut(id) {
            obj.map_id = new_id;
            obj.slots = new_slots;
        }
        true
    }

    pub fn own_keys(&self, id: ObjId) -> Vec<String> {
        let Some(obj) = self.get(id) else {
            return Vec::new();
        };
        let mut out = Vec::new();
        if let ObjectKind::Array(elems) = &obj.kind {
            for i in 0..elems.len() {
                out.push(i.to_string());
            }
        }
        if let Some(mc) = self.maps.get(obj.map_id.0 as usize) {
            out.extend(mc.property_order.iter().cloned());
        }
        if let Some(ref accs) = obj.accessors {
            for k in accs.keys() {
                if !out.contains(k) {
                    out.push(k.clone());
                }
            }
        }
        out
    }

    /// Tracing mark-and-sweep garbage collector.
    pub fn collect_garbage(&mut self, roots: &[JsValue]) {
        self.gc_runs += 1;
        let mut worklist: Vec<ObjId> = Vec::with_capacity(roots.len() * 2);
        for v in roots {
            if let JsValue::Object(id) = v {
                worklist.push(*id);
            }
        }
        while let Some(id) = worklist.pop() {
            let Some(obj) = self.objects.get_mut(id.0 as usize).and_then(|o| o.as_mut()) else {
                continue;
            };
            if obj.marked {
                continue;
            }
            obj.marked = true;
            if let Some(p) = obj.prototype {
                worklist.push(p);
            }
            for v in &obj.slots {
                if let JsValue::Object(c) = v {
                    worklist.push(*c);
                }
            }
            match &obj.kind {
                ObjectKind::Array(elems) => {
                    for v in elems {
                        if let JsValue::Object(c) = v {
                            worklist.push(*c);
                        }
                    }
                }
                ObjectKind::TypedArray { buffer, .. } | ObjectKind::DataView { buffer, .. } => {
                    worklist.push(*buffer);
                }
                ObjectKind::Function(cl) => {
                    if let Some(JsValue::Object(c)) = &cl.bound_this {
                        worklist.push(*c);
                    }
                    for uv in &cl.upvalues {
                        if let JsValue::Object(c) = &*uv.borrow() {
                            worklist.push(*c);
                        }
                    }
                }
                ObjectKind::Promise(st) => match st {
                    PromiseState::Pending {
                        on_fulfilled,
                        on_rejected,
                    } => {
                        worklist.extend_from_slice(on_fulfilled);
                        worklist.extend_from_slice(on_rejected);
                    }
                    PromiseState::Fulfilled(v) | PromiseState::Rejected(v) => {
                        if let JsValue::Object(c) = v {
                            worklist.push(*c);
                        }
                    }
                },
                ObjectKind::Map(entries) => {
                    for (_, v) in entries {
                        if let JsValue::Object(c) = v {
                            worklist.push(*c);
                        }
                    }
                }
                ObjectKind::Set(items) => {
                    for v in items {
                        if let JsValue::Object(c) = v {
                            worklist.push(*c);
                        }
                    }
                }
                _ => {}
            }
        }

        // Sweep unmarked objects and recompute live bytes accurately
        let mut recomputed_bytes = 0usize;
        for idx in 0..self.objects.len() {
            let sweep = match &mut self.objects[idx] {
                Some(obj) if obj.marked => {
                    obj.marked = false;
                    recomputed_bytes += Self::estimate_object_bytes(obj);
                    false
                }
                Some(_) => true,
                None => false,
            };
            if sweep {
                self.objects[idx] = None;
                self.free_list.push(idx as u32);
                self.live_count = self.live_count.saturating_sub(1);
            }
        }
        self.live_bytes = recomputed_bytes;
    }
}
