//! SHA-256 in the lowercase hexadecimal form that receipts, manifests and identities store.

use crate::tr;
use anyhow::{Context, Result};
use sha2::{Digest, Sha256};
use std::{
    io::{Read, Write},
    path::Path,
};

pub fn digest(bytes: &[u8]) -> String {
    hex(&Sha256::digest(bytes))
}

/// Borrowed field value for [`json_digest_object`], avoiding cloning large JSON
/// payloads just to wrap them in a small envelope object.
pub enum JsonField<'a> {
    Str(&'a str),
    Value(&'a serde_json::Value),
}

struct Sha256Writer {
    hasher: Sha256,
    buf: [u8; 4096],
    len: usize,
}

impl Sha256Writer {
    fn new() -> Self {
        Self {
            hasher: Sha256::new(),
            buf: [0u8; 4096],
            len: 0,
        }
    }

    fn flush_buf(&mut self) {
        if self.len > 0 {
            self.hasher.update(&self.buf[..self.len]);
            self.len = 0;
        }
    }

    fn finish(mut self) -> String {
        self.flush_buf();
        hex(&self.hasher.finalize())
    }
}

impl Write for Sha256Writer {
    fn write(&mut self, data: &[u8]) -> std::io::Result<usize> {
        if self.len + data.len() <= self.buf.len() {
            self.buf[self.len..self.len + data.len()].copy_from_slice(data);
            self.len += data.len();
            return Ok(data.len());
        }
        self.flush_buf();
        if data.len() >= self.buf.len() {
            self.hasher.update(data);
        } else {
            self.buf[..data.len()].copy_from_slice(data);
            self.len = data.len();
        }
        Ok(data.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.flush_buf();
        Ok(())
    }
}

fn write_canonical_json(
    value: &serde_json::Value,
    writer: &mut Sha256Writer,
) -> serde_json::Result<()> {
    match value {
        serde_json::Value::Null => writer.write_all(b"null").map_err(serde_json::Error::io),
        serde_json::Value::Bool(true) => writer.write_all(b"true").map_err(serde_json::Error::io),
        serde_json::Value::Bool(false) => writer.write_all(b"false").map_err(serde_json::Error::io),
        serde_json::Value::Number(number) => serde_json::to_writer(writer, number),
        serde_json::Value::String(text) => serde_json::to_writer(writer, text),
        serde_json::Value::Array(items) => {
            writer.write_all(b"[").map_err(serde_json::Error::io)?;
            for (index, item) in items.iter().enumerate() {
                if index > 0 {
                    writer.write_all(b",").map_err(serde_json::Error::io)?;
                }
                write_canonical_json(item, writer)?;
            }
            writer.write_all(b"]").map_err(serde_json::Error::io)
        }
        serde_json::Value::Object(map) => {
            writer.write_all(b"{").map_err(serde_json::Error::io)?;
            let mut entries: Vec<(&str, &serde_json::Value)> =
                map.iter().map(|(k, v)| (k.as_str(), v)).collect();
            entries.sort_unstable_by_key(|(k, _)| *k);
            for (index, (key, val)) in entries.into_iter().enumerate() {
                if index > 0 {
                    writer.write_all(b",").map_err(serde_json::Error::io)?;
                }
                serde_json::to_writer(&mut *writer, key)?;
                writer.write_all(b":").map_err(serde_json::Error::io)?;
                write_canonical_json(val, writer)?;
            }
            writer.write_all(b"}").map_err(serde_json::Error::io)
        }
    }
}

/// The digest of a JSON value in its canonical form, keys sorted at every level. An
/// identity must not depend on how serde_json was built: the desktop's stack turns on
/// `preserve_order`, which reaches this crate in any build that includes the desktop, and
/// a different digest would make a resumed task send its finished requests again.
pub fn json_digest(value: &serde_json::Value) -> serde_json::Result<String> {
    let mut writer = Sha256Writer::new();
    write_canonical_json(value, &mut writer)?;
    Ok(writer.finish())
}

/// Canonical SHA-256 of a top-level JSON object assembled from borrowed fields,
/// producing the exact same digest as [`json_digest`] without cloning nested values.
pub fn json_digest_object(fields: &[(&str, JsonField<'_>)]) -> serde_json::Result<String> {
    let mut writer = Sha256Writer::new();
    writer.write_all(b"{").map_err(serde_json::Error::io)?;
    let mut sorted: Vec<(&str, &JsonField<'_>)> = fields.iter().map(|(k, v)| (*k, v)).collect();
    sorted.sort_unstable_by_key(|(k, _)| *k);
    for (index, (key, field)) in sorted.into_iter().enumerate() {
        if index > 0 {
            writer.write_all(b",").map_err(serde_json::Error::io)?;
        }
        serde_json::to_writer(&mut writer, key)?;
        writer.write_all(b":").map_err(serde_json::Error::io)?;
        match field {
            JsonField::Str(s) => serde_json::to_writer(&mut writer, s)?,
            JsonField::Value(v) => write_canonical_json(v, &mut writer)?,
        }
    }
    writer.write_all(b"}").map_err(serde_json::Error::io)?;
    Ok(writer.finish())
}

/// Lowercase hexadecimal, the form digests take in receipts and manifests.
pub fn hex(bytes: &[u8]) -> String {
    const LUT: &[u8; 16] = b"0123456789abcdef";
    if let Ok(arr) = <[u8; 32]>::try_from(bytes) {
        let mut buf = [0u8; 64];
        for (i, &b) in arr.iter().enumerate() {
            buf[i * 2] = LUT[(b >> 4) as usize];
            buf[i * 2 + 1] = LUT[(b & 0x0f) as usize];
        }
        return std::str::from_utf8(&buf).expect("ascii hex").to_owned();
    }
    let mut buf = Vec::with_capacity(bytes.len() * 2);
    for &b in bytes {
        buf.push(LUT[(b >> 4) as usize]);
        buf.push(LUT[(b & 0x0f) as usize]);
    }
    String::from_utf8(buf).expect("ascii hex")
}

pub fn file_digest(path: &Path) -> Result<String> {
    file_digest_cancellable(path, &std::sync::atomic::AtomicBool::new(false))
}

/// Streaming SHA-256 that stops at the next 1 MiB block once `cancel` is set.
pub fn file_digest_cancellable(
    path: &Path,
    cancel: &std::sync::atomic::AtomicBool,
) -> Result<String> {
    use std::sync::atomic::Ordering;
    let mut file = std::fs::File::open(path).with_context(|| {
        tr!(
            "无法读取 {} / Cannot read {}",
            path.display(),
            path.display()
        )
    })?;
    let mut hash = Sha256::new();
    let mut buffer = vec![0u8; 1024 * 1024];
    loop {
        anyhow::ensure!(
            !cancel.load(Ordering::Relaxed),
            tr!("已取消读取文件 / File reading cancelled")
        );
        let n = file.read(&mut buffer)?;
        if n == 0 {
            break;
        }
        hash.update(&buffer[..n]);
    }
    Ok(hex(&hash.finalize()))
}

/// Copies `source` into `dest` in 1 MiB chunks while computing its SHA-256 hex digest
/// in a single pass.
pub fn copy_and_digest(source: &Path, dest: &mut impl Write) -> Result<String> {
    let mut file = std::fs::File::open(source).with_context(|| {
        tr!(
            "无法读取 {} / Cannot read {}",
            source.display(),
            source.display()
        )
    })?;
    let mut hash = Sha256::new();
    let mut buffer = vec![0u8; 1024 * 1024];
    loop {
        let n = file.read(&mut buffer)?;
        if n == 0 {
            break;
        }
        hash.update(&buffer[..n]);
        dest.write_all(&buffer[..n])?;
    }
    Ok(hex(&hash.finalize()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_json_digest_depends_on_content_not_key_order() {
        let value = serde_json::json!({"b": 1, "a": {"d": [{"f": 1, "e": 2}], "c": 2}});
        assert_eq!(
            json_digest(&value).unwrap(),
            digest(br#"{"a":{"c":2,"d":[{"e":2,"f":1}]},"b":1}"#)
        );
        let payload = serde_json::json!({"z": [true, false, null, -1.5, "a\"b\\c\n"], "a": 42});
        let envelope = serde_json::json!({
            "service_version": "v1",
            "purpose": "proofread",
            "endpoint": "https://example.test",
            "payload": payload,
        });
        assert_eq!(
            json_digest(&envelope).unwrap(),
            json_digest_object(&[
                ("service_version", JsonField::Str("v1")),
                ("purpose", JsonField::Str("proofread")),
                ("endpoint", JsonField::Str("https://example.test")),
                ("payload", JsonField::Value(&payload)),
            ])
            .unwrap()
        );
        assert_eq!(hex(&[0x00, 0xab, 0xff]), "00abff");
    }
}
