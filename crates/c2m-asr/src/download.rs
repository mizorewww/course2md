//! Model downloads for this application: `mirror-fetch` does the transfer; this finds
//! aria2, drives the progress bar and words what happened.
//!
//! What a file must be is not written into this program: the hub that serves it says
//! its size and SHA-256 (`X-Linked-Size`, `X-Linked-Etag`) and the commit it is at, and
//! the bytes are checked against that. A model the hub republishes is then simply the
//! new one, instead of a download that can never pass.

use anyhow::Result;
use mirror_fetch::{Cancel, Error, Event, Failure, Host, HubMetadata, Phase, Progress};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use crate::dispatch::TaskControl;
use crate::progress::{self, Bar, Stage, Unit};

pub use mirror_fetch::HubFile;

/// Terminal bar for model downloads; Apple model preparation uses it too.
pub(crate) const MODEL_BAR: &str =
    "{spinner:.green} {msg} [{bar:32.cyan/blue}] {bytes}/{total_bytes} ({eta})";

/// Downloads the files of one model preparation. Nothing is resolved until a file
/// is actually missing: choosing hosts may announce itself or wait on the network.
#[derive(Default)]
pub(crate) struct Downloader(OnceLock<mirror_fetch::Downloader>);

impl Downloader {
    pub fn new() -> Self {
        Self::default()
    }

    /// Downloads `file` to `dest`, checked against the size and hash its hub
    /// publishes, at the commit the hub names. `dest` with `.part` appended keeps the
    /// bytes received so far, so a later run resumes; `dest` with the extension
    /// `manifest.json` records what was verified.
    pub fn fetch(&self, file: &HubFile<'_>, dest: &Path, control: &TaskControl) -> Result<()> {
        let downloader = self.0.get_or_init(|| {
            mirror_fetch::Downloader::new(crate::hub::endpoints().hosts.clone(), find_aria2())
        });
        let hosts = downloader.hosts();
        let stage = Stage::ModelFile(file.file.to_owned());
        progress::start(stage.clone());
        let metadata = downloader
            .hub_metadata(&file.mirrors(hosts, None)?)
            .map_err(|error| failed(error, control))?;
        anyhow::ensure!(
            metadata.sha256.is_some() || metadata.git_sha1.is_some(),
            "{}: {}",
            metadata.host.name(),
            crate::tr!(
                "下载地址没有提供文件校验值 / The download host did not publish the file's checksum"
            )
        );
        tracing::info!(
            file = file.file,
            host = %metadata.host.name(),
            commit = metadata.commit.as_deref().unwrap_or("-"),
            size = metadata.size,
            sha256 = metadata.sha256.as_deref().unwrap_or("-"),
            "model file"
        );
        let target = metadata.target(file, hosts, None)?;
        let bar = Bar::new(stage.clone(), metadata.size.unwrap_or(0))
            .with_unit(Unit::Bytes)
            .with_template(MODEL_BAR);
        let report = Report {
            file: file.file,
            bar: &bar,
        };
        let result = downloader.download(&target, dest, &Stopped(control), &report);
        bar.finish();
        result.map_err(|error| failed(error, control))?;
        if let Err(error) = write_manifest(dest, &metadata) {
            tracing::warn!(
                file = file.file,
                "模型清单未能写入 / Could not write the model manifest: {error}"
            );
        }
        progress::done(stage);
        Ok(())
    }
}

/// `dest` with the extension `manifest.json`: the verified size and hash, and where
/// they came from.
fn write_manifest(dest: &Path, metadata: &HubMetadata) -> std::io::Result<()> {
    let manifest = serde_json::json!({
        "size": std::fs::metadata(dest)?.len(),
        "sha256": metadata.sha256,
        "git_sha1": metadata.git_sha1,
        "commit": metadata.commit,
        "host": metadata.host.name(),
    });
    let path = dest.with_extension("manifest.json");
    let temporary = dest.with_extension("manifest.json.tmp");
    std::fs::write(&temporary, manifest.to_string())?;
    std::fs::rename(&temporary, &path)
}

