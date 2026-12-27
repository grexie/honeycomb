//! Hardware-accelerated WebGL 1.0 / WebGL 2.0 GPU context for `honeycomb-skia` (zero external crates).
//!
//! On macOS, links directly against Apple's native `OpenGL.framework` (`CGLCreateContext` with
//! OpenGL 4.1 Core Profile + offscreen RGBA8/Depth24Stencil8 FBO + GLSL ES 1.00/3.00 -> GLSL 410
//! Core translator + full WebGL2 textures/VAOs/FBOs/instancing/MRT + `glReadPixels` -> [`SkImage`]).
//! On WASI / headless Linux targets, provides a portable software-backed fallback.

use crate::canvas::SkImage;

/// GL constants matching the W3C WebGL 1.0 / 2.0 specification.
pub mod gl_const {
    pub const DEPTH_BUFFER_BIT: u32 = 0x0000_0100;
    pub const STENCIL_BUFFER_BIT: u32 = 0x0000_0400;
    pub const COLOR_BUFFER_BIT: u32 = 0x0000_4000;

    pub const POINTS: u32 = 0x0000;
    pub const LINES: u32 = 0x0001;
    pub const LINE_LOOP: u32 = 0x0002;
    pub const LINE_STRIP: u32 = 0x0003;
    pub const TRIANGLES: u32 = 0x0004;
    pub const TRIANGLE_STRIP: u32 = 0x0005;
    pub const TRIANGLE_FAN: u32 = 0x0006;

    pub const ZERO: u32 = 0;
    pub const ONE: u32 = 1;
    pub const SRC_ALPHA: u32 = 0x0302;
    pub const ONE_MINUS_SRC_ALPHA: u32 = 0x0303;

    pub const CULL_FACE: u32 = 0x0B44;
    pub const DEPTH_TEST: u32 = 0x0B71;
    pub const BLEND: u32 = 0x0BE2;
    pub const SCISSOR_TEST: u32 = 0x0C11;

    pub const UNSIGNED_BYTE: u32 = 0x1401;
    pub const UNSIGNED_SHORT: u32 = 0x1403;
    pub const UNSIGNED_INT: u32 = 0x1405;
    pub const FLOAT: u32 = 0x1406;
    pub const HALF_FLOAT: u32 = 0x140B;
    pub const HALF_FLOAT_OES: u32 = 0x8D61;

    pub const RGBA: u32 = 0x1908;
    pub const RGBA8: u32 = 0x8058;
    pub const DEPTH24_STENCIL8: u32 = 0x88F0;

    pub const TEXTURE_2D: u32 = 0x0DE1;
    pub const TEXTURE_MAG_FILTER: u32 = 0x2800;
    pub const TEXTURE_MIN_FILTER: u32 = 0x2801;
    pub const TEXTURE_WRAP_S: u32 = 0x2802;
    pub const TEXTURE_WRAP_T: u32 = 0x2803;
    pub const NEAREST: u32 = 0x2600;
    pub const LINEAR: u32 = 0x2601;
    pub const CLAMP_TO_EDGE: u32 = 0x812F;

    pub const ARRAY_BUFFER: u32 = 0x8892;
    pub const ELEMENT_ARRAY_BUFFER: u32 = 0x8893;
    pub const STATIC_DRAW: u32 = 0x88E4;
    pub const DYNAMIC_DRAW: u32 = 0x88E8;

    pub const FRAGMENT_SHADER: u32 = 0x8B30;
    pub const VERTEX_SHADER: u32 = 0x8B31;
    pub const COMPILE_STATUS: u32 = 0x8B81;
    pub const LINK_STATUS: u32 = 0x8B82;

    pub const FRAMEBUFFER: u32 = 0x8D40;
    pub const READ_FRAMEBUFFER: u32 = 0x8CA8;
    pub const DRAW_FRAMEBUFFER: u32 = 0x8CA9;
    pub const RENDERBUFFER: u32 = 0x8D41;
    pub const COLOR_ATTACHMENT0: u32 = 0x8CE0;
    pub const DEPTH_STENCIL_ATTACHMENT: u32 = 0x821A;
    pub const FRAMEBUFFER_COMPLETE: u32 = 0x8CD5;

    pub const UNPACK_FLIP_Y_WEBGL: u32 = 0x9240;
    pub const UNPACK_PREMULTIPLY_ALPHA_WEBGL: u32 = 0x9241;
    pub const UNPACK_COLORSPACE_CONVERSION_WEBGL: u32 = 0x9243;

    pub const VENDOR: u32 = 0x1F00;
    pub const RENDERER: u32 = 0x1F01;
    pub const VERSION: u32 = 0x1F02;
    pub const SHADING_LANGUAGE_VERSION: u32 = 0x8B8C;
    pub const UNMASKED_VENDOR_WEBGL: u32 = 0x9245;
    pub const UNMASKED_RENDERER_WEBGL: u32 = 0x9246;
    pub const MAX_TEXTURE_SIZE: u32 = 0x0D33;
    pub const MAX_VERTEX_ATTRIBS: u32 = 0x8869;
    pub const MAX_COMBINED_TEXTURE_IMAGE_UNITS: u32 = 0x8B4D;
    pub const MAX_TEXTURE_IMAGE_UNITS: u32 = 0x8872;
    pub const MAX_VERTEX_TEXTURE_IMAGE_UNITS: u32 = 0x8B4C;
    pub const MAX_VARYING_VECTORS: u32 = 0x8DFC;
    pub const MAX_VERTEX_UNIFORM_VECTORS: u32 = 0x8DFB;
    pub const MAX_FRAGMENT_UNIFORM_VECTORS: u32 = 0x8DFD;
    pub const MAX_CUBE_MAP_TEXTURE_SIZE: u32 = 0x851C;
    pub const MAX_RENDERBUFFER_SIZE: u32 = 0x84E8;
    pub const MAX_VIEWPORT_DIMS: u32 = 0x0D3A;
    pub const MAX_SAMPLES: u32 = 0x8D57;
    pub const MAX_TEXTURE_MAX_ANISOTROPY_EXT: u32 = 0x84FF;
    pub const TEXTURE_MAX_ANISOTROPY_EXT: u32 = 0x84FE;
}

/// Active uniform or attribute metadata returned by `getActiveUniform` / `getActiveAttrib`.
#[derive(Debug, Clone)]
pub struct ActiveInfo {
    pub name: String,
    pub size: i32,
    pub kind: u32,
}

/// Translates WebGL GLSL ES 1.00 / 3.00 shaders into macOS OpenGL 4.1 Core Profile GLSL.
pub fn translate_glsl_es_to_core(src: &str, is_fragment: bool) -> String {
    let trimmed = src.trim_start();
    if let Some(rest) = trimmed.strip_prefix("#version 300 es") {
        let mut out = String::from("#version 410 core\n");
        let cleaned = strip_precision_decls(rest);
        for line in cleaned.lines() {
            let l = line.trim();
            if l.starts_with("#extension ")
                && (l.contains("GL_OES_") || l.contains("GL_EXT_") || l.contains("GL_WEBGL_"))
            {
                continue;
            }
            out.push_str(line);
            out.push('\n');
        }
        return out;
    }

    // GLSL ES 1.00 -> GLSL 410 core
    let mut out = String::from("#version 410 core\n");
    if is_fragment {
        out.push_str("out vec4 _hc_fragColor;\n");
    }
    let cleaned = strip_precision_decls(trimmed);
    for line in cleaned.lines() {
        let l = line.trim();
        if l.starts_with("#version")
            || (l.starts_with("#extension ")
                && (l.contains("GL_OES_") || l.contains("GL_EXT_") || l.contains("GL_WEBGL_")))
        {
            continue;
        }
        let mut s = line.to_string();
        if !is_fragment {
            s = replace_word(&s, "attribute", "in");
            s = replace_word(&s, "varying", "out");
        } else {
            s = replace_word(&s, "varying", "in");
            s = replace_word(&s, "gl_FragColor", "_hc_fragColor");
            s = replace_word(&s, "texture2D", "texture");
            s = replace_word(&s, "texture2DProj", "textureProj");
            s = replace_word(&s, "texture2DLodEXT", "textureLod");
            s = replace_word(&s, "textureCube", "texture");
            s = replace_word(&s, "textureCubeLodEXT", "textureLod");
        }
        s = replace_word(&s, "highp", "");
        s = replace_word(&s, "mediump", "");
        s = replace_word(&s, "lowp", "");
        out.push_str(&s);
        out.push('\n');
    }
    out
}

fn strip_precision_decls(src: &str) -> String {
    let mut out = String::with_capacity(src.len());
    for line in src.lines() {
        let trimmed = line.trim_start();
        if trimmed.starts_with("precision ") && trimmed.contains(';') {
            if let Some(idx) = trimmed.find(';') {
                let tail = trimmed[idx + 1..].trim();
                if !tail.is_empty() {
                    out.push_str(tail);
                    out.push('\n');
                }
                continue;
            }
        }
        out.push_str(line);
        out.push('\n');
    }
    out
}

fn replace_word(src: &str, word: &str, replacement: &str) -> String {
    let mut out = String::with_capacity(src.len());
    let b = src.as_bytes();
    let wb = word.as_bytes();
    let mut i = 0;
    while i < b.len() {
        if i + wb.len() <= b.len() && &b[i..i + wb.len()] == wb {
            let prev_ok = i == 0 || !(b[i - 1].is_ascii_alphanumeric() || b[i - 1] == b'_');
            let next_ok = i + wb.len() == b.len()
                || !(b[i + wb.len()].is_ascii_alphanumeric() || b[i + wb.len()] == b'_');
            if prev_ok && next_ok {
                out.push_str(replacement);
                i += wb.len();
                continue;
            }
        }
        out.push(b[i] as char);
        i += 1;
    }
    out
}

