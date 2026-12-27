//! `HTMLCanvasElement` WebGL 1.0 / WebGL 2.0 & 2D Context bindings for `honeycomb-blink`.
//!
//! Connects JavaScript `<canvas>.getContext("webgl" | "webgl2" | "2d")` directly to
//! `honeycomb-skia`'s hardware-accelerated OpenGL 4.1 Core `WebGlContext` and 2D `SkSurface`,
//! compositing rendered framebuffers into Blink's `paint_layout`.

use crate::dom::NodeId;
use honeycomb_skia::{
    webgl::gl_const, SkColor, SkImage, SkPaint, SkRect, SkSurface, WebGlContext,
};
use solid_v8::{Isolate, JsValue, ObjectKind, V8Error};
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

pub enum CanvasBacking {
    WebGl(WebGlContext),
    Canvas2d {
        surface: SkSurface,
        fill_style: SkColor,
        stroke_style: SkColor,
        line_width: f32,
    },
}

#[derive(Default)]
pub struct CanvasRegistry {
    pub canvases: HashMap<NodeId, CanvasBacking>,
    pub shader_is_frag: HashMap<u32, bool>,
}

impl CanvasRegistry {
    pub fn snapshot_images(&mut self) -> HashMap<NodeId, SkImage> {
        let mut out = HashMap::new();
        for (&nid, backing) in &mut self.canvases {
            match backing {
                CanvasBacking::WebGl(gl) => {
                    out.insert(nid, gl.read_image());
                }
                CanvasBacking::Canvas2d { surface, .. } => {
                    out.insert(
                        nid,
                        SkImage {
                            width: surface.width,
                            height: surface.height,
                            rgba: surface.pixels.clone(),
                        },
                    );
                }
            }
        }
        out
    }
}

