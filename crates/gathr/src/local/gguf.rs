//! A GGUF file's header: its scalar keys, which name the model and give what a launch is sized by
//! (architecture, layers, heads, trained context). Arrays (the tokenizer's) are skipped, but their
//! length; tensors aren't read.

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
    let mut magic = [0u8; 4];
    r.read_exact(&mut magic)?;
    if &magic != b"GGUF" {
        return Err(Error::Refused("not a GGUF file".into()));
    }
    let version = u32le(&mut r)?;
    if !(2..=3).contains(&version) {
        return Err(Error::Refused(format!("GGUF version {version} isn't read")));
    }
    let _tensors = u64le(&mut r)?;
    let count = u64le(&mut r)?;
    if count > MAX_KEYS {
        return Err(Error::Refused("the GGUF header is broken".into()));
    }
    let mut keys = Map::new();
    for _ in 0..count {
        let key = text(&mut r)?.unwrap_or_default();
        let kind = u32le(&mut r)?;
        if let Some(value) = value(&mut r, kind)? {
            keys.insert(key, value);
        }
    }
    Ok(Value::Object(keys))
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