/// A failed download in this application's words.
fn failed(error: Error, control: &TaskControl) -> anyhow::Error {
    match error {
        Error::AllHostsFailed(failures) => {
            let failures: Vec<_> = failures
                .iter()
                .map(|failed| format!("{}: {}", failed.host, failure_text(&failed.failure)))
                .collect();
            anyhow::anyhow!(
                "{}\n{}",
                crate::tr!("所有下载地址均失败 / Every download host failed"),
                failures.join("\n")
            )
        }
        Error::Io(error) => error.into(),
        Error::Cancelled => control.check().err().unwrap_or_else(|| {
            anyhow::anyhow!(crate::tr!("模型下载已停止 / Model download stopped"))
        }),
    }
}

/// A paused or cancelled task stops the transfer.
struct Stopped<'a>(&'a TaskControl);

impl Cancel for Stopped<'_> {
    fn is_cancelled(&self) -> bool {
        self.0.check().is_err()
    }
}

/// aria2c beside the executable (desktop packages) or on PATH.
fn find_aria2() -> Option<PathBuf> {
    if std::env::var_os("COURSE2MD_NO_ARIA2").is_some() {
        return None;
    }
    crate::tools::locate("aria2c").map(|tool| tool.path)
}

struct Report<'a> {
    file: &'a str,
    bar: &'a Bar,
}

impl Progress for Report<'_> {
    fn event(&self, event: Event<'_>) {
        let file = self.file;
        match event {
            Event::Phase { phase, host } => {
                let name = host.map(Host::name).unwrap_or_default();
                // "下载 Qwen3-ASR-1.7B-Q8_0.gguf · modelscope.cn" for the terminal bar.
                let (phase, human) = match phase {
                    Phase::Connect => (
                        progress::Phase::Connect,
                        crate::tr!("连接 {} · {}", name, file),
                    ),
                    Phase::Retry => (
                        progress::Phase::Retry,
                        crate::tr!("重新连接 {} · {}", name, file),
                    ),
                    Phase::Verify => (progress::Phase::Verify, crate::tr!("校验 {}", file)),
                    Phase::Download => (progress::Phase::Download, format!("{file} · {name}")),
                };
                self.bar.set_phase(phase, &name, human);
            }
            Event::Resumed { bytes } => self.bar.resume_at(bytes),
            Event::Position { bytes } => self.bar.set_position(bytes),
            Event::Request { url, from } => tracing::info!(url, from, "download"),
            Event::Interrupted {
                host,
                received,
                failure,
            } => tracing::warn!(
                file,
                host = %host.name(),
                received,
                "下载中断，正在续传 / Download interrupted; resuming: {}",
                failure_text(failure)
            ),
            Event::HostFailed { host, failure } => tracing::warn!(
                file,
                host = %host.name(),
                "模型下载失败，换下一个地址 / Model download failed; trying the next host: {}",
                failure_text(failure)
            ),
            Event::ChecksumMismatch { expected, actual } => {
                tracing::warn!(file, expected, actual, "checksum mismatch")
            }
            Event::Aria2Unavailable { reason } => tracing::warn!(
                "aria2 无法使用，改用内置下载 / aria2 unavailable; using the built-in downloader: {reason}"
            ),
            Event::ManifestFailed { error } => tracing::warn!(
                file,
                "模型清单未能写入 / Could not write the model manifest: {error}"
            ),
            Event::Completed { host } => tracing::info!(file, host = %host.name(), "downloaded"),
        }
    }
}