pub fn create_webgl_context_object(
    iso: &mut Isolate,
    nid: NodeId,
    width: u32,
    height: u32,
    is_webgl2: bool,
    registry: Rc<RefCell<CanvasRegistry>>,
) -> Result<JsValue, V8Error> {
    {
        let mut reg = registry.borrow_mut();
        if !reg.canvases.contains_key(&nid) {
            let gl = match WebGlContext::new(width, height, is_webgl2) {
                Ok(c) => c,
                Err(_) => return Ok(JsValue::Null),
            };
            reg.canvases.insert(nid, CanvasBacking::WebGl(gl));
        }
    }

    let obj = iso.alloc_object()?;
    iso.heap.set_property(obj, "drawingBufferWidth", JsValue::Smi(width as i32));
    iso.heap.set_property(obj, "drawingBufferHeight", JsValue::Smi(height as i32));

    // Standard WebGL constants
    let constants: &[(&str, u32)] = &[
        ("DEPTH_BUFFER_BIT", gl_const::DEPTH_BUFFER_BIT),
        ("STENCIL_BUFFER_BIT", gl_const::STENCIL_BUFFER_BIT),
        ("COLOR_BUFFER_BIT", gl_const::COLOR_BUFFER_BIT),
        ("POINTS", gl_const::POINTS),
        ("LINES", gl_const::LINES),
        ("LINE_LOOP", gl_const::LINE_LOOP),
        ("LINE_STRIP", gl_const::LINE_STRIP),
        ("TRIANGLES", gl_const::TRIANGLES),
        ("TRIANGLE_STRIP", gl_const::TRIANGLE_STRIP),
        ("TRIANGLE_FAN", gl_const::TRIANGLE_FAN),
        ("ZERO", gl_const::ZERO),
        ("ONE", gl_const::ONE),
        ("SRC_ALPHA", gl_const::SRC_ALPHA),
        ("ONE_MINUS_SRC_ALPHA", gl_const::ONE_MINUS_SRC_ALPHA),
        ("CULL_FACE", gl_const::CULL_FACE),
        ("DEPTH_TEST", gl_const::DEPTH_TEST),
        ("BLEND", gl_const::BLEND),
        ("SCISSOR_TEST", gl_const::SCISSOR_TEST),
        ("UNSIGNED_BYTE", gl_const::UNSIGNED_BYTE),
        ("UNSIGNED_SHORT", gl_const::UNSIGNED_SHORT),
        ("UNSIGNED_INT", gl_const::UNSIGNED_INT),
        ("FLOAT", gl_const::FLOAT),
        ("RGBA", gl_const::RGBA),
        ("TEXTURE_2D", gl_const::TEXTURE_2D),
        ("TEXTURE_MAG_FILTER", gl_const::TEXTURE_MAG_FILTER),
        ("TEXTURE_MIN_FILTER", gl_const::TEXTURE_MIN_FILTER),
        ("TEXTURE_WRAP_S", gl_const::TEXTURE_WRAP_S),
        ("TEXTURE_WRAP_T", gl_const::TEXTURE_WRAP_T),
        ("NEAREST", gl_const::NEAREST),
        ("LINEAR", gl_const::LINEAR),
        ("CLAMP_TO_EDGE", gl_const::CLAMP_TO_EDGE),
        ("ARRAY_BUFFER", gl_const::ARRAY_BUFFER),
        ("ELEMENT_ARRAY_BUFFER", gl_const::ELEMENT_ARRAY_BUFFER),
        ("STATIC_DRAW", gl_const::STATIC_DRAW),
        ("DYNAMIC_DRAW", gl_const::DYNAMIC_DRAW),
        ("FRAGMENT_SHADER", gl_const::FRAGMENT_SHADER),
        ("VERTEX_SHADER", gl_const::VERTEX_SHADER),
        ("COMPILE_STATUS", gl_const::COMPILE_STATUS),
        ("LINK_STATUS", gl_const::LINK_STATUS),
        ("FRAMEBUFFER", gl_const::FRAMEBUFFER),
        ("RENDERBUFFER", gl_const::RENDERBUFFER),
        ("COLOR_ATTACHMENT0", gl_const::COLOR_ATTACHMENT0),
        ("FRAMEBUFFER_COMPLETE", gl_const::FRAMEBUFFER_COMPLETE),
        ("VENDOR", gl_const::VENDOR),
        ("RENDERER", gl_const::RENDERER),
        ("VERSION", gl_const::VERSION),
        ("SHADING_LANGUAGE_VERSION", gl_const::SHADING_LANGUAGE_VERSION),
        ("MAX_TEXTURE_SIZE", gl_const::MAX_TEXTURE_SIZE),
        ("MAX_VERTEX_ATTRIBS", gl_const::MAX_VERTEX_ATTRIBS),
    ];
    for &(name, val) in constants {
        iso.heap.set_property(obj, name, JsValue::Smi(val as i32));
    }

    macro_rules! with_gl {
        ($reg:expr, $gl:ident => $body:expr) => {{
            let mut r = $reg.borrow_mut();
            if let Some(CanvasBacking::WebGl($gl)) = r.canvases.get_mut(&nid) {
                $body
            } else {
                Ok(JsValue::Undefined)
            }
        }};
    }

    let r = registry.clone();
    iso.define_native_method(obj, "viewport", move |_, _, args| {
        with_gl!(r, gl => {
            gl.viewport(
                args.first().map(|v| v.to_i32()).unwrap_or(0),
                args.get(1).map(|v| v.to_i32()).unwrap_or(0),
                args.get(2).map(|v| v.to_i32()).unwrap_or(gl.width as i32),
                args.get(3).map(|v| v.to_i32()).unwrap_or(gl.height as i32),
            );
            Ok(JsValue::Undefined)
        })
    })?;

    let r = registry.clone();
    iso.define_native_method(obj, "clearColor", move |_, _, args| {
        with_gl!(r, gl => {
            gl.clear_color(
                args.first().map(|v| v.to_f64() as f32).unwrap_or(0.0),
                args.get(1).map(|v| v.to_f64() as f32).unwrap_or(0.0),
                args.get(2).map(|v| v.to_f64() as f32).unwrap_or(0.0),
                args.get(3).map(|v| v.to_f64() as f32).unwrap_or(1.0),
            );
            Ok(JsValue::Undefined)
        })
    })?;

    let r = registry.clone();
    iso.define_native_method(obj, "clear", move |_, _, args| {
        with_gl!(r, gl => {
            gl.clear(args.first().map(|v| v.to_u32()).unwrap_or(gl_const::COLOR_BUFFER_BIT));
            Ok(JsValue::Undefined)
        })
    })?;

    let r = registry.clone();
    iso.define_native_method(obj, "enable", move |_, _, args| {
        with_gl!(r, gl => {
            gl.enable(args.first().map(|v| v.to_u32()).unwrap_or(0));
            Ok(JsValue::Undefined)
        })
    })?;

    let r = registry.clone();
    iso.define_native_method(obj, "disable", move |_, _, args| {
        with_gl!(r, gl => {
            gl.disable(args.first().map(|v| v.to_u32()).unwrap_or(0));
            Ok(JsValue::Undefined)
        })
    })?;

    let r = registry.clone();
    iso.define_native_method(obj, "blendFunc", move |_, _, args| {
        with_gl!(r, gl => {
            gl.blend_func(
                args.first().map(|v| v.to_u32()).unwrap_or(gl_const::ONE),
                args.get(1).map(|v| v.to_u32()).unwrap_or(gl_const::ZERO),
            );
            Ok(JsValue::Undefined)
        })
    })?;

    let r = registry.clone();
    iso.define_native_method(obj, "createShader", move |_, _, args| {
        let kind = args.first().map(|v| v.to_u32()).unwrap_or(gl_const::VERTEX_SHADER);
        let mut reg = r.borrow_mut();
        let id = if let Some(CanvasBacking::WebGl(gl)) = reg.canvases.get_mut(&nid) {
            gl.create_shader(kind)
        } else {
            0
        };
        reg.shader_is_frag.insert(id, kind == gl_const::FRAGMENT_SHADER);
        Ok(JsValue::Smi(id as i32))
    })?;

    let r = registry.clone();
    iso.define_native_method(obj, "shaderSource", move |iso, _, args| {
        let sid = args.first().map(|v| v.to_u32()).unwrap_or(0);
        let src = args.get(1).map(|v| iso.to_string(v)).unwrap_or_default();
        let mut reg = r.borrow_mut();
        let is_frag = reg.shader_is_frag.get(&sid).copied().unwrap_or(false);
        if let Some(CanvasBacking::WebGl(gl)) = reg.canvases.get_mut(&nid) {
            gl.shader_source(sid, &src, is_frag);
        }
        Ok(JsValue::Undefined)
    })?;

    let r = registry.clone();
    iso.define_native_method(obj, "compileShader", move |_, _, args| {
        with_gl!(r, gl => {
            gl.compile_shader(args.first().map(|v| v.to_u32()).unwrap_or(0));
            Ok(JsValue::Undefined)
        })
    })?;

    let r = registry.clone();
    iso.define_native_method(obj, "getShaderParameter", move |_, _, args| {
        with_gl!(r, gl => {
            let sid = args.first().map(|v| v.to_u32()).unwrap_or(0);
            let pname = args.get(1).map(|v| v.to_u32()).unwrap_or(gl_const::COMPILE_STATUS);
            let v = gl.get_shader_parameter(sid, pname);
            Ok(if pname == gl_const::COMPILE_STATUS { JsValue::Bool(v != 0) } else { JsValue::Smi(v) })
        })
    })?;

    let r = registry.clone();
    iso.define_native_method(obj, "getShaderInfoLog", move |_, _, args| {
        with_gl!(r, gl => {
            Ok(JsValue::Str(gl.get_shader_info_log(args.first().map(|v| v.to_u32()).unwrap_or(0))))
        })
    })?;

    let r = registry.clone();
    iso.define_native_method(obj, "createProgram", move |_, _, _| {
        with_gl!(r, gl => Ok(JsValue::Smi(gl.create_program() as i32)))
    })?;

    let r = registry.clone();
    iso.define_native_method(obj, "attachShader", move |_, _, args| {
        with_gl!(r, gl => {
            gl.attach_shader(
                args.first().map(|v| v.to_u32()).unwrap_or(0),
                args.get(1).map(|v| v.to_u32()).unwrap_or(0),
            );
            Ok(JsValue::Undefined)
        })
    })?;

    let r = registry.clone();
    iso.define_native_method(obj, "linkProgram", move |_, _, args| {
        with_gl!(r, gl => {
            gl.link_program(args.first().map(|v| v.to_u32()).unwrap_or(0));
            Ok(JsValue::Undefined)
        })
    })?;

    let r = registry.clone();
    iso.define_native_method(obj, "getProgramParameter", move |_, _, args| {
        with_gl!(r, gl => {
            let pid = args.first().map(|v| v.to_u32()).unwrap_or(0);
            let pname = args.get(1).map(|v| v.to_u32()).unwrap_or(gl_const::LINK_STATUS);
            let v = gl.get_program_parameter(pid, pname);
            Ok(if pname == gl_const::LINK_STATUS { JsValue::Bool(v != 0) } else { JsValue::Smi(v) })
        })
    })?;

    let r = registry.clone();
    iso.define_native_method(obj, "getProgramInfoLog", move |_, _, args| {
        with_gl!(r, gl => {
            Ok(JsValue::Str(gl.get_program_info_log(args.first().map(|v| v.to_u32()).unwrap_or(0))))
        })
    })?;

    let r = registry.clone();
    iso.define_native_method(obj, "useProgram", move |_, _, args| {
        with_gl!(r, gl => {
            gl.use_program(args.first().map(|v| v.to_u32()).unwrap_or(0));
            Ok(JsValue::Undefined)
        })
    })?;

    let r = registry.clone();
    iso.define_native_method(obj, "createBuffer", move |_, _, _| {
        with_gl!(r, gl => Ok(JsValue::Smi(gl.create_buffer() as i32)))
    })?;

    let r = registry.clone();
    iso.define_native_method(obj, "bindBuffer", move |_, _, args| {
        with_gl!(r, gl => {
            gl.bind_buffer(
                args.first().map(|v| v.to_u32()).unwrap_or(gl_const::ARRAY_BUFFER),
                args.get(1).map(|v| v.to_u32()).unwrap_or(0),
            );
            Ok(JsValue::Undefined)
        })
    })?;

    let r = registry.clone();
    iso.define_native_method(obj, "bufferData", move |iso, _, args| {
        let target = args.first().map(|v| v.to_u32()).unwrap_or(gl_const::ARRAY_BUFFER);
        let usage = args.get(2).map(|v| v.to_u32()).unwrap_or(gl_const::STATIC_DRAW);
        let bytes = extract_typed_array_bytes(iso, args.get(1));
        with_gl!(r, gl => {
            gl.buffer_data_bytes(target, &bytes, usage);
            Ok(JsValue::Undefined)
        })
    })?;

    let r = registry.clone();
    iso.define_native_method(obj, "getAttribLocation", move |iso, _, args| {
        let pid = args.first().map(|v| v.to_u32()).unwrap_or(0);
        let name = args.get(1).map(|v| iso.to_string(v)).unwrap_or_default();
        with_gl!(r, gl => Ok(JsValue::Smi(gl.get_attrib_location(pid, &name))))
    })?;

    let r = registry.clone();
    iso.define_native_method(obj, "getUniformLocation", move |iso, _, args| {
        let pid = args.first().map(|v| v.to_u32()).unwrap_or(0);
        let name = args.get(1).map(|v| iso.to_string(v)).unwrap_or_default();
        with_gl!(r, gl => Ok(JsValue::Smi(gl.get_uniform_location(pid, &name))))
    })?;

    let r = registry.clone();
    iso.define_native_method(obj, "enableVertexAttribArray", move |_, _, args| {
        with_gl!(r, gl => {
            gl.enable_vertex_attrib_array(args.first().map(|v| v.to_u32()).unwrap_or(0));
            Ok(JsValue::Undefined)
        })
    })?;

    let r = registry.clone();
    iso.define_native_method(obj, "vertexAttribPointer", move |_, _, args| {
        with_gl!(r, gl => {
            gl.vertex_attrib_pointer(
                args.first().map(|v| v.to_u32()).unwrap_or(0),
                args.get(1).map(|v| v.to_i32()).unwrap_or(2),
                args.get(2).map(|v| v.to_u32()).unwrap_or(gl_const::FLOAT),
                args.get(3).map(|v| v.to_bool()).unwrap_or(false),
                args.get(4).map(|v| v.to_i32()).unwrap_or(0),
                args.get(5).map(|v| v.to_u32() as usize).unwrap_or(0),
            );
            Ok(JsValue::Undefined)
        })
    })?;

    let r = registry.clone();
    iso.define_native_method(obj, "uniform1f", move |_, _, args| {
        with_gl!(r, gl => {
            gl.uniform1f(
                args.first().map(|v| v.to_i32()).unwrap_or(-1),
                args.get(1).map(|v| v.to_f64() as f32).unwrap_or(0.0),
            );
            Ok(JsValue::Undefined)
        })
    })?;

    let r = registry.clone();
    iso.define_native_method(obj, "uniform2f", move |_, _, args| {
        with_gl!(r, gl => {
            gl.uniform2f(
                args.first().map(|v| v.to_i32()).unwrap_or(-1),
                args.get(1).map(|v| v.to_f64() as f32).unwrap_or(0.0),
                args.get(2).map(|v| v.to_f64() as f32).unwrap_or(0.0),
            );
            Ok(JsValue::Undefined)
        })
    })?;

    let r = registry.clone();
    iso.define_native_method(obj, "uniform3f", move |_, _, args| {
        with_gl!(r, gl => {
            gl.uniform3f(
                args.first().map(|v| v.to_i32()).unwrap_or(-1),
                args.get(1).map(|v| v.to_f64() as f32).unwrap_or(0.0),
                args.get(2).map(|v| v.to_f64() as f32).unwrap_or(0.0),
                args.get(3).map(|v| v.to_f64() as f32).unwrap_or(0.0),
            );
            Ok(JsValue::Undefined)
        })
    })?;

    let r = registry.clone();
    iso.define_native_method(obj, "uniform4f", move |_, _, args| {
        with_gl!(r, gl => {
            gl.uniform4f(
                args.first().map(|v| v.to_i32()).unwrap_or(-1),
                args.get(1).map(|v| v.to_f64() as f32).unwrap_or(0.0),
                args.get(2).map(|v| v.to_f64() as f32).unwrap_or(0.0),
                args.get(3).map(|v| v.to_f64() as f32).unwrap_or(0.0),
                args.get(4).map(|v| v.to_f64() as f32).unwrap_or(1.0),
            );
            Ok(JsValue::Undefined)
        })
    })?;

    let r = registry.clone();
    iso.define_native_method(obj, "uniformMatrix4fv", move |iso, _, args| {
        let loc = args.first().map(|v| v.to_i32()).unwrap_or(-1);
        let transpose = args.get(1).map(|v| v.to_bool()).unwrap_or(false);
        let vals = extract_f32_slice(iso, args.get(2));
        with_gl!(r, gl => {
            gl.uniform_matrix4fv(loc, transpose, &vals);
            Ok(JsValue::Undefined)
        })
    })?;

    let r = registry.clone();
    iso.define_native_method(obj, "drawArrays", move |_, _, args| {
        with_gl!(r, gl => {
            gl.draw_arrays(
                args.first().map(|v| v.to_u32()).unwrap_or(gl_const::TRIANGLES),
                args.get(1).map(|v| v.to_i32()).unwrap_or(0),
                args.get(2).map(|v| v.to_i32()).unwrap_or(0),
            );
            Ok(JsValue::Undefined)
        })
    })?;

    let r = registry.clone();
    iso.define_native_method(obj, "drawElements", move |_, _, args| {
        with_gl!(r, gl => {
            gl.draw_elements(
                args.first().map(|v| v.to_u32()).unwrap_or(gl_const::TRIANGLES),
                args.get(1).map(|v| v.to_i32()).unwrap_or(0),
                args.get(2).map(|v| v.to_u32()).unwrap_or(gl_const::UNSIGNED_SHORT),
                args.get(3).map(|v| v.to_u32() as usize).unwrap_or(0),
            );
            Ok(JsValue::Undefined)
        })
    })?;

    let r = registry.clone();
    iso.define_native_method(obj, "getError", move |_, _, _| {
        with_gl!(r, gl => Ok(JsValue::Smi(gl.get_error() as i32)))
    })?;

    let r = registry.clone();
    iso.define_native_method(obj, "getParameter", move |_, _, args| {
        let p = args.first().map(|v| v.to_u32()).unwrap_or(0);
        match p {
            gl_const::VENDOR => Ok(JsValue::Str("Honeycomb / Solid".into())),
            gl_const::RENDERER => Ok(JsValue::Str("Honeycomb OpenGL 4.1 Core".into())),
            gl_const::VERSION => Ok(JsValue::Str(if is_webgl2 {
                "WebGL 2.0 (Honeycomb)".into()
            } else {
                "WebGL 1.0 (Honeycomb)".into()
            })),
            gl_const::SHADING_LANGUAGE_VERSION => Ok(JsValue::Str(if is_webgl2 {
                "WebGL GLSL ES 3.00".into()
            } else {
                "WebGL GLSL ES 1.00".into()
            })),
            _ => with_gl!(r, gl => Ok(JsValue::Smi(gl.get_parameter_int(p)))),
        }
    })?;

    iso.define_native_method(obj, "getExtension", |_, _, _| Ok(JsValue::Null))?;
    iso.define_native_method(obj, "getSupportedExtensions", |iso, _, _| {
        let oid = iso.heap.alloc(ObjectKind::Array(Vec::new()), None)?;
        Ok(JsValue::Object(oid))
    })?;

    Ok(JsValue::Object(obj))
}