/// Normalize WebGL1/2 pixel type constants for OpenGL 4.1 Core.
fn normalize_gl_type(ty: u32) -> u32 {
    if ty == gl_const::HALF_FLOAT_OES {
        gl_const::HALF_FLOAT
    } else {
        ty
    }
}

/// Normalize WebGL1/2 texture internalFormat/format pairs for OpenGL 4.1 Core.
fn normalize_tex_formats(internal_fmt: i32, fmt: u32, ty: u32) -> (i32, u32, u32) {
    let ty = normalize_gl_type(ty);
    // OpenGL 4.1 Core requires sized internal formats for float/half-float textures or unsized RGBA/RGB.
    let ifmt = match (internal_fmt as u32, ty) {
        (0x1908, 0x1406) => 0x8814, // RGBA + FLOAT -> RGBA32F
        (0x1908, 0x140B) => 0x881A, // RGBA + HALF_FLOAT -> RGBA16F
        (0x1907, 0x1406) => 0x8815, // RGB + FLOAT -> RGB32F
        (0x1907, 0x140B) => 0x881B, // RGB + HALF_FLOAT -> RGB16F
        (0x1909, _) => 0x8229,      // LUMINANCE -> R8
        (0x190A, _) => 0x822B,      // LUMINANCE_ALPHA -> RG8
        (0x1906, _) => 0x8229,      // ALPHA -> R8
        _ => internal_fmt,
    };
    let fmt = match fmt {
        0x1909 | 0x1906 => 0x1903, // LUMINANCE / ALPHA -> RED
        0x190A => 0x8227,          // LUMINANCE_ALPHA -> RG
        other => other,
    };
    (ifmt, fmt, ty)
}

/// Hardware-backed WebGL 1.0 / 2.0 rendering context.
pub struct WebGlContext {
    pub width: u32,
    pub height: u32,
    pub is_webgl2: bool,
    pub dirty: bool,
    pub unpack_flip_y: bool,
    pub unpack_premultiply_alpha: bool,
    clear_rgba: [f32; 4],
    pub dbg_draws: u32,
    pub dbg_clears: u32,
    pub dbg_programs: u32,
    pub dbg_textures: u32,
    pub dbg_last_vp: [i32; 4],
    #[cfg(target_os = "macos")]
    inner: Option<macos_cgl::CglState>,
}

impl WebGlContext {
    pub fn new(width: u32, height: u32, is_webgl2: bool) -> Result<Self, String> {
        let w = width.clamp(1, 4096);
        let h = height.clamp(1, 4096);
        #[cfg(target_os = "macos")]
        {
            let inner = macos_cgl::CglState::new(w, h)?;
            return Ok(Self {
                width: w,
                height: h,
                is_webgl2,
                dirty: true,
                unpack_flip_y: false,
                unpack_premultiply_alpha: false,
                clear_rgba: [0.0, 0.0, 0.0, 0.0],
                dbg_draws: 0,
                dbg_clears: 0,
                dbg_programs: 0,
                dbg_textures: 0,
                dbg_last_vp: [0, 0, w as i32, h as i32],
                inner: Some(inner),
            });
        }
        #[cfg(not(target_os = "macos"))]
        {
            Ok(Self {
                width: w,
                height: h,
                is_webgl2,
                dirty: true,
                unpack_flip_y: false,
                unpack_premultiply_alpha: false,
                clear_rgba: [0.0, 0.0, 0.0, 0.0],
                dbg_draws: 0,
                dbg_clears: 0,
                dbg_programs: 0,
                dbg_textures: 0,
                dbg_last_vp: [0, 0, w as i32, h as i32],
            })
        }
    }

    pub fn resize(&mut self, width: u32, height: u32) {
        let w = width.clamp(1, 4096);
        let h = height.clamp(1, 4096);
        if self.width == w && self.height == h {
            return;
        }
        self.width = w;
        self.height = h;
        self.dirty = true;
        #[cfg(target_os = "macos")]
        if let Some(ref mut c) = self.inner {
            c.resize(w, h);
        }
    }

    pub fn viewport(&mut self, x: i32, y: i32, w: i32, h: i32) {
        self.dbg_last_vp = [x, y, w, h];
        #[cfg(target_os = "macos")]
        if let Some(ref c) = self.inner {
            c.make_current();
            unsafe { macos_cgl::glViewport(x, y, w, h) };
        }
        let _ = (x, y, w, h);
    }

    pub fn scissor(&mut self, x: i32, y: i32, w: i32, h: i32) {
        #[cfg(target_os = "macos")]
        if let Some(ref c) = self.inner {
            c.make_current();
            unsafe { macos_cgl::glScissor(x, y, w, h) };
        }
        let _ = (x, y, w, h);
    }

    pub fn clear_color(&mut self, r: f32, g: f32, b: f32, a: f32) {
        self.clear_rgba = [r, g, b, a];
        #[cfg(target_os = "macos")]
        if let Some(ref c) = self.inner {
            c.make_current();
            unsafe { macos_cgl::glClearColor(r, g, b, a) };
        }
    }

    pub fn clear_depth(&mut self, d: f64) {
        #[cfg(target_os = "macos")]
        if let Some(ref c) = self.inner {
            c.make_current();
            unsafe { macos_cgl::glClearDepth(d) };
        }
        let _ = d;
    }

    pub fn clear_stencil(&mut self, s: i32) {
        #[cfg(target_os = "macos")]
        if let Some(ref c) = self.inner {
            c.make_current();
            unsafe { macos_cgl::glClearStencil(s) };
        }
        let _ = s;
    }

    pub fn clear(&mut self, mask: u32) {
        self.dirty = true;
        self.dbg_clears += 1;
        #[cfg(target_os = "macos")]
        if let Some(ref c) = self.inner {
            c.make_current();
            unsafe { macos_cgl::glClear(mask) };
        }
        let _ = mask;
    }

    pub fn color_mask(&mut self, r: bool, g: bool, b: bool, a: bool) {
        #[cfg(target_os = "macos")]
        if let Some(ref c) = self.inner {
            c.make_current();
            unsafe {
                macos_cgl::glColorMask(r as u8, g as u8, b as u8, a as u8);
            }
        }
        let _ = (r, g, b, a);
    }

    pub fn enable(&mut self, cap: u32) {
        #[cfg(target_os = "macos")]
        if let Some(ref c) = self.inner {
            c.make_current();
            unsafe { macos_cgl::glEnable(cap) };
        }
        let _ = cap;
    }

    pub fn disable(&mut self, cap: u32) {
        #[cfg(target_os = "macos")]
        if let Some(ref c) = self.inner {
            c.make_current();
            unsafe { macos_cgl::glDisable(cap) };
        }
        let _ = cap;
    }

    pub fn cull_face(&mut self, mode: u32) {
        #[cfg(target_os = "macos")]
        if let Some(ref c) = self.inner {
            c.make_current();
            unsafe { macos_cgl::glCullFace(mode) };
        }
        let _ = mode;
    }

    pub fn front_face(&mut self, mode: u32) {
        #[cfg(target_os = "macos")]
        if let Some(ref c) = self.inner {
            c.make_current();
            unsafe { macos_cgl::glFrontFace(mode) };
        }
        let _ = mode;
    }

    pub fn polygon_offset(&mut self, factor: f32, units: f32) {
        #[cfg(target_os = "macos")]
        if let Some(ref c) = self.inner {
            c.make_current();
            unsafe { macos_cgl::glPolygonOffset(factor, units) };
        }
        let _ = (factor, units);
    }

    pub fn line_width(&mut self, width: f32) {
        #[cfg(target_os = "macos")]
        if let Some(ref c) = self.inner {
            c.make_current();
            unsafe { macos_cgl::glLineWidth(width.clamp(1.0, 1.0)) };
        }
        let _ = width;
    }

    pub fn blend_func(&mut self, sfactor: u32, dfactor: u32) {
        #[cfg(target_os = "macos")]
        if let Some(ref c) = self.inner {
            c.make_current();
            unsafe { macos_cgl::glBlendFunc(sfactor, dfactor) };
        }
        let _ = (sfactor, dfactor);
    }

    pub fn blend_func_separate(&mut self, src_rgb: u32, dst_rgb: u32, src_a: u32, dst_a: u32) {
        #[cfg(target_os = "macos")]
        if let Some(ref c) = self.inner {
            c.make_current();
            unsafe { macos_cgl::glBlendFuncSeparate(src_rgb, dst_rgb, src_a, dst_a) };
        }
        let _ = (src_rgb, dst_rgb, src_a, dst_a);
    }

    pub fn blend_equation(&mut self, mode: u32) {
        #[cfg(target_os = "macos")]
        if let Some(ref c) = self.inner {
            c.make_current();
            unsafe { macos_cgl::glBlendEquation(mode) };
        }
        let _ = mode;
    }

    pub fn blend_equation_separate(&mut self, rgb: u32, alpha: u32) {
        #[cfg(target_os = "macos")]
        if let Some(ref c) = self.inner {
            c.make_current();
            unsafe { macos_cgl::glBlendEquationSeparate(rgb, alpha) };
        }
        let _ = (rgb, alpha);
    }

    pub fn blend_color(&mut self, r: f32, g: f32, b: f32, a: f32) {
        #[cfg(target_os = "macos")]
        if let Some(ref c) = self.inner {
            c.make_current();
            unsafe { macos_cgl::glBlendColor(r, g, b, a) };
        }
        let _ = (r, g, b, a);
    }

    pub fn depth_func(&mut self, func: u32) {
        #[cfg(target_os = "macos")]
        if let Some(ref c) = self.inner {
            c.make_current();
            unsafe { macos_cgl::glDepthFunc(func) };
        }
        let _ = func;
    }

    pub fn depth_mask(&mut self, flag: bool) {
        #[cfg(target_os = "macos")]
        if let Some(ref c) = self.inner {
            c.make_current();
            unsafe { macos_cgl::glDepthMask(flag as u8) };
        }
        let _ = flag;
    }

