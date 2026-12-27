//! Native macOS CoreText typography & ImageIO hardware image decoder (zero external crates!).
//!
//! Uses standard macOS system frameworks (`CoreText`, `CoreGraphics`, `CoreFoundation`, `ImageIO`)
//! so Honeycomb gets Safari-grade Retina SF Pro / Menlo text rendering, full Unicode support,
//! exact typographic metrics, and hardware PNG/JPEG/WebP/GIF/HEIC decoding with **0 KB** crate bloat.

#![cfg(target_os = "macos")]
#![allow(non_camel_case_types, non_snake_case, dead_code)]

use crate::color::SkColor;
use crate::font::SkFont;
use std::collections::HashMap;
use std::ffi::{c_char, c_void, CString};
use std::sync::{Arc, Mutex, OnceLock};

type CFTypeRef = *const c_void;
type CFStringRef = *const c_void;
type CFAllocatorRef = *const c_void;
type CFDictionaryRef = *const c_void;
type CFAttributedStringRef = *const c_void;
type CTFontRef = *const c_void;
type CTLineRef = *const c_void;
type CGContextRef = *mut c_void;
type CGColorSpaceRef = *mut c_void;
type CGImageRef = *mut c_void;
type CFDataRef = *const c_void;
type CGImageSourceRef = *const c_void;
type CGFloat = f64;

#[repr(C)]
#[derive(Clone, Copy)]
struct CGRect {
    x: CGFloat,
    y: CGFloat,
    w: CGFloat,
    h: CGFloat,
}

#[link(name = "CoreFoundation", kind = "framework")]
extern "C" {
    static kCFAllocatorDefault: CFAllocatorRef;
    static kCFTypeDictionaryKeyCallBacks: c_void;
    static kCFTypeDictionaryValueCallBacks: c_void;
    fn CFRelease(cf: CFTypeRef);
    fn CFStringCreateWithCString(
        alloc: CFAllocatorRef,
        c_str: *const c_char,
        encoding: u32,
    ) -> CFStringRef;
    fn CFDictionaryCreate(
        alloc: CFAllocatorRef,
        keys: *const *const c_void,
        values: *const *const c_void,
        num_values: isize,
        key_cb: *const c_void,
        val_cb: *const c_void,
    ) -> CFDictionaryRef;
    fn CFAttributedStringCreate(
        alloc: CFAllocatorRef,
        string: CFStringRef,
        attributes: CFDictionaryRef,
    ) -> CFAttributedStringRef;
    fn CFDataCreate(alloc: CFAllocatorRef, bytes: *const u8, length: isize) -> CFDataRef;
}

#[link(name = "CoreText", kind = "framework")]
extern "C" {
    static kCTFontAttributeName: CFStringRef;
    static kCTForegroundColorFromContextAttributeName: CFStringRef;
    fn CTFontCreateWithName(name: CFStringRef, size: CGFloat, matrix: *const c_void) -> CTFontRef;
    fn CTLineCreateWithAttributedString(attr_str: CFAttributedStringRef) -> CTLineRef;
    fn CTLineGetTypographicBounds(
        line: CTLineRef,
        ascent: *mut CGFloat,
        descent: *mut CGFloat,
        leading: *mut CGFloat,
    ) -> CGFloat;
    fn CTLineDraw(line: CTLineRef, context: CGContextRef);
}

#[link(name = "CoreGraphics", kind = "framework")]
extern "C" {
    fn CGColorSpaceCreateDeviceRGB() -> CGColorSpaceRef;
    fn CGColorSpaceRelease(space: CGColorSpaceRef);
    fn CGBitmapContextCreate(
        data: *mut c_void,
        width: usize,
        height: usize,
        bits_per_component: usize,
        bytes_per_row: usize,
        space: CGColorSpaceRef,
        bitmap_info: u32,
    ) -> CGContextRef;
    fn CGContextRelease(c: CGContextRef);
    fn CGContextSetRGBFillColor(c: CGContextRef, r: CGFloat, g: CGFloat, b: CGFloat, a: CGFloat);
    fn CGContextSetTextPosition(c: CGContextRef, x: CGFloat, y: CGFloat);
    fn CGContextSetShouldAntialias(c: CGContextRef, should: bool);
    fn CGContextSetShouldSmoothFonts(c: CGContextRef, should: bool);
    fn CGContextSetAllowsFontSmoothing(c: CGContextRef, allows: bool);
    fn CGContextDrawImage(c: CGContextRef, rect: CGRect, image: CGImageRef);
    fn CGImageGetWidth(image: CGImageRef) -> usize;
    fn CGImageGetHeight(image: CGImageRef) -> usize;
    fn CGImageRelease(image: CGImageRef);
}