pub fn create_2d_context_object(
    iso: &mut Isolate,
    nid: NodeId,
    width: u32,
    height: u32,
    registry: Rc<RefCell<CanvasRegistry>>,
) -> Result<JsValue, V8Error> {
    {
        let mut reg = registry.borrow_mut();
        if !reg.canvases.contains_key(&nid) {
            let mut surface = SkSurface::new(width.max(1), height.max(1));
            surface.pixels.fill(0);
            reg.canvases.insert(
                nid,
                CanvasBacking::Canvas2d {
                    surface,
                    fill_style: SkColor::BLACK,
                    stroke_style: SkColor::BLACK,
                    line_width: 1.0,
                },
            );
        }
    }
    let obj = iso.alloc_object()?;
    iso.heap.set_property(obj, "fillStyle", JsValue::Str("#000000".into()));
    iso.heap.set_property(obj, "strokeStyle", JsValue::Str("#000000".into()));
    iso.heap.set_property(obj, "lineWidth", JsValue::Smi(1));

    let r = registry.clone();
    iso.define_native_method(obj, "clearRect", move |_, _, args| {
        let x = args.first().map(|v| v.to_f64() as f32).unwrap_or(0.0);
        let y = args.get(1).map(|v| v.to_f64() as f32).unwrap_or(0.0);
        let w = args.get(2).map(|v| v.to_f64() as f32).unwrap_or(0.0);
        let h = args.get(3).map(|v| v.to_f64() as f32).unwrap_or(0.0);
        if let Some(CanvasBacking::Canvas2d { surface, .. }) = r.borrow_mut().canvases.get_mut(&nid) {
            let mut c = surface.canvas();
            c.draw_rect(SkRect::from_xywh(x, y, w, h), &SkPaint::fill(SkColor::TRANSPARENT));
        }
        Ok(JsValue::Undefined)
    })?;

    let r = registry.clone();
    iso.define_native_method(obj, "fillRect", move |iso, this, args| {
        let color_str = if let JsValue::Object(oid) = this {
            iso.heap
                .get_property(oid, "fillStyle")
                .map(|v| iso.to_string(&v))
                .unwrap_or_else(|| "#000000".into())
        } else {
            "#000000".into()
        };
        let col = crate::css::parse_color(&color_str, SkColor::BLACK).unwrap_or(SkColor::BLACK);
        let x = args.first().map(|v| v.to_f64() as f32).unwrap_or(0.0);
        let y = args.get(1).map(|v| v.to_f64() as f32).unwrap_or(0.0);
        let w = args.get(2).map(|v| v.to_f64() as f32).unwrap_or(0.0);
        let h = args.get(3).map(|v| v.to_f64() as f32).unwrap_or(0.0);
        if let Some(CanvasBacking::Canvas2d { surface, .. }) = r.borrow_mut().canvases.get_mut(&nid) {
            let mut c = surface.canvas();
            c.draw_rect(SkRect::from_xywh(x, y, w, h), &SkPaint::fill(col));
        }
        Ok(JsValue::Undefined)
    })?;

    Ok(JsValue::Object(obj))
}

