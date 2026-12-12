//! Minimal JPEG marker walking: validity, dimensions, and finding embedded previews in RAW files.

use std::ops::Range;

pub fn is_jpeg(b: &[u8]) -> bool {
    b.len() > 4 && b[0] == 0xFF && b[1] == 0xD8 && b[2] == 0xFF
}

fn be16(b: &[u8], at: usize) -> Option<usize> {
    Some(u16::from_be_bytes([*b.get(at)?, *b.get(at + 1)?]) as usize)
}

fn is_sof(m: u8) -> bool {
    (0xC0..=0xCF).contains(&m) && m != 0xC4 && m != 0xC8 && m != 0xCC
}

/// Pixel size (width, height) from the first SOF marker, without the EXIF orientation applied.
pub fn dimensions(b: &[u8]) -> Option<(u32, u32)> {
    if !is_jpeg(b) {
        return None;
    }
    let mut pos = 2;
    loop {
        while *b.get(pos)? == 0xFF && *b.get(pos + 1)? == 0xFF {
            pos += 1;
        }
        if *b.get(pos)? != 0xFF {
            return None;
        }
        let m = *b.get(pos + 1)?;
        if is_sof(m) {
            let h = be16(b, pos + 5)? as u32;
            let w = be16(b, pos + 7)? as u32;
            return Some((w, h));
        }
        if m == 0xD9 || m == 0xDA {
            return None;
        }
        if (0xD0..=0xD7).contains(&m) || m == 0x01 {
            pos += 2;
            continue;
        }
        pos += 2 + be16(b, pos + 2)?;
    }
}

/// If a well-formed JPEG starts at `start`, the index one past its EOI marker.
fn jpeg_end(b: &[u8], start: usize) -> Option<usize> {
    let mut pos = start + 2;
    let mut seen_frame = false;
    loop {
        if *b.get(pos)? != 0xFF {
            return None;
        }
        while *b.get(pos + 1)? == 0xFF {
            pos += 1;
        }
        let m = *b.get(pos + 1)?;
        match m {
            0xD9 => return seen_frame.then_some(pos + 2),
            0xD0..=0xD7 | 0x01 => pos += 2,
            0x00 | 0xD8 => return None,
            _ => {
                let len = be16(b, pos + 2)?;
                if len < 2 {
                    return None;
                }
                seen_frame |= is_sof(m);
                pos += 2 + len;
                if m == 0xDA {
                    if !seen_frame {
                        return None;
                    }
                    // Entropy-coded data: runs until an FF that is not stuffing (FF00) or a restart.
                    loop {
                        let rel = b.get(pos..)?.iter().position(|&x| x == 0xFF)?;
                        pos += rel;
                        let n = *b.get(pos + 1)?;
                        if n == 0x00 || (0xD0..=0xD7).contains(&n) || n == 0xFF {
                            pos += if n == 0xFF { 1 } else { 2 };
                        } else {
                            break;
                        }
                    }
                }
            }
        }
    }
}

/// Byte range of the largest well-formed JPEG embedded in `data` (e.g. a RAW's full-size preview).
pub fn largest_embedded(data: &[u8]) -> Option<Range<usize>> {
    let mut best: Option<Range<usize>> = None;
    let mut i = 0;
    while i + 3 <= data.len() {
        let Some(rel) = data[i..].windows(3).position(|w| w == [0xFF, 0xD8, 0xFF]) else { break };
        let start = i + rel;
        match jpeg_end(data, start) {
            Some(end) => {
                if best.as_ref().is_none_or(|r| end - start > r.len()) {
                    best = Some(start..end);
                }
                // Thumbnails nested inside this JPEG's APP1 are smaller; skip past it.
                i = end;
            }
            None => i = start + 1,
        }
    }
    best
}
