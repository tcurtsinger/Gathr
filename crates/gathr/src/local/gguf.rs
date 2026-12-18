//! A GGUF file's header: its scalar keys, which name the model and give what a launch is sized by
//! (architecture, layers, heads, trained context). Arrays (the tokenizer's) are skipped, but their
//! length. Tensor descriptors are read only when sizing lazy storage; weights are never read.

use std::fs::File;
use std::io::{BufReader, Read, Seek, SeekFrom};
use std::path::Path;

use serde_json::{Map, Value, json};

use crate::Error;

/// More than any real header has; a broken one stops here rather than reading the whole file.
const MAX_KEYS: u64 = 100_000;
/// A text value longer than this (a chat template is ~10 KB) is kept as its length.
const MAX_TEXT: u64 = 64 * 1024;

pub fn metadata(path: &Path) -> Result<Value, Error> {
    let mut r = BufReader::new(File::open(path)?);
    header(&mut r).map(|(_, metadata)| metadata)
}

fn header(r: &mut BufReader<File>) -> Result<(u64, Value), Error> {
    let mut magic = [0u8; 4];
    r.read_exact(&mut magic)?;
    if &magic != b"GGUF" {
        return Err(Error::Refused("not a GGUF file".into()));
    }
    let version = u32le(r)?;
    if !(2..=3).contains(&version) {
        return Err(Error::Refused(format!("GGUF version {version} isn't read")));
    }
    let tensors = u64le(r)?;
    let count = u64le(r)?;
    if count > MAX_KEYS || tensors > MAX_KEYS {
        return Err(Error::Refused("the GGUF header is broken".into()));
    }
    let mut keys = Map::new();
    for _ in 0..count {
        let key = text(r)?.unwrap_or_default();
        let kind = u32le(r)?;
        if let Some(value) = value(r, kind)? {
            keys.insert(key, value);
        }
    }
    Ok((tensors, Value::Object(keys)))
}

/// b13467 qwen4exp marks only this input table TENSOR_READ_LAZY. Other
/// architectures/types remain fully charged until their native layout is known.
pub(super) fn lazy_bytes(paths: &[std::path::PathBuf], mode: &str) -> Result<u64, Error> {
    if mode == "off" || !matches!(mode, "auto" | "on") {
        return Ok(0);
    }
    let mut total = 0_u64;
    let mut architecture = None;
    for path in paths {
        let mut r = BufReader::new(File::open(path)?);
        let (count, metadata) = header(&mut r)?;
        // Split companions may contain only split keys, not the model architecture.
        if architecture.is_none() {
            architecture = metadata["general.architecture"]
                .as_str()
                .map(str::to_string);
        }
        let file_architecture = metadata["general.architecture"]
            .as_str()
            .or(architecture.as_deref());
        if file_architecture != Some("qwen4exp") {
            continue;
        }
        let mut candidates = Vec::new();
        for _ in 0..count {
            let name = text(&mut r)?.unwrap_or_default();
            let dimensions = u32le(&mut r)?;
            if !(1..=4).contains(&dimensions) {
                return Err(Error::Refused("Invalid GGUF tensor dimensions".into()));
            }
            let mut elements = Some(1_u64);
            let mut row = 0;
            for dimension in 0..dimensions {
                let length = u64le(&mut r)?;
                if dimension == 0 {
                    row = length;
                }
                elements = elements.and_then(|n| n.checked_mul(length));
            }
            let kind = u32le(&mut r)?;
            let offset = u64le(&mut r)?;
            if name != "per_layer_token_embd.weight" {
                continue;
            }
            // GGML block sizes: F32, F16, Q4_0, Q4_1, Q8_0 and IQ4_NL.
            let (block, bytes) = match kind {
                0 => (1, 4),
                1 => (1, 2),
                2 | 20 => (32, 18),
                3 => (32, 20),
                8 => (32, 34),
                _ => continue,
            };
            if row == 0 || row % block != 0 {
                continue;
            }
            if let Some(size) = elements.and_then(|n| (n / block).checked_mul(bytes))
                && (mode == "on" || size > 4 * 1024 * 1024 * 1024)
            {
                candidates.push((offset, size));
            }
        }
        let alignment = metadata["general.alignment"].as_u64().unwrap_or(32);
        if alignment == 0 {
            return Err(Error::Refused("Invalid GGUF alignment".into()));
        }
        let start = r
            .stream_position()?
            .checked_add(alignment - 1)
            .map(|n| n / alignment * alignment);
        let length = r.get_ref().metadata()?.len();
        for (offset, size) in candidates {
            if start
                .and_then(|s| s.checked_add(offset))
                .and_then(|s| s.checked_add(size))
                .is_some_and(|end| end <= length)
            {
                total = total
                    .checked_add(size)
                    .ok_or_else(|| Error::Refused("GGUF size overflow".into()))?;
            }
        }
    }
    Ok(total)
}