fn extract_f32_slice(iso: &Isolate, val: Option<&JsValue>) -> Vec<f32> {
    let Some(JsValue::Object(oid)) = val else {
        return Vec::new();
    };
    match iso.heap.get(*oid).map(|o| &o.kind) {
        Some(ObjectKind::Array(elems)) => elems.iter().map(|v| v.to_f64() as f32).collect(),
        _ => Vec::new(),
    }
}

fn extract_typed_array_bytes(iso: &Isolate, val: Option<&JsValue>) -> Vec<u8> {
    let Some(JsValue::Object(oid)) = val else {
        return Vec::new();
    };
    let kind_name = iso
        .heap
        .get_property(*oid, "__typedArray")
        .map(|v| iso.to_string(&v))
        .unwrap_or_else(|| "Float32Array".into());
    let Some(ObjectKind::Array(elems)) = iso.heap.get(*oid).map(|o| &o.kind) else {
        return Vec::new();
    };
    match kind_name.as_str() {
        "Uint8Array" | "Uint8ClampedArray" => elems.iter().map(|v| v.to_u32() as u8).collect(),
        "Uint16Array" => elems
            .iter()
            .flat_map(|v| (v.to_u32() as u16).to_ne_bytes())
            .collect(),
        "Uint32Array" => elems.iter().flat_map(|v| v.to_u32().to_ne_bytes()).collect(),
        "Int32Array" => elems.iter().flat_map(|v| v.to_i32().to_ne_bytes()).collect(),
        _ => elems
            .iter()
            .flat_map(|v| (v.to_f64() as f32).to_ne_bytes())
            .collect(),
    }
}
