//! Pure-Rust zero-dependency PNG encoder (for screenshots) and decoder (for `<img>`).

/// Encodes an RGBA8888 buffer into a valid PNG binary using RFC 1950 zlib stored blocks.
pub fn encode_png_rgba(width: u32, height: u32, rgba: &[u8]) -> Result<Vec<u8>, String> {
    let expected = (width as usize)
        .checked_mul(height as usize)
        .and_then(|n| n.checked_mul(4))
        .ok_or_else(|| "PNG dimensions overflow".to_string())?;
    if rgba.len() < expected {
        return Err("RGBA buffer smaller than width*height*4".into());
    }
    let mut out = Vec::with_capacity(expected + 128);
    // PNG signature
    out.extend_from_slice(&[137, 80, 78, 71, 13, 10, 26, 10]);

    // IHDR
    let mut ihdr = Vec::with_capacity(13);
    ihdr.extend_from_slice(&width.to_be_bytes());
    ihdr.extend_from_slice(&height.to_be_bytes());
    ihdr.push(8); // bit depth
    ihdr.push(6); // color type RGBA
    ihdr.push(0); // compression
    ihdr.push(0); // filter
    ihdr.push(0); // interlace
    write_chunk(&mut out, b"IHDR", &ihdr);

    // Build unfiltered scanlines: [0, R, G, B, A, ...] per row
    let row_bytes = (width as usize) * 4;
    let mut raw = Vec::with_capacity((row_bytes + 1) * (height as usize));
    for y in 0..height as usize {
        raw.push(0); // Filter type 0 (None)
        let off = y * row_bytes;
        raw.extend_from_slice(&rgba[off..off + row_bytes]);
    }

    // Wrap in valid zlib stream (stored deflate blocks + Adler-32)
    let mut zlib = Vec::with_capacity(raw.len() + 64);
    zlib.push(0x78);
    zlib.push(0x01);
    let mut pos = 0;
    while pos < raw.len() {
        let len = (raw.len() - pos).min(65_535);
        let is_last = pos + len >= raw.len();
        zlib.push(if is_last { 0x01 } else { 0x00 });
        let l16 = len as u16;
        zlib.extend_from_slice(&l16.to_le_bytes());
        zlib.extend_from_slice(&(!l16).to_le_bytes());
        zlib.extend_from_slice(&raw[pos..pos + len]);
        pos += len;
    }
    zlib.extend_from_slice(&adler32(&raw).to_be_bytes());
    write_chunk(&mut out, b"IDAT", &zlib);

    // IEND
    write_chunk(&mut out, b"IEND", &[]);
    Ok(out)
}