/// One value: `None` for what isn't kept (a long text); an array is `{"array": len}`.
fn value(r: &mut BufReader<File>, kind: u32) -> Result<Option<Value>, Error> {
    let v = match kind {
        0 => json!(bytes(r, 1)?[0]),
        1 => json!(bytes(r, 1)?[0] as i8),
        2 => json!(u16::from_le_bytes(
            bytes(r, 2)?.try_into().expect("2 bytes")
        )),
        3 => json!(i16::from_le_bytes(
            bytes(r, 2)?.try_into().expect("2 bytes")
        )),
        4 => json!(u32::from_le_bytes(
            bytes(r, 4)?.try_into().expect("4 bytes")
        )),
        5 => json!(i32::from_le_bytes(
            bytes(r, 4)?.try_into().expect("4 bytes")
        )),
        6 => json!(f32::from_le_bytes(
            bytes(r, 4)?.try_into().expect("4 bytes")
        )),
        7 => json!(bytes(r, 1)?[0] != 0),
        8 => return Ok(text(r)?.map(Value::from)),
        9 => {
            let item = u32le(r)?;
            let len = u64le(r)?;
            for _ in 0..len {
                skip(r, item)?;
            }
            json!({ "array": len })
        }
        10 => json!(u64::from_le_bytes(
            bytes(r, 8)?.try_into().expect("8 bytes")
        )),
        11 => json!(i64::from_le_bytes(
            bytes(r, 8)?.try_into().expect("8 bytes")
        )),
        12 => json!(f64::from_le_bytes(
            bytes(r, 8)?.try_into().expect("8 bytes")
        )),
        _ => return Err(Error::Refused(format!("GGUF value type {kind} isn't read"))),
    };
    Ok(Some(v))
}

fn skip(r: &mut BufReader<File>, kind: u32) -> Result<(), Error> {
    let size: i64 = match kind {
        0 | 1 | 7 => 1,
        2 | 3 => 2,
        4..=6 => 4,
        10..=12 => 8,
        8 => u64le(r)? as i64,
        9 => {
            let item = u32le(r)?;
            for _ in 0..u64le(r)? {
                skip(r, item)?;
            }
            0
        }
        _ => return Err(Error::Refused(format!("GGUF value type {kind} isn't read"))),
    };
    r.seek(SeekFrom::Current(size))?;
    Ok(())
}

/// A text, `None` when it's too long to keep (it's skipped).
fn text(r: &mut BufReader<File>) -> Result<Option<String>, Error> {
    let len = u64le(r)?;
    if len > MAX_TEXT {
        r.seek(SeekFrom::Current(len as i64))?;
        return Ok(None);
    }
    let mut b = vec![0u8; len as usize];
    r.read_exact(&mut b)?;
    Ok(Some(String::from_utf8_lossy(&b).into_owned()))
}

fn bytes(r: &mut impl Read, n: usize) -> Result<Vec<u8>, Error> {
    let mut b = vec![0u8; n];
    r.read_exact(&mut b)?;
    Ok(b)
}

fn u32le(r: &mut impl Read) -> Result<u32, Error> {
    let mut b = [0u8; 4];
    r.read_exact(&mut b)?;
    Ok(u32::from_le_bytes(b))
}

fn u64le(r: &mut impl Read) -> Result<u64, Error> {
    let mut b = [0u8; 8];
    r.read_exact(&mut b)?;
    Ok(u64::from_le_bytes(b))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lazy_table_sizing_respects_mode_type_and_file_bounds() {
        fn string(out: &mut Vec<u8>, s: &str) {
            out.extend((s.len() as u64).to_le_bytes());
            out.extend(s.as_bytes());
        }
        let path = std::env::temp_dir().join(format!("lazy-{}.gguf", crate::ids::span_id()));
        let mut data = b"GGUF".to_vec();
        data.extend(3_u32.to_le_bytes());
        data.extend(1_u64.to_le_bytes());
        data.extend(1_u64.to_le_bytes());
        string(&mut data, "general.architecture");
        data.extend(8_u32.to_le_bytes());
        string(&mut data, "qwen4exp");
        string(&mut data, "per_layer_token_embd.weight");
        data.extend(2_u32.to_le_bytes());
        data.extend(32_u64.to_le_bytes());
        data.extend(2_u64.to_le_bytes());
        let kind_at = data.len();
        data.extend(20_u32.to_le_bytes());
        data.extend(0_u64.to_le_bytes());
        data.resize(data.len().div_ceil(32) * 32 + 36, 0);
        std::fs::write(&path, &data).unwrap();
        assert_eq!(lazy_bytes(std::slice::from_ref(&path), "on").unwrap(), 36);
        assert_eq!(lazy_bytes(std::slice::from_ref(&path), "auto").unwrap(), 0);
        assert_eq!(lazy_bytes(std::slice::from_ref(&path), "off").unwrap(), 0);
        data.truncate(data.len() - 1);
        std::fs::write(&path, &data).unwrap();
        assert_eq!(lazy_bytes(std::slice::from_ref(&path), "on").unwrap(), 0);
        data[kind_at..kind_at + 4].copy_from_slice(&999_u32.to_le_bytes());
        std::fs::write(&path, &data).unwrap();
        assert_eq!(lazy_bytes(std::slice::from_ref(&path), "on").unwrap(), 0);
        std::fs::remove_file(path).unwrap();
    }
}
