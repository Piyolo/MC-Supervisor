//! Minimal PNG encoder: 8-bit RGB/RGBA, filter 0, stored (uncompressed)
//! deflate.
//!
//! The hub needs a 64×64 `server-icon.png` on disk and nothing else — no
//! decoder, no palette, no interlacing. Keeping the deflate stream *stored*
//! means the whole format is a few dozen lines of pure Rust: no image crate,
//! no C toolchain, and the output is still a file every Minecraft client and
//! image viewer accepts.

/// The 8-byte PNG signature.
pub const SIGNATURE: [u8; 8] = [0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];

/// Encode `rgb` (row-major, 3 bytes per pixel) as an `width × height` PNG.
///
/// Panics when `rgb` does not hold exactly `width * height * 3` bytes — a
/// programming error in the caller, not a runtime condition.
pub fn encode_rgb_8(width: u32, height: u32, rgb: &[u8]) -> Vec<u8> {
    encode(width, height, rgb, 3, 2) // truecolour
}

/// Encode `rgba` (row-major, 4 bytes per pixel) as an `width × height` PNG.
///
/// Minecraft's `server-icon.png` accepts RGBA, and the procedural icon
/// presets keep every pixel opaque, so the alpha channel is always 255.
pub fn encode_rgba_8(width: u32, height: u32, rgba: &[u8]) -> Vec<u8> {
    encode(width, height, rgba, 4, 6) // truecolour + alpha
}

/// Shared encoder: `bpp` bytes per pixel, `colour_type` per the PNG spec
/// (2 = RGB, 6 = RGBA). 8-bit depth, filter 0, no interlace.
fn encode(width: u32, height: u32, pixels: &[u8], bpp: usize, colour_type: u8) -> Vec<u8> {
    let stride = width as usize * bpp;
    assert_eq!(
        pixels.len(),
        stride * height as usize,
        "pixel buffer does not match the declared size"
    );

    // Each scanline is prefixed with filter type 0 (None).
    let mut raw = Vec::with_capacity((stride + 1) * height as usize);
    for row in pixels.chunks(stride) {
        raw.push(0);
        raw.extend_from_slice(row);
    }

    let mut out = Vec::with_capacity(raw.len() + 64);
    out.extend_from_slice(&SIGNATURE);

    let mut ihdr = Vec::with_capacity(13);
    ihdr.extend_from_slice(&width.to_be_bytes());
    ihdr.extend_from_slice(&height.to_be_bytes());
    ihdr.extend_from_slice(&[8, colour_type, 0, 0, 0]); // 8-bit, no interlace
    push_chunk(&mut out, b"IHDR", &ihdr);
    push_chunk(&mut out, b"IDAT", &zlib_store(&raw));
    push_chunk(&mut out, b"IEND", &[]);
    out
}

/// `<length><type><data><crc>` — the CRC covers the type bytes plus the data.
fn push_chunk(out: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) {
    out.extend_from_slice(&(data.len() as u32).to_be_bytes());
    out.extend_from_slice(kind);
    out.extend_from_slice(data);
    let mut crc_input = Vec::with_capacity(4 + data.len());
    crc_input.extend_from_slice(kind);
    crc_input.extend_from_slice(data);
    out.extend_from_slice(&crc32(&crc_input).to_be_bytes());
}

/// zlib stream: 2-byte header, stored deflate blocks, then Adler-32.
fn zlib_store(data: &[u8]) -> Vec<u8> {
    let mut out = vec![0x78, 0x01];
    let blocks: Vec<&[u8]> = if data.is_empty() {
        vec![&[]]
    } else {
        data.chunks(0xFFFF).collect()
    };
    let last = blocks.len() - 1;
    for (i, block) in blocks.iter().enumerate() {
        let len = block.len() as u16;
        // BFINAL on the last block only; BTYPE = 00 (stored) throughout.
        out.push(if i == last { 0x01 } else { 0x00 });
        out.extend_from_slice(&len.to_le_bytes());
        out.extend_from_slice(&(!len).to_le_bytes());
        out.extend_from_slice(block);
    }
    out.extend_from_slice(&adler32(data).to_be_bytes());
    out
}

/// CRC-32 (IEEE 802.3), the checksum PNG uses for every chunk.
pub fn crc32(data: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for &byte in data {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
        }
    }
    !crc
}