    pub fn stencil_mask(&mut self, mask: u32) {
        #[cfg(target_os = "macos")]
        if let Some(ref c) = self.inner {
            c.make_current();
            unsafe { macos_cgl::glStencilMask(mask) };
        }
        let _ = mask;
    }

    pub fn stencil_func(&mut self, func: u32, r: i32, mask: u32) {
        #[cfg(target_os = "macos")]
        if let Some(ref c) = self.inner {
            c.make_current();
            unsafe { macos_cgl::glStencilFunc(func, r, mask) };
        }
        let _ = (func, r, mask);
    }

    pub fn stencil_op(&mut self, fail: u32, zfail: u32, zpass: u32) {
        #[cfg(target_os = "macos")]
        if let Some(ref c) = self.inner {
            c.make_current();
            unsafe { macos_cgl::glStencilOp(fail, zfail, zpass) };
        }
        let _ = (fail, zfail, zpass);
    }

    pub fn pixel_storei(&mut self, pname: u32, param: i32) {
        match pname {
            gl_const::UNPACK_FLIP_Y_WEBGL => {
                self.unpack_flip_y = param != 0;
                return;
            }
            gl_const::UNPACK_PREMULTIPLY_ALPHA_WEBGL => {
                self.unpack_premultiply_alpha = param != 0;
                return;
            }
            gl_const::UNPACK_COLORSPACE_CONVERSION_WEBGL => return,
            _ => {}
        }
        #[cfg(target_os = "macos")]
        if let Some(ref c) = self.inner {
            c.make_current();
            unsafe { macos_cgl::glPixelStorei(pname, param) };
        }
        let _ = (pname, param);
    }

    // ---- Shaders & Programs ----

    pub fn create_shader(&mut self, shader_type: u32) -> u32 {
        #[cfg(target_os = "macos")]
        if let Some(ref c) = self.inner {
            c.make_current();
            return unsafe { macos_cgl::glCreateShader(shader_type) };
        }
        let _ = shader_type;
        1
    }

    pub fn delete_shader(&mut self, shader: u32) {
        #[cfg(target_os = "macos")]
        if let Some(ref c) = self.inner {
            c.make_current();
            unsafe { macos_cgl::glDeleteShader(shader) };
        }
        let _ = shader;
    }

    pub fn shader_source(&mut self, shader: u32, source: &str, is_fragment: bool) {
        #[cfg(target_os = "macos")]
        if let Some(ref c) = self.inner {
            c.make_current();
            let translated = translate_glsl_es_to_core(source, is_fragment);
            let ptr = translated.as_ptr() as *const i8;
            let len = translated.len() as i32;
            unsafe { macos_cgl::glShaderSource(shader, 1, &ptr, &len) };
        }
        let _ = (shader, source, is_fragment);
    }

    pub fn get_shader_source(&mut self, shader: u32) -> String {
        #[cfg(target_os = "macos")]
        if let Some(ref c) = self.inner {
            c.make_current();
            let mut len = 0i32;
            unsafe { macos_cgl::glGetShaderiv(shader, 0x8B88, &mut len) };
            if len > 0 {
                let mut buf = vec![0u8; len as usize + 1];
                let mut out_len = 0i32;
                unsafe {
                    macos_cgl::glGetShaderSource(shader, buf.len() as i32, &mut out_len, buf.as_mut_ptr() as *mut i8);
                }
                buf.truncate(out_len.max(0) as usize);
                return String::from_utf8_lossy(&buf).into_owned();
            }
        }
        let _ = shader;
        String::new()
    }

    pub fn compile_shader(&mut self, shader: u32) {
        #[cfg(target_os = "macos")]
        if let Some(ref c) = self.inner {
            c.make_current();
            unsafe { macos_cgl::glCompileShader(shader) };
            if std::env::var("HONEYCOMB_DEBUG_JS").is_ok() {
                let mut ok = 0i32;
                unsafe { macos_cgl::glGetShaderiv(shader, gl_const::COMPILE_STATUS, &mut ok) };
                if ok == 0 {
                    let log = self.get_shader_info_log(shader);
                    eprintln!("[gl shader {shader} compile err] {log}");
                }
            }
        }
        let _ = shader;
    }

    pub fn get_shader_parameter(&mut self, shader: u32, pname: u32) -> i32 {
        #[cfg(target_os = "macos")]
        if let Some(ref c) = self.inner {
            c.make_current();
            let mut val = 0i32;
            unsafe { macos_cgl::glGetShaderiv(shader, pname, &mut val) };
            return val;
        }
        let _ = (shader, pname);
        1
    }

    pub fn get_shader_info_log(&mut self, shader: u32) -> String {
        #[cfg(target_os = "macos")]
        if let Some(ref c) = self.inner {
            c.make_current();
            let mut buf = vec![0u8; 4096];
            let mut len = 0i32;
            unsafe {
                macos_cgl::glGetShaderInfoLog(shader, buf.len() as i32, &mut len, buf.as_mut_ptr() as *mut i8);
            }
            buf.truncate(len.max(0) as usize);
            return String::from_utf8_lossy(&buf).into_owned();
        }
        let _ = shader;
        String::new()
    }

    pub fn create_program(&mut self) -> u32 {
        self.dbg_programs += 1;
        #[cfg(target_os = "macos")]
        if let Some(ref c) = self.inner {
            c.make_current();
            return unsafe { macos_cgl::glCreateProgram() };
        }
        1
    }

    pub fn delete_program(&mut self, program: u32) {
        #[cfg(target_os = "macos")]
        if let Some(ref c) = self.inner {
            c.make_current();
            unsafe { macos_cgl::glDeleteProgram(program) };
        }
        let _ = program;
    }

    pub fn attach_shader(&mut self, program: u32, shader: u32) {
        #[cfg(target_os = "macos")]
        if let Some(ref c) = self.inner {
            c.make_current();
            unsafe { macos_cgl::glAttachShader(program, shader) };
        }
        let _ = (program, shader);
    }

    pub fn detach_shader(&mut self, program: u32, shader: u32) {
        #[cfg(target_os = "macos")]
        if let Some(ref c) = self.inner {
            c.make_current();
            unsafe { macos_cgl::glDetachShader(program, shader) };
        }
        let _ = (program, shader);
    }

    pub fn bind_attrib_location(&mut self, program: u32, index: u32, name: &str) {
        #[cfg(target_os = "macos")]
        if let Some(ref c) = self.inner {
            c.make_current();
            if let Ok(cs) = std::ffi::CString::new(name) {
                unsafe { macos_cgl::glBindAttribLocation(program, index, cs.as_ptr()) };
            }
        }
        let _ = (program, index, name);
    }

    pub fn link_program(&mut self, program: u32) {
        #[cfg(target_os = "macos")]
        if let Some(ref c) = self.inner {
            c.make_current();
            unsafe { macos_cgl::glLinkProgram(program) };
            if std::env::var("HONEYCOMB_DEBUG_JS").is_ok() {
                let mut ok = 0i32;
                unsafe { macos_cgl::glGetProgramiv(program, gl_const::LINK_STATUS, &mut ok) };
                if ok == 0 {
                    let log = self.get_program_info_log(program);
                    eprintln!("[gl program {program} link err] {log}");
                }
            }
        }
        let _ = program;
    }

    pub fn get_program_parameter(&mut self, program: u32, pname: u32) -> i32 {
        #[cfg(target_os = "macos")]
        if let Some(ref c) = self.inner {
            c.make_current();
            let mut val = 0i32;
            unsafe { macos_cgl::glGetProgramiv(program, pname, &mut val) };
            return val;
        }
        let _ = (program, pname);
        1
    }

    pub fn get_program_info_log(&mut self, program: u32) -> String {
        #[cfg(target_os = "macos")]
        if let Some(ref c) = self.inner {
            c.make_current();
            let mut buf = vec![0u8; 4096];
            let mut len = 0i32;
            unsafe {
                macos_cgl::glGetProgramInfoLog(program, buf.len() as i32, &mut len, buf.as_mut_ptr() as *mut i8);
            }
            buf.truncate(len.max(0) as usize);
            return String::from_utf8_lossy(&buf).into_owned();
        }
        let _ = program;
        String::new()
    }

    pub fn use_program(&mut self, program: u32) {
        #[cfg(target_os = "macos")]
        if let Some(ref c) = self.inner {
            c.make_current();
            unsafe { macos_cgl::glUseProgram(program) };
        }
        let _ = program;
    }

    pub fn get_active_uniform(&mut self, program: u32, index: u32) -> Option<ActiveInfo> {
        #[cfg(target_os = "macos")]
        if let Some(ref c) = self.inner {
            c.make_current();
            let mut name_buf = vec![0u8; 256];
            let mut len = 0i32;
            let mut size = 0i32;
            let mut kind = 0u32;
            unsafe {
                macos_cgl::glGetActiveUniform(
                    program,
                    index,
                    name_buf.len() as i32,
                    &mut len,
                    &mut size,
                    &mut kind,
                    name_buf.as_mut_ptr() as *mut i8,
                );
            }
            if len > 0 {
                name_buf.truncate(len as usize);
                return Some(ActiveInfo {
                    name: String::from_utf8_lossy(&name_buf).into_owned(),
                    size,
                    kind,
                });
            }
        }
        let _ = (program, index);
        None
    }

    pub fn get_active_attrib(&mut self, program: u32, index: u32) -> Option<ActiveInfo> {
        #[cfg(target_os = "macos")]
        if let Some(ref c) = self.inner {
            c.make_current();
            let mut name_buf = vec![0u8; 256];
            let mut len = 0i32;
            let mut size = 0i32;
            let mut kind = 0u32;
            unsafe {
                macos_cgl::glGetActiveAttrib(
                    program,
                    index,
                    name_buf.len() as i32,
                    &mut len,
                    &mut size,
                    &mut kind,
                    name_buf.as_mut_ptr() as *mut i8,
                );
            }
            if len > 0 {
                name_buf.truncate(len as usize);
                return Some(ActiveInfo {
                    name: String::from_utf8_lossy(&name_buf).into_owned(),
                    size,
                    kind,
                });
            }
        }
        let _ = (program, index);
        None
    }

