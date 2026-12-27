//! `HTMLCanvasElement` WebGL 1.0 / WebGL 2.0 & 2D Context bindings for `honeycomb-blink`.
//!
//! Connects JavaScript `<canvas>.getContext("webgl" | "webgl2" | "2d")` directly to
//! `honeycomb-skia`'s hardware-accelerated OpenGL 4.1 Core `WebGlContext` and 2D `SkSurface`,
//! compositing rendered framebuffers into Blink's `paint_layout`.

use crate::bindings::EventRegistry;
use crate::dom::NodeId;
use honeycomb_skia::{
    webgl::gl_const, SkColor, SkImage, SkPaint, SkRect, SkSurface, WebGlContext,
};
use solid_v8::{Isolate, JsValue, ObjId, ObjectKind, V8Error};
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
    pub gl_objs: HashMap<NodeId, ObjId>,
    pub shader_is_frag: HashMap<u32, bool>,
    /// Cached WebGL readback `(width, height, draws, clears, image)` to skip redundant `glReadPixels` during scroll/hover repaints.
    cached_webgl: HashMap<NodeId, (u32, u32, u32, u32, SkImage)>,
}

impl CanvasRegistry {
    pub fn snapshot_images(&mut self) -> HashMap<NodeId, SkImage> {
        let mut out = HashMap::new();
        for (&nid, backing) in &mut self.canvases {
            match backing {
                CanvasBacking::WebGl(gl) => {
                    let sig = (gl.width, gl.height, gl.dbg_draws, gl.dbg_clears);
                    if let Some((cw, ch, cd, cc, ref cached)) = self.cached_webgl.get(&nid) {
                        if (*cw, *ch, *cd, *cc) == sig {
                            out.insert(nid, cached.clone());
                            continue;
                        }
                    }
                    let img = gl.read_image();
                    if std::env::var("HONEYCOMB_DEBUG_JS").is_ok() {
                        let non_zero = img
                            .rgba
                            .chunks_exact(4)
                            .filter(|p| p[0] != 0 || p[1] != 0 || p[2] != 0)
                            .count();
                        let mid = ((img.height as usize / 2) * img.width as usize + img.width as usize / 2) * 4;
                        let center = if mid + 4 <= img.rgba.len() {
                            [img.rgba[mid], img.rgba[mid + 1], img.rgba[mid + 2], img.rgba[mid + 3]]
                        } else {
                            [0, 0, 0, 0]
                        };
                        let err = gl.get_error();
                        eprintln!(
                            "[webgl readback] nid={nid} {}x{} non_zero_px={non_zero} center_rgba={center:?} draws={} clears={} progs={} texs={} vp={:?} gl_err=0x{err:x}",
                            img.width, img.height, gl.dbg_draws, gl.dbg_clears, gl.dbg_programs, gl.dbg_textures, gl.dbg_last_vp
                        );
                        if let Ok(path) = std::env::var("HONEYCOMB_DUMP_WEBGL") {
                            let mut s = SkSurface::new(img.width, img.height);
                            s.pixels.copy_from_slice(&img.rgba);
                            if let Ok(png) = s.encode_png() {
                                let _ = std::fs::write(&path, png);
                            }
                        }
                    }
                    self.cached_webgl.insert(nid, (sig.0, sig.1, sig.2, sig.3, img.clone()));
                    out.insert(nid, img);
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
    canvas_obj: ObjId,
    width: u32,
    height: u32,
    is_webgl2: bool,
    registry: Rc<RefCell<CanvasRegistry>>,
    events: Rc<RefCell<EventRegistry>>,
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

    // Attach WebGL2RenderingContext.prototype / WebGLRenderingContext.prototype so `instanceof` works!
    let ctor_name = if is_webgl2 {
        "WebGL2RenderingContext"
    } else {
        "WebGLRenderingContext"
    };
    let proto = match iso.get_global(ctor_name) {
        JsValue::Object(cid) => match iso.get_property_value(JsValue::Object(cid), "prototype") {
            JsValue::Object(pid) => Some(pid),
            _ => None,
        },
        _ => None,
    };

    let obj = iso.heap.alloc(ObjectKind::Ordinary, proto)?;
    registry.borrow_mut().gl_objs.insert(nid, obj);
    iso.heap.set_property(obj, "canvas", JsValue::Object(canvas_obj));
    iso.heap.set_property(obj, "drawingBufferWidth", JsValue::Smi(width as i32));
    iso.heap.set_property(obj, "drawingBufferHeight", JsValue::Smi(height as i32));

    // Full WebGL 1.0 + WebGL 2.0 constant table
    let constants: &[(&str, u32)] = &[
        ("DEPTH_BUFFER_BIT", 0x0000_0100),
        ("STENCIL_BUFFER_BIT", 0x0000_0400),
        ("COLOR_BUFFER_BIT", 0x0000_4000),
        ("POINTS", 0x0000),
        ("LINES", 0x0001),
        ("LINE_LOOP", 0x0002),
        ("LINE_STRIP", 0x0003),
        ("TRIANGLES", 0x0004),
        ("TRIANGLE_STRIP", 0x0005),
        ("TRIANGLE_FAN", 0x0006),
        ("ZERO", 0),
        ("ONE", 1),
        ("SRC_COLOR", 0x0300),
        ("ONE_MINUS_SRC_COLOR", 0x0301),
        ("SRC_ALPHA", 0x0302),
        ("ONE_MINUS_SRC_ALPHA", 0x0303),
        ("DST_ALPHA", 0x0304),
        ("ONE_MINUS_DST_ALPHA", 0x0305),
        ("DST_COLOR", 0x0306),
        ("ONE_MINUS_DST_COLOR", 0x0307),
        ("SRC_ALPHA_SATURATE", 0x0308),
        ("CONSTANT_COLOR", 0x8001),
        ("ONE_MINUS_CONSTANT_COLOR", 0x8002),
        ("CONSTANT_ALPHA", 0x8003),
        ("ONE_MINUS_CONSTANT_ALPHA", 0x8004),
        ("FUNC_ADD", 0x8006),
        ("MIN", 0x8007),
        ("MAX", 0x8008),
        ("FUNC_SUBTRACT", 0x800A),
        ("FUNC_REVERSE_SUBTRACT", 0x800B),
        ("NEVER", 0x0200),
        ("LESS", 0x0201),
        ("EQUAL", 0x0202),
        ("LEQUAL", 0x0203),
        ("GREATER", 0x0204),
        ("NOTEQUAL", 0x0205),
        ("GEQUAL", 0x0206),
        ("ALWAYS", 0x0207),
        ("KEEP", 0x1E00),
        ("REPLACE", 0x1E01),
        ("INCR", 0x1E02),
        ("DECR", 0x1E03),
        ("INVERT", 0x150A),
        ("INCR_WRAP", 0x8507),
        ("DECR_WRAP", 0x8508),
        ("FRONT", 0x0404),
        ("BACK", 0x0405),
        ("FRONT_AND_BACK", 0x0408),
        ("NONE", 0),
        ("CW", 0x0900),
        ("CCW", 0x0901),
        ("CULL_FACE", 0x0B44),
        ("DEPTH_TEST", 0x0B71),
        ("STENCIL_TEST", 0x0B90),
        ("DITHER", 0x0BD0),
        ("BLEND", 0x0BE2),
        ("SCISSOR_TEST", 0x0C11),
        ("POLYGON_OFFSET_FILL", 0x8037),
        ("SAMPLE_ALPHA_TO_COVERAGE", 0x809E),
        ("SAMPLE_COVERAGE", 0x80A0),
        ("RASTERIZER_DISCARD", 0x8C89),
        ("BYTE", 0x1400),
        ("UNSIGNED_BYTE", 0x1401),
        ("SHORT", 0x1402),
        ("UNSIGNED_SHORT", 0x1403),
        ("INT", 0x1404),
        ("UNSIGNED_INT", 0x1405),
        ("FLOAT", 0x1406),
        ("HALF_FLOAT", 0x140B),
        ("UNSIGNED_SHORT_4_4_4_4", 0x8033),
        ("UNSIGNED_SHORT_5_5_5_1", 0x8034),
        ("UNSIGNED_SHORT_5_6_5", 0x8363),
        ("UNSIGNED_INT_2_10_10_10_REV", 0x8368),
        ("UNSIGNED_INT_24_8", 0x84FA),
        ("UNSIGNED_INT_10F_11F_11F_REV", 0x8C3B),
        ("UNSIGNED_INT_5_9_9_9_REV", 0x8C3E),
        ("FLOAT_32_UNSIGNED_INT_24_8_REV", 0x8DAD),
        ("DEPTH_COMPONENT", 0x1902),
        ("RED", 0x1903),
        ("ALPHA", 0x1906),
        ("RGB", 0x1907),
        ("RGBA", 0x1908),
        ("LUMINANCE", 0x1909),
        ("LUMINANCE_ALPHA", 0x190A),
        ("RG", 0x8227),
        ("RG_INTEGER", 0x8228),
        ("R8", 0x8229),
        ("RG8", 0x822B),
        ("R16F", 0x822D),
        ("R32F", 0x822E),
        ("RG16F", 0x822F),
        ("RG32F", 0x8230),
        ("R8I", 0x8231),
        ("R8UI", 0x8232),
        ("R16I", 0x8233),
        ("R16UI", 0x8234),
        ("R32I", 0x8235),
        ("R32UI", 0x8236),
        ("RG8I", 0x8237),
        ("RG8UI", 0x8238),
        ("RG16I", 0x8239),
        ("RG16UI", 0x823A),
        ("RG32I", 0x823B),
        ("RG32UI", 0x823C),
        ("RGB8", 0x8051),
        ("RGBA4", 0x8056),
        ("RGB5_A1", 0x8057),
        ("RGBA8", 0x8058),
        ("RGB10_A2", 0x8059),
        ("RGBA32F", 0x8814),
        ("RGB32F", 0x8815),
        ("RGBA16F", 0x881A),
        ("RGB16F", 0x881B),
        ("R11F_G11F_B10F", 0x8C3A),
        ("RGB9_E5", 0x8C3D),
        ("SRGB", 0x8C40),
        ("SRGB8", 0x8C41),
        ("SRGB8_ALPHA8", 0x8C43),
        ("RGBA32UI", 0x8D70),
        ("RGBA16UI", 0x8D76),
        ("RGBA8UI", 0x8D7C),
        ("RGBA32I", 0x8D82),
        ("RGBA16I", 0x8D88),
        ("RGBA8I", 0x8D8E),
        ("RED_INTEGER", 0x8D94),
        ("RGB_INTEGER", 0x8D98),
        ("RGBA_INTEGER", 0x8D99),
        ("DEPTH_COMPONENT16", 0x81A5),
        ("DEPTH_COMPONENT24", 0x81A6),
        ("DEPTH_COMPONENT32F", 0x8CAC),
        ("DEPTH_STENCIL", 0x84F9),
        ("DEPTH24_STENCIL8", 0x88F0),
        ("DEPTH32F_STENCIL8", 0x8CAD),
        ("STENCIL_INDEX8", 0x8D48),
        ("TEXTURE_2D", 0x0DE1),
        ("TEXTURE_3D", 0x806F),
        ("TEXTURE_2D_ARRAY", 0x8C1A),
        ("TEXTURE_CUBE_MAP", 0x8513),
        ("TEXTURE_CUBE_MAP_POSITIVE_X", 0x8515),
        ("TEXTURE_CUBE_MAP_NEGATIVE_X", 0x8516),
        ("TEXTURE_CUBE_MAP_POSITIVE_Y", 0x8517),
        ("TEXTURE_CUBE_MAP_NEGATIVE_Y", 0x8518),
        ("TEXTURE_CUBE_MAP_POSITIVE_Z", 0x8519),
        ("TEXTURE_CUBE_MAP_NEGATIVE_Z", 0x851A),
        ("TEXTURE_MAG_FILTER", 0x2800),
        ("TEXTURE_MIN_FILTER", 0x2801),
        ("TEXTURE_WRAP_S", 0x2802),
        ("TEXTURE_WRAP_T", 0x2803),
        ("TEXTURE_WRAP_R", 0x8072),
        ("TEXTURE_BASE_LEVEL", 0x813C),
        ("TEXTURE_MAX_LEVEL", 0x813D),
        ("TEXTURE_MIN_LOD", 0x813A),
        ("TEXTURE_MAX_LOD", 0x813B),
        ("TEXTURE_COMPARE_MODE", 0x884C),
        ("TEXTURE_COMPARE_FUNC", 0x884D),
        ("COMPARE_REF_TO_TEXTURE", 0x884E),
        ("NEAREST", 0x2600),
        ("LINEAR", 0x2601),
        ("NEAREST_MIPMAP_NEAREST", 0x2700),
        ("LINEAR_MIPMAP_NEAREST", 0x2701),
        ("NEAREST_MIPMAP_LINEAR", 0x2702),
        ("LINEAR_MIPMAP_LINEAR", 0x2703),
        ("REPEAT", 0x2901),
        ("CLAMP_TO_EDGE", 0x812F),
        ("MIRRORED_REPEAT", 0x8370),
        ("TEXTURE0", 0x84C0),
        ("TEXTURE1", 0x84C1),
        ("TEXTURE2", 0x84C2),
        ("TEXTURE3", 0x84C3),
        ("TEXTURE4", 0x84C4),
        ("TEXTURE5", 0x84C5),
        ("TEXTURE6", 0x84C6),
        ("TEXTURE7", 0x84C7),
        ("TEXTURE8", 0x84C8),
        ("TEXTURE9", 0x84C9),
        ("TEXTURE10", 0x84CA),
        ("TEXTURE11", 0x84CB),
        ("TEXTURE12", 0x84CC),
        ("TEXTURE13", 0x84CD),
        ("TEXTURE14", 0x84CE),
        ("TEXTURE15", 0x84CF),
        ("UNPACK_ALIGNMENT", 0x0CF5),
        ("PACK_ALIGNMENT", 0x0D05),
        ("UNPACK_ROW_LENGTH", 0x0CF2),
        ("UNPACK_SKIP_ROWS", 0x0CF3),
        ("UNPACK_SKIP_PIXELS", 0x0CF4),
        ("UNPACK_SKIP_IMAGES", 0x806D),
        ("UNPACK_IMAGE_HEIGHT", 0x806E),
        ("UNPACK_FLIP_Y_WEBGL", 0x9240),
        ("UNPACK_PREMULTIPLY_ALPHA_WEBGL", 0x9241),
        ("UNPACK_COLORSPACE_CONVERSION_WEBGL", 0x9243),
        ("BROWSER_DEFAULT_WEBGL", 0x9244),
        ("ARRAY_BUFFER", 0x8892),
        ("ELEMENT_ARRAY_BUFFER", 0x8893),
        ("UNIFORM_BUFFER", 0x8A11),
        ("COPY_READ_BUFFER", 0x8F36),
        ("COPY_WRITE_BUFFER", 0x8F37),
        ("PIXEL_PACK_BUFFER", 0x88EB),
        ("PIXEL_UNPACK_BUFFER", 0x88EC),
        ("TRANSFORM_FEEDBACK_BUFFER", 0x8C8E),
        ("STREAM_DRAW", 0x88E0),
        ("STATIC_DRAW", 0x88E4),
        ("DYNAMIC_DRAW", 0x88E8),
        ("FRAGMENT_SHADER", 0x8B30),
        ("VERTEX_SHADER", 0x8B31),
        ("DELETE_STATUS", 0x8B80),
        ("COMPILE_STATUS", 0x8B81),
        ("LINK_STATUS", 0x8B82),
        ("VALIDATE_STATUS", 0x8B83),
        ("ATTACHED_SHADERS", 0x8B85),
        ("ACTIVE_UNIFORMS", 0x8B86),
        ("ACTIVE_ATTRIBUTES", 0x8B89),
        ("FLOAT_VEC2", 0x8B50),
        ("FLOAT_VEC3", 0x8B51),
        ("FLOAT_VEC4", 0x8B52),
        ("INT_VEC2", 0x8B53),
        ("INT_VEC3", 0x8B54),
        ("INT_VEC4", 0x8B55),
        ("BOOL", 0x8B56),
        ("BOOL_VEC2", 0x8B57),
        ("BOOL_VEC3", 0x8B58),
        ("BOOL_VEC4", 0x8B59),
        ("FLOAT_MAT2", 0x8B5A),
        ("FLOAT_MAT3", 0x8B5B),
        ("FLOAT_MAT4", 0x8B5C),
        ("SAMPLER_2D", 0x8B5E),
        ("SAMPLER_3D", 0x8B5F),
        ("SAMPLER_CUBE", 0x8B60),
        ("SAMPLER_2D_SHADOW", 0x8B62),
        ("SAMPLER_2D_ARRAY", 0x8DC1),
        ("SAMPLER_2D_ARRAY_SHADOW", 0x8DC4),
        ("SAMPLER_CUBE_SHADOW", 0x8DC5),
        ("INT_SAMPLER_2D", 0x8DCA),
        ("UNSIGNED_INT_SAMPLER_2D", 0x8DD2),
        ("FRAMEBUFFER", 0x8D40),
        ("READ_FRAMEBUFFER", 0x8CA8),
        ("DRAW_FRAMEBUFFER", 0x8CA9),
        ("RENDERBUFFER", 0x8D41),
        ("COLOR_ATTACHMENT0", 0x8CE0),
        ("COLOR_ATTACHMENT1", 0x8CE1),
        ("COLOR_ATTACHMENT2", 0x8CE2),
        ("COLOR_ATTACHMENT3", 0x8CE3),
        ("DEPTH_ATTACHMENT", 0x8D00),
        ("STENCIL_ATTACHMENT", 0x8D20),
        ("DEPTH_STENCIL_ATTACHMENT", 0x821A),
        ("FRAMEBUFFER_COMPLETE", 0x8CD5),
        ("VENDOR", 0x1F00),
        ("RENDERER", 0x1F01),
        ("VERSION", 0x1F02),
        ("SHADING_LANGUAGE_VERSION", 0x8B8C),
        ("MAX_TEXTURE_SIZE", 0x0D33),
        ("MAX_VIEWPORT_DIMS", 0x0D3A),
        ("MAX_RENDERBUFFER_SIZE", 0x84E8),
        ("MAX_CUBE_MAP_TEXTURE_SIZE", 0x851C),
        ("MAX_3D_TEXTURE_SIZE", 0x8073),
        ("MAX_ARRAY_TEXTURE_LAYERS", 0x88FF),
        ("MAX_VERTEX_ATTRIBS", 0x8869),
        ("MAX_VERTEX_UNIFORM_VECTORS", 0x8DFB),
        ("MAX_VARYING_VECTORS", 0x8DFC),
        ("MAX_FRAGMENT_UNIFORM_VECTORS", 0x8DFD),
        ("MAX_VERTEX_TEXTURE_IMAGE_UNITS", 0x8B4C),
        ("MAX_COMBINED_TEXTURE_IMAGE_UNITS", 0x8B4D),
        ("MAX_TEXTURE_IMAGE_UNITS", 0x8872),
        ("MAX_SAMPLES", 0x8D57),
        ("SAMPLES", 0x80A9),
        ("MAX_DRAW_BUFFERS", 0x8824),
        ("MAX_COLOR_ATTACHMENTS", 0x8CDF),
        ("MAX_UNIFORM_BUFFER_BINDINGS", 0x8A2F),
        ("MAX_UNIFORM_BLOCK_SIZE", 0x8A30),
        ("UNIFORM_BUFFER_OFFSET_ALIGNMENT", 0x8A34),
        ("LOW_FLOAT", 0x8DF0),
        ("MEDIUM_FLOAT", 0x8DF1),
        ("HIGH_FLOAT", 0x8DF2),
        ("LOW_INT", 0x8DF3),
        ("MEDIUM_INT", 0x8DF4),
        ("HIGH_INT", 0x8DF5),
        ("INVALID_INDEX", 0xFFFF_FFFF),
    ];
    for &(name, val) in constants {
        iso.heap.set_property(obj, name, JsValue::from_f64(val as f64));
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

    // ---- Capabilities, Precision & Extensions ----
    iso.define_native_method(obj, "getShaderPrecisionFormat", |iso, _, _| {
        let fmt = iso.alloc_object()?;
        iso.heap.set_property(fmt, "rangeMin", JsValue::Smi(127));
        iso.heap.set_property(fmt, "rangeMax", JsValue::Smi(127));
        iso.heap.set_property(fmt, "precision", JsValue::Smi(23));
        Ok(JsValue::Object(fmt))
    })?;

    iso.define_native_method(obj, "getContextAttributes", |iso, _, _| {
        let a = iso.alloc_object()?;
        iso.heap.set_property(a, "alpha", JsValue::Bool(true));
        iso.heap.set_property(a, "antialias", JsValue::Bool(false));
        iso.heap.set_property(a, "depth", JsValue::Bool(true));
        iso.heap.set_property(a, "stencil", JsValue::Bool(true));
        iso.heap.set_property(a, "premultipliedAlpha", JsValue::Bool(true));
        iso.heap.set_property(a, "preserveDrawingBuffer", JsValue::Bool(true));
        iso.heap.set_property(a, "failIfMajorPerformanceCaveat", JsValue::Bool(false));
        Ok(JsValue::Object(a))
    })?;

    iso.define_native_method(obj, "isContextLost", |_, _, _| Ok(JsValue::Bool(false)))?;

    iso.define_native_method(obj, "getInternalformatParameter", |iso, _, _| {
        let arr = iso.heap.alloc(ObjectKind::Array(vec![JsValue::Smi(0)]), None)?;
        Ok(JsValue::Object(arr))
    })?;

    for stub in ["clearBufferfv", "clearBufferiv", "clearBufferuiv", "clearBufferfi"] {
        iso.define_native_method(obj, stub, |_, _, _| Ok(JsValue::Undefined))?;
    }

    iso.define_native_method(obj, "getExtension", |iso, _, args| {
        let name = args.first().map(|v| iso.to_string(v)).unwrap_or_default();
        match name.as_str() {
            "EXT_color_buffer_float"
            | "EXT_color_buffer_half_float"
            | "OES_texture_float"
            | "OES_texture_float_linear"
            | "OES_texture_half_float_linear"
            | "OES_standard_derivatives"
            | "OES_element_index_uint"
            | "EXT_shader_texture_lod"
            | "EXT_frag_depth"
            | "WEBGL_depth_texture" => {
                let o = iso.alloc_object()?;
                Ok(JsValue::Object(o))
            }
            "OES_texture_half_float" => {
                let o = iso.alloc_object()?;
                iso.heap.set_property(o, "HALF_FLOAT_OES", JsValue::Smi(gl_const::HALF_FLOAT_OES as i32));
                Ok(JsValue::Object(o))
            }
            "EXT_texture_filter_anisotropic" | "MOZ_EXT_texture_filter_anisotropic" | "WEBKIT_EXT_texture_filter_anisotropic" => {
                let o = iso.alloc_object()?;
                iso.heap.set_property(o, "TEXTURE_MAX_ANISOTROPY_EXT", JsValue::Smi(gl_const::TEXTURE_MAX_ANISOTROPY_EXT as i32));
                iso.heap.set_property(o, "MAX_TEXTURE_MAX_ANISOTROPY_EXT", JsValue::Smi(gl_const::MAX_TEXTURE_MAX_ANISOTROPY_EXT as i32));
                Ok(JsValue::Object(o))
            }
            "WEBGL_debug_renderer_info" => {
                let o = iso.alloc_object()?;
                iso.heap.set_property(o, "UNMASKED_VENDOR_WEBGL", JsValue::Smi(gl_const::UNMASKED_VENDOR_WEBGL as i32));
                iso.heap.set_property(o, "UNMASKED_RENDERER_WEBGL", JsValue::Smi(gl_const::UNMASKED_RENDERER_WEBGL as i32));
                Ok(JsValue::Object(o))
            }
            _ => Ok(JsValue::Null),
        }
    })?;

    iso.define_native_method(obj, "getSupportedExtensions", |iso, _, _| {
        let exts = [
            "EXT_color_buffer_float",
            "EXT_color_buffer_half_float",
            "OES_texture_float_linear",
            "EXT_texture_filter_anisotropic",
            "WEBGL_debug_renderer_info",
        ]
        .into_iter()
        .map(|s| JsValue::Str(s.into()))
        .collect();
        let oid = iso.heap.alloc(ObjectKind::Array(exts), None)?;
        Ok(JsValue::Object(oid))
    })?;

    // ---- Viewport, State, Clearing ----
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
    iso.define_native_method(obj, "scissor", move |_, _, args| {
        with_gl!(r, gl => {
            gl.scissor(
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
    iso.define_native_method(obj, "clearDepth", move |_, _, args| {
        with_gl!(r, gl => {
            gl.clear_depth(args.first().map(|v| v.to_f64()).unwrap_or(1.0));
            Ok(JsValue::Undefined)
        })
    })?;

    let r = registry.clone();
    iso.define_native_method(obj, "clearStencil", move |_, _, args| {
        with_gl!(r, gl => {
            gl.clear_stencil(args.first().map(|v| v.to_i32()).unwrap_or(0));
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
    iso.define_native_method(obj, "colorMask", move |_, _, args| {
        with_gl!(r, gl => {
            gl.color_mask(
                args.first().map(|v| v.to_bool()).unwrap_or(true),
                args.get(1).map(|v| v.to_bool()).unwrap_or(true),
                args.get(2).map(|v| v.to_bool()).unwrap_or(true),
                args.get(3).map(|v| v.to_bool()).unwrap_or(true),
            );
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
    iso.define_native_method(obj, "cullFace", move |_, _, args| {
        with_gl!(r, gl => {
            gl.cull_face(args.first().map(|v| v.to_u32()).unwrap_or(0x0405));
            Ok(JsValue::Undefined)
        })
    })?;

    let r = registry.clone();
    iso.define_native_method(obj, "frontFace", move |_, _, args| {
        with_gl!(r, gl => {
            gl.front_face(args.first().map(|v| v.to_u32()).unwrap_or(0x0901));
            Ok(JsValue::Undefined)
        })
    })?;

    let r = registry.clone();
    iso.define_native_method(obj, "polygonOffset", move |_, _, args| {
        with_gl!(r, gl => {
            gl.polygon_offset(
                args.first().map(|v| v.to_f64() as f32).unwrap_or(0.0),
                args.get(1).map(|v| v.to_f64() as f32).unwrap_or(0.0),
            );
            Ok(JsValue::Undefined)
        })
    })?;

    let r = registry.clone();
    iso.define_native_method(obj, "lineWidth", move |_, _, args| {
        with_gl!(r, gl => {
            gl.line_width(args.first().map(|v| v.to_f64() as f32).unwrap_or(1.0));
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
    iso.define_native_method(obj, "blendFuncSeparate", move |_, _, args| {
        with_gl!(r, gl => {
            gl.blend_func_separate(
                args.first().map(|v| v.to_u32()).unwrap_or(gl_const::ONE),
                args.get(1).map(|v| v.to_u32()).unwrap_or(gl_const::ZERO),
                args.get(2).map(|v| v.to_u32()).unwrap_or(gl_const::ONE),
                args.get(3).map(|v| v.to_u32()).unwrap_or(gl_const::ZERO),
            );
            Ok(JsValue::Undefined)
        })
    })?;

    let r = registry.clone();
    iso.define_native_method(obj, "blendEquation", move |_, _, args| {
        with_gl!(r, gl => {
            gl.blend_equation(args.first().map(|v| v.to_u32()).unwrap_or(0x8006));
            Ok(JsValue::Undefined)
        })
    })?;

    let r = registry.clone();
    iso.define_native_method(obj, "blendEquationSeparate", move |_, _, args| {
        with_gl!(r, gl => {
            gl.blend_equation_separate(
                args.first().map(|v| v.to_u32()).unwrap_or(0x8006),
                args.get(1).map(|v| v.to_u32()).unwrap_or(0x8006),
            );
            Ok(JsValue::Undefined)
        })
    })?;

    let r = registry.clone();
    iso.define_native_method(obj, "blendColor", move |_, _, args| {
        with_gl!(r, gl => {
            gl.blend_color(
                args.first().map(|v| v.to_f64() as f32).unwrap_or(0.0),
                args.get(1).map(|v| v.to_f64() as f32).unwrap_or(0.0),
                args.get(2).map(|v| v.to_f64() as f32).unwrap_or(0.0),
                args.get(3).map(|v| v.to_f64() as f32).unwrap_or(0.0),
            );
            Ok(JsValue::Undefined)
        })
    })?;

    let r = registry.clone();
    iso.define_native_method(obj, "depthFunc", move |_, _, args| {
        with_gl!(r, gl => {
            gl.depth_func(args.first().map(|v| v.to_u32()).unwrap_or(0x0203));
            Ok(JsValue::Undefined)
        })
    })?;

    let r = registry.clone();
    iso.define_native_method(obj, "depthMask", move |_, _, args| {
        with_gl!(r, gl => {
            gl.depth_mask(args.first().map(|v| v.to_bool()).unwrap_or(true));
            Ok(JsValue::Undefined)
        })
    })?;

    let r = registry.clone();
    iso.define_native_method(obj, "stencilMask", move |_, _, args| {
        with_gl!(r, gl => {
            gl.stencil_mask(args.first().map(|v| v.to_u32()).unwrap_or(0xFF));
            Ok(JsValue::Undefined)
        })
    })?;

    let r = registry.clone();
    iso.define_native_method(obj, "stencilFunc", move |_, _, args| {
        with_gl!(r, gl => {
            gl.stencil_func(
                args.first().map(|v| v.to_u32()).unwrap_or(0x0207),
                args.get(1).map(|v| v.to_i32()).unwrap_or(0),
                args.get(2).map(|v| v.to_u32()).unwrap_or(0xFF),
            );
            Ok(JsValue::Undefined)
        })
    })?;

    let r = registry.clone();
    iso.define_native_method(obj, "stencilOp", move |_, _, args| {
        with_gl!(r, gl => {
            gl.stencil_op(
                args.first().map(|v| v.to_u32()).unwrap_or(0x1E00),
                args.get(1).map(|v| v.to_u32()).unwrap_or(0x1E00),
                args.get(2).map(|v| v.to_u32()).unwrap_or(0x1E00),
            );
            Ok(JsValue::Undefined)
        })
    })?;

    let r = registry.clone();
    iso.define_native_method(obj, "pixelStorei", move |_, _, args| {
        with_gl!(r, gl => {
            gl.pixel_storei(
                args.first().map(|v| v.to_u32()).unwrap_or(0),
                args.get(1).map(|v| v.to_i32()).unwrap_or(0),
            );
            Ok(JsValue::Undefined)
        })
    })?;

    // ---- Shaders & Programs ----
    let r = registry.clone();
    iso.define_native_method(obj, "createShader", move |iso, _, args| {
        let kind = args.first().map(|v| v.to_u32()).unwrap_or(gl_const::VERTEX_SHADER);
        let mut reg = r.borrow_mut();
        let id = if let Some(CanvasBacking::WebGl(gl)) = reg.canvases.get_mut(&nid) {
            gl.create_shader(kind)
        } else {
            0
        };
        reg.shader_is_frag.insert(id, kind == gl_const::FRAGMENT_SHADER);
        wrap_gl_handle(iso, id)
    })?;

    let r = registry.clone();
    iso.define_native_method(obj, "deleteShader", move |iso, _, args| {
        let id = extract_gl_id(iso, args.first());
        with_gl!(r, gl => {
            gl.delete_shader(id);
            Ok(JsValue::Undefined)
        })
    })?;

    let r = registry.clone();
    iso.define_native_method(obj, "shaderSource", move |iso, _, args| {
        let sid = extract_gl_id(iso, args.first());
        let src = args.get(1).map(|v| iso.to_string(v)).unwrap_or_default();
        let mut reg = r.borrow_mut();
        let is_frag = reg.shader_is_frag.get(&sid).copied().unwrap_or(false);
        if let Some(CanvasBacking::WebGl(gl)) = reg.canvases.get_mut(&nid) {
            gl.shader_source(sid, &src, is_frag);
        }
        Ok(JsValue::Undefined)
    })?;

    let r = registry.clone();
    iso.define_native_method(obj, "compileShader", move |iso, _, args| {
        let sid = extract_gl_id(iso, args.first());
        with_gl!(r, gl => {
            gl.compile_shader(sid);
            Ok(JsValue::Undefined)
        })
    })?;

    let r = registry.clone();
    iso.define_native_method(obj, "getShaderParameter", move |iso, _, args| {
        let sid = extract_gl_id(iso, args.first());
        let pname = args.get(1).map(|v| v.to_u32()).unwrap_or(gl_const::COMPILE_STATUS);
        with_gl!(r, gl => {
            let v = gl.get_shader_parameter(sid, pname);
            Ok(if pname == gl_const::COMPILE_STATUS { JsValue::Bool(v != 0) } else { JsValue::Smi(v) })
        })
    })?;

    let r = registry.clone();
    iso.define_native_method(obj, "getShaderInfoLog", move |iso, _, args| {
        let sid = extract_gl_id(iso, args.first());
        with_gl!(r, gl => {
            Ok(JsValue::Str(gl.get_shader_info_log(sid)))
        })
    })?;

    let r = registry.clone();
    iso.define_native_method(obj, "getShaderSource", move |iso, _, args| {
        let sid = extract_gl_id(iso, args.first());
        with_gl!(r, gl => {
            Ok(JsValue::Str(gl.get_shader_source(sid)))
        })
    })?;

    let r = registry.clone();
    iso.define_native_method(obj, "createProgram", move |iso, _, _| {
        let id = {
            let mut reg = r.borrow_mut();
            if let Some(CanvasBacking::WebGl(gl)) = reg.canvases.get_mut(&nid) {
                gl.create_program()
            } else {
                0
            }
        };
        wrap_gl_handle(iso, id)
    })?;

    let r = registry.clone();
    iso.define_native_method(obj, "deleteProgram", move |iso, _, args| {
        let pid = extract_gl_id(iso, args.first());
        with_gl!(r, gl => {
            gl.delete_program(pid);
            Ok(JsValue::Undefined)
        })
    })?;

    let r = registry.clone();
    iso.define_native_method(obj, "attachShader", move |iso, _, args| {
        let pid = extract_gl_id(iso, args.first());
        let sid = extract_gl_id(iso, args.get(1));
        with_gl!(r, gl => {
            gl.attach_shader(pid, sid);
            Ok(JsValue::Undefined)
        })
    })?;

    let r = registry.clone();
    iso.define_native_method(obj, "detachShader", move |iso, _, args| {
        let pid = extract_gl_id(iso, args.first());
        let sid = extract_gl_id(iso, args.get(1));
        with_gl!(r, gl => {
            gl.detach_shader(pid, sid);
            Ok(JsValue::Undefined)
        })
    })?;

    let r = registry.clone();
    iso.define_native_method(obj, "bindAttribLocation", move |iso, _, args| {
        let pid = extract_gl_id(iso, args.first());
        let idx = args.get(1).map(|v| v.to_u32()).unwrap_or(0);
        let name = args.get(2).map(|v| iso.to_string(v)).unwrap_or_default();
        with_gl!(r, gl => {
            gl.bind_attrib_location(pid, idx, &name);
            Ok(JsValue::Undefined)
        })
    })?;

    let r = registry.clone();
    iso.define_native_method(obj, "linkProgram", move |iso, _, args| {
        let pid = extract_gl_id(iso, args.first());
        with_gl!(r, gl => {
            gl.link_program(pid);
            Ok(JsValue::Undefined)
        })
    })?;

    let r = registry.clone();
    iso.define_native_method(obj, "getProgramParameter", move |iso, _, args| {
        let pid = extract_gl_id(iso, args.first());
        let pname = args.get(1).map(|v| v.to_u32()).unwrap_or(gl_const::LINK_STATUS);
        with_gl!(r, gl => {
            let v = gl.get_program_parameter(pid, pname);
            Ok(if pname == gl_const::LINK_STATUS || pname == 0x8B83 || pname == 0x8B80 {
                JsValue::Bool(v != 0)
            } else {
                JsValue::Smi(v)
            })
        })
    })?;

    let r = registry.clone();
    iso.define_native_method(obj, "getProgramInfoLog", move |iso, _, args| {
        let pid = extract_gl_id(iso, args.first());
        with_gl!(r, gl => {
            Ok(JsValue::Str(gl.get_program_info_log(pid)))
        })
    })?;

    let r = registry.clone();
    iso.define_native_method(obj, "useProgram", move |iso, _, args| {
        let pid = extract_gl_id(iso, args.first());
        with_gl!(r, gl => {
            gl.use_program(pid);
            Ok(JsValue::Undefined)
        })
    })?;

    let r = registry.clone();
    iso.define_native_method(obj, "getActiveUniform", move |iso, _, args| {
        let pid = extract_gl_id(iso, args.first());
        let idx = args.get(1).map(|v| v.to_u32()).unwrap_or(0);
        let info = {
            let mut reg = r.borrow_mut();
            match reg.canvases.get_mut(&nid) {
                Some(CanvasBacking::WebGl(gl)) => gl.get_active_uniform(pid, idx),
                _ => None,
            }
        };
        if let Some(i) = info {
            let o = iso.alloc_object()?;
            iso.heap.set_property(o, "name", JsValue::Str(i.name));
            iso.heap.set_property(o, "size", JsValue::Smi(i.size));
            iso.heap.set_property(o, "type", JsValue::Smi(i.kind as i32));
            Ok(JsValue::Object(o))
        } else {
            Ok(JsValue::Null)
        }
    })?;

    let r = registry.clone();
    iso.define_native_method(obj, "getActiveAttrib", move |iso, _, args| {
        let pid = extract_gl_id(iso, args.first());
        let idx = args.get(1).map(|v| v.to_u32()).unwrap_or(0);
        let info = {
            let mut reg = r.borrow_mut();
            match reg.canvases.get_mut(&nid) {
                Some(CanvasBacking::WebGl(gl)) => gl.get_active_attrib(pid, idx),
                _ => None,
            }
        };
        if let Some(i) = info {
            let o = iso.alloc_object()?;
            iso.heap.set_property(o, "name", JsValue::Str(i.name));
            iso.heap.set_property(o, "size", JsValue::Smi(i.size));
            iso.heap.set_property(o, "type", JsValue::Smi(i.kind as i32));
            Ok(JsValue::Object(o))
        } else {
            Ok(JsValue::Null)
        }
    })?;

    let r = registry.clone();
    iso.define_native_method(obj, "getUniformBlockIndex", move |iso, _, args| {
        let pid = extract_gl_id(iso, args.first());
        let name = args.get(1).map(|v| iso.to_string(v)).unwrap_or_default();
        with_gl!(r, gl => Ok(JsValue::from_f64(gl.get_uniform_block_index(pid, &name) as f64)))
    })?;

    let r = registry.clone();
    iso.define_native_method(obj, "uniformBlockBinding", move |iso, _, args| {
        let pid = extract_gl_id(iso, args.first());
        with_gl!(r, gl => {
            gl.uniform_block_binding(
                pid,
                args.get(1).map(|v| v.to_u32()).unwrap_or(0),
                args.get(2).map(|v| v.to_u32()).unwrap_or(0),
            );
            Ok(JsValue::Undefined)
        })
    })?;

    // ---- Buffers & VAOs ----
    let r = registry.clone();
    iso.define_native_method(obj, "createBuffer", move |iso, _, _| {
        let id = {
            let mut reg = r.borrow_mut();
            if let Some(CanvasBacking::WebGl(gl)) = reg.canvases.get_mut(&nid) { gl.create_buffer() } else { 0 }
        };
        wrap_gl_handle(iso, id)
    })?;

    let r = registry.clone();
    iso.define_native_method(obj, "deleteBuffer", move |iso, _, args| {
        let id = extract_gl_id(iso, args.first());
        with_gl!(r, gl => { gl.delete_buffer(id); Ok(JsValue::Undefined) })
    })?;

    let r = registry.clone();
    iso.define_native_method(obj, "bindBuffer", move |iso, _, args| {
        let id = extract_gl_id(iso, args.get(1));
        with_gl!(r, gl => {
            gl.bind_buffer(args.first().map(|v| v.to_u32()).unwrap_or(gl_const::ARRAY_BUFFER), id);
            Ok(JsValue::Undefined)
        })
    })?;

    let r = registry.clone();
    iso.define_native_method(obj, "bindBufferBase", move |iso, _, args| {
        let id = extract_gl_id(iso, args.get(2));
        with_gl!(r, gl => {
            gl.bind_buffer_base(
                args.first().map(|v| v.to_u32()).unwrap_or(0x8A11),
                args.get(1).map(|v| v.to_u32()).unwrap_or(0),
                id,
            );
            Ok(JsValue::Undefined)
        })
    })?;

    let r = registry.clone();
    iso.define_native_method(obj, "bufferData", move |iso, _, args| {
        let target = args.first().map(|v| v.to_u32()).unwrap_or(gl_const::ARRAY_BUFFER);
        let usage = args.get(2).map(|v| v.to_u32()).unwrap_or(gl_const::STATIC_DRAW);
        if matches!(args.get(1), Some(JsValue::Smi(_) | JsValue::Number(_))) {
            let sz = args[1].to_i32().max(0) as isize;
            return with_gl!(r, gl => {
                gl.buffer_data_size(target, sz, usage);
                Ok(JsValue::Undefined)
            });
        }
        let bytes = extract_typed_array_bytes(iso, args.get(1));
        with_gl!(r, gl => {
            gl.buffer_data_bytes(target, &bytes, usage);
            Ok(JsValue::Undefined)
        })
    })?;

    let r = registry.clone();
    iso.define_native_method(obj, "bufferSubData", move |iso, _, args| {
        let target = args.first().map(|v| v.to_u32()).unwrap_or(gl_const::ARRAY_BUFFER);
        let offset = args.get(1).map(|v| v.to_i32().max(0) as isize).unwrap_or(0);
        let src_offset = args.get(3).map(|v| v.to_i32().max(0) as usize).unwrap_or(0);
        let src_len = args.get(4).map(|v| v.to_i32().max(0) as usize).unwrap_or(0);
        let mut bytes = extract_typed_array_bytes(iso, args.get(2));
        if src_offset > 0 || src_len > 0 {
            let elem_sz = elem_byte_size(iso, args.get(2));
            let bstart = (src_offset * elem_sz).min(bytes.len());
            let bend = if src_len > 0 {
                (bstart + src_len * elem_sz).min(bytes.len())
            } else {
                bytes.len()
            };
            bytes = bytes[bstart..bend].to_vec();
        }
        with_gl!(r, gl => {
            gl.buffer_sub_data(target, offset, &bytes);
            Ok(JsValue::Undefined)
        })
    })?;

    let r = registry.clone();
    iso.define_native_method(obj, "createVertexArray", move |iso, _, _| {
        let id = {
            let mut reg = r.borrow_mut();
            if let Some(CanvasBacking::WebGl(gl)) = reg.canvases.get_mut(&nid) { gl.create_vertex_array() } else { 0 }
        };
        wrap_gl_handle(iso, id)
    })?;

    let r = registry.clone();
    iso.define_native_method(obj, "deleteVertexArray", move |iso, _, args| {
        let id = extract_gl_id(iso, args.first());
        with_gl!(r, gl => { gl.delete_vertex_array(id); Ok(JsValue::Undefined) })
    })?;

    let r = registry.clone();
    iso.define_native_method(obj, "bindVertexArray", move |iso, _, args| {
        let id = extract_gl_id(iso, args.first());
        with_gl!(r, gl => { gl.bind_vertex_array(id); Ok(JsValue::Undefined) })
    })?;

    let r = registry.clone();
    iso.define_native_method(obj, "getAttribLocation", move |iso, _, args| {
        let pid = extract_gl_id(iso, args.first());
        let name = args.get(1).map(|v| iso.to_string(v)).unwrap_or_default();
        with_gl!(r, gl => Ok(JsValue::Smi(gl.get_attrib_location(pid, &name))))
    })?;

    let r = registry.clone();
    iso.define_native_method(obj, "getUniformLocation", move |iso, _, args| {
        let pid = extract_gl_id(iso, args.first());
        let name = args.get(1).map(|v| iso.to_string(v)).unwrap_or_default();
        let loc = {
            let mut reg = r.borrow_mut();
            if let Some(CanvasBacking::WebGl(gl)) = reg.canvases.get_mut(&nid) {
                gl.get_uniform_location(pid, &name)
            } else {
                -1
            }
        };
        if loc < 0 {
            Ok(JsValue::Null)
        } else {
            let o = iso.alloc_object()?;
            iso.heap.set_property(o, "__glLoc", JsValue::Smi(loc));
            Ok(JsValue::Object(o))
        }
    })?;

    let r = registry.clone();
    iso.define_native_method(obj, "enableVertexAttribArray", move |_, _, args| {
        with_gl!(r, gl => {
            gl.enable_vertex_attrib_array(args.first().map(|v| v.to_u32()).unwrap_or(0));
            Ok(JsValue::Undefined)
        })
    })?;

    let r = registry.clone();
    iso.define_native_method(obj, "disableVertexAttribArray", move |_, _, args| {
        with_gl!(r, gl => {
            gl.disable_vertex_attrib_array(args.first().map(|v| v.to_u32()).unwrap_or(0));
            Ok(JsValue::Undefined)
        })
    })?;

    let r = registry.clone();
    iso.define_native_method(obj, "vertexAttribDivisor", move |_, _, args| {
        with_gl!(r, gl => {
            gl.vertex_attrib_divisor(
                args.first().map(|v| v.to_u32()).unwrap_or(0),
                args.get(1).map(|v| v.to_u32()).unwrap_or(0),
            );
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
    iso.define_native_method(obj, "vertexAttribIPointer", move |_, _, args| {
        with_gl!(r, gl => {
            gl.vertex_attrib_ipointer(
                args.first().map(|v| v.to_u32()).unwrap_or(0),
                args.get(1).map(|v| v.to_i32()).unwrap_or(2),
                args.get(2).map(|v| v.to_u32()).unwrap_or(0x1404),
                args.get(3).map(|v| v.to_i32()).unwrap_or(0),
                args.get(4).map(|v| v.to_u32() as usize).unwrap_or(0),
            );
            Ok(JsValue::Undefined)
        })
    })?;

    // ---- Textures ----
    let r = registry.clone();
    iso.define_native_method(obj, "createTexture", move |iso, _, _| {
        let id = {
            let mut reg = r.borrow_mut();
            if let Some(CanvasBacking::WebGl(gl)) = reg.canvases.get_mut(&nid) { gl.create_texture() } else { 0 }
        };
        wrap_gl_handle(iso, id)
    })?;

    let r = registry.clone();
    iso.define_native_method(obj, "deleteTexture", move |iso, _, args| {
        let id = extract_gl_id(iso, args.first());
        with_gl!(r, gl => { gl.delete_texture(id); Ok(JsValue::Undefined) })
    })?;

    let r = registry.clone();
    iso.define_native_method(obj, "activeTexture", move |_, _, args| {
        with_gl!(r, gl => {
            gl.active_texture(args.first().map(|v| v.to_u32()).unwrap_or(0x84C0));
            Ok(JsValue::Undefined)
        })
    })?;

    let r = registry.clone();
    iso.define_native_method(obj, "bindTexture", move |iso, _, args| {
        let id = extract_gl_id(iso, args.get(1));
        with_gl!(r, gl => {
            gl.bind_texture(args.first().map(|v| v.to_u32()).unwrap_or(gl_const::TEXTURE_2D), id);
            Ok(JsValue::Undefined)
        })
    })?;

    let r = registry.clone();
    iso.define_native_method(obj, "texParameteri", move |_, _, args| {
        with_gl!(r, gl => {
            gl.tex_parameteri(
                args.first().map(|v| v.to_u32()).unwrap_or(gl_const::TEXTURE_2D),
                args.get(1).map(|v| v.to_u32()).unwrap_or(0),
                args.get(2).map(|v| v.to_i32()).unwrap_or(0),
            );
            Ok(JsValue::Undefined)
        })
    })?;

    let r = registry.clone();
    iso.define_native_method(obj, "texParameterf", move |_, _, args| {
        with_gl!(r, gl => {
            gl.tex_parameterf(
                args.first().map(|v| v.to_u32()).unwrap_or(gl_const::TEXTURE_2D),
                args.get(1).map(|v| v.to_u32()).unwrap_or(0),
                args.get(2).map(|v| v.to_f64() as f32).unwrap_or(0.0),
            );
            Ok(JsValue::Undefined)
        })
    })?;

    let r = registry.clone();
    let ev_tex = events.clone();
    iso.define_native_method(obj, "texImage2D", move |iso, _, args| {
        let target = args.first().map(|v| v.to_u32()).unwrap_or(gl_const::TEXTURE_2D);
        let level = args.get(1).map(|v| v.to_i32()).unwrap_or(0);
        let internal_fmt = args.get(2).map(|v| v.to_i32()).unwrap_or(gl_const::RGBA as i32);
        if args.len() == 6 {
            // 6-arg form: (target, level, internalformat, format, type, sourceElement)
            let fmt = args.get(3).map(|v| v.to_u32()).unwrap_or(gl_const::RGBA);
            let ty = args.get(4).map(|v| v.to_u32()).unwrap_or(gl_const::UNSIGNED_BYTE);
            if let Some((w, h, mut rgba)) = extract_image_source(iso, args.get(5), &ev_tex, &r) {
                let flip_y = r.borrow().canvases.get(&nid).map(|b| matches!(b, CanvasBacking::WebGl(g) if g.unpack_flip_y)).unwrap_or(false);
                if flip_y {
                    flip_rgba_vertical(&mut rgba, w as usize, h as usize);
                }
                return with_gl!(r, gl => {
                    gl.tex_image_2d(target, level, internal_fmt, w as i32, h as i32, 0, fmt, ty, Some(&rgba));
                    Ok(JsValue::Undefined)
                });
            }
            return Ok(JsValue::Undefined);
        }
        // 9- or 10-arg form: (target, level, internalformat, width, height, border, format, type, pixels, [srcOffset])
        let width = args.get(3).map(|v| v.to_i32()).unwrap_or(0);
        let height = args.get(4).map(|v| v.to_i32()).unwrap_or(0);
        let border = args.get(5).map(|v| v.to_i32()).unwrap_or(0);
        let fmt = args.get(6).map(|v| v.to_u32()).unwrap_or(gl_const::RGBA);
        let ty = args.get(7).map(|v| v.to_u32()).unwrap_or(gl_const::UNSIGNED_BYTE);
        let src_arg = args.get(8);
        if src_arg.map(|v| v.is_nullish()).unwrap_or(true) {
            return with_gl!(r, gl => {
                gl.tex_image_2d(target, level, internal_fmt, width, height, border, fmt, ty, None);
                Ok(JsValue::Undefined)
            });
        }
        // Could be an HTML image element (WebGL2 9-arg form with HTMLImageElement!) or TypedArray
        if let Some((iw, ih, mut rgba)) = extract_image_source(iso, src_arg, &ev_tex, &r) {
            let flip_y = r.borrow().canvases.get(&nid).map(|b| matches!(b, CanvasBacking::WebGl(g) if g.unpack_flip_y)).unwrap_or(false);
            if flip_y {
                flip_rgba_vertical(&mut rgba, iw as usize, ih as usize);
            }
            return with_gl!(r, gl => {
                gl.tex_image_2d(target, level, internal_fmt, iw as i32, ih as i32, border, fmt, ty, Some(&rgba));
                Ok(JsValue::Undefined)
            });
        }
        let mut bytes = extract_typed_array_bytes(iso, src_arg);
        if let Some(off_val) = args.get(9) {
            let elem_sz = elem_byte_size(iso, src_arg);
            let boff = (off_val.to_i32().max(0) as usize * elem_sz).min(bytes.len());
            bytes = bytes[boff..].to_vec();
        }
        with_gl!(r, gl => {
            gl.tex_image_2d(target, level, internal_fmt, width, height, border, fmt, ty, Some(&bytes));
            Ok(JsValue::Undefined)
        })
    })?;

    let r = registry.clone();
    let ev_sub = events.clone();
    iso.define_native_method(obj, "texSubImage2D", move |iso, _, args| {
        let target = args.first().map(|v| v.to_u32()).unwrap_or(gl_const::TEXTURE_2D);
        let level = args.get(1).map(|v| v.to_i32()).unwrap_or(0);
        let xoff = args.get(2).map(|v| v.to_i32()).unwrap_or(0);
        let yoff = args.get(3).map(|v| v.to_i32()).unwrap_or(0);
        if args.len() == 7 {
            let fmt = args.get(4).map(|v| v.to_u32()).unwrap_or(gl_const::RGBA);
            let ty = args.get(5).map(|v| v.to_u32()).unwrap_or(gl_const::UNSIGNED_BYTE);
            if let Some((w, h, mut rgba)) = extract_image_source(iso, args.get(6), &ev_sub, &r) {
                let flip_y = r.borrow().canvases.get(&nid).map(|b| matches!(b, CanvasBacking::WebGl(g) if g.unpack_flip_y)).unwrap_or(false);
                if flip_y {
                    flip_rgba_vertical(&mut rgba, w as usize, h as usize);
                }
                return with_gl!(r, gl => {
                    gl.tex_sub_image_2d(target, level, xoff, yoff, w as i32, h as i32, fmt, ty, &rgba);
                    Ok(JsValue::Undefined)
                });
            }
            return Ok(JsValue::Undefined);
        }
        let width = args.get(4).map(|v| v.to_i32()).unwrap_or(0);
        let height = args.get(5).map(|v| v.to_i32()).unwrap_or(0);
        let fmt = args.get(6).map(|v| v.to_u32()).unwrap_or(gl_const::RGBA);
        let ty = args.get(7).map(|v| v.to_u32()).unwrap_or(gl_const::UNSIGNED_BYTE);
        let src_arg = args.get(8);
        if let Some((iw, ih, mut rgba)) = extract_image_source(iso, src_arg, &ev_sub, &r) {
            let flip_y = r.borrow().canvases.get(&nid).map(|b| matches!(b, CanvasBacking::WebGl(g) if g.unpack_flip_y)).unwrap_or(false);
            if flip_y {
                flip_rgba_vertical(&mut rgba, iw as usize, ih as usize);
            }
            return with_gl!(r, gl => {
                gl.tex_sub_image_2d(target, level, xoff, yoff, iw as i32, ih as i32, fmt, ty, &rgba);
                Ok(JsValue::Undefined)
            });
        }
        let bytes = extract_typed_array_bytes(iso, src_arg);
        with_gl!(r, gl => {
            if !bytes.is_empty() {
                gl.tex_sub_image_2d(target, level, xoff, yoff, width, height, fmt, ty, &bytes);
            }
            Ok(JsValue::Undefined)
        })
    })?;

    let r = registry.clone();
    iso.define_native_method(obj, "texStorage2D", move |_, _, args| {
        with_gl!(r, gl => {
            gl.tex_storage_2d(
                args.first().map(|v| v.to_u32()).unwrap_or(gl_const::TEXTURE_2D),
                args.get(1).map(|v| v.to_i32()).unwrap_or(1),
                args.get(2).map(|v| v.to_u32()).unwrap_or(gl_const::RGBA8),
                args.get(3).map(|v| v.to_i32()).unwrap_or(1),
                args.get(4).map(|v| v.to_i32()).unwrap_or(1),
            );
            Ok(JsValue::Undefined)
        })
    })?;

    let r = registry.clone();
    iso.define_native_method(obj, "generateMipmap", move |_, _, args| {
        with_gl!(r, gl => {
            gl.generate_mipmap(args.first().map(|v| v.to_u32()).unwrap_or(gl_const::TEXTURE_2D));
            Ok(JsValue::Undefined)
        })
    })?;

    let r = registry.clone();
    iso.define_native_method(obj, "copyTexSubImage2D", move |_, _, args| {
        with_gl!(r, gl => {
            gl.copy_tex_sub_image_2d(
                args.first().map(|v| v.to_u32()).unwrap_or(gl_const::TEXTURE_2D),
                args.get(1).map(|v| v.to_i32()).unwrap_or(0),
                args.get(2).map(|v| v.to_i32()).unwrap_or(0),
                args.get(3).map(|v| v.to_i32()).unwrap_or(0),
                args.get(4).map(|v| v.to_i32()).unwrap_or(0),
                args.get(5).map(|v| v.to_i32()).unwrap_or(0),
                args.get(6).map(|v| v.to_i32()).unwrap_or(0),
                args.get(7).map(|v| v.to_i32()).unwrap_or(0),
            );
            Ok(JsValue::Undefined)
        })
    })?;

    // No-op stubs for 3D / compressed textures so calls never throw
    for stub in ["texImage3D", "texSubImage3D", "texStorage3D", "compressedTexImage2D", "invalidateFramebuffer"] {
        iso.define_native_method(obj, stub, |_, _, _| Ok(JsValue::Undefined))?;
    }

    // ---- Framebuffers & Renderbuffers ----
    let r = registry.clone();
    iso.define_native_method(obj, "createFramebuffer", move |iso, _, _| {
        let id = {
            let mut reg = r.borrow_mut();
            if let Some(CanvasBacking::WebGl(gl)) = reg.canvases.get_mut(&nid) { gl.create_framebuffer() } else { 0 }
        };
        wrap_gl_handle(iso, id)
    })?;

    let r = registry.clone();
    iso.define_native_method(obj, "deleteFramebuffer", move |iso, _, args| {
        let id = extract_gl_id(iso, args.first());
        with_gl!(r, gl => { gl.delete_framebuffer(id); Ok(JsValue::Undefined) })
    })?;

    let r = registry.clone();
    iso.define_native_method(obj, "bindFramebuffer", move |iso, _, args| {
        let id = extract_gl_id(iso, args.get(1));
        with_gl!(r, gl => {
            gl.bind_framebuffer(args.first().map(|v| v.to_u32()).unwrap_or(gl_const::FRAMEBUFFER), id);
            Ok(JsValue::Undefined)
        })
    })?;

    let r = registry.clone();
    iso.define_native_method(obj, "framebufferTexture2D", move |iso, _, args| {
        let tex = extract_gl_id(iso, args.get(3));
        with_gl!(r, gl => {
            gl.framebuffer_texture_2d(
                args.first().map(|v| v.to_u32()).unwrap_or(gl_const::FRAMEBUFFER),
                args.get(1).map(|v| v.to_u32()).unwrap_or(gl_const::COLOR_ATTACHMENT0),
                args.get(2).map(|v| v.to_u32()).unwrap_or(gl_const::TEXTURE_2D),
                tex,
                args.get(4).map(|v| v.to_i32()).unwrap_or(0),
            );
            Ok(JsValue::Undefined)
        })
    })?;

    let r = registry.clone();
    iso.define_native_method(obj, "framebufferRenderbuffer", move |iso, _, args| {
        let rb = extract_gl_id(iso, args.get(3));
        with_gl!(r, gl => {
            gl.framebuffer_renderbuffer(
                args.first().map(|v| v.to_u32()).unwrap_or(gl_const::FRAMEBUFFER),
                args.get(1).map(|v| v.to_u32()).unwrap_or(gl_const::DEPTH_STENCIL_ATTACHMENT),
                args.get(2).map(|v| v.to_u32()).unwrap_or(gl_const::RENDERBUFFER),
                rb,
            );
            Ok(JsValue::Undefined)
        })
    })?;

    let r = registry.clone();
    iso.define_native_method(obj, "checkFramebufferStatus", move |_, _, args| {
        with_gl!(r, gl => Ok(JsValue::Smi(gl.check_framebuffer_status(
            args.first().map(|v| v.to_u32()).unwrap_or(gl_const::FRAMEBUFFER),
        ) as i32)))
    })?;

    let r = registry.clone();
    iso.define_native_method(obj, "createRenderbuffer", move |iso, _, _| {
        let id = {
            let mut reg = r.borrow_mut();
            if let Some(CanvasBacking::WebGl(gl)) = reg.canvases.get_mut(&nid) { gl.create_renderbuffer() } else { 0 }
        };
        wrap_gl_handle(iso, id)
    })?;

    let r = registry.clone();
    iso.define_native_method(obj, "deleteRenderbuffer", move |iso, _, args| {
        let id = extract_gl_id(iso, args.first());
        with_gl!(r, gl => { gl.delete_renderbuffer(id); Ok(JsValue::Undefined) })
    })?;

    let r = registry.clone();
    iso.define_native_method(obj, "bindRenderbuffer", move |iso, _, args| {
        let id = extract_gl_id(iso, args.get(1));
        with_gl!(r, gl => {
            gl.bind_renderbuffer(args.first().map(|v| v.to_u32()).unwrap_or(gl_const::RENDERBUFFER), id);
            Ok(JsValue::Undefined)
        })
    })?;

    let r = registry.clone();
    iso.define_native_method(obj, "renderbufferStorage", move |_, _, args| {
        with_gl!(r, gl => {
            gl.renderbuffer_storage(
                args.first().map(|v| v.to_u32()).unwrap_or(gl_const::RENDERBUFFER),
                args.get(1).map(|v| v.to_u32()).unwrap_or(gl_const::DEPTH24_STENCIL8),
                args.get(2).map(|v| v.to_i32()).unwrap_or(1),
                args.get(3).map(|v| v.to_i32()).unwrap_or(1),
            );
            Ok(JsValue::Undefined)
        })
    })?;

    let r = registry.clone();
    iso.define_native_method(obj, "renderbufferStorageMultisample", move |_, _, args| {
        with_gl!(r, gl => {
            gl.renderbuffer_storage_multisample(
                args.first().map(|v| v.to_u32()).unwrap_or(gl_const::RENDERBUFFER),
                args.get(1).map(|v| v.to_i32()).unwrap_or(4),
                args.get(2).map(|v| v.to_u32()).unwrap_or(gl_const::RGBA8),
                args.get(3).map(|v| v.to_i32()).unwrap_or(1),
                args.get(4).map(|v| v.to_i32()).unwrap_or(1),
            );
            Ok(JsValue::Undefined)
        })
    })?;

    let r = registry.clone();
    iso.define_native_method(obj, "drawBuffers", move |iso, _, args| {
        let bufs: Vec<u32> = extract_i32_slice(iso, args.first()).into_iter().map(|v| v as u32).collect();
        with_gl!(r, gl => {
            gl.draw_buffers(&bufs);
            Ok(JsValue::Undefined)
        })
    })?;

    let r = registry.clone();
    iso.define_native_method(obj, "blitFramebuffer", move |_, _, args| {
        with_gl!(r, gl => {
            gl.blit_framebuffer(
                args.first().map(|v| v.to_i32()).unwrap_or(0),
                args.get(1).map(|v| v.to_i32()).unwrap_or(0),
                args.get(2).map(|v| v.to_i32()).unwrap_or(0),
                args.get(3).map(|v| v.to_i32()).unwrap_or(0),
                args.get(4).map(|v| v.to_i32()).unwrap_or(0),
                args.get(5).map(|v| v.to_i32()).unwrap_or(0),
                args.get(6).map(|v| v.to_i32()).unwrap_or(0),
                args.get(7).map(|v| v.to_i32()).unwrap_or(0),
                args.get(8).map(|v| v.to_u32()).unwrap_or(gl_const::COLOR_BUFFER_BIT),
                args.get(9).map(|v| v.to_u32()).unwrap_or(gl_const::NEAREST),
            );
            Ok(JsValue::Undefined)
        })
    })?;

    // ---- Uniforms ----
    let r = registry.clone();
    iso.define_native_method(obj, "uniform1i", move |iso, _, args| {
        let Some(loc) = extract_gl_loc(iso, args.first()) else { return Ok(JsValue::Undefined); };
        with_gl!(r, gl => {
            gl.uniform1i(loc, args.get(1).map(|v| v.to_i32()).unwrap_or(0));
            Ok(JsValue::Undefined)
        })
    })?;

    let r = registry.clone();
    iso.define_native_method(obj, "uniform2i", move |iso, _, args| {
        let Some(loc) = extract_gl_loc(iso, args.first()) else { return Ok(JsValue::Undefined); };
        with_gl!(r, gl => {
            gl.uniform2i(
                loc,
                args.get(1).map(|v| v.to_i32()).unwrap_or(0),
                args.get(2).map(|v| v.to_i32()).unwrap_or(0),
            );
            Ok(JsValue::Undefined)
        })
    })?;

    let r = registry.clone();
    iso.define_native_method(obj, "uniform3i", move |iso, _, args| {
        let Some(loc) = extract_gl_loc(iso, args.first()) else { return Ok(JsValue::Undefined); };
        with_gl!(r, gl => {
            gl.uniform3i(
                loc,
                args.get(1).map(|v| v.to_i32()).unwrap_or(0),
                args.get(2).map(|v| v.to_i32()).unwrap_or(0),
                args.get(3).map(|v| v.to_i32()).unwrap_or(0),
            );
            Ok(JsValue::Undefined)
        })
    })?;

    let r = registry.clone();
    iso.define_native_method(obj, "uniform4i", move |iso, _, args| {
        let Some(loc) = extract_gl_loc(iso, args.first()) else { return Ok(JsValue::Undefined); };
        with_gl!(r, gl => {
            gl.uniform4i(
                loc,
                args.get(1).map(|v| v.to_i32()).unwrap_or(0),
                args.get(2).map(|v| v.to_i32()).unwrap_or(0),
                args.get(3).map(|v| v.to_i32()).unwrap_or(0),
                args.get(4).map(|v| v.to_i32()).unwrap_or(0),
            );
            Ok(JsValue::Undefined)
        })
    })?;

    for (m, n) in [("uniform1iv", 1), ("uniform2iv", 2), ("uniform3iv", 3), ("uniform4iv", 4), ("uniform1uiv", 1), ("uniform2uiv", 2), ("uniform3uiv", 3), ("uniform4uiv", 4)] {
        let r = registry.clone();
        iso.define_native_method(obj, m, move |iso, _, args| {
            let Some(loc) = extract_gl_loc(iso, args.first()) else { return Ok(JsValue::Undefined); };
            let vals = extract_i32_slice(iso, args.get(1));
            with_gl!(r, gl => {
                match n {
                    1 => gl.uniform1iv(loc, &vals),
                    2 => gl.uniform2iv(loc, &vals),
                    3 => gl.uniform3iv(loc, &vals),
                    _ => gl.uniform4iv(loc, &vals),
                }
                Ok(JsValue::Undefined)
            })
        })?;
    }

    for (m, n) in [("uniform1ui", 1), ("uniform2ui", 2), ("uniform3ui", 3), ("uniform4ui", 4)] {
        let r = registry.clone();
        iso.define_native_method(obj, m, move |iso, _, args| {
            let Some(loc) = extract_gl_loc(iso, args.first()) else { return Ok(JsValue::Undefined); };
            with_gl!(r, gl => {
                match n {
                    1 => gl.uniform1i(loc, args.get(1).map(|v| v.to_i32()).unwrap_or(0)),
                    2 => gl.uniform2i(loc, args.get(1).map(|v| v.to_i32()).unwrap_or(0), args.get(2).map(|v| v.to_i32()).unwrap_or(0)),
                    3 => gl.uniform3i(loc, args.get(1).map(|v| v.to_i32()).unwrap_or(0), args.get(2).map(|v| v.to_i32()).unwrap_or(0), args.get(3).map(|v| v.to_i32()).unwrap_or(0)),
                    _ => gl.uniform4i(loc, args.get(1).map(|v| v.to_i32()).unwrap_or(0), args.get(2).map(|v| v.to_i32()).unwrap_or(0), args.get(3).map(|v| v.to_i32()).unwrap_or(0), args.get(4).map(|v| v.to_i32()).unwrap_or(0)),
                }
                Ok(JsValue::Undefined)
            })
        })?;
    }

    let r = registry.clone();
    iso.define_native_method(obj, "uniform1f", move |iso, _, args| {
        let Some(loc) = extract_gl_loc(iso, args.first()) else { return Ok(JsValue::Undefined); };
        with_gl!(r, gl => {
            gl.uniform1f(loc, args.get(1).map(|v| v.to_f64() as f32).unwrap_or(0.0));
            Ok(JsValue::Undefined)
        })
    })?;

    let r = registry.clone();
    iso.define_native_method(obj, "uniform2f", move |iso, _, args| {
        let Some(loc) = extract_gl_loc(iso, args.first()) else { return Ok(JsValue::Undefined); };
        with_gl!(r, gl => {
            gl.uniform2f(
                loc,
                args.get(1).map(|v| v.to_f64() as f32).unwrap_or(0.0),
                args.get(2).map(|v| v.to_f64() as f32).unwrap_or(0.0),
            );
            Ok(JsValue::Undefined)
        })
    })?;

    let r = registry.clone();
    iso.define_native_method(obj, "uniform3f", move |iso, _, args| {
        let Some(loc) = extract_gl_loc(iso, args.first()) else { return Ok(JsValue::Undefined); };
        with_gl!(r, gl => {
            gl.uniform3f(
                loc,
                args.get(1).map(|v| v.to_f64() as f32).unwrap_or(0.0),
                args.get(2).map(|v| v.to_f64() as f32).unwrap_or(0.0),
                args.get(3).map(|v| v.to_f64() as f32).unwrap_or(0.0),
            );
            Ok(JsValue::Undefined)
        })
    })?;

    let r = registry.clone();
    iso.define_native_method(obj, "uniform4f", move |iso, _, args| {
        let Some(loc) = extract_gl_loc(iso, args.first()) else { return Ok(JsValue::Undefined); };
        with_gl!(r, gl => {
            gl.uniform4f(
                loc,
                args.get(1).map(|v| v.to_f64() as f32).unwrap_or(0.0),
                args.get(2).map(|v| v.to_f64() as f32).unwrap_or(0.0),
                args.get(3).map(|v| v.to_f64() as f32).unwrap_or(0.0),
                args.get(4).map(|v| v.to_f64() as f32).unwrap_or(1.0),
            );
            Ok(JsValue::Undefined)
        })
    })?;

    for (m, n) in [("uniform1fv", 1), ("uniform2fv", 2), ("uniform3fv", 3), ("uniform4fv", 4)] {
        let r = registry.clone();
        iso.define_native_method(obj, m, move |iso, _, args| {
            let Some(loc) = extract_gl_loc(iso, args.first()) else { return Ok(JsValue::Undefined); };
            let vals = extract_f32_slice(iso, args.get(1));
            with_gl!(r, gl => {
                match n {
                    1 => gl.uniform1fv(loc, &vals),
                    2 => gl.uniform2fv(loc, &vals),
                    3 => gl.uniform3fv(loc, &vals),
                    _ => gl.uniform4fv(loc, &vals),
                }
                Ok(JsValue::Undefined)
            })
        })?;
    }

    let r = registry.clone();
    iso.define_native_method(obj, "uniformMatrix2fv", move |iso, _, args| {
        let Some(loc) = extract_gl_loc(iso, args.first()) else { return Ok(JsValue::Undefined); };
        let transpose = args.get(1).map(|v| v.to_bool()).unwrap_or(false);
        let vals = extract_f32_slice(iso, args.get(2));
        with_gl!(r, gl => {
            gl.uniform_matrix2fv(loc, transpose, &vals);
            Ok(JsValue::Undefined)
        })
    })?;

    let r = registry.clone();
    iso.define_native_method(obj, "uniformMatrix3fv", move |iso, _, args| {
        let Some(loc) = extract_gl_loc(iso, args.first()) else { return Ok(JsValue::Undefined); };
        let transpose = args.get(1).map(|v| v.to_bool()).unwrap_or(false);
        let vals = extract_f32_slice(iso, args.get(2));
        with_gl!(r, gl => {
            gl.uniform_matrix3fv(loc, transpose, &vals);
            Ok(JsValue::Undefined)
        })
    })?;

    let r = registry.clone();
    iso.define_native_method(obj, "uniformMatrix4fv", move |iso, _, args| {
        let Some(loc) = extract_gl_loc(iso, args.first()) else { return Ok(JsValue::Undefined); };
        let transpose = args.get(1).map(|v| v.to_bool()).unwrap_or(false);
        let vals = extract_f32_slice(iso, args.get(2));
        with_gl!(r, gl => {
            gl.uniform_matrix4fv(loc, transpose, &vals);
            Ok(JsValue::Undefined)
        })
    })?;

    // ---- Draw Calls ----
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
    iso.define_native_method(obj, "drawArraysInstanced", move |_, _, args| {
        with_gl!(r, gl => {
            gl.draw_arrays_instanced(
                args.first().map(|v| v.to_u32()).unwrap_or(gl_const::TRIANGLES),
                args.get(1).map(|v| v.to_i32()).unwrap_or(0),
                args.get(2).map(|v| v.to_i32()).unwrap_or(0),
                args.get(3).map(|v| v.to_i32()).unwrap_or(1),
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
    iso.define_native_method(obj, "drawElementsInstanced", move |_, _, args| {
        with_gl!(r, gl => {
            gl.draw_elements_instanced(
                args.first().map(|v| v.to_u32()).unwrap_or(gl_const::TRIANGLES),
                args.get(1).map(|v| v.to_i32()).unwrap_or(0),
                args.get(2).map(|v| v.to_u32()).unwrap_or(gl_const::UNSIGNED_SHORT),
                args.get(3).map(|v| v.to_u32() as usize).unwrap_or(0),
                args.get(4).map(|v| v.to_i32()).unwrap_or(1),
            );
            Ok(JsValue::Undefined)
        })
    })?;

    let r = registry.clone();
    iso.define_native_method(obj, "flush", move |_, _, _| {
        with_gl!(r, gl => { gl.flush(); Ok(JsValue::Undefined) })
    })?;

    let r = registry.clone();
    iso.define_native_method(obj, "finish", move |_, _, _| {
        with_gl!(r, gl => { gl.finish(); Ok(JsValue::Undefined) })
    })?;

    let r = registry.clone();
    iso.define_native_method(obj, "getError", move |_, _, _| {
        with_gl!(r, gl => Ok(JsValue::Smi(gl.get_error() as i32)))
    })?;

    let r = registry.clone();
    iso.define_native_method(obj, "getParameter", move |iso, _, args| {
        let p = args.first().map(|v| v.to_u32()).unwrap_or(0);
        match p {
            gl_const::VENDOR | gl_const::UNMASKED_VENDOR_WEBGL => Ok(JsValue::Str("Honeycomb / Solid".into())),
            gl_const::RENDERER | gl_const::UNMASKED_RENDERER_WEBGL => Ok(JsValue::Str("Honeycomb OpenGL 4.1 Core".into())),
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
            gl_const::MAX_VIEWPORT_DIMS => {
                let dims = {
                    let mut reg = r.borrow_mut();
                    match reg.canvases.get_mut(&nid) {
                        Some(CanvasBacking::WebGl(gl)) => gl.get_parameter_vec2(p),
                        _ => [4096, 4096],
                    }
                };
                let arr = iso.heap.alloc(
                    ObjectKind::Array(vec![JsValue::Smi(dims[0]), JsValue::Smi(dims[1])]),
                    None,
                )?;
                Ok(JsValue::Object(arr))
            }
            _ => with_gl!(r, gl => Ok(JsValue::Smi(gl.get_parameter_int(p)))),
        }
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

fn wrap_gl_handle(iso: &mut Isolate, id: u32) -> Result<JsValue, V8Error> {
    if id == 0 {
        return Ok(JsValue::Null);
    }
    let o = iso.alloc_object()?;
    iso.heap.set_property(o, "__glId", JsValue::Smi(id as i32));
    Ok(JsValue::Object(o))
}

fn extract_gl_id(iso: &Isolate, val: Option<&JsValue>) -> u32 {
    match val {
        Some(JsValue::Object(oid)) => iso
            .heap
            .get_own_property(*oid, "__glId")
            .map(|v| v.to_u32())
            .unwrap_or(0),
        Some(v) if !v.is_nullish() => v.to_u32(),
        _ => 0,
    }
}

fn extract_gl_loc(iso: &Isolate, val: Option<&JsValue>) -> Option<i32> {
    match val {
        Some(JsValue::Object(oid)) => iso
            .heap
            .get_own_property(*oid, "__glLoc")
            .map(|v| v.to_i32()),
        Some(v) if !v.is_nullish() => Some(v.to_i32()),
        _ => None,
    }
}

fn flip_rgba_vertical(rgba: &mut [u8], w: usize, h: usize) {
    let row = w * 4;
    if row == 0 || h <= 1 || rgba.len() < row * h {
        return;
    }
    let mut tmp = vec![0u8; row];
    for y in 0..(h / 2) {
        let top = y * row;
        let bot = (h - 1 - y) * row;
        tmp.copy_from_slice(&rgba[top..top + row]);
        rgba.copy_within(bot..bot + row, top);
        rgba[bot..bot + row].copy_from_slice(&tmp);
    }
}

fn extract_image_source(
    iso: &Isolate,
    val: Option<&JsValue>,
    events: &Rc<RefCell<EventRegistry>>,
    registry: &Rc<RefCell<CanvasRegistry>>,
) -> Option<(u32, u32, Vec<u8>)> {
    let JsValue::Object(oid) = val? else {
        return None;
    };
    if let Some(ObjectKind::HostData { tag: 2, handle }) = iso.heap.get(*oid).map(|o| &o.kind) {
        let src_nid = *handle as NodeId;
        if let Some(img) = events.borrow().loaded_images.get(&src_nid) {
            return Some((img.width, img.height, img.rgba.clone()));
        }
        if let Some(backing) = registry.borrow_mut().canvases.get_mut(&src_nid) {
            match backing {
                CanvasBacking::WebGl(gl) => {
                    let img = gl.read_image();
                    return Some((img.width, img.height, img.rgba));
                }
                CanvasBacking::Canvas2d { surface, .. } => {
                    return Some((surface.width, surface.height, surface.pixels.clone()));
                }
            }
        }
    }
    None
}

fn elem_byte_size(iso: &Isolate, val: Option<&JsValue>) -> usize {
    if let Some(JsValue::Object(oid)) = val {
        if let Some(ObjectKind::TypedArray { kind, .. }) = iso.heap.get(*oid).map(|o| &o.kind) {
            return kind.bytes_per_element();
        }
    }
    1
}

fn extract_i32_slice(iso: &Isolate, val: Option<&JsValue>) -> Vec<i32> {
    let Some(JsValue::Object(oid)) = val else {
        return Vec::new();
    };
    match iso.heap.get(*oid).map(|o| &o.kind) {
        Some(ObjectKind::Array(elems)) => elems.iter().map(|v| v.to_i32()).collect(),
        Some(ObjectKind::TypedArray {
            kind,
            buffer,
            byte_offset,
            length,
        }) => {
            if let Some(ObjectKind::ArrayBuffer(buf)) = iso.heap.get(*buffer).map(|o| &o.kind) {
                let bytes = buf.borrow();
                (0..*length)
                    .map(|i| kind.read(&bytes, *byte_offset, i).to_i32())
                    .collect()
            } else {
                Vec::new()
            }
        }
        _ => Vec::new(),
    }
}

fn extract_f32_slice(iso: &Isolate, val: Option<&JsValue>) -> Vec<f32> {
    let Some(JsValue::Object(oid)) = val else {
        return Vec::new();
    };
    match iso.heap.get(*oid).map(|o| &o.kind) {
        Some(ObjectKind::Array(elems)) => elems.iter().map(|v| v.to_f64() as f32).collect(),
        Some(ObjectKind::TypedArray {
            kind,
            buffer,
            byte_offset,
            length,
        }) => {
            if let Some(ObjectKind::ArrayBuffer(buf)) = iso.heap.get(*buffer).map(|o| &o.kind) {
                let bytes = buf.borrow();
                (0..*length)
                    .map(|i| kind.read(&bytes, *byte_offset, i).to_f64() as f32)
                    .collect()
            } else {
                Vec::new()
            }
        }
        _ => Vec::new(),
    }
}

fn extract_typed_array_bytes(iso: &Isolate, val: Option<&JsValue>) -> Vec<u8> {
    let Some(JsValue::Object(oid)) = val else {
        return Vec::new();
    };
    match iso.heap.get(*oid).map(|o| &o.kind) {
        Some(ObjectKind::ArrayBuffer(buf)) => buf.borrow().clone(),
        Some(ObjectKind::TypedArray {
            kind,
            buffer,
            byte_offset,
            length,
        }) => {
            let byte_len = *length * kind.bytes_per_element();
            if let Some(ObjectKind::ArrayBuffer(buf)) = iso.heap.get(*buffer).map(|o| &o.kind) {
                let bytes = buf.borrow();
                let end = (*byte_offset + byte_len).min(bytes.len());
                if *byte_offset <= end {
                    return bytes[*byte_offset..end].to_vec();
                }
            }
            Vec::new()
        }
        Some(ObjectKind::DataView {
            buffer,
            byte_offset,
            byte_length,
        }) => {
            if let Some(ObjectKind::ArrayBuffer(buf)) = iso.heap.get(*buffer).map(|o| &o.kind) {
                let bytes = buf.borrow();
                let end = (*byte_offset + *byte_length).min(bytes.len());
                if *byte_offset <= end {
                    return bytes[*byte_offset..end].to_vec();
                }
            }
            Vec::new()
        }
        Some(ObjectKind::Array(elems)) => elems
            .iter()
            .flat_map(|v| (v.to_f64() as f32).to_ne_bytes())
            .collect(),
        _ => Vec::new(),
    }
}