/// Adler-32, the checksum at the end of every zlib stream.
pub fn adler32(data: &[u8]) -> u32 {
    const BASE: u32 = 65521;
    let (mut a, mut b) = (1u32, 0u32);
    for &byte in data {
        a = (a + u32::from(byte)) % BASE;
        b = (b + a) % BASE;
    }
    (b << 16) | a
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Standard check values: these anchor the checksums independently of
    /// this file's implementation.
    #[test]
    fn checksums_match_the_published_check_values() {
        assert_eq!(crc32(b"123456789"), 0xCBF4_3926);
        assert_eq!(adler32(b"Wikipedia"), 0x11E6_0398);
    }

    #[test]
    fn encodes_the_signature_and_chunk_structure() {
        let png = encode_rgb_8(2, 2, &[0xFF, 0, 0, 0, 0xFF, 0, 0, 0, 0xFF, 255, 255, 0]);
        assert_eq!(&png[..8], &SIGNATURE);

        let chunks = chunks(&png);
        let kinds: Vec<&str> = chunks.iter().map(|c| c.0.as_str()).collect();
        assert_eq!(kinds, vec!["IHDR", "IDAT", "IEND"]);
        assert_eq!(&chunks[0].1[0..8], &[0, 0, 0, 2, 0, 0, 0, 2]);
        assert_eq!(chunks[0].1[8], 8, "bit depth");
        assert_eq!(chunks[0].1[9], 2, "truecolour");
    }

    #[test]
    fn encodes_rgba_with_the_alpha_colour_type() {
        let png = encode_rgba_8(2, 1, &[1, 2, 3, 255, 4, 5, 6, 255]);
        let chunks = chunks(&png);
        assert_eq!(chunks[0].0, "IHDR");
        assert_eq!(&chunks[0].1[0..8], &[0, 0, 0, 2, 0, 0, 0, 1]);
        assert_eq!(chunks[0].1[8], 8, "bit depth");
        assert_eq!(chunks[0].1[9], 6, "truecolour + alpha");
    }

    #[test]
    fn every_chunk_carries_a_valid_crc() {
        let png = encode_rgb_8(3, 1, &[1, 2, 3, 4, 5, 6, 7, 8, 9]);
        let mut pos = 8;
        while pos < png.len() {
            let len = u32::from_be_bytes(png[pos..pos + 4].try_into().unwrap()) as usize;
            let kind = &png[pos + 4..pos + 8];
            let data = &png[pos + 8..pos + 8 + len];
            let stored = u32::from_be_bytes(png[pos + 8 + len..pos + 12 + len].try_into().unwrap());
            let mut input = kind.to_vec();
            input.extend_from_slice(data);
            assert_eq!(
                crc32(&input),
                stored,
                "bad CRC on {:?}",
                String::from_utf8_lossy(kind)
            );
            pos += 12 + len;
        }
        assert_eq!(pos, png.len());
    }

    /// Round-trip: inflate the *stored* deflate stream (trivial by design)
    /// and check it reproduces the filtered scanlines byte for byte.
    #[test]
    fn idat_round_trips_to_the_filtered_pixels() {
        let rgb: Vec<u8> = (0..48u8).collect(); // 4×4 RGB
        let png = encode_rgb_8(4, 4, &rgb);
        let idat = chunks(&png)
            .into_iter()
            .find(|c| c.0 == "IDAT")
            .expect("IDAT chunk")
            .1;
        assert_eq!(idat[0], 0x78, "zlib header");
        assert_eq!(inflate_stored(&idat[2..]), expected_filtered(&rgb, 4));
    }

    // -- helpers ------------------------------------------------------------

    fn chunks(png: &[u8]) -> Vec<(String, Vec<u8>)> {
        let mut out = Vec::new();
        let mut pos = 8;
        while pos < png.len() {
            let len = u32::from_be_bytes(png[pos..pos + 4].try_into().unwrap()) as usize;
            let kind = String::from_utf8(png[pos + 4..pos + 8].to_vec()).unwrap();
            out.push((kind, png[pos + 8..pos + 8 + len].to_vec()));
            pos += 12 + len;
        }
        out
    }

    fn inflate_stored(zlib: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        let mut pos = 0;
        loop {
            let header = zlib[pos];
            pos += 1;
            let len = u16::from_le_bytes([zlib[pos], zlib[pos + 1]]) as usize;
            pos += 4; // LEN + NLEN
            out.extend_from_slice(&zlib[pos..pos + len]);
            pos += len;
            if header & 1 == 1 {
                break;
            }
        }
        out
    }

    fn expected_filtered(rgb: &[u8], width: usize) -> Vec<u8> {
        let stride = width * 3;
        let mut out = Vec::new();
        for row in rgb.chunks(stride) {
            out.push(0);
            out.extend_from_slice(row);
        }
        out
    }
}