    pub fn get_uniform_block_index(&mut self, program: u32, name: &str) -> u32 {
        #[cfg(target_os = "macos")]
        if let Some(ref c) = self.inner {
            c.make_current();
            if let Ok(cs) = std::ffi::CString::new(name) {
                return unsafe { macos_cgl::glGetUniformBlockIndex(program, cs.as_ptr()) };
            }
        }
        let _ = (program, name);
        0xFFFF_FFFF
    }

    pub fn uniform_block_binding(&mut self, program: u32, block_index: u32, binding: u32) {
        #[cfg(target_os = "macos")]
        if let Some(ref c) = self.inner {
            c.make_current();
            unsafe { macos_cgl::glUniformBlockBinding(program, block_index, binding) };
        }
        let _ = (program, block_index, binding);
    }

    // ---- Buffers & VAOs ----

    pub fn create_buffer(&mut self) -> u32 {
        #[cfg(target_os = "macos")]
        if let Some(ref c) = self.inner {
            c.make_current();
            let mut id = 0u32;
            unsafe { macos_cgl::glGenBuffers(1, &mut id) };
            return id;
        }
        1
    }

    pub fn delete_buffer(&mut self, buf: u32) {
        #[cfg(target_os = "macos")]
        if let Some(ref c) = self.inner {
            c.make_current();
            unsafe { macos_cgl::glDeleteBuffers(1, &buf) };
        }
        let _ = buf;
    }

    pub fn bind_buffer(&mut self, target: u32, buffer: u32) {
        #[cfg(target_os = "macos")]
        if let Some(ref c) = self.inner {
            c.make_current();
            unsafe { macos_cgl::glBindBuffer(target, buffer) };
        }
        let _ = (target, buffer);
    }

    pub fn bind_buffer_base(&mut self, target: u32, index: u32, buffer: u32) {
        #[cfg(target_os = "macos")]
        if let Some(ref c) = self.inner {
            c.make_current();
            unsafe { macos_cgl::glBindBufferBase(target, index, buffer) };
        }
        let _ = (target, index, buffer);
    }

    pub fn buffer_data_bytes(&mut self, target: u32, bytes: &[u8], usage: u32) {
        #[cfg(target_os = "macos")]
        if let Some(ref c) = self.inner {
            c.make_current();
            unsafe {
                macos_cgl::glBufferData(
                    target,
                    bytes.len() as isize,
                    bytes.as_ptr() as *const std::ffi::c_void,
                    usage,
                );
            }
        }
        let _ = (target, bytes, usage);
    }

    pub fn buffer_data_size(&mut self, target: u32, size: isize, usage: u32) {
        #[cfg(target_os = "macos")]
        if let Some(ref c) = self.inner {
            c.make_current();
            unsafe {
                macos_cgl::glBufferData(target, size, std::ptr::null(), usage);
            }
        }
        let _ = (target, size, usage);
    }

    pub fn buffer_sub_data(&mut self, target: u32, offset: isize, bytes: &[u8]) {
        #[cfg(target_os = "macos")]
        if let Some(ref c) = self.inner {
            c.make_current();
            unsafe {
                macos_cgl::glBufferSubData(
                    target,
                    offset,
                    bytes.len() as isize,
                    bytes.as_ptr() as *const std::ffi::c_void,
                );
            }
        }
        let _ = (target, offset, bytes);
    }

    pub fn create_vertex_array(&mut self) -> u32 {
        #[cfg(target_os = "macos")]
        if let Some(ref c) = self.inner {
            c.make_current();
            let mut id = 0u32;
            unsafe { macos_cgl::glGenVertexArrays(1, &mut id) };
            return id;
        }
        1
    }

    pub fn delete_vertex_array(&mut self, vao: u32) {
        #[cfg(target_os = "macos")]
        if let Some(ref c) = self.inner {
            c.make_current();
            unsafe { macos_cgl::glDeleteVertexArrays(1, &vao) };
        }
        let _ = vao;
    }

    pub fn bind_vertex_array(&mut self, vao: u32) {
        #[cfg(target_os = "macos")]
        if let Some(ref c) = self.inner {
            c.make_current();
            let actual = if vao == 0 { c.default_vao } else { vao };
            unsafe { macos_cgl::glBindVertexArray(actual) };
        }
        let _ = vao;
    }

    pub fn get_attrib_location(&mut self, program: u32, name: &str) -> i32 {
        #[cfg(target_os = "macos")]
        if let Some(ref c) = self.inner {
            c.make_current();
            if let Ok(cs) = std::ffi::CString::new(name) {
                return unsafe { macos_cgl::glGetAttribLocation(program, cs.as_ptr()) };
            }
        }
        let _ = (program, name);
        -1
    }

    pub fn get_uniform_location(&mut self, program: u32, name: &str) -> i32 {
        #[cfg(target_os = "macos")]
        if let Some(ref c) = self.inner {
            c.make_current();
            if let Ok(cs) = std::ffi::CString::new(name) {
                return unsafe { macos_cgl::glGetUniformLocation(program, cs.as_ptr()) };
            }
        }
        let _ = (program, name);
        -1
    }

    pub fn enable_vertex_attrib_array(&mut self, idx: u32) {
        #[cfg(target_os = "macos")]
        if let Some(ref c) = self.inner {
            c.make_current();
            unsafe { macos_cgl::glEnableVertexAttribArray(idx) };
        }
        let _ = idx;
    }

    pub fn disable_vertex_attrib_array(&mut self, idx: u32) {
        #[cfg(target_os = "macos")]
        if let Some(ref c) = self.inner {
            c.make_current();
            unsafe { macos_cgl::glDisableVertexAttribArray(idx) };
        }
        let _ = idx;
    }

    pub fn vertex_attrib_divisor(&mut self, idx: u32, divisor: u32) {
        #[cfg(target_os = "macos")]
        if let Some(ref c) = self.inner {
            c.make_current();
            unsafe { macos_cgl::glVertexAttribDivisor(idx, divisor) };
        }
        let _ = (idx, divisor);
    }

    pub fn vertex_attrib_pointer(
        &mut self,
        idx: u32,
        size: i32,
        kind: u32,
        normalized: bool,
        stride: i32,
        offset: usize,
    ) {
        #[cfg(target_os = "macos")]
        if let Some(ref c) = self.inner {
            c.make_current();
            unsafe {
                macos_cgl::glVertexAttribPointer(
                    idx,
                    size,
                    normalize_gl_type(kind),
                    normalized as u8,
                    stride,
                    offset as *const std::ffi::c_void,
                );
            }
        }
        let _ = (idx, size, kind, normalized, stride, offset);
    }

    pub fn vertex_attrib_ipointer(
        &mut self,
        idx: u32,
        size: i32,
        kind: u32,
        stride: i32,
        offset: usize,
    ) {
        #[cfg(target_os = "macos")]
        if let Some(ref c) = self.inner {
            c.make_current();
            unsafe {
                macos_cgl::glVertexAttribIPointer(
                    idx,
                    size,
                    kind,
                    stride,
                    offset as *const std::ffi::c_void,
                );
            }
        }
        let _ = (idx, size, kind, stride, offset);
    }

    // ---- Textures ----

    pub fn create_texture(&mut self) -> u32 {
        self.dbg_textures += 1;
        #[cfg(target_os = "macos")]
        if let Some(ref c) = self.inner {
            c.make_current();
            let mut id = 0u32;
            unsafe { macos_cgl::glGenTextures(1, &mut id) };
            return id;
        }
        1
    }

    pub fn delete_texture(&mut self, tex: u32) {
        #[cfg(target_os = "macos")]
        if let Some(ref c) = self.inner {
            c.make_current();
            unsafe { macos_cgl::glDeleteTextures(1, &tex) };
        }
        let _ = tex;
    }

    pub fn active_texture(&mut self, unit: u32) {
        #[cfg(target_os = "macos")]
        if let Some(ref c) = self.inner {
            c.make_current();
            unsafe { macos_cgl::glActiveTexture(unit) };
        }
        let _ = unit;
    }

    pub fn bind_texture(&mut self, target: u32, tex: u32) {
        #[cfg(target_os = "macos")]
        if let Some(ref c) = self.inner {
            c.make_current();
            unsafe { macos_cgl::glBindTexture(target, tex) };
        }
        let _ = (target, tex);
    }

    pub fn tex_parameteri(&mut self, target: u32, pname: u32, param: i32) {
        #[cfg(target_os = "macos")]
        if let Some(ref c) = self.inner {
            c.make_current();
            unsafe { macos_cgl::glTexParameteri(target, pname, param) };
        }
        let _ = (target, pname, param);
    }

    pub fn tex_parameterf(&mut self, target: u32, pname: u32, param: f32) {
        #[cfg(target_os = "macos")]
        if let Some(ref c) = self.inner {
            c.make_current();
            unsafe { macos_cgl::glTexParameterf(target, pname, param) };
        }
        let _ = (target, pname, param);
    }

    #[allow(clippy::too_many_arguments)]
    pub fn tex_image_2d(
        &mut self,
        target: u32,
        level: i32,
        internal_fmt: i32,
        width: i32,
        height: i32,
        border: i32,
        fmt: u32,
        ty: u32,
        pixels: Option<&[u8]>,
    ) {
        #[cfg(target_os = "macos")]
        if let Some(ref c) = self.inner {
            c.make_current();
            let (ifmt, nfmt, nty) = normalize_tex_formats(internal_fmt, fmt, ty);
            let ptr = pixels
                .map(|p| p.as_ptr() as *const std::ffi::c_void)
                .unwrap_or(std::ptr::null());
            unsafe {
                macos_cgl::glTexImage2D(target, level, ifmt, width, height, border, nfmt, nty, ptr);
            }
        }
        let _ = (target, level, internal_fmt, width, height, border, fmt, ty, pixels);
    }