fn failure_text(failure: &Failure) -> String {
    match failure {
        Failure::Request(message) => {
            format!(
                "{}: {message}",
                crate::tr!("模型请求失败 / Model request failed")
            )
        }
        Failure::Status { code, body } => format!("HTTP {code}: {body}"),
        // Also a finished file of the wrong size: more or fewer bytes than announced.
        Failure::Incomplete { expected, received } => crate::tr!(
            "下载不完整：应为 {} 字节，收到 {} 字节 / Incomplete download: expected {} bytes, received {}",
            expected,
            received
        ),
        Failure::Stalled => crate::tr!("一分钟没有收到数据 / No data for a minute").into(),
        Failure::ChecksumMismatch => crate::tr!("文件校验不符 / Checksum mismatch").into(),
        Failure::Aria2 { code, message } => format!("aria2 {code}: {message}"),
        Failure::Aria2Exited { status, stderr } => format!("aria2c {status}: {stderr}"),
        Failure::Aria2Rpc(message) => format!("aria2 RPC: {message}"),
        Failure::Io(error) => error.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sha2::{Digest, Sha256};

    fn sha256(body: &[u8]) -> String {
        Sha256::digest(body)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect()
    }

    #[test]
    fn failures_use_the_application_wording() {
        assert_eq!(
            failure_text(&Failure::Stalled),
            crate::tr!("一分钟没有收到数据 / No data for a minute")
        );
        assert_eq!(
            failure_text(&Failure::ChecksumMismatch),
            crate::tr!("文件校验不符 / Checksum mismatch")
        );
        assert_eq!(
            failure_text(&Failure::Status {
                code: 503,
                body: "busy".into()
            }),
            "HTTP 503: busy"
        );
        assert_eq!(
            failure_text(&Failure::Incomplete {
                expected: 5,
                received: 3
            }),
            crate::tr!(
                "下载不完整：应为 {} 字节，收到 {} 字节 / Incomplete download: expected {} bytes, received {}",
                5,
                3
            )
        );
    }

    const COMMIT: &str = "3b2c29585c2180452ccb14d3b6b58127f352400d";
    const FILE: HubFile<'static> = HubFile {
        repo: "test/repo",
        revision: "main",
        file: "synthetic.bin",
    };

    /// The hub's answer to a `HEAD`: the file's size and hash, and its commit.
    fn published(size: u64, sha256: &str) -> String {
        format!(
            "HTTP/1.1 200 OK\r\nX-Linked-Size: {size}\r\nX-Linked-Etag: \"{sha256}\"\r\n\
             X-Repo-Commit: {COMMIT}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
        )
    }

    fn downloader(base: String) -> Downloader {
        let downloader = Downloader::new();
        downloader
            .0
            .set(mirror_fetch::Downloader::new(vec![Host::Hub(base)], None))
            .unwrap();
        downloader
    }

    #[test]
    fn a_file_is_verified_against_what_its_hub_publishes() {
        let (base, server) = crate::test_http::serve(vec![
            published(5, &sha256(b"12345")),
            "HTTP/1.1 200 OK\r\nContent-Length: 5\r\nConnection: close\r\n\r\n12345".into(),
        ]);
        let root = tempfile::tempdir().unwrap();
        let dest = root.path().join("synthetic.bin");
        downloader(base)
            .fetch(&FILE, &dest, &TaskControl::default())
            .unwrap();
        let requests = server.join().unwrap();
        assert!(
            requests[0].head.starts_with("HEAD "),
            "{}",
            requests[0].head
        );
        // The file is fetched at the commit the hub named, so it cannot change
        // between asking and downloading.
        assert!(
            requests[1]
                .head
                .contains(&format!("/test/repo/resolve/{COMMIT}/synthetic.bin")),
            "{}",
            requests[1].head
        );
        assert_eq!(std::fs::read(&dest).unwrap(), b"12345");
        let manifest: serde_json::Value =
            serde_json::from_slice(&std::fs::read(dest.with_extension("manifest.json")).unwrap())
                .unwrap();
        assert_eq!(manifest["size"], 5);
        assert_eq!(manifest["sha256"], sha256(b"12345"));
        assert_eq!(manifest["commit"], COMMIT);
        // The model folder holds the file and its manifest: no partial file, lock
        // or resume validator is left beside them.
        assert_eq!(
            folder(root.path()),
            ["synthetic.bin", "synthetic.manifest.json"]
        );
    }

    /// The issue this design answers: a republished file is the new one, not a
    /// download that can never pass.
    #[test]
    fn a_republished_file_is_accepted_as_published() {
        let (base, server) = crate::test_http::serve(vec![
            published(6, &sha256(b"123456")),
            "HTTP/1.1 200 OK\r\nContent-Length: 6\r\nConnection: close\r\n\r\n123456".into(),
        ]);
        let root = tempfile::tempdir().unwrap();
        let dest = root.path().join("synthetic.bin");
        downloader(base)
            .fetch(&FILE, &dest, &TaskControl::default())
            .unwrap();
        server.join().unwrap();
        assert_eq!(std::fs::read(&dest).unwrap(), b"123456");
    }

    #[test]
    fn bytes_that_differ_from_the_published_hash_are_refused() {
        let (base, server) = crate::test_http::serve(vec![
            published(5, &sha256(b"12345")),
            "HTTP/1.1 200 OK\r\nContent-Length: 5\r\nConnection: close\r\n\r\nxxxxx".into(),
        ]);
        let root = tempfile::tempdir().unwrap();
        let dest = root.path().join("synthetic.bin");
        let message = downloader(base)
            .fetch(&FILE, &dest, &TaskControl::default())
            .unwrap_err()
            .to_string();
        server.join().unwrap();
        // Then the same host at `main`, which this server no longer answers.
        assert!(
            message.contains(&format!(
                "127.0.0.1: {}",
                failure_text(&Failure::ChecksumMismatch)
            )),
            "{message}"
        );
        assert!(!dest.exists());
    }

    #[test]
    fn a_host_that_publishes_no_hash_is_not_downloaded_from() {
        let (base, server) = crate::test_http::serve(vec![
            "HTTP/1.1 200 OK\r\nContent-Length: 5\r\nConnection: close\r\n\r\n".into(),
        ]);
        let root = tempfile::tempdir().unwrap();
        let dest = root.path().join("synthetic.bin");
        let error = downloader(base)
            .fetch(&FILE, &dest, &TaskControl::default())
            .unwrap_err();
        assert_eq!(server.join().unwrap().len(), 1, "nothing was downloaded");
        assert!(!dest.exists(), "{error:#}");
    }

    fn folder(dir: &Path) -> Vec<String> {
        let mut names: Vec<_> = std::fs::read_dir(dir)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }

    #[test]
    fn a_resumed_file_that_fails_its_hash_is_fetched_again_from_the_start() {
        let root = tempfile::tempdir().unwrap();
        let dest = root.path().join("synthetic.bin");
        // Bytes left by an earlier run that are not this file's.
        std::fs::write(mirror_fetch::part_path(&dest), b"xx").unwrap();
        let (base, server) = crate::test_http::serve(vec![
            published(5, &sha256(b"12345")),
            "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes 2-4/5\r\nContent-Length: 3\r\nConnection: close\r\n\r\n345".into(),
            "HTTP/1.1 200 OK\r\nContent-Length: 5\r\nConnection: close\r\n\r\n12345".into(),
        ]);
        downloader(base)
            .fetch(&FILE, &dest, &TaskControl::default())
            .unwrap();
        let requests = server.join().unwrap();
        let range = |head: &str| head.to_ascii_lowercase().contains("range: bytes=");
        assert!(range(&requests[1].head), "{}", requests[1].head);
        assert!(!range(&requests[2].head), "{}", requests[2].head);
        assert_eq!(std::fs::read(&dest).unwrap(), b"12345");
        assert_eq!(
            folder(root.path()),
            ["synthetic.bin", "synthetic.manifest.json"]
        );
    }

    #[test]
    fn a_file_of_the_wrong_size_is_reported_as_incomplete() {
        let (base, server) = crate::test_http::serve(vec![
            published(5, &sha256(b"12345")),
            "HTTP/1.1 200 OK\r\nContent-Length: 4\r\nConnection: close\r\n\r\n1234".into(),
        ]);
        let root = tempfile::tempdir().unwrap();
        let message = downloader(base)
            .fetch(
                &FILE,
                &root.path().join("synthetic.bin"),
                &TaskControl::default(),
            )
            .unwrap_err()
            .to_string();
        server.join().unwrap();
        let incomplete = failure_text(&Failure::Incomplete {
            expected: 5,
            received: 4,
        });
        assert!(
            message.contains(&format!("127.0.0.1: {incomplete}")),
            "{message}"
        );
        assert!(
            !folder(root.path())
                .iter()
                .any(|name| name.ends_with(".lock") || name.ends_with(".meta")),
            "{:?}",
            folder(root.path())
        );
    }

    #[test]
    fn every_failed_host_is_listed_under_one_message() {
        let (base, server) = crate::test_http::serve(vec![
            "HTTP/1.1 404 Not Found\r\nContent-Length: 4\r\nConnection: close\r\n\r\n".into(),
        ]);
        let root = tempfile::tempdir().unwrap();
        let message = downloader(base)
            .fetch(&FILE, &root.path().join("f"), &TaskControl::default())
            .unwrap_err()
            .to_string();
        server.join().unwrap();
        assert!(message.starts_with(crate::tr!(
            "所有下载地址均失败 / Every download host failed"
        )));
        assert!(message.contains("127.0.0.1: HTTP 404"), "{message}");
    }
}
