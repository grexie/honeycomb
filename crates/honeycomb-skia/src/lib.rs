//! `honeycomb-skia` — Zero-dependency pure-Rust Skia 2D graphics engine for Honeycomb.

pub mod canvas;
pub mod color;
pub mod font;
#[cfg(target_os = "macos")]
pub mod macos_native;
pub mod paint;
pub mod path;
pub mod png;
pub mod svg;
pub mod webgl;

pub use canvas::{DrawCmd, SkCanvas, SkImage, SkPicture, SkSurface};
pub use color::{BlendMode, SkColor, SkMatrix, SkPoint, SkRRect, SkRect};
pub use font::SkFont;
pub use paint::{GradientStop, PaintStyle, SkPaint, SkShader};
pub use path::SkPath;
pub use png::{decode_png_rgba, encode_png_rgba};
pub use svg::{is_svg_bytes, rasterize_svg, tint_mask_image};
pub use webgl::WebGlContext;

/// Decodes SVG, PNG, JPEG, WebP, GIF, or HEIC bytes into an [`SkImage`] (SVG vector rasterizer +
/// hardware ImageIO on macOS, pure-Rust PNG decoder on WASI / other targets).
pub fn decode_image(bytes: &[u8]) -> Result<SkImage, String> {
    if svg::is_svg_bytes(bytes) {
        if let Ok(s) = std::str::from_utf8(bytes) {
            return svg::rasterize_svg(s, 256, 256, SkColor::BLACK, 0.0);
        }
    }
    #[cfg(target_os = "macos")]
    {
        if let Ok((w, h, rgba)) = macos_native::decode_image_imageio(bytes) {
            return Ok(SkImage { width: w, height: h, rgba });
        }
    }
    let (w, h, rgba) = decode_png_rgba(bytes)?;
    Ok(SkImage { width: w, height: h, rgba })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn draws_rrect_gradient_text_and_roundtrips_png() {
        let mut surface = SkSurface::new(64, 64);
        {
            let mut canvas = surface.canvas();
            canvas.clear(SkColor::WHITE);
            let grad = SkShader::LinearGradient {
                start: SkPoint::new(0.0, 0.0),
                end: SkPoint::new(64.0, 0.0),
                stops: vec![
                    GradientStop { offset: 0.0, color: SkColor::rgb(255, 0, 0) },
                    GradientStop { offset: 1.0, color: SkColor::rgb(0, 0, 255) },
                ],
            };
            let paint = SkPaint::fill(SkColor::BLACK).with_shader(grad);
            canvas.draw_rrect(
                SkRRect::from_rect_xy(SkRect::from_xywh(4.0, 4.0, 56.0, 56.0), 8.0, 8.0),
                &paint,
            );
            canvas.draw_text("Hi", 14.0, 24.0, SkFont::new(16.0), SkColor::WHITE);
        }
        assert!(surface.pixel(10, 32).r > 150);
        assert!(surface.pixel(54, 32).b > 150);

        let png = surface.encode_png().unwrap();
        assert_eq!(&png[0..8], b"\x89PNG\r\n\x1a\n");
        let (w, h, rgba) = decode_png_rgba(&png).unwrap();
        assert_eq!((w, h), (64, 64));
        assert_eq!(rgba, surface.pixels);
    }

    #[test]
    fn rasterizes_svg_and_renders_hardware_webgl_triangle() {
        let svg = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 64 64">
            <rect x="2" y="2" width="60" height="60" rx="12" fill="#558eff"/>
            <path d="M16 32 L32 16 L48 32 Z" fill="#ffffff"/>
        </svg>"##;
        let img = decode_image(svg.as_bytes()).expect("svg decode");
        assert_eq!((img.width, img.height), (256, 256));
        // Center-ish pixel inside white triangle should be bright
        let mid = ((110 * 256 + 128) * 4) as usize;
        assert!(img.rgba[mid] > 200 && img.rgba[mid + 3] > 200);

        let mut gl = WebGlContext::new(64, 64, true).expect("webgl ctx");
        gl.clear_color(0.1, 0.2, 0.8, 1.0);
        gl.clear(webgl::gl_const::COLOR_BUFFER_BIT);
        let vs = gl.create_shader(webgl::gl_const::VERTEX_SHADER);
        gl.shader_source(
            vs,
            "attribute vec2 aPos; void main() { gl_Position = vec4(aPos, 0.0, 1.0); }",
            false,
        );
        gl.compile_shader(vs);
        assert_eq!(gl.get_shader_parameter(vs, webgl::gl_const::COMPILE_STATUS), 1);

        let fs = gl.create_shader(webgl::gl_const::FRAGMENT_SHADER);
        gl.shader_source(
            fs,
            "precision mediump float; void main() { gl_FragColor = vec4(1.0, 0.5, 0.0, 1.0); }",
            true,
        );
        gl.compile_shader(fs);
        assert_eq!(gl.get_shader_parameter(fs, webgl::gl_const::COMPILE_STATUS), 1);

        let prog = gl.create_program();
        gl.attach_shader(prog, vs);
        gl.attach_shader(prog, fs);
        gl.link_program(prog);
        assert_eq!(gl.get_program_parameter(prog, webgl::gl_const::LINK_STATUS), 1);
        gl.use_program(prog);

        let verts: [f32; 6] = [-1.0, -1.0, 1.0, -1.0, 0.0, 1.0];
        let vbo = gl.create_buffer();
        gl.bind_buffer(webgl::gl_const::ARRAY_BUFFER, vbo);
        let bytes: Vec<u8> = verts.iter().flat_map(|f| f.to_ne_bytes()).collect();
        gl.buffer_data_bytes(webgl::gl_const::ARRAY_BUFFER, &bytes, webgl::gl_const::STATIC_DRAW);
        let loc = gl.get_attrib_location(prog, "aPos") as u32;
        gl.enable_vertex_attrib_array(loc);
        gl.vertex_attrib_pointer(loc, 2, webgl::gl_const::FLOAT, false, 0, 0);
        gl.draw_arrays(webgl::gl_const::TRIANGLES, 0, 3);

        let fb = gl.read_image();
        assert_eq!((fb.width, fb.height), (64, 64));
        // Center pixel (32, 32) is inside orange triangle (255, ~128, 0)
        let center = (32 * 64 + 32) * 4;
        assert!(fb.rgba[center] > 220 && fb.rgba[center + 1] > 100 && fb.rgba[center + 2] < 30);
    }
}