    #[allow(clippy::too_many_arguments)]
    pub fn tex_sub_image_2d(
        &mut self,
        target: u32,
        level: i32,
        xoff: i32,
        yoff: i32,
        width: i32,
        height: i32,
        fmt: u32,
        ty: u32,
        pixels: &[u8],
    ) {
        #[cfg(target_os = "macos")]
        if let Some(ref c) = self.inner {
            c.make_current();
            let (_, nfmt, nty) = normalize_tex_formats(fmt as i32, fmt, ty);
            unsafe {
                macos_cgl::glTexSubImage2D(
                    target,
                    level,
                    xoff,
                    yoff,
                    width,
                    height,
                    nfmt,
                    nty,
                    pixels.as_ptr() as *const std::ffi::c_void,
                );
            }
        }
        let _ = (target, level, xoff, yoff, width, height, fmt, ty, pixels);
    }

    pub fn tex_storage_2d(
        &mut self,
        target: u32,
        levels: i32,
        internal_fmt: u32,
        width: i32,
        height: i32,
    ) {
        // OpenGL 4.1 Core (macOS) does not ship ARB_texture_storage (GL 4.2), so emulate with
        // standard glTexImage2D mip chain allocation (100% compatible with WebGL2 texSubImage2D!).
        #[cfg(target_os = "macos")]
        if let Some(ref c) = self.inner {
            c.make_current();
            let (fmt, ty) = match internal_fmt {
                0x8814 | 0x881A => (0x1908, 0x1406), // RGBA32F / RGBA16F
                0x8815 | 0x881B => (0x1907, 0x1406), // RGB32F / RGB16F
                0x81A5 | 0x81A6 => (0x1902, 0x1405), // DEPTH_COMPONENT16 / 24 -> UNSIGNED_INT
                0x8CAC => (0x1902, 0x1406),          // DEPTH_COMPONENT32F -> FLOAT
                0x88F0 => (0x84F9, 0x84FA),          // DEPTH24_STENCIL8
                0x8229 | 0x822D | 0x822E => (0x1903, 0x1401), // R8 / R16F / R32F
                0x822B | 0x822F | 0x8230 => (0x8227, 0x1401), // RG8 / RG16F / RG32F
                _ => (0x1908, 0x1401),               // RGBA8 / SRGB8_ALPHA8
            };
            let lvls = levels.max(1);
            let mut w = width.max(1);
            let mut h = height.max(1);
            for lvl in 0..lvls {
                unsafe {
                    macos_cgl::glTexImage2D(
                        target,
                        lvl,
                        internal_fmt as i32,
                        w,
                        h,
                        0,
                        fmt,
                        ty,
                        std::ptr::null(),
                    );
                }
                w = (w / 2).max(1);
                h = (h / 2).max(1);
            }
        }
        let _ = (target, levels, internal_fmt, width, height);
    }

    pub fn generate_mipmap(&mut self, target: u32) {
        #[cfg(target_os = "macos")]
        if let Some(ref c) = self.inner {
            c.make_current();
            unsafe { macos_cgl::glGenerateMipmap(target) };
        }
        let _ = target;
    }

    #[allow(clippy::too_many_arguments)]
    pub fn copy_tex_sub_image_2d(
        &mut self,
        target: u32,
        level: i32,
        xoff: i32,
        yoff: i32,
        x: i32,
        y: i32,
        w: i32,
        h: i32,
    ) {
        #[cfg(target_os = "macos")]
        if let Some(ref c) = self.inner {
            c.make_current();
            unsafe { macos_cgl::glCopyTexSubImage2D(target, level, xoff, yoff, x, y, w, h) };
        }
        let _ = (target, level, xoff, yoff, x, y, w, h);
    }

    // ---- Framebuffers & Renderbuffers ----

    pub fn create_framebuffer(&mut self) -> u32 {
        #[cfg(target_os = "macos")]
        if let Some(ref c) = self.inner {
            c.make_current();
            let mut id = 0u32;
            unsafe { macos_cgl::glGenFramebuffers(1, &mut id) };
            return id;
        }
        1
    }

    pub fn delete_framebuffer(&mut self, fb: u32) {
        #[cfg(target_os = "macos")]
        if let Some(ref c) = self.inner {
            c.make_current();
            unsafe { macos_cgl::glDeleteFramebuffers(1, &fb) };
        }
        let _ = fb;
    }

    pub fn bind_framebuffer(&mut self, target: u32, fb: u32) {
        #[cfg(target_os = "macos")]
        if let Some(ref mut c) = self.inner {
            c.make_current();
            let actual = if fb == 0 { c.fbo } else { fb };
            match target {
                gl_const::READ_FRAMEBUFFER => c.bound_read_fbo = actual,
                gl_const::DRAW_FRAMEBUFFER => c.bound_draw_fbo = actual,
                _ => {
                    c.bound_draw_fbo = actual;
                    c.bound_read_fbo = actual;
                }
            }
            unsafe { macos_cgl::glBindFramebuffer(target, actual) };
        }
        let _ = (target, fb);
    }

    pub fn framebuffer_texture_2d(
        &mut self,
        target: u32,
        attachment: u32,
        textarget: u32,
        texture: u32,
        level: i32,
    ) {
        #[cfg(target_os = "macos")]
        if let Some(ref c) = self.inner {
            c.make_current();
            unsafe {
                macos_cgl::glFramebufferTexture2D(target, attachment, textarget, texture, level);
            }
        }
        let _ = (target, attachment, textarget, texture, level);
    }

    pub fn framebuffer_renderbuffer(
        &mut self,
        target: u32,
        attachment: u32,
        rbtarget: u32,
        rb: u32,
    ) {
        #[cfg(target_os = "macos")]
        if let Some(ref c) = self.inner {
            c.make_current();
            unsafe { macos_cgl::glFramebufferRenderbuffer(target, attachment, rbtarget, rb) };
        }
        let _ = (target, attachment, rbtarget, rb);
    }

    pub fn check_framebuffer_status(&mut self, target: u32) -> u32 {
        #[cfg(target_os = "macos")]
        if let Some(ref c) = self.inner {
            c.make_current();
            return unsafe { macos_cgl::glCheckFramebufferStatus(target) };
        }
        let _ = target;
        gl_const::FRAMEBUFFER_COMPLETE
    }

    pub fn create_renderbuffer(&mut self) -> u32 {
        #[cfg(target_os = "macos")]
        if let Some(ref c) = self.inner {
            c.make_current();
            let mut id = 0u32;
            unsafe { macos_cgl::glGenRenderbuffers(1, &mut id) };
            return id;
        }
        1
    }

    pub fn delete_renderbuffer(&mut self, rb: u32) {
        #[cfg(target_os = "macos")]
        if let Some(ref c) = self.inner {
            c.make_current();
            unsafe { macos_cgl::glDeleteRenderbuffers(1, &rb) };
        }
        let _ = rb;
    }

    pub fn bind_renderbuffer(&mut self, target: u32, rb: u32) {
        #[cfg(target_os = "macos")]
        if let Some(ref c) = self.inner {
            c.make_current();
            unsafe { macos_cgl::glBindRenderbuffer(target, rb) };
        }
        let _ = (target, rb);
    }

    pub fn renderbuffer_storage(&mut self, target: u32, internal_fmt: u32, w: i32, h: i32) {
        #[cfg(target_os = "macos")]
        if let Some(ref c) = self.inner {
            c.make_current();
            unsafe { macos_cgl::glRenderbufferStorage(target, internal_fmt, w, h) };
        }
        let _ = (target, internal_fmt, w, h);
    }

    pub fn renderbuffer_storage_multisample(
        &mut self,
        target: u32,
        samples: i32,
        internal_fmt: u32,
        w: i32,
        h: i32,
    ) {
        #[cfg(target_os = "macos")]
        if let Some(ref c) = self.inner {
            c.make_current();
            unsafe {
                macos_cgl::glRenderbufferStorageMultisample(target, samples, internal_fmt, w, h);
            }
        }
        let _ = (target, samples, internal_fmt, w, h);
    }

    pub fn draw_buffers(&mut self, bufs: &[u32]) {
        #[cfg(target_os = "macos")]
        if let Some(ref c) = self.inner {
            c.make_current();
            // On our offscreen default FBO, WebGL's GL_BACK (0x0405) maps to COLOR_ATTACHMENT0.
            let mapped: Vec<u32> = bufs
                .iter()
                .map(|&b| if b == 0x0405 && c.bound_draw_fbo == c.fbo { gl_const::COLOR_ATTACHMENT0 } else { b })
                .collect();
            unsafe { macos_cgl::glDrawBuffers(mapped.len() as i32, mapped.as_ptr()) };
        }
        let _ = bufs;
    }

    #[allow(clippy::too_many_arguments)]
    pub fn blit_framebuffer(
        &mut self,
        sx0: i32,
        sy0: i32,
        sx1: i32,
        sy1: i32,
        dx0: i32,
        dy0: i32,
        dx1: i32,
        dy1: i32,
        mask: u32,
        filter: u32,
    ) {
        #[cfg(target_os = "macos")]
        if let Some(ref c) = self.inner {
            c.make_current();
            unsafe {
                macos_cgl::glBlitFramebuffer(sx0, sy0, sx1, sy1, dx0, dy0, dx1, dy1, mask, filter);
            }
        }
        let _ = (sx0, sy0, sx1, sy1, dx0, dy0, dx1, dy1, mask, filter);
    }

    // ---- Uniforms ----

