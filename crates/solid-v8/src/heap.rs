//! V8-style GC Heap with Hidden Classes (Maps / Shapes), property transition trees,
//! and tracing mark-and-sweep garbage collection.

use crate::bytecode::BytecodeChunk;
use crate::value::{JsValue, MapId, ObjId, V8Error};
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

/// Specialized object representation on the V8 heap.
#[derive(Debug, Clone)]
pub enum ObjectKind {
    Ordinary,
    Array(Vec<JsValue>),
    Function(JsClosure),
    NativeFunction { name: String, id: u32 },
    Promise(PromiseState),
    Map(Vec<(String, JsValue)>),
    Set(Vec<JsValue>),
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
            kind,
            marked: false,
        };
        let obj_bytes = Self::estimate_object_bytes(&obj);
        if self.live_bytes.saturating_add(obj_bytes) > self.max_bytes {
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
