use crate::config;
use image::{codecs::jpeg::JpegEncoder, GenericImage, GenericImageView, RgbImage};
use std::io::Cursor;

const FACTORIALS: [u64; 11] = [1, 1, 2, 6, 24, 120, 720, 5040, 40320, 362880, 3628800];

pub fn decode_base58(s: &str, alphabet: &str) -> Option<u64> {
    let mut res: u64 = 0;
    for ch in s.chars() {
        let idx = alphabet.find(ch)? as u64;
        res = res.checked_mul(58)?.checked_add(idx)?;
    }
    Some(res)
}

pub fn decode_permutation(num: u64, count: usize) -> Option<Vec<usize>> {
    if count == 0 || count > FACTORIALS.len() {
        return None;
    }
    let mut rem = num;
    let mut available: Vec<usize> = (0..count).collect();
    let mut permutation = Vec::with_capacity(count);
    for a in (0..count).rev() {
        let fact = FACTORIALS[a];
        let idx = (rem / fact) as usize;
        rem %= fact;
        if idx >= available.len() {
            return None;
        }
        permutation.push(available.remove(idx));
    }
    Some(permutation)
}

pub fn parse_slice_key(key_str: Option<&str>) -> Option<Vec<usize>> {
    let raw = key_str?;
    if raw.chars().count() < 5 {
        return None;
    }
    let chars: Vec<char> = raw.chars().collect();
    let sliced = &chars[4..];
    if sliced.len() < 3 || sliced[0] != 'H' {
        return None;
    }
    let t: String = sliced[1..sliced.len() - 1].iter().collect();
    let r = sliced[sliced.len() - 1];
    let alphabet = config::base58_alphabet();
    let n = decode_base58(&t, &alphabet)?;
    let expected = alphabet.chars().nth((n % 58) as usize)?;
    if expected != r {
        return None;
    }
    decode_permutation(n, 10)
}

pub fn ys_slice_heights(total_h: u32, count: u32) -> Vec<u32> {
    let base_h = total_h / count;
    let rem = total_h % count;
    (0..count)
        .map(|s| base_h + if s < rem { 1 } else { 0 })
        .collect()
}

pub fn js_inverse_permutation(perm: &[usize]) -> Vec<usize> {
    let mut inv = vec![0usize; perm.len()];
    for (i, &p) in perm.iter().enumerate() {
        if p < inv.len() {
            inv[p] = i;
        }
    }
    inv
}

pub fn descramble_image_to_jpeg(raw_bytes: &[u8], permutation: &[usize]) -> Result<Vec<u8>, String> {
    let img = image::load_from_memory(raw_bytes)
        .map_err(|e| format!("decode image failed: {e}"))?
        .to_rgb8();

    let (width, height) = img.dimensions();
    let num_slices = permutation.len() as u32;
    if num_slices == 0 || width == 0 || height == 0 {
        return Err("invalid image dimensions or permutation".to_string());
    }

    let gap: u32 = 4;
    let total_gap = gap.saturating_mul(num_slices.saturating_sub(1));
    let clean_height = if height > total_gap {
        height - total_gap
    } else {
        height
    };

    let inv_perm = js_inverse_permutation(permutation);
    let slice_heights = ys_slice_heights(clean_height, num_slices);
    let scrambled_slice_heights: Vec<u32> = permutation
        .iter()
        .map(|&k| slice_heights.get(k).copied().unwrap_or(0))
        .collect();

    let mut h_offsets = vec![0u32; permutation.len() + 1];
    for t in 0..permutation.len() {
        h_offsets[t + 1] = h_offsets[t] + scrambled_slice_heights[t];
    }

    let mut unscrambled = RgbImage::new(width, clean_height);
    let mut dest_y: u32 = 0;

    for &src_idx in &inv_perm {
        let src_y = h_offsets[src_idx] + gap * (src_idx as u32);
        let slice_h = scrambled_slice_heights[src_idx];
        if src_y >= height || slice_h == 0 {
            continue;
        }
        let actual_h = slice_h.min(height - src_y).min(clean_height.saturating_sub(dest_y));
        if actual_h == 0 {
            continue;
        }
        let slice = img.view(0, src_y, width, actual_h);
        unscrambled
            .copy_from(&*slice, 0, dest_y)
            .map_err(|e| format!("paste slice failed: {e}"))?;
        dest_y += slice_h;
    }

    let mut out = Vec::new();
    let mut cursor = Cursor::new(&mut out);
    let mut encoder = JpegEncoder::new_with_quality(&mut cursor, 90);
    encoder
        .encode_image(&unscrambled)
        .map_err(|e| format!("encode jpeg failed: {e}"))?;

    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_slice_heights_sum() {
        let heights = ys_slice_heights(1000, 10);
        assert_eq!(heights.iter().sum::<u32>(), 1000);
        let heights_odd = ys_slice_heights(1007, 10);
        assert_eq!(heights_odd.iter().sum::<u32>(), 1007);
    }

    #[test]
    fn test_inverse_permutation_roundtrip() {
        let perm = decode_permutation(123456, 10).unwrap();
        let inv = js_inverse_permutation(&perm);
        for i in 0..10 {
            assert_eq!(inv[perm[i]], i);
        }
    }

    #[test]
    fn test_parse_slice_key_valid() {
        let alphabet = config::base58_alphabet();
        let n: u64 = 42;
        let check = alphabet.chars().nth((n % 58) as usize).unwrap();
        let b58_char = alphabet.chars().nth(n as usize).unwrap();
        let key = format!("abcdH{b58_char}{check}");
        let perm = parse_slice_key(Some(&key));
        assert!(perm.is_some());
        assert_eq!(perm.unwrap().len(), 10);
    }
}