#[link(name = "ImageIO", kind = "framework")]
extern "C" {
    fn CGImageSourceCreateWithData(data: CFDataRef, options: CFDictionaryRef) -> CGImageSourceRef;
    fn CGImageSourceCreateImageAtIndex(
        isrc: CGImageSourceRef,
        index: usize,
        options: CFDictionaryRef,
    ) -> CGImageRef;
}

const K_CF_STRING_ENCODING_UTF8: u32 = 0x0800_0100;
const K_CF_BOOLEAN_TRUE_SENTINEL: usize = 1;

#[link(name = "CoreFoundation", kind = "framework")]
extern "C" {
    static kCFBooleanTrue: CFTypeRef;
}

fn font_name_for(font: SkFont) -> &'static str {
    if font.monospace {
        if font.bold { "Menlo-Bold" } else { "Menlo-Regular" }
    } else if font.bold {
        "HelveticaNeue-Bold"
    } else {
        "HelveticaNeue"
    }
}

fn get_cached_ctfont(font: SkFont, pixel_scale: f32) -> usize {
    static FONT_CACHE: OnceLock<Mutex<HashMap<(&'static str, u32), usize>>> = OnceLock::new();
    let cache = FONT_CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    let name = font_name_for(font);
    let px_key = ((font.size * pixel_scale) * 10.0).round() as u32;
    let mut g = cache.lock().unwrap();
    if let Some(&ptr) = g.get(&(name, px_key)) {
        return ptr;
    }
    unsafe {
        let c_name = CString::new(name).unwrap();
        let cf_name = CFStringCreateWithCString(
            kCFAllocatorDefault,
            c_name.as_ptr(),
            K_CF_STRING_ENCODING_UTF8,
        );
        let ct_font = CTFontCreateWithName(
            cf_name,
            (font.size * pixel_scale) as CGFloat,
            std::ptr::null(),
        );
        CFRelease(cf_name);
        g.insert((name, px_key), ct_font as usize);
        ct_font as usize
    }
}

type MeasureCacheKey = (String, u16, bool, bool);
type RasterCacheKey = (String, u16, bool, bool, u32, u16);
type RasterBitmap = Arc<(u32, u32, f32, Vec<u8>)>;

/// Measures exact CoreText advance width in logical CSS pixels (cached).
pub fn measure_text_coretext(text: &str, font: SkFont) -> f32 {
    if text.is_empty() {
        return 0.0;
    }
    static MEASURE_CACHE: OnceLock<Mutex<HashMap<MeasureCacheKey, f32>>> = OnceLock::new();
    let cache = MEASURE_CACHE.get_or_init(|| Mutex::new(HashMap::with_capacity(512)));
    let key = (
        text.to_string(),
        (font.size * 10.0).round() as u16,
        font.bold,
        font.monospace,
    );
    if let Ok(g) = cache.lock() {
        if let Some(&w) = g.get(&key) {
            return w;
        }
    }
    let width = unsafe {
        let Ok(c_text) = CString::new(text) else {
            return text.len() as f32 * font.size * 0.55;
        };
        let cf_str = CFStringCreateWithCString(
            kCFAllocatorDefault,
            c_text.as_ptr(),
            K_CF_STRING_ENCODING_UTF8,
        );
        if cf_str.is_null() {
            return text.len() as f32 * font.size * 0.55;
        }
        let ct_font = get_cached_ctfont(font, 1.0) as CTFontRef;
        let keys = [kCTFontAttributeName as *const c_void];
        let vals = [ct_font as *const c_void];
        let dict = CFDictionaryCreate(
            kCFAllocatorDefault,
            keys.as_ptr(),
            vals.as_ptr(),
            1,
            &kCFTypeDictionaryKeyCallBacks,
            &kCFTypeDictionaryValueCallBacks,
        );
        let attr = CFAttributedStringCreate(kCFAllocatorDefault, cf_str, dict);
        let line = CTLineCreateWithAttributedString(attr);
        let mut ascent = 0.0;
        let mut descent = 0.0;
        let mut leading = 0.0;
        let w = CTLineGetTypographicBounds(line, &mut ascent, &mut descent, &mut leading);
        CFRelease(line);
        CFRelease(attr);
        CFRelease(dict);
        CFRelease(cf_str);
        w as f32
    };
    if let Ok(mut g) = cache.lock() {
        if g.len() >= 2048 {
            g.clear();
        }
        g.insert(key, width);
    }
    width
}

/// Rasterizes a text run into a tight premultiplied RGBA8888 bitmap at native `scale` (e.g. 2.0 on Retina),
/// backed by an in-memory cache so scrolling and repaints reuse cached Retina text bitmaps with zero CGContext allocations.
pub fn rasterize_text_coretext(
    text: &str,
    font: SkFont,
    color: SkColor,
    scale: f32,
) -> Option<RasterBitmap> {
    if text.is_empty() {
        return None;
    }
    let scale = scale.clamp(1.0, 4.0);
    static RASTER_CACHE: OnceLock<Mutex<HashMap<RasterCacheKey, RasterBitmap>>> = OnceLock::new();
    let cache = RASTER_CACHE.get_or_init(|| Mutex::new(HashMap::with_capacity(512)));
    let col_key = ((color.r as u32) << 24)
        | ((color.g as u32) << 16)
        | ((color.b as u32) << 8)
        | (color.a as u32);
    let key = (
        text.to_string(),
        (font.size * 10.0).round() as u16,
        font.bold,
        font.monospace,
        col_key,
        (scale * 100.0).round() as u16,
    );
    if let Ok(g) = cache.lock() {
        if let Some(bmp) = g.get(&key) {
            return Some(bmp.clone());
        }
    }
    let c_text = CString::new(text).ok()?;
    let bmp = unsafe {
        let cf_str = CFStringCreateWithCString(
            kCFAllocatorDefault,
            c_text.as_ptr(),
            K_CF_STRING_ENCODING_UTF8,
        );
        if cf_str.is_null() {
            return None;
        }
        let ct_font = get_cached_ctfont(font, scale) as CTFontRef;
        let keys = [
            kCTFontAttributeName as *const c_void,
            kCTForegroundColorFromContextAttributeName as *const c_void,
        ];
        let vals = [ct_font as *const c_void, kCFBooleanTrue as *const c_void];
        let dict = CFDictionaryCreate(
            kCFAllocatorDefault,
            keys.as_ptr(),
            vals.as_ptr(),
            2,
            &kCFTypeDictionaryKeyCallBacks,
            &kCFTypeDictionaryValueCallBacks,
        );
        let attr = CFAttributedStringCreate(kCFAllocatorDefault, cf_str, dict);
        let line = CTLineCreateWithAttributedString(attr);
        let mut ascent = 0.0;
        let mut descent = 0.0;
        let mut leading = 0.0;
        let width_f = CTLineGetTypographicBounds(line, &mut ascent, &mut descent, &mut leading);

        let pad = (2.0 * scale).ceil() as u32;
        let w = (width_f.ceil() as u32 + pad * 2).clamp(1, 8192);
        let h = ((ascent + descent).ceil() as u32 + pad * 2).clamp(1, 1024);
        let mut buf = vec![0u8; (w as usize) * (h as usize) * 4];

        let space = CGColorSpaceCreateDeviceRGB();
        // RGBA8888 premultiplied last, big-endian byte order
        const BITMAP_INFO: u32 = (4 << 12) | 1;
        let ctx = CGBitmapContextCreate(
            buf.as_mut_ptr() as *mut c_void,
            w as usize,
            h as usize,
            8,
            (w as usize) * 4,
            space,
            BITMAP_INFO,
        );
        if !ctx.is_null() {
            CGContextSetShouldAntialias(ctx, true);
            CGContextSetAllowsFontSmoothing(ctx, true);
            CGContextSetShouldSmoothFonts(ctx, true);
            CGContextSetRGBFillColor(
                ctx,
                color.r as CGFloat / 255.0,
                color.g as CGFloat / 255.0,
                color.b as CGFloat / 255.0,
                color.a as CGFloat / 255.0,
            );
            // CoreGraphics origin is bottom-left; place baseline at descent + pad
            let baseline_y = descent + pad as CGFloat;
            CGContextSetTextPosition(ctx, pad as CGFloat, baseline_y);
            CTLineDraw(line, ctx);
            CGContextRelease(ctx);
        }
        CGColorSpaceRelease(space);
        CFRelease(line);
        CFRelease(attr);
        CFRelease(dict);
        CFRelease(cf_str);
        Arc::new((w, h, pad as f32, buf))
    };
    if let Ok(mut g) = cache.lock() {
        if g.len() >= 512 {
            g.clear();
        }
        g.insert(key, bmp.clone());
    }
    Some(bmp)
}

/// Decodes PNG, JPEG, WebP, GIF, HEIC, TIFF, or BMP bytes into RGBA8888 using macOS `ImageIO.framework`.
pub fn decode_image_imageio(data: &[u8]) -> Result<(u32, u32, Vec<u8>), String> {
    if data.is_empty() {
        return Err("empty image data".into());
    }
    unsafe {
        let cf_data = CFDataCreate(kCFAllocatorDefault, data.as_ptr(), data.len() as isize);
        if cf_data.is_null() {
            return Err("CFDataCreate failed".into());
        }
        let src = CGImageSourceCreateWithData(cf_data, std::ptr::null());
        CFRelease(cf_data);
        if src.is_null() {
            return Err("ImageIO could not recognize image format".into());
        }
        let img = CGImageSourceCreateImageAtIndex(src, 0, std::ptr::null());
        CFRelease(src);
        if img.is_null() {
            return Err("ImageIO failed to decode frame 0".into());
        }
        let w = CGImageGetWidth(img);
        let h = CGImageGetHeight(img);
        if w == 0 || h == 0 || w > 8192 || h > 8192 {
            CGImageRelease(img);
            return Err(format!("invalid decoded image dimensions {w}x{h}"));
        }
        let mut rgba = vec![0u8; w * h * 4];
        let space = CGColorSpaceCreateDeviceRGB();
        const BITMAP_INFO: u32 = (4 << 12) | 1; // RGBA8888 premultiplied
        let ctx = CGBitmapContextCreate(
            rgba.as_mut_ptr() as *mut c_void,
            w,
            h,
            8,
            w * 4,
            space,
            BITMAP_INFO,
        );
        if !ctx.is_null() {
            CGContextDrawImage(
                ctx,
                CGRect {
                    x: 0.0,
                    y: 0.0,
                    w: w as CGFloat,
                    h: h as CGFloat,
                },
                img,
            );
            CGContextRelease(ctx);
        }
        CGColorSpaceRelease(space);
        CGImageRelease(img);
        // Un-premultiply RGBA for consistent straight-alpha blending in SkCanvas
        for px in rgba.chunks_exact_mut(4) {
            let a = px[3];
            if a > 0 && a < 255 {
                let af = 255.0 / a as f32;
                px[0] = ((px[0] as f32 * af).min(255.0)) as u8;
                px[1] = ((px[1] as f32 * af).min(255.0)) as u8;
                px[2] = ((px[2] as f32 * af).min(255.0)) as u8;
            }
        }
        Ok((w as u32, h as u32, rgba))
    }
}
