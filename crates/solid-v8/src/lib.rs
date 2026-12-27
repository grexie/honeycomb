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
pub mod bigint;
pub mod builtins;
pub mod bytecode;
pub mod heap;
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
pub mod jit_arm64;
pub mod lexer;
pub mod parser;
pub mod regex;
pub mod solid_ir;
pub mod value;
pub mod vm;

pub use builtins::{json_parse, json_stringify};
pub use heap::{Heap, HeapStats, ObjectKind, TypedArrayKind};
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

    #[test]
    fn es2022_classes_regex_typed_arrays_and_try_finally_unwinding() {
        let mut iso = Isolate::new(IsolateConfig::default()).unwrap();
        let res = iso
            .eval(
                r##"
                class Base {
                    static { Base.prototype.isBase = true; }
                    constructor(v = 10, w = 20) { this._v = v + w; }
                    get val() { return this._v; }
                    set val(x) { this._v = x; }
                }
                class Sub extends Base {
                    static { Sub.prototype.isSub = true; }
                    extra = 5;
                }
                const s = new Sub(1, 2);
                const re = /#pragma\s+(\w+)\s+([\s\S]*?)#end/g;
                const replaced = "#pragma foo hello world #end".replace(re, (_, k, body) => k.toUpperCase() + ":" + body.trim());
                const buf = new ArrayBuffer(16);
                const f32 = new Float32Array(buf);
                f32[0] = 3.5;
                const dv = new DataView(buf);
                const decoded = new TextDecoder().decode(new TextEncoder().encode("honeycomb"));
                function sumArgs() { return Array.from(arguments).reduce((a, b) => a + b, 0); }
                const log = [];
                try {
                    outer: {
                        try {
                            log.push("body");
                            break outer;
                        } finally {
                            log.push("inner");
                        }
                    }
                } finally {
                    log.push("outer");
                }
                let threw = false;
                try {
                    try { throw new Error("boom"); } finally { log.push("rethrow_fin"); }
                } catch (e) {
                    threw = String(e.message || e).includes("boom");
                }
                JSON.stringify({
                    inst: (s instanceof Base) && (s instanceof Sub) && s.isBase && s.isSub,
                    val: s.val + s.extra,
                    replaced,
                    f32: dv.getFloat32(0, true),
                    decoded,
                    args: sumArgs(1, 2, 3, 4),
                    log: log.join(","),
                    threw,
                });
                "##,
                "es2022.js",
            )
            .unwrap();
        assert_eq!(
            res.to_string_primitive(),
            r#"{"inst":true,"val":8,"replaced":"FOO:hello world","f32":3.5,"decoded":"honeycomb","args":10,"log":"body,inner,outer,rethrow_fin","threw":true}"#
        );
    }

    #[test]
    fn bigint_256_named_regex_and_jit_differential() {
        let mut iso = Isolate::new(IsolateConfig::default()).unwrap();
        let res = iso
            .eval(
                r##"
                // 256-bit secp256k1 curve equation check + null loose equality
                const p = 0xfffffffffffffffffffffffffffffffffffffffffffffffffffffffefffffc2fn;
                const Gx = 0x79be667ef9dcbbac55a06295ce870b07029bfcdb2dce28d959f2815b16f81798n;
                const Gy = 0x483ada7726a3c4655da4fbfc0e1108a8fd17b448a68554199c47d08ffb10d4b8n;
                const onCurve = ((Gy * Gy) % p) === ((Gx * Gx * Gx + 7n) % p);
                const zeroNotNull = !(0n == null) && !(0n == undefined) && (0n == 0);

                // ES2018 named capture groups
                const m = /^function (?<name>[a-zA-Z_]\w*)\((?<params>.*?)\)$/.exec("function balanceOf(address)");
                const regexOk = m && m.groups.name === "balanceOf" && m.groups.params === "address";

                // Differential test across JIT tier-up (warmup < 16 = interpreter, >= 16 = ARM64 JIT)
                function prng(seed) {
                    let t = seed + 0x6D2B79F5;
                    t = Math.imul(t ^ (t >>> 15), t | 1);
                    t ^= t + Math.imul(t ^ (t >>> 7), t | 61);
                    return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
                }
                let pInterp = 0, pJit = 0;
                for (let i = 0; i < 12; i++) pInterp += prng(i);
                for (let i = 0; i < 20; i++) prng(i); // force JIT tier-up
                for (let i = 0; i < 12; i++) pJit += prng(i);

                class Vec {
                    constructor(x, y) { this.x = x; this.y = y; }
                    get magSq() { return this.x * this.x + this.y * this.y; }
                    dot(o) { return this.x * o.x + this.y * o.y; }
                }
                const v1 = new Vec(3, 4), v2 = new Vec(5, 12);
                let dotSum = 0;
                for (let i = 0; i < 40; i++) dotSum += v1.dot(v2);

                const f32 = new Float32Array([1.5, 2.5, 3.5, 4.5]);
                function sumTA(a) { let s = 0; for (let i = 0; i < a.length; i++) s += a[i]; return s; }
                let taSum = 0;
                for (let i = 0; i < 30; i++) taSum = sumTA(f32);

                JSON.stringify({
                    onCurve,
                    zeroNotNull,
                    regexOk,
                    prngExact: pInterp === pJit,
                    dotSum,
                    taSum,
                    rev: Uint8Array.from([1, 2, 3]).reverse().join(","),
                });
                "##,
                "jit_diff.js",
            )
            .unwrap();
        assert_eq!(
            res.to_string_primitive(),
            r#"{"onCurve":true,"zeroNotNull":true,"regexOk":true,"prngExact":true,"dotSum":2520,"taSum":12,"rev":"3,2,1"}"#
        );
    }
}
