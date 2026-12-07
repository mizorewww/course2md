//! Crash-safe file replacement, the one way this project writes small files.

use crate::tr;
use anyhow::{Context, Result};
use std::io::Write;
use std::path::Path;

/// 小文件原子写：tmp → fsync → rename，避免崩溃留下半截文件。
/// 保证级别：崩溃安全（文件本体已 fsync 后才 rename）；
/// 不含掉电场景下父目录的 fsync（极端掉电时目录项本身可能未落盘）。
/// 文件仅本人可读（0600）：配置、凭据与任务记录都走这里。
pub fn atomic_write(path: &Path, bytes: &[u8]) -> Result<()> {
    write_atomically(path, bytes, false)
}

/// 同 [`atomic_write`]，但产物是用户要阅读、分享的笔记文件：权限与普通文件一致（0644）。
pub fn atomic_write_shared(path: &Path, bytes: &[u8]) -> Result<()> {
    write_atomically(path, bytes, true)
}

/// 把临时文件放宽为普通文件权限（0644）；非 Unix 无此概念。
pub fn make_shared(file: &std::fs::File) -> Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        file.set_permissions(std::fs::Permissions::from_mode(0o644))?;
    }
    #[cfg(not(unix))]
    let _ = file;
    Ok(())
}

#[cfg(windows)]
fn is_transient_replace_error(err: &std::io::Error) -> bool {
    // ERROR_ACCESS_DENIED (5), ERROR_SHARING_VIOLATION (32), ERROR_LOCK_VIOLATION (33)
    matches!(err.raw_os_error(), Some(5 | 32 | 33))
}

/// Renames `from` to `to`, retrying briefly on Windows when antivirus or
/// indexers momentarily hold a file handle open.
pub fn rename_retry(from: &Path, to: &Path) -> std::io::Result<()> {
    #[cfg(windows)]
    {
        const DELAYS_MS: [u64; 5] = [10, 25, 50, 100, 200];
        let mut attempt = 0;
        loop {
            match std::fs::rename(from, to) {
                Ok(()) => return Ok(()),
                Err(err) if attempt < DELAYS_MS.len() && is_transient_replace_error(&err) => {
                    std::thread::sleep(std::time::Duration::from_millis(DELAYS_MS[attempt]));
                    attempt += 1;
                }
                Err(err) => return Err(err),
            }
        }
    }
    #[cfg(not(windows))]
    {
        std::fs::rename(from, to)
    }
}

fn write_atomically(path: &Path, bytes: &[u8], shared: bool) -> Result<()> {
    let dir = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    std::fs::create_dir_all(dir).with_context(|| {
        tr!(
            "创建目录 {} / Failed to create directory {}",
            dir.display(),
            dir.display()
        )
    })?;
    let mut tmp = tempfile::NamedTempFile::new_in(dir)?;
    tmp.write_all(bytes)
        .with_context(|| tr!("写 {} / Failed to write {}", path.display(), path.display()))?;
    if shared {
        make_shared(tmp.as_file())?;
    }
    tmp.as_file().sync_all()?;
    #[cfg(windows)]
    {
        const DELAYS_MS: [u64; 5] = [10, 25, 50, 100, 200];
        let mut tmp = tmp;
        let mut attempt = 0;
        loop {
            match tmp.persist(path) {
                Ok(_) => break,
                Err(err) if attempt < DELAYS_MS.len() && is_transient_replace_error(&err.error) => {
                    std::thread::sleep(std::time::Duration::from_millis(DELAYS_MS[attempt]));
                    tmp = err.file;
                    attempt += 1;
                }
                Err(err) => {
                    return Err(err).with_context(|| {
                        tr!(
                            "替换 {} / Failed to replace {}",
                            path.display(),
                            path.display()
                        )
                    });
                }
            }
        }
    }
    #[cfg(not(windows))]
    {
        tmp.persist(path).with_context(|| {
            tr!(
                "替换 {} / Failed to replace {}",
                path.display(),
                path.display()
            )
        })?;
    }
    Ok(())
}