/// Decodes a basic uncompressed/stored-zlib RGBA/RGB PNG back into `(width, height, rgba)`.
pub fn decode_png_rgba(data: &[u8]) -> Result<(u32, u32, Vec<u8>), String> {
    if data.len() < 8 || &data[0..8] != b"\x89PNG\r\n\x1a\n" {
        return Err("invalid PNG signature".into());
    }
    let mut pos = 8;
    let mut width = 0u32;
    let mut height = 0u32;
    let mut color_type = 0u8;
    let mut idat = Vec::new();
    while pos + 12 <= data.len() {
        let len = u32::from_be_bytes(data[pos..pos + 4].try_into().unwrap()) as usize;
        let kind = &data[pos + 4..pos + 8];
        if pos + 12 + len > data.len() {
            return Err("truncated PNG chunk".into());
        }
        let payload = &data[pos + 8..pos + 8 + len];
        match kind {
            b"IHDR" if len >= 13 => {
                width = u32::from_be_bytes(payload[0..4].try_into().unwrap());
                height = u32::from_be_bytes(payload[4..8].try_into().unwrap());
                color_type = payload[9];
            }
            b"IDAT" => idat.extend_from_slice(payload),
            b"IEND" => break,
            _ => {}
        }
        pos += 12 + len;
    }
    if width == 0 || height == 0 || idat.len() < 6 {
        return Err("invalid or empty PNG image".into());
    }
    let raw = inflate_zlib(&idat)?;
    let bpp: usize = match color_type {
        6 => 4,
        2 => 3,
        _ => return Err(format!("unsupported PNG color type {color_type}")),
    };
    let stride = (width as usize) * bpp;
    let mut prev_row = vec![0u8; stride];
    let mut cur_row = vec![0u8; stride];
    let mut rgba = Vec::with_capacity((width as usize) * (height as usize) * 4);
    let mut rpos = 0;
    for _y in 0..height as usize {
        if rpos + 1 + stride > raw.len() {
            return Err("truncated PNG scanline".into());
        }
        let filter = raw[rpos];
        rpos += 1;
        let line = &raw[rpos..rpos + stride];
        rpos += stride;
        for i in 0..stride {
            let a = if i >= bpp { cur_row[i - bpp] } else { 0 };
            let b = prev_row[i];
            let c = if i >= bpp { prev_row[i - bpp] } else { 0 };
            cur_row[i] = match filter {
                0 => line[i],
                1 => line[i].wrapping_add(a),
                2 => line[i].wrapping_add(b),
                3 => line[i].wrapping_add(((a as u16 + b as u16) / 2) as u8),
                4 => line[i].wrapping_add(paeth(a, b, c)),
                _ => line[i],
            };
        }
        if bpp == 4 {
            rgba.extend_from_slice(&cur_row);
        } else {
            for px in cur_row.chunks_exact(3) {
                rgba.extend_from_slice(&[px[0], px[1], px[2], 255]);
            }
        }
        prev_row.copy_from_slice(&cur_row);
    }
    Ok((width, height, rgba))
}

fn paeth(a: u8, b: u8, c: u8) -> u8 {
    let p = a as i32 + b as i32 - c as i32;
    let pa = (p - a as i32).abs();
    let pb = (p - b as i32).abs();
    let pc = (p - c as i32).abs();
    if pa <= pb && pa <= pc {
        a
    } else if pb <= pc {
        b
    } else {
        c
    }
}

fn inflate_zlib(zlib: &[u8]) -> Result<Vec<u8>, String> {
    if zlib.len() < 6 {
        return Err("short zlib stream".into());
    }
    let mut out = Vec::new();
    let mut pos = 2; // skip CMF/FLG
    loop {
        if pos >= zlib.len() {
            break;
        }
        let b = zlib[pos];
        let bfinal = b & 1;
        let btype = (b >> 1) & 3;
        if btype == 0 {
            // Stored block (byte-aligned)
            pos += 1;
            if pos + 4 > zlib.len() {
                return Err("truncated stored deflate block".into());
            }
            let len = u16::from_le_bytes([zlib[pos], zlib[pos + 1]]) as usize;
            pos += 4;
            if pos + len > zlib.len() {
                return Err("truncated stored deflate data".into());
            }
            out.extend_from_slice(&zlib[pos..pos + len]);
            pos += len;
        } else {
            return Err("compressed PNG inflate block not supported by minimal decoder".into());
        }
        if bfinal != 0 {
            break;
        }
    }
    Ok(out)
}

fn write_chunk(out: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) {
    out.extend_from_slice(&(data.len() as u32).to_be_bytes());
    out.extend_from_slice(kind);
    out.extend_from_slice(data);
    let mut crc = 0xffff_ffffu32;
    for &b in kind.iter().chain(data.iter()) {
        crc = crc32_step(crc, b);
    }
    out.extend_from_slice(&(!crc).to_be_bytes());
}

fn crc32_step(mut crc: u32, byte: u8) -> u32 {
    crc ^= byte as u32;
    for _ in 0..8 {
        let mask = (crc & 1).wrapping_neg();
        crc = (crc >> 1) ^ (0xedb8_8320 & mask);
    }
    crc
}

fn adler32(data: &[u8]) -> u32 {
    let mut a = 1u32;
    let mut b = 0u32;
    for &byte in data {
        a = (a + byte as u32) % 65521;
        b = (b + a) % 65521;
    }
    (b << 16) | a
}
