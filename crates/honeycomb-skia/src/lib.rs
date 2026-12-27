//! `honeycomb-skia` — Zero-dependency pure-Rust Skia 2D graphics engine for Honeycomb.

pub mod canvas;
pub mod color;
pub mod font;
#[cfg(target_os = "macos")]
pub mod macos_native;
pub mod paint;
pub mod path;
pub mod png;

pub use canvas::{DrawCmd, SkCanvas, SkImage, SkPicture, SkSurface};
pub use color::{BlendMode, SkColor, SkMatrix, SkPoint, SkRRect, SkRect};
pub use font::SkFont;
pub use paint::{GradientStop, PaintStyle, SkPaint, SkShader};
pub use path::SkPath;
pub use png::{decode_png_rgba, encode_png_rgba};

/// Decodes PNG, JPEG, WebP, GIF, or HEIC bytes into an [`SkImage`] (hardware ImageIO on macOS,
/// pure-Rust PNG decoder on WASI / other targets).
pub fn decode_image(bytes: &[u8]) -> Result<SkImage, String> {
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
}