    pub fn uniform1i(&mut self, loc: i32, v: i32) {
        #[cfg(target_os = "macos")]
        if let Some(ref c) = self.inner {
            c.make_current();
            unsafe { macos_cgl::glUniform1i(loc, v) };
        }
        let _ = (loc, v);
    }

    pub fn uniform2i(&mut self, loc: i32, x: i32, y: i32) {
        #[cfg(target_os = "macos")]
        if let Some(ref c) = self.inner {
            c.make_current();
            unsafe { macos_cgl::glUniform2i(loc, x, y) };
        }
        let _ = (loc, x, y);
    }

    pub fn uniform3i(&mut self, loc: i32, x: i32, y: i32, z: i32) {
        #[cfg(target_os = "macos")]
        if let Some(ref c) = self.inner {
            c.make_current();
            unsafe { macos_cgl::glUniform3i(loc, x, y, z) };
        }
        let _ = (loc, x, y, z);
    }

    pub fn uniform4i(&mut self, loc: i32, x: i32, y: i32, z: i32, w: i32) {
        #[cfg(target_os = "macos")]
        if let Some(ref c) = self.inner {
            c.make_current();
            unsafe { macos_cgl::glUniform4i(loc, x, y, z, w) };
        }
        let _ = (loc, x, y, z, w);
    }

    pub fn uniform1iv(&mut self, loc: i32, vals: &[i32]) {
        #[cfg(target_os = "macos")]
        if let Some(ref c) = self.inner {
            if !vals.is_empty() {
                c.make_current();
                unsafe { macos_cgl::glUniform1iv(loc, vals.len() as i32, vals.as_ptr()) };
            }
        }
        let _ = (loc, vals);
    }

    pub fn uniform2iv(&mut self, loc: i32, vals: &[i32]) {
        #[cfg(target_os = "macos")]
        if let Some(ref c) = self.inner {
            if vals.len() >= 2 {
                c.make_current();
                unsafe { macos_cgl::glUniform2iv(loc, (vals.len() / 2) as i32, vals.as_ptr()) };
            }
        }
        let _ = (loc, vals);
    }

    pub fn uniform3iv(&mut self, loc: i32, vals: &[i32]) {
        #[cfg(target_os = "macos")]
        if let Some(ref c) = self.inner {
            if vals.len() >= 3 {
                c.make_current();
                unsafe { macos_cgl::glUniform3iv(loc, (vals.len() / 3) as i32, vals.as_ptr()) };
            }
        }
        let _ = (loc, vals);
    }

    pub fn uniform4iv(&mut self, loc: i32, vals: &[i32]) {
        #[cfg(target_os = "macos")]
        if let Some(ref c) = self.inner {
            if vals.len() >= 4 {
                c.make_current();
                unsafe { macos_cgl::glUniform4iv(loc, (vals.len() / 4) as i32, vals.as_ptr()) };
            }
        }
        let _ = (loc, vals);
    }

    pub fn uniform1f(&mut self, loc: i32, v: f32) {
        #[cfg(target_os = "macos")]
        if let Some(ref c) = self.inner {
            c.make_current();
            unsafe { macos_cgl::glUniform1f(loc, v) };
        }
        let _ = (loc, v);
    }

    pub fn uniform2f(&mut self, loc: i32, x: f32, y: f32) {
        #[cfg(target_os = "macos")]
        if let Some(ref c) = self.inner {
            c.make_current();
            unsafe { macos_cgl::glUniform2f(loc, x, y) };
        }
        let _ = (loc, x, y);
    }

    pub fn uniform3f(&mut self, loc: i32, x: f32, y: f32, z: f32) {
        #[cfg(target_os = "macos")]
        if let Some(ref c) = self.inner {
            c.make_current();
            unsafe { macos_cgl::glUniform3f(loc, x, y, z) };
        }
        let _ = (loc, x, y, z);
    }

    pub fn uniform4f(&mut self, loc: i32, x: f32, y: f32, z: f32, w: f32) {
        #[cfg(target_os = "macos")]
        if let Some(ref c) = self.inner {
            c.make_current();
            unsafe { macos_cgl::glUniform4f(loc, x, y, z, w) };
        }
        let _ = (loc, x, y, z, w);
    }

    pub fn uniform1fv(&mut self, loc: i32, vals: &[f32]) {
        #[cfg(target_os = "macos")]
        if let Some(ref c) = self.inner {
            if !vals.is_empty() {
                c.make_current();
                unsafe { macos_cgl::glUniform1fv(loc, vals.len() as i32, vals.as_ptr()) };
            }
        }
        let _ = (loc, vals);
    }

    pub fn uniform2fv(&mut self, loc: i32, vals: &[f32]) {
        #[cfg(target_os = "macos")]
        if let Some(ref c) = self.inner {
            if vals.len() >= 2 {
                c.make_current();
                unsafe { macos_cgl::glUniform2fv(loc, (vals.len() / 2) as i32, vals.as_ptr()) };
            }
        }
        let _ = (loc, vals);
    }

    pub fn uniform3fv(&mut self, loc: i32, vals: &[f32]) {
        #[cfg(target_os = "macos")]
        if let Some(ref c) = self.inner {
            if vals.len() >= 3 {
                c.make_current();
                unsafe { macos_cgl::glUniform3fv(loc, (vals.len() / 3) as i32, vals.as_ptr()) };
            }
        }
        let _ = (loc, vals);
    }

    pub fn uniform4fv(&mut self, loc: i32, vals: &[f32]) {
        #[cfg(target_os = "macos")]
        if let Some(ref c) = self.inner {
            if vals.len() >= 4 {
                c.make_current();
                unsafe { macos_cgl::glUniform4fv(loc, (vals.len() / 4) as i32, vals.as_ptr()) };
            }
        }
        let _ = (loc, vals);
    }

    pub fn uniform_matrix2fv(&mut self, loc: i32, transpose: bool, mat: &[f32]) {
        #[cfg(target_os = "macos")]
        if let Some(ref c) = self.inner {
            if mat.len() >= 4 {
                c.make_current();
                unsafe {
                    macos_cgl::glUniformMatrix2fv(loc, (mat.len() / 4) as i32, transpose as u8, mat.as_ptr());
                }
            }
        }
        let _ = (loc, transpose, mat);
    }

    pub fn uniform_matrix3fv(&mut self, loc: i32, transpose: bool, mat: &[f32]) {
        #[cfg(target_os = "macos")]
        if let Some(ref c) = self.inner {
            if mat.len() >= 9 {
                c.make_current();
                unsafe {
                    macos_cgl::glUniformMatrix3fv(loc, (mat.len() / 9) as i32, transpose as u8, mat.as_ptr());
                }
            }
        }
        let _ = (loc, transpose, mat);
    }

    pub fn uniform_matrix4fv(&mut self, loc: i32, transpose: bool, mat: &[f32]) {
        #[cfg(target_os = "macos")]
        if let Some(ref c) = self.inner {
            if mat.len() >= 16 {
                c.make_current();
                unsafe {
                    macos_cgl::glUniformMatrix4fv(loc, (mat.len() / 16) as i32, transpose as u8, mat.as_ptr());
                }
            }
        }
        let _ = (loc, transpose, mat);
    }

    // ---- Draw Calls ----

    pub fn draw_arrays(&mut self, mode: u32, first: i32, count: i32) {
        self.dirty = true;
        self.dbg_draws += 1;
        #[cfg(target_os = "macos")]
        if let Some(ref c) = self.inner {
            c.make_current();
            unsafe { macos_cgl::glDrawArrays(mode, first, count) };
        }
        let _ = (mode, first, count);
    }

    pub fn draw_arrays_instanced(&mut self, mode: u32, first: i32, count: i32, instances: i32) {
        self.dirty = true;
        self.dbg_draws += 1;
        #[cfg(target_os = "macos")]
        if let Some(ref c) = self.inner {
            c.make_current();
            unsafe { macos_cgl::glDrawArraysInstanced(mode, first, count, instances) };
        }
        let _ = (mode, first, count, instances);
    }

    pub fn draw_elements(&mut self, mode: u32, count: i32, kind: u32, offset: usize) {
        self.dirty = true;
        self.dbg_draws += 1;
        #[cfg(target_os = "macos")]
        if let Some(ref c) = self.inner {
            c.make_current();
            unsafe {
                macos_cgl::glDrawElements(mode, count, kind, offset as *const std::ffi::c_void)
            };
        }
        let _ = (mode, count, kind, offset);
    }

    pub fn draw_elements_instanced(
        &mut self,
        mode: u32,
        count: i32,
        kind: u32,
        offset: usize,
        instances: i32,
    ) {
        self.dirty = true;
        self.dbg_draws += 1;
        #[cfg(target_os = "macos")]
        if let Some(ref c) = self.inner {
            c.make_current();
            unsafe {
                macos_cgl::glDrawElementsInstanced(
                    mode,
                    count,
                    kind,
                    offset as *const std::ffi::c_void,
                    instances,
                );
            }
        }
        let _ = (mode, count, kind, offset, instances);
    }

    pub fn flush(&mut self) {
        #[cfg(target_os = "macos")]
        if let Some(ref c) = self.inner {
            c.make_current();
            unsafe { macos_cgl::glFlush() };
        }
    }

    pub fn finish(&mut self) {
        #[cfg(target_os = "macos")]
        if let Some(ref c) = self.inner {
            c.make_current();
            unsafe { macos_cgl::glFinish() };
        }
    }

    pub fn get_error(&mut self) -> u32 {
        #[cfg(target_os = "macos")]
        if let Some(ref c) = self.inner {
            c.make_current();
            return unsafe { macos_cgl::glGetError() };
        }
        0
    }

