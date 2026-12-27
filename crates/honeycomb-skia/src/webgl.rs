//! Hardware-accelerated WebGL 1.0 / WebGL 2.0 GPU context for `honeycomb-skia` (zero external crates).
//!
//! On macOS, links directly against Apple's native `OpenGL.framework` (`CGLCreateContext` with
//! OpenGL 4.1 Core Profile + offscreen RGBA8/Depth24Stencil8 FBO + GLSL ES 1.00/3.00 -> GLSL 410
//! Core translator + `glReadPixels` -> [`SkImage`]). On WASI / headless Linux targets, provides a
//! portable software-backed WebGL context state machine so pages gracefully render or fall back.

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
    pub const RENDERBUFFER: u32 = 0x8D41;
    pub const COLOR_ATTACHMENT0: u32 = 0x8CE0;
    pub const DEPTH_STENCIL_ATTACHMENT: u32 = 0x821A;
    pub const FRAMEBUFFER_COMPLETE: u32 = 0x8CD5;

    pub const VENDOR: u32 = 0x1F00;
    pub const RENDERER: u32 = 0x1F01;
    pub const VERSION: u32 = 0x1F02;
    pub const SHADING_LANGUAGE_VERSION: u32 = 0x8B8C;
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
}

/// Translates WebGL GLSL ES 1.00 / 3.00 shaders into macOS OpenGL 4.1 Core Profile GLSL.
pub fn translate_glsl_es_to_core(src: &str, is_fragment: bool) -> String {
    let trimmed = src.trim_start();
    if let Some(rest) = trimmed.strip_prefix("#version 300 es") {
        let mut out = String::from("#version 410 core\n");
        out.push_str(&strip_precision_decls(rest));
        out.push('\n');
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
        if l.starts_with("#version") {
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
            s = replace_word(&s, "textureCube", "texture");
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
    let mut rest = src;
    while let Some(idx) = rest.find("precision ") {
        out.push_str(&rest[..idx]);
        let after = &rest[idx..];
        if let Some(semi) = after.find(';') {
            rest = &after[semi + 1..];
        } else {
            out.push_str(after);
            rest = "";
            break;
        }
    }
    out.push_str(rest);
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

/// Hardware-backed WebGL 1.0 / 2.0 rendering context.
pub struct WebGlContext {
    pub width: u32,
    pub height: u32,
    pub is_webgl2: bool,
    pub dirty: bool,
    clear_rgba: [f32; 4],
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
                clear_rgba: [0.0, 0.0, 0.0, 0.0],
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
                clear_rgba: [0.0, 0.0, 0.0, 0.0],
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
        #[cfg(target_os = "macos")]
        if let Some(ref c) = self.inner {
            c.make_current();
            unsafe { macos_cgl::glViewport(x, y, w, h) };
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

    pub fn clear(&mut self, mask: u32) {
        self.dirty = true;
        #[cfg(target_os = "macos")]
        if let Some(ref c) = self.inner {
            c.make_current();
            unsafe { macos_cgl::glClear(mask) };
        }
        let _ = mask;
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

    pub fn blend_func(&mut self, sfactor: u32, dfactor: u32) {
        #[cfg(target_os = "macos")]
        if let Some(ref c) = self.inner {
            c.make_current();
            unsafe { macos_cgl::glBlendFunc(sfactor, dfactor) };
        }
        let _ = (sfactor, dfactor);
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
            unsafe { macos_cgl::glDepthMask(if flag { 1 } else { 0 }) };
        }
        let _ = flag;
    }

    pub fn create_shader(&mut self, shader_type: u32) -> u32 {
        #[cfg(target_os = "macos")]
        if let Some(ref c) = self.inner {
            c.make_current();
            return unsafe { macos_cgl::glCreateShader(shader_type) };
        }
        let _ = shader_type;
        1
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

    pub fn compile_shader(&mut self, shader: u32) {
        #[cfg(target_os = "macos")]
        if let Some(ref c) = self.inner {
            c.make_current();
            unsafe { macos_cgl::glCompileShader(shader) };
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
            let mut buf = vec![0u8; 2048];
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
        #[cfg(target_os = "macos")]
        if let Some(ref c) = self.inner {
            c.make_current();
            return unsafe { macos_cgl::glCreateProgram() };
        }
        1
    }

    pub fn attach_shader(&mut self, program: u32, shader: u32) {
        #[cfg(target_os = "macos")]
        if let Some(ref c) = self.inner {
            c.make_current();
            unsafe { macos_cgl::glAttachShader(program, shader) };
        }
        let _ = (program, shader);
    }

    pub fn link_program(&mut self, program: u32) {
        #[cfg(target_os = "macos")]
        if let Some(ref c) = self.inner {
            c.make_current();
            unsafe { macos_cgl::glLinkProgram(program) };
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
            let mut buf = vec![0u8; 2048];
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

    pub fn bind_buffer(&mut self, target: u32, buffer: u32) {
        #[cfg(target_os = "macos")]
        if let Some(ref c) = self.inner {
            c.make_current();
            unsafe { macos_cgl::glBindBuffer(target, buffer) };
        }
        let _ = (target, buffer);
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
                    kind,
                    if normalized { 1 } else { 0 },
                    stride,
                    offset as *const std::ffi::c_void,
                );
            }
        }
        let _ = (idx, size, kind, normalized, stride, offset);
    }

    pub fn uniform1i(&mut self, loc: i32, v: i32) {
        #[cfg(target_os = "macos")]
        if let Some(ref c) = self.inner {
            c.make_current();
            unsafe { macos_cgl::glUniform1i(loc, v) };
        }
        let _ = (loc, v);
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

    pub fn uniform_matrix4fv(&mut self, loc: i32, transpose: bool, mat: &[f32]) {
        #[cfg(target_os = "macos")]
        if let Some(ref c) = self.inner {
            if mat.len() >= 16 {
                c.make_current();
                unsafe {
                    macos_cgl::glUniformMatrix4fv(
                        loc,
                        (mat.len() / 16) as i32,
                        if transpose { 1 } else { 0 },
                        mat.as_ptr(),
                    );
                }
            }
        }
        let _ = (loc, transpose, mat);
    }

    pub fn draw_arrays(&mut self, mode: u32, first: i32, count: i32) {
        self.dirty = true;
        #[cfg(target_os = "macos")]
        if let Some(ref c) = self.inner {
            c.make_current();
            unsafe { macos_cgl::glDrawArrays(mode, first, count) };
        }
        let _ = (mode, first, count);
    }

    pub fn draw_elements(&mut self, mode: u32, count: i32, kind: u32, offset: usize) {
        self.dirty = true;
        #[cfg(target_os = "macos")]
        if let Some(ref c) = self.inner {
            c.make_current();
            unsafe {
                macos_cgl::glDrawElements(mode, count, kind, offset as *const std::ffi::c_void)
            };
        }
        let _ = (mode, count, kind, offset);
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
            let mut val = 0i32;
            unsafe { macos_cgl::glGetIntegerv(pname, &mut val) };
            return val;
        }
        match pname {
            gl_const::MAX_TEXTURE_SIZE | gl_const::MAX_RENDERBUFFER_SIZE => 4096,
            gl_const::MAX_VERTEX_ATTRIBS => 16,
            _ => 0,
        }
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
        pub fn glClearColor(r: f32, g: f32, b: f32, a: f32);
        pub fn glClearDepth(d: f64);
        pub fn glClear(mask: u32);
        pub fn glEnable(cap: u32);
        pub fn glDisable(cap: u32);
        pub fn glBlendFunc(sfactor: u32, dfactor: u32);
        pub fn glDepthFunc(func: u32);
        pub fn glDepthMask(flag: u8);
        pub fn glFinish();
        pub fn glGetError() -> u32;
        pub fn glGetIntegerv(pname: u32, params: *mut i32);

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

        pub fn glGenRenderbuffers(n: i32, ids: *mut u32);
        pub fn glDeleteRenderbuffers(n: i32, ids: *const u32);
        pub fn glBindRenderbuffer(target: u32, rb: u32);
        pub fn glRenderbufferStorage(target: u32, internal_fmt: u32, w: i32, h: i32);

        pub fn glGenTextures(n: i32, ids: *mut u32);
        pub fn glDeleteTextures(n: i32, ids: *const u32);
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
        pub fn glTexParameteri(target: u32, pname: u32, param: i32);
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
        pub fn glBindBuffer(target: u32, buf: u32);
        pub fn glBufferData(target: u32, size: isize, data: *const c_void, usage: u32);

        pub fn glCreateShader(kind: u32) -> u32;
        pub fn glShaderSource(shader: u32, count: i32, strings: *const *const i8, lengths: *const i32);
        pub fn glCompileShader(shader: u32);
        pub fn glGetShaderiv(shader: u32, pname: u32, params: *mut i32);
        pub fn glGetShaderInfoLog(shader: u32, max_len: i32, len: *mut i32, log: *mut i8);

        pub fn glCreateProgram() -> u32;
        pub fn glAttachShader(prog: u32, shader: u32);
        pub fn glLinkProgram(prog: u32);
        pub fn glGetProgramiv(prog: u32, pname: u32, params: *mut i32);
        pub fn glGetProgramInfoLog(prog: u32, max_len: i32, len: *mut i32, log: *mut i8);
        pub fn glUseProgram(prog: u32);

        pub fn glGetAttribLocation(prog: u32, name: *const i8) -> i32;
        pub fn glGetUniformLocation(prog: u32, name: *const i8) -> i32;
        pub fn glEnableVertexAttribArray(idx: u32);
        pub fn glVertexAttribPointer(
            idx: u32,
            size: i32,
            kind: u32,
            normalized: u8,
            stride: i32,
            ptr: *const c_void,
        );
        pub fn glUniform1i(loc: i32, v: i32);
        pub fn glUniform1f(loc: i32, v: f32);
        pub fn glUniform2f(loc: i32, x: f32, y: f32);
        pub fn glUniform3f(loc: i32, x: f32, y: f32, z: f32);
        pub fn glUniform4f(loc: i32, x: f32, y: f32, z: f32, w: f32);
        pub fn glUniformMatrix4fv(loc: i32, count: i32, transpose: u8, val: *const f32);

        pub fn glDrawArrays(mode: u32, first: i32, count: i32);
        pub fn glDrawElements(mode: u32, count: i32, kind: u32, indices: *const c_void);
    }

    pub struct CglState {
        ctx: CGLContextObj,
        fbo: u32,
        color_tex: u32,
        depth_rbo: u32,
        default_vao: u32,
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
                    width: 0,
                    height: 0,
                };
                st.resize(width, height);
                Ok(st)
            }
        }

        pub fn make_current(&self) {
            unsafe {
                CGLSetCurrentContext(self.ctx);
                glBindFramebuffer(FRAMEBUFFER, self.fbo);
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
                glViewport(0, 0, self.width as i32, self.height as i32);
            }
        }

        pub fn read_image(&self) -> SkImage {
            let w = self.width as usize;
            let h = self.height as usize;
            let mut raw = vec![0u8; w * h * 4];
            unsafe {
                self.make_current();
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
