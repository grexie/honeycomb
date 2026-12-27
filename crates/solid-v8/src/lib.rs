//! `solid-v8` — Pure-Rust V8-architecture JavaScript engine ported to Solid.
//!
//! Features:
//! - V8 embedder API (`Isolate`, `IsolateConfig`, `HandleScope`, `Context`, `Script`)
//! - Hidden Classes (Maps) with property transition trees & Monomorphic Inline Caches
//! - Ignition Register + Accumulator Bytecode Compiler & Metered VM
//! - Tracing Mark-and-Sweep Garbage Collector
//! - Standard ECMAScript Builtins (zero external crate dependencies)
//! - Solid-IR Compiler Tier (`SolidIrModule` -> `.solid-ir`, `.wasm`, and `SOLID01\0` `.solid`)

pub mod ast;
pub mod builtins;
pub mod bytecode;
pub mod heap;
pub mod lexer;
pub mod parser;
pub mod solid_ir;
pub mod value;
pub mod vm;

pub use builtins::{json_parse, json_stringify};
pub use heap::{Heap, HeapStats, ObjectKind};
pub use solid_ir::SolidIrModule;
pub use value::{JsValue, MapId, ObjId, V8Error};
pub use vm::{HostPropGetter, HostPropSetter, Isolate, IsolateConfig, NativeFn};

/// Embedded `wit/v8.wit` contract for `solid:v8/isolate@0.1.0`.
pub const V8_WIT_SOURCE: &str = include_str!("../../../wit/v8.wit");

/// Scoped V8 HandleScope convenience wrapper over an [`Isolate`].
pub struct HandleScope<'a> {
    pub isolate: &'a mut Isolate,
}

impl<'a> HandleScope<'a> {
    pub fn new(isolate: &'a mut Isolate) -> Self {
        Self { isolate }
    }

    pub fn eval(&mut self, source: &str) -> Result<JsValue, V8Error> {
        self.isolate.eval(source, "<eval>")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ignition_closures_classes_arrays_json_and_gc() {
        let mut iso = Isolate::new(IsolateConfig::default()).unwrap();
        let val = iso
            .eval(
                r#"
                class Counter {
                    constructor(start) {
                        this.value = start;
                    }
                    inc(by = 1) {
                        this.value += by;
                        return this.value;
                    }
                }
                const c = new Counter(10);
                c.inc(5);
                const nums = [1, 2, 3, 4].map(n => n * 2).filter(n => n > 4);
                const sum = nums.reduce((a, b) => a + b, 0);
                const makeAdder = x => y => x + y;
                const add7 = makeAdder(7);
                const obj = JSON.parse('{"k": 3}');
                console.log("counter", c.value, "sum", sum);
                c.value + sum + add7(obj.k);
                "#,
                "test.js",
            )
            .unwrap();
        assert_eq!(val.to_f64(), 15.0 + 14.0 + 10.0);
        assert_eq!(iso.console_output(), &["counter 15 sum 14"]);

        let stats = iso.collect_garbage();
        assert!(stats.gc_runs >= 1);
        assert!(stats.hidden_classes >= 2);
    }

    #[test]
    fn fuel_metering_interrupts_infinite_loop() {
        let mut iso = Isolate::new(IsolateConfig {
            max_fuel: 500,
            ..Default::default()
        })
        .unwrap();
        let err = iso.eval("while (true) {}", "loop.js").unwrap_err();
        assert!(matches!(err, V8Error::FuelExhausted(500)));
    }

    #[test]
    fn promises_and_microtasks_drain_in_order() {
        let mut iso = Isolate::new(IsolateConfig::default()).unwrap();
        iso.eval(
            r#"
            let out = [];
            Promise.resolve(41).then(v => { out.push(v + 1); });
            out.push("sync");
            "#,
            "promise.js",
        )
        .unwrap();
        let res = iso.eval("out.join(',')", "check.js").unwrap();
        assert_eq!(res.to_string_primitive(), "sync,42");
    }

    #[test]
    fn solid_ir_and_wasm_solid_artifact_emission() {
        let src = r#"
            function fib(n) {
                if (n <= 1) return n;
                return fib(n - 1) + fib(n - 2);
            }
            fib(10);
        "#;
        let ir = SolidIrModule::compile_js(src, "fib_demo").unwrap();
        let text = ir.to_ir_text();
        assert!(text.contains("export fn fib"));
        let wasm = ir.emit_core_wasm();
        assert_eq!(&wasm[0..8], b"\0asm\x01\x00\x00\x00");
        let solid = ir.emit_solid_artifact();
        assert_eq!(&solid[0..8], b"SOLID01\0");
    }

    #[test]
    fn byte_heap_limit_and_solid_ir_dynamic_bailout() {
        let mut iso = Isolate::new(IsolateConfig {
            max_heap_bytes: 256 * 1024,
            max_heap_objects: 100_000,
            ..Default::default()
        })
        .unwrap();
        let err = iso
            .eval(
                "let arr = []; for (let i = 0; i < 10000; i++) { arr.push({ a: 'x'.repeat(200) }); }",
                "oom.js",
            )
            .unwrap_err();
        assert!(matches!(err, V8Error::HeapLimitExceeded(_)));

        // Dynamic JS constructs must explicitly bail out of static Solid-IR tier
        let bail = SolidIrModule::compile_js("const o = { a: 1 }; o;", "dyn").unwrap_err();
        assert!(matches!(bail, V8Error::TypeError(_)));
    }
}