    pub fn get_parameter_int(&mut self, pname: u32) -> i32 {
        #[cfg(target_os = "macos")]
        if let Some(ref c) = self.inner {
            c.make_current();
            if pname == gl_const::MAX_TEXTURE_MAX_ANISOTROPY_EXT {
                let mut f = 1.0f32;
                unsafe { macos_cgl::glGetFloatv(pname, &mut f) };
                return f.max(1.0) as i32;
            }
            let mut val = 0i32;
            unsafe { macos_cgl::glGetIntegerv(pname, &mut val) };
            return val;
        }
        match pname {
            gl_const::MAX_TEXTURE_SIZE | gl_const::MAX_RENDERBUFFER_SIZE => 4096,
            gl_const::MAX_VERTEX_ATTRIBS => 16,
            gl_const::MAX_TEXTURE_IMAGE_UNITS | gl_const::MAX_COMBINED_TEXTURE_IMAGE_UNITS => 16,
            gl_const::MAX_VERTEX_UNIFORM_VECTORS | gl_const::MAX_FRAGMENT_UNIFORM_VECTORS => 1024,
            gl_const::MAX_VARYING_VECTORS => 32,
            gl_const::MAX_CUBE_MAP_TEXTURE_SIZE => 4096,
            gl_const::MAX_SAMPLES => 4,
            _ => 0,
        }
    }

    pub fn get_parameter_vec2(&mut self, pname: u32) -> [i32; 2] {
        #[cfg(target_os = "macos")]
        if let Some(ref c) = self.inner {
            c.make_current();
            let mut vals = [0i32; 2];
            unsafe { macos_cgl::glGetIntegerv(pname, vals.as_mut_ptr()) };
            return vals;
        }
        let _ = pname;
        [4096, 4096]
    }

    /// Reads the GPU framebuffer back into an [`SkImage`] (flipping OpenGL bottom-up rows to top-down RGBA).
    pub fn read_image(&mut self) -> SkImage {
        let w = self.width as usize;
        let h = self.height as usize;
        #[cfg(target_os = "macos")]
        if let Some(ref c) = self.inner {
            return c.read_image();
        }
        let r = (self.clear_rgba[0].clamp(0.0, 1.0) * 255.0) as u8;
        let g = (self.clear_rgba[1].clamp(0.0, 1.0) * 255.0) as u8;
        let b = (self.clear_rgba[2].clamp(0.0, 1.0) * 255.0) as u8;
        let a = (self.clear_rgba[3].clamp(0.0, 1.0) * 255.0) as u8;
        let mut rgba = vec![0u8; w * h * 4];
        for px in rgba.chunks_exact_mut(4) {
            px.copy_from_slice(&[r, g, b, a]);
        }
        SkImage {
            width: self.width,
            height: self.height,
            rgba,
        }
    }
}

#[cfg(target_os = "macos")]
#[allow(dead_code)]
mod macos_cgl {
    use super::gl_const::*;
    use crate::canvas::SkImage;
    use std::ffi::c_void;

    type CGLPixelFormatObj = *mut c_void;
    type CGLContextObj = *mut c_void;
    type CGLError = i32;

    const KCGL_PFA_OPENGL_PROFILE: u32 = 99;
    const KCGL_OGLP_VERSION_3_2_CORE: u32 = 0x3200;
    const KCGL_PFA_COLOR_SIZE: u32 = 8;
    const KCGL_PFA_ALPHA_SIZE: u32 = 11;
    const KCGL_PFA_DEPTH_SIZE: u32 = 12;
    const KCGL_PFA_STENCIL_SIZE: u32 = 13;
    const KCGL_PFA_ALLOW_OFFLINE_RENDERERS: u32 = 96;

    #[link(name = "OpenGL", kind = "framework")]
    extern "C" {
        fn CGLChoosePixelFormat(
            attribs: *const u32,
            pix: *mut CGLPixelFormatObj,
            npix: *mut i32,
        ) -> CGLError;
        fn CGLDestroyPixelFormat(pix: CGLPixelFormatObj) -> CGLError;
        fn CGLCreateContext(
            pix: CGLPixelFormatObj,
            share: CGLContextObj,
            ctx: *mut CGLContextObj,
        ) -> CGLError;
        fn CGLDestroyContext(ctx: CGLContextObj) -> CGLError;
        fn CGLSetCurrentContext(ctx: CGLContextObj) -> CGLError;

        pub fn glViewport(x: i32, y: i32, w: i32, h: i32);
        pub fn glScissor(x: i32, y: i32, w: i32, h: i32);
        pub fn glClearColor(r: f32, g: f32, b: f32, a: f32);
        pub fn glClearDepth(d: f64);
        pub fn glClearStencil(s: i32);
        pub fn glClear(mask: u32);
        pub fn glColorMask(r: u8, g: u8, b: u8, a: u8);
        pub fn glEnable(cap: u32);
        pub fn glDisable(cap: u32);
        pub fn glCullFace(mode: u32);
        pub fn glFrontFace(mode: u32);
        pub fn glPolygonOffset(factor: f32, units: f32);
        pub fn glLineWidth(width: f32);
        pub fn glBlendFunc(sfactor: u32, dfactor: u32);
        pub fn glBlendFuncSeparate(sr: u32, dr: u32, sa: u32, da: u32);
        pub fn glBlendEquation(mode: u32);
        pub fn glBlendEquationSeparate(rgb: u32, alpha: u32);
        pub fn glBlendColor(r: f32, g: f32, b: f32, a: f32);
        pub fn glDepthFunc(func: u32);
        pub fn glDepthMask(flag: u8);
        pub fn glStencilMask(mask: u32);
        pub fn glStencilFunc(func: u32, r: i32, mask: u32);
        pub fn glStencilOp(fail: u32, zfail: u32, zpass: u32);
        pub fn glPixelStorei(pname: u32, param: i32);
        pub fn glFlush();
        pub fn glFinish();
        pub fn glGetError() -> u32;
        pub fn glGetIntegerv(pname: u32, params: *mut i32);
        pub fn glGetFloatv(pname: u32, params: *mut f32);

        pub fn glGenFramebuffers(n: i32, ids: *mut u32);
        pub fn glDeleteFramebuffers(n: i32, ids: *const u32);
        pub fn glBindFramebuffer(target: u32, fb: u32);
        pub fn glFramebufferTexture2D(
            target: u32,
            attachment: u32,
            textarget: u32,
            texture: u32,
            level: i32,
        );
        pub fn glFramebufferRenderbuffer(
            target: u32,
            attachment: u32,
            rbtarget: u32,
            rb: u32,
        );
        pub fn glCheckFramebufferStatus(target: u32) -> u32;
        pub fn glDrawBuffers(n: i32, bufs: *const u32);
        pub fn glBlitFramebuffer(
            sx0: i32,
            sy0: i32,
            sx1: i32,
            sy1: i32,
            dx0: i32,
            dy0: i32,
            dx1: i32,
            dy1: i32,
            mask: u32,
            filter: u32,
        );

        pub fn glGenRenderbuffers(n: i32, ids: *mut u32);
        pub fn glDeleteRenderbuffers(n: i32, ids: *const u32);
        pub fn glBindRenderbuffer(target: u32, rb: u32);
        pub fn glRenderbufferStorage(target: u32, internal_fmt: u32, w: i32, h: i32);
        pub fn glRenderbufferStorageMultisample(
            target: u32,
            samples: i32,
            internal_fmt: u32,
            w: i32,
            h: i32,
        );

        pub fn glGenTextures(n: i32, ids: *mut u32);
        pub fn glDeleteTextures(n: i32, ids: *const u32);
        pub fn glActiveTexture(unit: u32);
        pub fn glBindTexture(target: u32, tex: u32);
        pub fn glTexImage2D(
            target: u32,
            level: i32,
            internal_fmt: i32,
            w: i32,
            h: i32,
            border: i32,
            fmt: u32,
            kind: u32,
            pixels: *const c_void,
        );
        pub fn glTexSubImage2D(
            target: u32,
            level: i32,
            xoff: i32,
            yoff: i32,
            w: i32,
            h: i32,
            fmt: u32,
            kind: u32,
            pixels: *const c_void,
        );
        pub fn glCopyTexSubImage2D(
            target: u32,
            level: i32,
            xoff: i32,
            yoff: i32,
            x: i32,
            y: i32,
            w: i32,
            h: i32,
        );
        pub fn glTexParameteri(target: u32, pname: u32, param: i32);
        pub fn glTexParameterf(target: u32, pname: u32, param: f32);
        pub fn glGenerateMipmap(target: u32);
        pub fn glReadPixels(
            x: i32,
            y: i32,
            w: i32,
            h: i32,
            fmt: u32,
            kind: u32,
            data: *mut c_void,
        );

        pub fn glGenVertexArrays(n: i32, ids: *mut u32);
        pub fn glDeleteVertexArrays(n: i32, ids: *const u32);
        pub fn glBindVertexArray(vao: u32);

        pub fn glGenBuffers(n: i32, ids: *mut u32);
        pub fn glDeleteBuffers(n: i32, ids: *const u32);
        pub fn glBindBuffer(target: u32, buf: u32);
        pub fn glBindBufferBase(target: u32, index: u32, buf: u32);
        pub fn glBufferData(target: u32, size: isize, data: *const c_void, usage: u32);
        pub fn glBufferSubData(target: u32, offset: isize, size: isize, data: *const c_void);

        pub fn glCreateShader(kind: u32) -> u32;
        pub fn glDeleteShader(shader: u32);
        pub fn glShaderSource(shader: u32, count: i32, strings: *const *const i8, lengths: *const i32);
        pub fn glGetShaderSource(shader: u32, buf_size: i32, len: *mut i32, source: *mut i8);
        pub fn glCompileShader(shader: u32);
        pub fn glGetShaderiv(shader: u32, pname: u32, params: *mut i32);
        pub fn glGetShaderInfoLog(shader: u32, max_len: i32, len: *mut i32, log: *mut i8);

        pub fn glCreateProgram() -> u32;
        pub fn glDeleteProgram(prog: u32);
        pub fn glAttachShader(prog: u32, shader: u32);
        pub fn glDetachShader(prog: u32, shader: u32);
        pub fn glBindAttribLocation(prog: u32, index: u32, name: *const i8);
        pub fn glLinkProgram(prog: u32);
        pub fn glGetProgramiv(prog: u32, pname: u32, params: *mut i32);
        pub fn glGetProgramInfoLog(prog: u32, max_len: i32, len: *mut i32, log: *mut i8);
        pub fn glUseProgram(prog: u32);

        pub fn glGetActiveUniform(
            prog: u32,
            index: u32,
            buf_size: i32,
            length: *mut i32,
            size: *mut i32,
            kind: *mut u32,
            name: *mut i8,
        );
        pub fn glGetActiveAttrib(
            prog: u32,
            index: u32,
            buf_size: i32,
            length: *mut i32,
            size: *mut i32,
            kind: *mut u32,
            name: *mut i8,
        );
        pub fn glGetUniformBlockIndex(prog: u32, name: *const i8) -> u32;
        pub fn glUniformBlockBinding(prog: u32, block_index: u32, binding: u32);

        pub fn glGetAttribLocation(prog: u32, name: *const i8) -> i32;
        pub fn glGetUniformLocation(prog: u32, name: *const i8) -> i32;
        pub fn glEnableVertexAttribArray(idx: u32);
        pub fn glDisableVertexAttribArray(idx: u32);
        pub fn glVertexAttribDivisor(idx: u32, divisor: u32);
        pub fn glVertexAttribPointer(
            idx: u32,
            size: i32,
            kind: u32,
            normalized: u8,
            stride: i32,
            ptr: *const c_void,
        );
        pub fn glVertexAttribIPointer(
            idx: u32,
            size: i32,
            kind: u32,
            stride: i32,
            ptr: *const c_void,
        );
        pub fn glUniform1i(loc: i32, v: i32);
        pub fn glUniform2i(loc: i32, x: i32, y: i32);
        pub fn glUniform3i(loc: i32, x: i32, y: i32, z: i32);
        pub fn glUniform4i(loc: i32, x: i32, y: i32, z: i32, w: i32);
        pub fn glUniform1iv(loc: i32, count: i32, val: *const i32);
        pub fn glUniform2iv(loc: i32, count: i32, val: *const i32);
        pub fn glUniform3iv(loc: i32, count: i32, val: *const i32);
        pub fn glUniform4iv(loc: i32, count: i32, val: *const i32);
        pub fn glUniform1f(loc: i32, v: f32);
        pub fn glUniform2f(loc: i32, x: f32, y: f32);
        pub fn glUniform3f(loc: i32, x: f32, y: f32, z: f32);
        pub fn glUniform4f(loc: i32, x: f32, y: f32, z: f32, w: f32);
        pub fn glUniform1fv(loc: i32, count: i32, val: *const f32);
        pub fn glUniform2fv(loc: i32, count: i32, val: *const f32);
        pub fn glUniform3fv(loc: i32, count: i32, val: *const f32);
        pub fn glUniform4fv(loc: i32, count: i32, val: *const f32);
        pub fn glUniformMatrix2fv(loc: i32, count: i32, transpose: u8, val: *const f32);
        pub fn glUniformMatrix3fv(loc: i32, count: i32, transpose: u8, val: *const f32);
        pub fn glUniformMatrix4fv(loc: i32, count: i32, transpose: u8, val: *const f32);

        pub fn glDrawArrays(mode: u32, first: i32, count: i32);
        pub fn glDrawArraysInstanced(mode: u32, first: i32, count: i32, instances: i32);
        pub fn glDrawElements(mode: u32, count: i32, kind: u32, indices: *const c_void);
        pub fn glDrawElementsInstanced(
            mode: u32,
            count: i32,
            kind: u32,
            indices: *const c_void,
            instances: i32,
        );
    }

    pub struct CglState {
        ctx: CGLContextObj,
        pub fbo: u32,
        color_tex: u32,
        depth_rbo: u32,
        pub default_vao: u32,
        pub bound_draw_fbo: u32,
        pub bound_read_fbo: u32,
        width: u32,
        height: u32,
    }

    impl CglState {
        pub fn new(width: u32, height: u32) -> Result<Self, String> {
            unsafe {
                let attribs = [
                    KCGL_PFA_OPENGL_PROFILE,
                    KCGL_OGLP_VERSION_3_2_CORE,
                    KCGL_PFA_COLOR_SIZE,
                    24,
                    KCGL_PFA_ALPHA_SIZE,
                    8,
                    KCGL_PFA_DEPTH_SIZE,
                    24,
                    KCGL_PFA_STENCIL_SIZE,
                    8,
                    KCGL_PFA_ALLOW_OFFLINE_RENDERERS,
                    0,
                ];
                let mut pix: CGLPixelFormatObj = std::ptr::null_mut();
                let mut npix = 0i32;
                if CGLChoosePixelFormat(attribs.as_ptr(), &mut pix, &mut npix) != 0 || pix.is_null() {
                    return Err("CGLChoosePixelFormat failed".into());
                }
                let mut ctx: CGLContextObj = std::ptr::null_mut();
                let err = CGLCreateContext(pix, std::ptr::null_mut(), &mut ctx);
                CGLDestroyPixelFormat(pix);
                if err != 0 || ctx.is_null() {
                    return Err("CGLCreateContext failed".into());
                }
                CGLSetCurrentContext(ctx);

                let mut fbo = 0u32;
                let mut color_tex = 0u32;
                let mut depth_rbo = 0u32;
                let mut default_vao = 0u32;
                glGenFramebuffers(1, &mut fbo);
                glGenTextures(1, &mut color_tex);
                glGenRenderbuffers(1, &mut depth_rbo);
                glGenVertexArrays(1, &mut default_vao);
                glBindVertexArray(default_vao);

                let mut st = Self {
                    ctx,
                    fbo,
                    color_tex,
                    depth_rbo,
                    default_vao,
                    bound_draw_fbo: fbo,
                    bound_read_fbo: fbo,
                    width: 0,
                    height: 0,
                };
                st.resize(width, height);
                Ok(st)
            }
        }

        #[inline]
        pub fn make_current(&self) {
            unsafe {
                CGLSetCurrentContext(self.ctx);
            }
        }

        pub fn resize(&mut self, width: u32, height: u32) {
            self.width = width.max(1);
            self.height = height.max(1);
            unsafe {
                CGLSetCurrentContext(self.ctx);
                glBindTexture(TEXTURE_2D, self.color_tex);
                glTexImage2D(
                    TEXTURE_2D,
                    0,
                    RGBA8 as i32,
                    self.width as i32,
                    self.height as i32,
                    0,
                    RGBA,
                    UNSIGNED_BYTE,
                    std::ptr::null(),
                );
                glTexParameteri(TEXTURE_2D, TEXTURE_MIN_FILTER, LINEAR as i32);
                glTexParameteri(TEXTURE_2D, TEXTURE_MAG_FILTER, LINEAR as i32);
                glTexParameteri(TEXTURE_2D, TEXTURE_WRAP_S, CLAMP_TO_EDGE as i32);
                glTexParameteri(TEXTURE_2D, TEXTURE_WRAP_T, CLAMP_TO_EDGE as i32);

                glBindRenderbuffer(RENDERBUFFER, self.depth_rbo);
                glRenderbufferStorage(
                    RENDERBUFFER,
                    DEPTH24_STENCIL8,
                    self.width as i32,
                    self.height as i32,
                );

                glBindFramebuffer(FRAMEBUFFER, self.fbo);
                glFramebufferTexture2D(
                    FRAMEBUFFER,
                    COLOR_ATTACHMENT0,
                    TEXTURE_2D,
                    self.color_tex,
                    0,
                );
                glFramebufferRenderbuffer(
                    FRAMEBUFFER,
                    DEPTH_STENCIL_ATTACHMENT,
                    RENDERBUFFER,
                    self.depth_rbo,
                );
                glBindFramebuffer(DRAW_FRAMEBUFFER, self.bound_draw_fbo);
                glBindFramebuffer(READ_FRAMEBUFFER, self.bound_read_fbo);
                glViewport(0, 0, self.width as i32, self.height as i32);
            }
        }

        pub fn read_image(&self) -> SkImage {
            let w = self.width as usize;
            let h = self.height as usize;
            let mut raw = vec![0u8; w * h * 4];
            unsafe {
                CGLSetCurrentContext(self.ctx);
                glBindFramebuffer(READ_FRAMEBUFFER, self.fbo);
                glFinish();
                glReadPixels(
                    0,
                    0,
                    self.width as i32,
                    self.height as i32,
                    RGBA,
                    UNSIGNED_BYTE,
                    raw.as_mut_ptr() as *mut c_void,
                );
                glBindFramebuffer(READ_FRAMEBUFFER, self.bound_read_fbo);
            }
            // Flip OpenGL bottom-up rows to top-down SkImage rows
            let row_bytes = w * 4;
            let mut flipped = vec![0u8; raw.len()];
            for y in 0..h {
                let src_row = (h - 1 - y) * row_bytes;
                let dst_row = y * row_bytes;
                flipped[dst_row..dst_row + row_bytes].copy_from_slice(&raw[src_row..src_row + row_bytes]);
            }
            SkImage {
                width: self.width,
                height: self.height,
                rgba: flipped,
            }
        }
    }

    impl Drop for CglState {
        fn drop(&mut self) {
            unsafe {
                CGLSetCurrentContext(self.ctx);
                glDeleteVertexArrays(1, &self.default_vao);
                glDeleteRenderbuffers(1, &self.depth_rbo);
                glDeleteTextures(1, &self.color_tex);
                glDeleteFramebuffers(1, &self.fbo);
                CGLSetCurrentContext(std::ptr::null_mut());
                CGLDestroyContext(self.ctx);
            }
        }
    }
}
