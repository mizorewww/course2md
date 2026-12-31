//! Real source metadata and cached covers, outside the UI thread.
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::{
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant, SystemTime},
};

/// Preview/subtitle probing gives up on a hung helper after this long.
const PREVIEW_TIMEOUT: Duration = Duration::from_secs(45);
/// Cached covers and subtitles unused for this long are removed.
const CACHE_MAX_AGE: Duration = Duration::from_secs(30 * 24 * 60 * 60);

pub use c2m_source::fetch::SourceCandidate;
pub use desktop_store::workspace::Source;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub enum SourceProbe {
    Single(Box<Source>),
    Collection {
        title: String,
        candidates: Vec<SourceCandidate>,
        unavailable_entries: usize,
    },
    Unresolved {
        message: String,
    },
}

struct CommandOutput {
    stdout: Vec<u8>,
    stderr: String,
}

/// A read stopped by the user or by PREVIEW_TIMEOUT.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Interrupted {
    Cancelled,
    TimedOut,
}

impl std::fmt::Display for Interrupted {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Interrupted::Cancelled => c2m_i18n::tr!("已取消读取"),
            Interrupted::TimedOut => c2m_i18n::tr!("读取超时，请重试"),
        })
    }
}

impl std::error::Error for Interrupted {}

/// A helper exited unsuccessfully; `kind` is classified from its stderr.
#[derive(Debug)]
struct CommandFailure {
    kind: FailureKind,
    message: String,
    /// The helper's final reason was a dropped connection (see
    /// [`preview_ended_by_connection_reset`]); decided from its own last error
    /// line, before `message` may become a translated summary.
    reset: bool,
}

impl std::fmt::Display for CommandFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for CommandFailure {}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FailureKind {
    NotFound,
    Forbidden,
    Timeout,
    RateLimited,
    LoginRequired,
    Player(c2m_source::fetch::PlayerFailure),
    Other,
}

/// Classifies external tool output (yt-dlp stderr), never this app's own messages.
fn failure_kind(message: &str) -> FailureKind {
    let lower = message.to_ascii_lowercase();
    let http = |code: &str| {
        lower.lines().any(|line| {
            line.contains(code) && (line.contains("http") || line.contains("status code"))
        })
    };
    if let Some(player) = c2m_source::fetch::PlayerFailure::from_output(message) {
        FailureKind::Player(player)
    } else if http("404") || lower.contains("video not found") || lower.contains("视频不存在")
    {
        FailureKind::NotFound
    } else if lower.contains("timed out") || lower.contains("timeout") {
        FailureKind::Timeout
    } else if http("429") || http("412") || lower.contains("too many requests") {
        FailureKind::RateLimited
    } else if http("403") || lower.contains("access denied") || lower.contains("权限不足") {
        FailureKind::Forbidden
    } else if [
        "sign in",
        "sign-in",
        "log in",
        "logged in",
        "please login",
        "login required",
        "authentication required",
    ]
    .iter()
    .any(|phrase| lower.contains(phrase))
    {
        FailureKind::LoginRequired
    } else {
        FailureKind::Other
    }
}

/// The kind of a failed read, from its typed cause.
fn error_kind(error: &anyhow::Error) -> FailureKind {
    for cause in error.chain() {
        if cause.downcast_ref::<Interrupted>() == Some(&Interrupted::TimedOut) {
            return FailureKind::Timeout;
        }
        if let Some(failure) = cause.downcast_ref::<CommandFailure>() {
            return failure.kind;
        }
    }
    FailureKind::Other
}

/// Returns `true` when `error` carries a typed [`FailureKind::LoginRequired`] cause.
pub fn error_requires_login(error: &anyhow::Error) -> bool {
    error_kind(error) == FailureKind::LoginRequired
}

/// Local sources use a content digest identity; online sources use platform ids.
pub fn is_local_identity(identity: &str) -> bool {
    identity.starts_with("local:sha256:")
}

/// Repair actions follow the actual response, never a platform-wide login tip.
/// Stored messages keep the tool's own lines, which are what this matches.
/// Legacy stored subtitle text predates typed causes. New code must carry
/// [`FailureKind`] from the probe; this helper is only for old workspace strings.
pub fn legacy_login_failure_from_text(message: &str) -> bool {
    failure_kind(message) == FailureKind::LoginRequired
}

fn preview_command_error(program: &str, code: Option<i32>, stderr: &str) -> anyhow::Error {
    let mut lines = Vec::new();
    for line in stderr
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
    {
        if !lines.contains(&line) {
            lines.push(line);
        }
    }
    let cause = lines
        .iter()
        .rev()
        .find(|line| line.starts_with("ERROR:"))
        .or_else(|| lines.last())
        .copied()
        .unwrap_or_default();
    let kind = failure_kind(stderr);
    let reset = c2m_source::fetch::is_connection_reset(cause);
    let failure = |message: String| {
        anyhow::Error::new(CommandFailure {
            kind,
            message,
            reset,
        })
    };
    let summary = match kind {
        FailureKind::NotFound => {
            c2m_i18n::tr!("无法找到这个视频，请检查链接或确认视频仍可访问。").to_owned()
        }
        FailureKind::Forbidden => c2m_i18n::tr!("视频平台拒绝访问，请确认访问权限").to_owned(),
        FailureKind::Timeout => {
            c2m_i18n::tr!("读取视频信息超时，请检查网络后重新读取。").to_owned()
        }
        FailureKind::RateLimited => c2m_i18n::tr!("平台暂时限制读取，请稍后重试").to_owned(),
        FailureKind::LoginRequired => {
            c2m_i18n::tr!("视频平台要求登录后读取，请登录对应账号后重试。").to_owned()
        }
        FailureKind::Player(player) => player.advice().to_owned(),
        FailureKind::Other if !cause.is_empty() => {
            cause.trim_start_matches("ERROR:").trim().to_owned()
        }
        // No stderr at all: the program and exit code only go to the log.
        FailureKind::Other => {
            eprintln!("{program} exited without output (code {code:?})");
            return failure(c2m_i18n::tr!("读取失败，请重试").into());
        }
    };
    let details = lines
        .iter()
        .rev()
        .take(8)
        .rev()
        .copied()
        .collect::<Vec<_>>()
        .join("\n");
    if details.is_empty()
        || details == summary
        || details.trim_start_matches("ERROR:").trim() == summary
    {
        failure(summary)
    } else {
        failure(format!("{summary}\n{details}"))
    }
}

fn subtitle_failure_message(error: &anyhow::Error) -> String {
    let message = format!("{error:#}");
    let summary = match error_kind(error) {
        FailureKind::NotFound => {
            c2m_i18n::tr!("字幕链接暂时无法访问，请重新读取字幕，或选择其他文字来源。")
        }
        FailureKind::Forbidden => {
            c2m_i18n::tr!("平台拒绝了这次字幕读取，请确认视频的访问权限，或选择其他文字来源。")
        }
        FailureKind::Timeout => c2m_i18n::tr!("读取字幕超时，请检查网络后重新读取字幕。"),
        FailureKind::RateLimited => {
            c2m_i18n::tr!("平台暂时限制了字幕读取，请稍后重试，或选择其他文字来源。")
        }
        FailureKind::LoginRequired => {
            c2m_i18n::tr!("平台要求登录后读取字幕，请登录对应账号后重试。")
        }
        FailureKind::Player(player) => player.advice(),
        FailureKind::Other => return message,
    };
    let details = message.lines().skip(1).collect::<Vec<_>>().join("\n");
    if details.is_empty() {
        summary.into()
    } else {
        format!("{summary}\n{details}")
    }
}

/// yt-dlp's final reason was a dropped connection. Its log may mention a reset
/// it already retried on its own before a refusal, and a timeout warning may
/// turn the message into a summary, so only that final line is consulted.
fn preview_ended_by_connection_reset(error: &anyhow::Error) -> bool {
    error
        .downcast_ref::<CommandFailure>()
        .is_some_and(|failure| failure.reset)
}

fn command(name: &str, args: &[&str], cancel: &AtomicBool) -> Result<Vec<u8>> {
    command_output(name, args, cancel).map(|output| output.stdout)
}

fn command_output(name: &str, args: &[&str], cancel: &AtomicBool) -> Result<CommandOutput> {
    let start = Instant::now();
    let mut retries = 0;
    let mut include_browser_cookies = true;
    loop {
        let (result, used_browser_cookies) =
            command_once(name, args, include_browser_cookies, cancel, start);
        let Err(error) = &result else { return result };
        let message = error.to_string();
        if name != "yt-dlp" || cancel.load(Ordering::Relaxed) || start.elapsed() >= PREVIEW_TIMEOUT
        {
            return result;
        }
        if used_browser_cookies && c2m_source::auth::youtube::browser_cookie_failed(&message) {
            include_browser_cookies = false;
            continue;
        }
        let delay = if c2m_source::fetch::is_bilibili_412(&message) {
            let Some(delay) = c2m_source::fetch::bilibili_retry_delay(&message, retries) else {
                return result.context(c2m_source::fetch::BILIBILI_412_DESKTOP_HINT);
            };
            delay
        } else if preview_ended_by_connection_reset(error) && retries < 2 {
            // The site's edge dropped the connection; the next attempt usually passes.
            Duration::from_secs(1)
        } else {
            return result;
        };
        retries += 1;
        let retry_at = Instant::now() + delay;
        while Instant::now() < retry_at {
            check_preview_deadline(cancel, start)?;
            std::thread::sleep(Duration::from_millis(50));
        }
    }
}

fn check_cancel(cancel: &AtomicBool) -> Result<()> {
    if cancel.load(Ordering::Relaxed) {
        return Err(Interrupted::Cancelled.into());
    }
    Ok(())
}

fn check_preview_deadline(cancel: &AtomicBool, start: Instant) -> Result<()> {
    check_cancel(cancel)?;
    if start.elapsed() >= PREVIEW_TIMEOUT {
        return Err(Interrupted::TimedOut.into());
    }
    Ok(())
}

fn command_once(
    name: &str,
    args: &[&str],
    include_browser_cookies: bool,
    cancel: &AtomicBool,
    start: Instant,
) -> (Result<CommandOutput>, bool) {
    let mut used_browser_cookies = false;
    let run = (|| -> Result<CommandOutput> {
        check_preview_deadline(cancel, start)?;
        let stdout = tempfile::tempfile()?;
        let stderr = tempfile::tempfile()?;
        let tool_path = desktop_prefs::environment::tool_path();
        let program = if name == "yt-dlp" {
            c2m_process::ytdlp::resolve_in(Some(&tool_path)).unwrap_or_else(|| PathBuf::from(name))
        } else {
            c2m_process::tools::locate_in(name, Some(&tool_path))
                .map_or_else(|| PathBuf::from(name), |tool| tool.path)
        };
        let mut command = Command::new(&program);
        let _auth = if name == "yt-dlp" {
            let url = args.last().copied().unwrap_or_default();
            let auth = if include_browser_cookies {
                c2m_source::auth::configure_ytdlp(&mut command, url)?
            } else {
                c2m_source::auth::configure_ytdlp_without_browser_cookies(&mut command, url)?
            };
            used_browser_cookies = auth.used_browser_cookies;
            if let Some(ffmpeg) = c2m_process::tools::locate_in("ffmpeg", Some(&tool_path)) {
                command.arg("--ffmpeg-location").arg(ffmpeg.path);
            }
            Some(auth)
        } else {
            None
        };
        command
            .args(args)
            .env("PATH", tool_path)
            .stdin(Stdio::null())
            .stdout(stdout.try_clone()?)
            .stderr(stderr.try_clone()?);
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            command.process_group(0);
        }
        let child = c2m_process::runtime::hide_console(&mut command)
            .spawn()
            .map_err(|error| {
                eprintln!("cannot start {name}: {error}");
                anyhow::anyhow!(c2m_i18n::tr!(
                    "缺少读取视频所需的组件，请在设置中检查运行环境"
                ))
            })?;
        let (exited, exit) = std::sync::mpsc::channel();
        let process = crate::backend::Watched::spawn(child, move |status, _| {
            let _ = exited.send(status);
        });
        // Exit is delivered the moment the reaper sees it. The caller's cancel flag
        // is a plain atomic, so it is still sampled between waits.
        const CANCEL_CHECK: Duration = Duration::from_millis(100);
        let status = loop {
            if cancel.load(Ordering::Relaxed) || start.elapsed() >= PREVIEW_TIMEOUT {
                process.kill();
                let _ = exit.recv();
                check_preview_deadline(cancel, start)?;
            }
            let wait = PREVIEW_TIMEOUT
                .saturating_sub(start.elapsed())
                .min(CANCEL_CHECK);
            match exit.recv_timeout(wait) {
                Ok(status) => break status?,
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                    anyhow::bail!(desktop_prefs::interrupted())
                }
            }
        };
        use std::io::{Read, Seek};
        let read = |mut file: std::fs::File| -> Result<Vec<u8>> {
            file.rewind()?;
            let mut bytes = Vec::new();
            file.take(32 * 1024 * 1024 + 1).read_to_end(&mut bytes)?;
            ensure!(
                bytes.len() <= 32 * 1024 * 1024,
                c2m_i18n::tr!("返回的视频信息超过读取上限，请复制具体单集的链接")
            );
            Ok(bytes)
        };
        let error_bytes = read(stderr)?;
        let error_text = String::from_utf8_lossy(&error_bytes);
        if !status.success() {
            return Err(preview_command_error(name, status.code(), &error_text));
        }
        check_cancel(cancel)?;
        Ok(CommandOutput {
            stdout: read(stdout)?,
            stderr: error_text.into_owned(),
        })
    })();
    (run, used_browser_cookies)
}

/// A file path typed or pasted where a link was expected: absolute, `~/`, or a
/// `file://` URL, optionally quoted as Finder's "Copy as Pathname" leaves it.
/// Only paths that name an existing file count, so a mistyped link still gets
/// the link message.
pub fn pasted_local_path(input: &str) -> Option<PathBuf> {
    let text = input.trim().trim_matches(|c| c == '"' || c == '\'');
    let path = if text.starts_with("file://") {
        url::Url::parse(text).ok()?.to_file_path().ok()?
    } else if text.starts_with("~/") || Path::new(text).is_absolute() {
        c2m_config::config::expand_tilde(text.into())
    } else {
        return None;
    };
    path.is_file().then_some(path)
}

pub fn validate_url(input: &str) -> Result<url::Url> {
    let message = c2m_i18n::tr!("请输入视频链接（http:// 或 https://）、BV 号或 AV 号");
    let url = url::Url::parse(input).context(message)?;
    ensure!(
        matches!(url.scheme(), "http" | "https") && url.host_str().is_some(),
        message
    );
    Ok(url)
}

fn bilibili_video_url(input: &str) -> Option<String> {
    let (prefix, id) = input.trim().split_at_checked(2)?;
    let prefix = if prefix.eq_ignore_ascii_case("BV")
        && id.len() == 10
        && id.bytes().all(|byte| byte.is_ascii_alphanumeric())
    {
        "BV"
    } else if prefix.eq_ignore_ascii_case("av")
        && !id.is_empty()
        && id.bytes().all(|byte| byte.is_ascii_digit())
    {
        "av"
    } else {
        return None;
    };
    Some(format!("https://www.bilibili.com/video/{prefix}{id}"))
}

/// Share text is data. Extract actual HTTP(S) links and require an explicit
/// choice when more than one is present; never execute surrounding text.
pub fn video_links(input: &str) -> Vec<String> {
    if let Some(link) = bilibili_video_url(input) {
        return vec![link];
    }
    let mut links = Vec::new();
    for word in input.split_whitespace() {
        let mut rest = word;
        while let Some(start) = ["https://", "http://"]
            .iter()
            .filter_map(|scheme| rest.find(scheme))
            .min()
        {
            let tail = &rest[start..];
            let end = tail.find(ends_link).unwrap_or(tail.len());
            let candidate = tail[..end].trim_end_matches([',', ';', '!', ')', ']', '\'']);
            if validate_url(candidate).is_ok() && !links.iter().any(|link| link == candidate) {
                links.push(candidate.to_owned());
            }
            rest = &tail[end..];
        }
    }
    links
}

/// Characters a pasted link cannot contain unencoded, so the text glued after it
/// starts here: CJK and fullwidth punctuation, typographic quotes and URL delimiters.
/// Letters do not count; a path may be written in any script.
fn ends_link(c: char) -> bool {
    matches!(
        c,
        '\u{3000}'..='\u{303F}'
            | '\u{FF01}'..='\u{FF0F}'
            | '\u{FF1A}'..='\u{FF20}'
            | '\u{FF3B}'..='\u{FF40}'
            | '\u{FF5B}'..='\u{FF65}'
            | '\u{2018}'..='\u{201F}'
            | '\u{2026}'
            | '"'
            | '<'
            | '>'
            | '`'
    )
}

/// Read metadata and subtitle candidates without downloading video or running AI.
/// The caller owns draft/revision matching; every successful return also checks
/// cancellation, including after optional cover work and local content hashing.
/// `single` reads a link as the one video it names even when it also names a
/// playlist; see [`reads_one_video`].
pub fn probe(
    input: String,
    online: bool,
    single: bool,
    cancel: Arc<AtomicBool>,
) -> Result<SourceProbe> {
    check_cancel(&cancel)?;
    if !online {
        return inspect_local(input, &cancel).map(|source| SourceProbe::Single(Box::new(source)));
    }
    validate_url(&input)?;
    let output = online_metadata(&input, single, true, &cancel);
    let (metadata, subtitle_failure) = match output {
        Ok(output) => (
            c2m_source::fetch::parse_online_probe(&output.stdout, &input, &output.stderr)?,
            None,
        ),
        Err(error) => {
            check_cancel(&cancel)?;
            // A subtitle channel can fail while basic metadata remains available.
            // Preserve that video and the failure evidence instead of claiming no captions.
            let basic = online_metadata(&input, single, false, &cancel)?;
            (
                c2m_source::fetch::parse_online_probe(&basic.stdout, &input, &basic.stderr)?,
                Some(subtitle_failure_message(&error)),
            )
        }
    };
    let result = match metadata {
        c2m_source::fetch::OnlineProbe::Collection {
            title,
            mut candidates,
            unavailable_entries,
        } => {
            // 分 P 视频的 flat 探测只有裸链接：补真实分集标题与首帧预览图。
            // 辅助探测失败不影响候选（辅助探测失败不阻断任务）。
            if !cancel.load(Ordering::Relaxed) {
                c2m_source::fetch::enrich_bilibili_candidates(&mut candidates);
            }
            SourceProbe::Collection {
                title,
                candidates,
                unavailable_entries,
            }
        }
        c2m_source::fetch::OnlineProbe::Unresolved { message } => {
            SourceProbe::Unresolved { message }
        }
        c2m_source::fetch::OnlineProbe::Video { video } => {
            let mut source = Source {
                input: video.meta.webpage_url,
                title: video.meta.title,
                author: video.meta.uploader,
                duration: video.meta.duration,
                identity: video.identity,
                online: true,
                original_language: video.original_language,
                subtitles: video.subtitles,
                published: video.published,
                ..Source::default()
            };
            if let Some(message) = subtitle_failure {
                source.subtitles = c2m_source::subtitle::SubtitleEvidence::Failed { message };
            }
            if let c2m_source::subtitle::SubtitleEvidence::Found { tracks, .. } =
                &mut source.subtitles
            {
                c2m_source::subtitle::sort_tracks(
                    tracks,
                    &[],
                    c2m_i18n::i18n::lang().code(),
                    source.original_language.as_deref(),
                );
            }
            if let Some(thumbnail) = video.thumbnail {
                match cache_remote_cover(&thumbnail, &cancel) {
                    Ok(path) => source.cover = Some(path),
                    Err(error) => source.cover_error = Some(format!("{error:#}")),
                }
            }
            SourceProbe::Single(Box::new(source))
        }
    };
    check_cancel(&cancel)?;
    Ok(result)
}

/// Whether `input` is the link of `known`, a video already confirmed: reading it
/// again reads that one video, not the playlist its link also names (a pasted
/// playlist link is listed so a video can be chosen from it).
pub fn reads_one_video(input: &str, known: Option<&Source>) -> bool {
    known.is_some_and(|source| source.online && source.input.trim() == input.trim())
}

/// `single` reads the one video a source names, even one opened from a playlist;
/// a preview lists a pasted playlist so a video can be chosen from it.
fn online_metadata(
    input: &str,
    single: bool,
    with_subtitles: bool,
    cancel: &AtomicBool,
) -> Result<CommandOutput> {
    command_output(
        "yt-dlp",
        &metadata_args(input, single, with_subtitles),
        cancel,
    )
}

fn metadata_args(input: &str, single: bool, with_subtitles: bool) -> Vec<&str> {
    let socket_timeout = c2m_source::fetch::YTDLP_SOCKET_TIMEOUT;
    let mut args = vec!["--ignore-config", "--socket-timeout", socket_timeout];
    args.extend(c2m_source::fetch::probe_args(with_subtitles));
    if single && c2m_source::playback::names_youtube_video(input) {
        args.push("--no-playlist");
    }
    args.extend(["--", input]);
    args
}

/// The cache file for `key`: the same cover or track reuses one file instead
/// of leaving a new one behind on every read.
fn cache_file(kind: &str, key: &str, extension: &str) -> Result<PathBuf> {
    cache_file_in(&c2m_config::config::cache_dir(), kind, key, extension)
}

/// [`cache_file`] under `root` (the app's cache directory, or a test's own).
fn cache_file_in(root: &Path, kind: &str, key: &str, extension: &str) -> Result<PathBuf> {
    let dir = root.join(kind);
    std::fs::create_dir_all(&dir)?;
    Ok(dir.join(cache_name(key, extension)))
}

/// A digest rather than `DefaultHasher`, whose output may change with the
/// toolchain and would strand every cached file.
fn cache_name(key: &str, extension: &str) -> String {
    let digest = c2m_core::digest::digest(key.as_bytes());
    format!("{}.{extension}", &digest[..16])
}

/// Whether `file` is already cached. A hit counts as use, so a file still being
/// reused does not age out of the cache.
fn cache_hit(file: &Path) -> bool {
    if !file.is_file() {
        return false;
    }
    let _ = std::fs::File::options()
        .write(true)
        .open(file)
        .and_then(|file| file.set_modified(SystemTime::now()));
    true
}

/// Removes cached covers and subtitles that have not been used for
/// CACHE_MAX_AGE. Notes keep their own copies, and drafts keep subtitle text.
pub fn prune_cache() {
    let Some(cutoff) = SystemTime::now().checked_sub(CACHE_MAX_AGE) else {
        return;
    };
    for kind in ["covers", "subtitles"] {
        let Ok(entries) = std::fs::read_dir(c2m_config::config::cache_dir().join(kind)) else {
            continue;
        };
        for entry in entries.flatten() {
            let Ok(metadata) = entry.metadata() else {
                continue;
            };
            if metadata.modified().is_ok_and(|modified| modified < cutoff) {
                let _ = if metadata.is_dir() {
                    std::fs::remove_dir_all(entry.path())
                } else {
                    std::fs::remove_file(entry.path())
                };
            }
        }
    }
}

pub fn cache_remote_cover(url: &str, cancel: &AtomicBool) -> Result<PathBuf> {
    check_cancel(cancel)?;
    let target = cache_file("covers", url, "jpg")?;
    if cache_hit(&target) {
        return Ok(target);
    }
    // Bilibili's image CDN needs the platform TLS stack, as its pages do.
    let bytes = c2m_source::fetch::read_remote(url, 12 * 1024 * 1024, cancel)?;
    check_cancel(cancel)?;
    let image = image::load_from_memory(&bytes).context(c2m_i18n::tr!("封面格式无法识别"))?;
    let file = tempfile::Builder::new()
        .suffix(".jpg")
        .tempfile_in(target.parent().context(c2m_i18n::tr!("封面缓存位置无效"))?)?;
    image
        .thumbnail(1280, 720)
        .to_rgb8()
        .save_with_format(file.path(), image::ImageFormat::Jpeg)?;
    check_cancel(cancel)?;
    file.persist(&target)?;
    Ok(target)
}

fn inspect_local(input: String, cancel: &AtomicBool) -> Result<Source> {
    let path = c2m_config::config::expand_tilde(input.into());
    // An app bundle or folder exists but is not a video; say so instead of "missing".
    ensure!(
        !path.exists() || path.is_file(),
        c2m_i18n::tr!("所选项目不是视频文件，请选择一个视频文件")
    );
    ensure!(path.is_file(), c2m_i18n::tr!("视频文件不存在，请重新选择"));
    // The path goes to ffprobe/ffmpeg and into the note's source line, so it
    // keeps the plain `C:\...` spelling rather than `\\?\C:\...`.
    let path = c2m_config::config::canonicalize(path)
        .context(c2m_i18n::tr!("无法读取所选视频的位置，请重新选择"))?;
    let before_probe = std::fs::metadata(&path).context(c2m_i18n::tr!("无法读取所选视频"))?;
    let input = path
        .to_str()
        .context(c2m_i18n::tr!("文件名含有无法识别的字符，请改名后重试"))?
        .to_owned();
    let bytes = command(
        "ffprobe",
        &[
            "-v",
            "error",
            "-show_format",
            "-show_streams",
            "-of",
            "json",
            "-i",
            &input,
        ],
        cancel,
    )?;
    let meta: serde_json::Value =
        serde_json::from_slice(&bytes).context(c2m_i18n::tr!("无法读取所选视频的信息"))?;
    ensure!(
        meta["streams"]
            .as_array()
            .is_some_and(|streams| streams.iter().any(|stream| stream["codec_type"] == "video")),
        c2m_i18n::tr!("所选文件不包含视频画面")
    );
    let mut source = Source {
        input,
        title: meta["format"]["tags"]["title"]
            .as_str()
            .filter(|title| !title.trim().is_empty())
            .map(str::to_owned)
            .unwrap_or_else(|| {
                path.file_stem()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .into_owned()
            }),
        author: ["artist", "author"]
            .iter()
            .find_map(|key| {
                meta["format"]["tags"][key]
                    .as_str()
                    .filter(|value| !value.trim().is_empty())
            })
            .unwrap_or_default()
            .to_owned(),
        duration: meta["format"]["duration"]
            .as_str()
            .and_then(|value| value.parse::<f64>().ok())
            .filter(|duration| duration.is_finite() && *duration >= 0.)
            .unwrap_or_default(),
        identity: c2m_source::fetch::local_content_identity(&path, cancel)?,
        online: false,
        ..Source::default()
    };
    let after_probe =
        std::fs::metadata(&path).context(c2m_i18n::tr!("视频在读取期间已移动或无法访问"))?;
    ensure!(
        before_probe.len() == after_probe.len()
            && before_probe.modified().ok() == after_probe.modified().ok(),
        c2m_i18n::tr!("视频在读取期间发生变化，请等文件保存完成后重新读取")
    );
    source.subtitles = local_subtitle_evidence(&path, &meta, &source.identity);
    let target = cache_file("covers", &source.identity, "jpg")?;
    if cache_hit(&target) {
        source.cover = Some(target);
        check_cancel(cancel)?;
        return Ok(source);
    }
    let file = tempfile::Builder::new()
        .suffix(".jpg")
        .tempfile_in(target.parent().context(c2m_i18n::tr!("封面缓存位置无效"))?)?;
    let offset = (source.duration * 0.1).min(10.).to_string();
    match command(
        "ffmpeg",
        &[
            "-v",
            "error",
            "-y",
            "-ss",
            &offset,
            "-i",
            &source.input,
            "-frames:v",
            "1",
            "-vf",
            "scale=960:-2",
            file.path()
                .to_str()
                .context(c2m_i18n::tr!("文件名含有无法识别的字符，请改名后重试"))?,
        ],
        cancel,
    ) {
        Ok(_) => {
            file.persist(&target)?;
            source.cover = Some(target);
        }
        Err(error) => source.cover_error = Some(format!("{error:#}")),
    }
    check_cancel(cancel)?;
    Ok(source)
}

fn local_subtitle_evidence(
    path: &Path,
    metadata: &serde_json::Value,
    identity: &str,
) -> c2m_source::subtitle::SubtitleEvidence {
    use c2m_source::subtitle::{SubtitleEvidence, SubtitleKind, SubtitleOrigin, SubtitleTrack};
    let mut tracks = Vec::new();
    let mut image_tracks = 0;
    for stream in metadata["streams"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default()
    {
        if stream["codec_type"] != "subtitle" {
            continue;
        }
        let Some(index) = stream["index"]
            .as_u64()
            .and_then(|index| u32::try_from(index).ok())
        else {
            continue;
        };
        let codec = stream["codec_name"].as_str().unwrap_or_default();
        if !matches!(
            codec,
            "subrip" | "srt" | "webvtt" | "mov_text" | "ass" | "ssa" | "text" | "ttml"
        ) {
            image_tracks += 1;
            continue;
        }
        tracks.push(SubtitleTrack {
            id: format!("{identity}:embedded:{index}"),
            language: stream["tags"]["language"]
                .as_str()
                .filter(|language| !matches!(*language, "und" | ""))
                .map(str::to_owned),
            name: stream["tags"]["title"]
                .as_str()
                .filter(|title| !title.is_empty())
                .map(str::to_owned),
            kind: SubtitleKind::Unknown,
            translated: false,
            origin: SubtitleOrigin::Embedded {
                stream_index: index,
                codec: codec.to_owned(),
            },
            source_order: tracks.len(),
        });
    }
    tracks.extend(c2m_source::subtitle::sidecar_tracks(path));
    for (index, track) in tracks.iter_mut().enumerate() {
        track.source_order = index;
    }
    c2m_source::subtitle::sort_tracks(&mut tracks, &[], c2m_i18n::i18n::lang().code(), None);
    if !tracks.is_empty() {
        SubtitleEvidence::Found {
            tracks,
            warning: None,
        }
    } else if image_tracks > 0 {
        SubtitleEvidence::Unsupported {
            message: c2m_i18n::tr!("内嵌字幕无法读取").into(),
        }
    } else {
        SubtitleEvidence::NoneFound
    }
}

/// Refresh only the selected video's subtitle evidence. An extractor returning a
/// different identity is an error; old cached selection remains the caller's data.
pub fn refresh_subtitles(
    source: &Source,
    cancel: Arc<AtomicBool>,
) -> Result<c2m_source::subtitle::SubtitleEvidence> {
    if !source.online {
        let current_identity =
            c2m_source::fetch::local_content_identity(Path::new(&source.input), &cancel)?;
        ensure!(
            current_identity == source.identity,
            c2m_i18n::tr!("视频文件内容发生变化，请重新读取视频")
        );
        let probe_path = c2m_config::config::canonicalize(Path::new(&source.input))
            .unwrap_or_else(|_| PathBuf::from(&source.input));
        let probe_input = probe_path.to_string_lossy();
        let bytes = command(
            "ffprobe",
            &[
                "-v",
                "error",
                "-show_streams",
                "-of",
                "json",
                "-i",
                &probe_input,
            ],
            &cancel,
        )?;
        let metadata = serde_json::from_slice(&bytes)?;
        return Ok(local_subtitle_evidence(
            Path::new(&source.input),
            &metadata,
            &source.identity,
        ));
    }
    let output = online_metadata(&source.input, true, true, &cancel)
        .map_err(|error| anyhow::anyhow!(subtitle_failure_message(&error)))?;
    match c2m_source::fetch::parse_online_probe(&output.stdout, &source.input, &output.stderr)? {
        c2m_source::fetch::OnlineProbe::Video { mut video } => {
            ensure!(
                video.identity == source.identity,
                c2m_i18n::tr!("视频来源发生变化，请重新读取视频")
            );
            if let c2m_source::subtitle::SubtitleEvidence::Found { tracks, .. } =
                &mut video.subtitles
            {
                c2m_source::subtitle::sort_tracks(
                    tracks,
                    &[],
                    c2m_i18n::i18n::lang().code(),
                    source.original_language.as_deref(),
                );
            }
            check_cancel(&cancel)?;
            Ok(video.subtitles)
        }
        _ => anyhow::bail!(c2m_i18n::tr!("还无法确定字幕对应哪个视频，请重新读取视频")),
    }
}

/// Read one explicit track. This function never mutates the source or switches
/// language/ASR. The UI installs the returned value only if draft + revision match.
pub fn read_subtitle(
    source: &Source,
    track: &c2m_source::subtitle::SubtitleTrack,
    cancel: Arc<AtomicBool>,
) -> std::result::Result<
    c2m_source::subtitle::CachedSubtitle,
    c2m_source::subtitle::SubtitleReadError,
> {
    read_subtitle_in(&c2m_config::config::cache_dir(), source, track, cancel)
}

/// [`read_subtitle`] caching under `cache_root` (the app's cache directory; a
/// test's own temporary one, so no test writes to the person's home).
fn read_subtitle_in(
    cache_root: &Path,
    source: &Source,
    track: &c2m_source::subtitle::SubtitleTrack,
    cancel: Arc<AtomicBool>,
) -> std::result::Result<
    c2m_source::subtitle::CachedSubtitle,
    c2m_source::subtitle::SubtitleReadError,
> {
    use c2m_source::subtitle::{CachedSubtitle, SubtitleOrigin, SubtitleReadError};
    let read = || -> Result<CachedSubtitle> {
        check_cancel(&cancel)?;
        ensure!(
            !source.identity.is_empty(),
            c2m_i18n::tr!("请先重新读取视频，确认字幕对应的来源")
        );
        let cache = cache_root.join("subtitles");
        std::fs::create_dir_all(&cache)?;
        let temp = tempfile::Builder::new()
            .prefix("read-")
            .tempdir_in(&cache)?;
        let text = match &track.origin {
            SubtitleOrigin::File { path } => {
                ensure!(
                    c2m_source::subtitle::is_subtitle_file(path),
                    c2m_i18n::tr!("请选择 SRT 或 VTT 字幕文件")
                );
                c2m_source::subtitle::read_subtitle_text(path)?
            }
            SubtitleOrigin::Embedded { stream_index, .. } => {
                ensure!(
                    !source.online
                        && track
                            .id
                            .starts_with(&format!("{}:embedded:", source.identity)),
                    c2m_i18n::tr!("所选内嵌字幕与当前视频不一致，请重新选择字幕")
                );
                ensure!(
                    c2m_source::fetch::local_content_identity(Path::new(&source.input), &cancel)?
                        == source.identity,
                    c2m_i18n::tr!("视频内容发生变化，请重新读取视频")
                );
                let file = temp.path().join("embedded.srt");
                command(
                    "ffmpeg",
                    &[
                        "-v",
                        "error",
                        "-y",
                        "-i",
                        &source.input,
                        "-map",
                        &format!("0:{stream_index}"),
                        "-c:s",
                        "srt",
                        file.to_str()
                            .context(c2m_i18n::tr!("字幕缓存路径无法编码"))?,
                    ],
                    &cancel,
                )?;
                c2m_source::subtitle::read_subtitle_text(&file)?
            }
            SubtitleOrigin::Online {
                language_key,
                automatic,
                inline_text,
            } => {
                ensure!(
                    source.online
                        && track
                            .id
                            .starts_with(&format!("{}:subtitle:", source.identity)),
                    c2m_i18n::tr!("所选字幕与当前视频不一致，请重新选择字幕")
                );
                if let Some(text) = inline_text {
                    text.clone()
                } else {
                    let template = temp.path().join("subtitle");
                    let template_str = template
                        .to_str()
                        .context(c2m_i18n::tr!("字幕缓存路径无法编码"))?;
                    let mut args = vec![
                        "--ignore-config".to_owned(),
                        "--socket-timeout".to_owned(),
                        c2m_source::fetch::YTDLP_SOCKET_TIMEOUT.to_owned(),
                    ];
                    args.extend(c2m_source::fetch::subtitle_download_args(
                        language_key,
                        template_str,
                        *automatic,
                    ));
                    args.push("--".to_owned());
                    args.push(source.input.clone());
                    let arg_refs: Vec<&str> = args.iter().map(String::as_str).collect();
                    command_output("yt-dlp", &arg_refs, &cancel)?;
                    let file = c2m_source::subtitle::pick_subtitle_file(temp.path()).context(
                        c2m_i18n::tr!("所选字幕没有下载成功，请重新读取字幕或选择其他文字来源"),
                    )?;
                    c2m_source::subtitle::read_subtitle_text(&file)?
                }
            }
        };
        check_cancel(&cancel)?;
        let events = c2m_source::subtitle::parse_subtitle(&text);
        if events.is_empty() {
            return Err(SubtitleReadError::NoReadableText {
                message: c2m_i18n::tr!("这份字幕未包含可读取的文字，请选择其他字幕").into(),
            }
            .into());
        }
        let target = cache_file_in(
            cache_root,
            "subtitles",
            &format!("{}\n{}", source.identity, track.id),
            "srt",
        )?;
        let mut file = tempfile::Builder::new()
            .suffix(".srt")
            .tempfile_in(&cache)?;
        // Write through the temporary file's handle, then publish it whole.
        use std::io::Write;
        file.write_all(c2m_source::subtitle::to_srt(&events).as_bytes())?;
        file.as_file().sync_all()?;
        check_cancel(&cancel)?;
        Ok(CachedSubtitle {
            source_identity: source.identity.clone(),
            track_id: track.id.clone(),
            label: c2m_source::subtitle::track_label(track),
            path: {
                file.persist(&target)?;
                target
            },
            events,
        })
    };
    match read() {
        Ok(subtitle) => Ok(subtitle),
        Err(_) if cancel.load(Ordering::Relaxed) => Err(SubtitleReadError::Cancelled),
        Err(error) => match error.downcast::<SubtitleReadError>() {
            Ok(error) => Err(error),
            Err(error) => Err(SubtitleReadError::Failed {
                message: subtitle_failure_message(&error),
            }),
        },
    }
}

/// Read the track chosen for the person rather than by them, or, when it cannot be
/// read, the next ones in the source's order, as the command line does
/// ([`c2m_source::subtitle::fallback_tracks`]). The first failure is reported when
/// none can be read.
pub fn read_default_subtitle(
    source: &Source,
    track: &c2m_source::subtitle::SubtitleTrack,
    cancel: Arc<AtomicBool>,
) -> std::result::Result<
    c2m_source::subtitle::CachedSubtitle,
    c2m_source::subtitle::SubtitleReadError,
> {
    read_default_subtitle_in(&c2m_config::config::cache_dir(), source, track, cancel)
}

fn read_default_subtitle_in(
    cache_root: &Path,
    source: &Source,
    track: &c2m_source::subtitle::SubtitleTrack,
    cancel: Arc<AtomicBool>,
) -> std::result::Result<
    c2m_source::subtitle::CachedSubtitle,
    c2m_source::subtitle::SubtitleReadError,
> {
    use c2m_source::subtitle::SubtitleReadError;
    let mut first_error = None;
    for candidate in c2m_source::subtitle::fallback_tracks(
        source.subtitles.tracks(),
        track,
        c2m_i18n::i18n::lang().code(),
        source.original_language.as_deref(),
    ) {
        if first_error.is_some() {
            eprintln!("trying the next subtitle track: {}", candidate.id);
        }
        match read_subtitle_in(cache_root, source, candidate, cancel.clone()) {
            Ok(subtitle) => return Ok(subtitle),
            Err(SubtitleReadError::Cancelled) => return Err(SubtitleReadError::Cancelled),
            Err(error) => {
                eprintln!("cannot read subtitle track {}: {error}", candidate.id);
                first_error.get_or_insert(error);
            }
        }
    }
    Err(first_error.expect("the chosen track is always tried"))
}

pub fn save_cover(source: &Source, dir: &Path) -> Result<()> {
    if let Some(path) = &source.cover {
        c2m_core::fsio::atomic_write(&dir.join("cover.jpg"), &std::fs::read(path)?)?;
    }
    Ok(())
}

/// Display name of a known video site, shared by the workbench preview and the
/// reader header.
pub fn video_site_name(url: &str) -> Option<&'static str> {
    match c2m_config::config::known_video_site(url) {
        Some("bilibili") => Some("Bilibili"),
        Some("youtube") => Some("YouTube"),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn single_video(input: String, online: bool, cancel: Arc<AtomicBool>) -> Result<Source> {
        match probe(input, online, false, cancel)? {
            SourceProbe::Single(source) => Ok(*source),
            _ => anyhow::bail!("not a single video"),
        }
    }

    /// Re-reading a confirmed video, whose link keeps the playlist it plays in,
    /// reads that video; a playlist link pasted afresh is listed to choose from.
    #[test]
    fn a_confirmed_video_is_read_again_as_one_video() {
        let link = "https://www.youtube.com/watch?v=abc123&list=PLcourse";
        let confirmed = Source {
            input: link.into(),
            online: true,
            ..Source::default()
        };
        assert!(reads_one_video(link, Some(&confirmed)));
        assert!(reads_one_video(&format!(" {link} "), Some(&confirmed)));
        assert!(!reads_one_video(link, None));
        assert!(!reads_one_video(
            "https://www.youtube.com/watch?v=other&list=PLcourse",
            Some(&confirmed)
        ));
        let local = Source {
            online: false,
            ..confirmed.clone()
        };
        assert!(!reads_one_video(link, Some(&local)));

        assert!(metadata_args(link, true, true).contains(&"--no-playlist"));
        assert!(!metadata_args(link, false, true).contains(&"--no-playlist"));
        // A part of a Bilibili video is already one video; the flag would pick part 1.
        let part = "https://www.bilibili.com/video/BV1xx";
        assert!(!metadata_args(part, true, true).contains(&"--no-playlist"));
        assert_eq!(metadata_args(link, true, false).last(), Some(&link));
    }

    #[test]
    fn pasted_paths_to_existing_files_are_local_sources() {
        let dir = tempfile::tempdir().unwrap();
        let video = dir.path().join("lecture one.mp4");
        std::fs::write(&video, b"x").unwrap();
        let shown = video.display().to_string();
        assert_eq!(pasted_local_path(&shown), Some(video.clone()));
        assert_eq!(
            pasted_local_path(&format!("'{shown}'")),
            Some(video.clone())
        );
        let url = url::Url::from_file_path(&video).unwrap().to_string();
        assert_eq!(pasted_local_path(&url), Some(video));
        assert_eq!(pasted_local_path(dir.path().to_str().unwrap()), None);
        assert_eq!(pasted_local_path("/no/such/video.mp4"), None);
        assert_eq!(pasted_local_path("bilibili.com/video/BV1"), None);
    }

    #[test]
    fn a_preview_is_retried_only_when_yt_dlp_ended_on_a_dropped_connection() {
        let reset = "ERROR: [BiliBili] BV1: Unable to download webpage: ('Connection aborted.', ConnectionResetError(54, 'Connection reset by peer'))";
        assert!(preview_ended_by_connection_reset(&preview_command_error(
            "yt-dlp",
            Some(1),
            reset
        )));
        // A timeout warning makes the message a summary; the final reset still counts.
        let after_timeout = format!("WARNING: [BiliBili] Read timed out. Retrying\n{reset}");
        let error = preview_command_error("yt-dlp", Some(1), &after_timeout);
        let summary = error
            .to_string()
            .lines()
            .next()
            .unwrap_or_default()
            .to_owned();
        assert!(!summary.contains("Connection reset"), "{error}");
        assert!(preview_ended_by_connection_reset(&error), "{error}");
        let refused = format!(
            "WARNING: [BiliBili] Got error: ('Connection aborted.', ConnectionResetError(54, 'Connection reset by peer')). Retrying\n{}",
            "ERROR: [BiliBili] BV1: Unable to download JSON metadata: HTTP Error 403: Forbidden"
        );
        assert!(!preview_ended_by_connection_reset(&preview_command_error(
            "yt-dlp",
            Some(1),
            &refused
        )));
    }

    #[test]
    fn actual_http_failures_do_not_turn_into_login_repairs_or_repeat_stderr() {
        let raw =
            "ERROR: [BiliBili] BVexample: Unable to download webpage: HTTP Error 404: Not Found";
        let error = preview_command_error("yt-dlp", Some(1), &format!("{raw}\n{raw}\n"));
        let message = error.to_string();
        assert_eq!(
            message.lines().next(),
            Some("无法找到这个视频，请检查链接或确认视频仍可访问。")
        );
        assert_eq!(message.matches(raw).count(), 1);
        assert!(!legacy_login_failure_from_text(&message));
        let subtitle_message = subtitle_failure_message(&error);
        assert!(subtitle_message.starts_with("字幕链接暂时无法访问"));
        assert!(!subtitle_message.contains("无法找到这个视频"));
        assert!(!legacy_login_failure_from_text(&format!(
            "{message}\nPlease log in to Bilibili"
        )));
        let forbidden =
            preview_command_error("yt-dlp", Some(1), "ERROR: HTTP Error 403: Forbidden")
                .to_string();
        assert!(forbidden.starts_with("视频平台拒绝访问"));
        assert!(!legacy_login_failure_from_text(&forbidden));
        let timeout =
            preview_command_error("yt-dlp", Some(1), "ERROR: Connection timed out").to_string();
        assert!(timeout.starts_with("读取视频信息超时"));
        assert!(!legacy_login_failure_from_text(&timeout));
        let login =
            preview_command_error("yt-dlp", Some(1), "ERROR: Sign in to read these subtitles")
                .to_string();
        assert!(legacy_login_failure_from_text(&login));
        let unknown =
            preview_command_error("yt-dlp", Some(1), "ERROR: Unsupported URL: example.test")
                .to_string();
        assert_eq!(unknown, "Unsupported URL: example.test");
        let player = preview_command_error(
            "yt-dlp",
            Some(1),
            "WARNING: [youtube] x: n challenge solving failed: Some formats may be missing.\nERROR: [youtube] x: Requested format is not available.",
        )
        .to_string();
        assert!(player.starts_with("YouTube 更新了播放器"), "{player}");
        assert!(
            player.contains("Requested format is not available"),
            "{player}"
        );
        assert!(!legacy_login_failure_from_text(&player));
    }

    #[test]
    fn persisted_sources_round_trip_and_old_drafts_get_unchecked_evidence() {
        let source: Source = serde_json::from_str(r#"{"input":"old","title":"Lecture","author":"","duration":0,"cover":null,"cover_error":null}"#).unwrap();
        assert!(matches!(
            source.subtitles,
            c2m_source::subtitle::SubtitleEvidence::Unchecked
        ));
        assert_eq!(
            source,
            serde_json::from_str::<Source>(&serde_json::to_string(&source).unwrap()).unwrap()
        );
    }

    /// A default choice that cannot be read gives way to the next track (#25);
    /// a track read on its own reports its own failure.
    #[test]
    fn a_default_subtitle_that_cannot_be_read_falls_back_to_the_next() {
        let dir = tempfile::tempdir().unwrap();
        // The app's cache, as a temporary directory: no test writes to the home.
        let cache = tempfile::tempdir().unwrap();
        let broken = dir.path().join("lecture.zh.srt");
        let readable = dir.path().join("lecture.en.srt");
        std::fs::write(&broken, "not subtitles").unwrap();
        std::fs::write(&readable, "1\n00:00:01,000 --> 00:00:02,000\nHello\n").unwrap();
        let tracks = vec![
            c2m_source::subtitle::file_track(broken, None),
            c2m_source::subtitle::file_track(readable, None),
        ];
        let source = Source {
            input: "lecture.mp4".into(),
            identity: "local:fixture".into(),
            subtitles: c2m_source::subtitle::SubtitleEvidence::Found {
                tracks: tracks.clone(),
                warning: None,
            },
            ..Source::default()
        };
        let cancel = || Arc::new(AtomicBool::new(false));
        assert!(matches!(
            read_subtitle_in(cache.path(), &source, &tracks[0], cancel()),
            Err(c2m_source::subtitle::SubtitleReadError::NoReadableText { .. })
        ));
        let cached = read_default_subtitle_in(cache.path(), &source, &tracks[0], cancel()).unwrap();
        assert_eq!(cached.track_id, tracks[1].id);
        assert_eq!(cached.events[0].text, "Hello");
        std::fs::remove_file(cached.path).unwrap();
        // A chosen track that can be read is the one read.
        assert!(matches!(
            read_default_subtitle_in(cache.path(), &source, &tracks[1], cancel()).map(|cached| {
                let _ = std::fs::remove_file(&cached.path);
                cached.track_id
            }),
            Ok(id) if id == tracks[1].id
        ));
        // Nothing after it: the chosen track's own failure.
        let lone = Source {
            subtitles: c2m_source::subtitle::SubtitleEvidence::Found {
                tracks: tracks[..1].to_vec(),
                warning: None,
            },
            ..source
        };
        assert!(matches!(
            read_default_subtitle_in(cache.path(), &lone, &tracks[0], cancel()),
            Err(c2m_source::subtitle::SubtitleReadError::NoReadableText { .. })
        ));
    }

    #[test]
    fn arbitrary_sidecar_is_cached_without_mutating_the_video_or_old_selection() {
        let dir = tempfile::tempdir().unwrap();
        let cache = tempfile::tempdir().unwrap();
        let path = dir.path().join("different-name.FR.VTT");
        std::fs::write(
            &path,
            "WEBVTT\n\n00:00:01.000 --> 00:00:03.000\nBonjour le monde\n",
        )
        .unwrap();
        let source = Source {
            input: "original.mp4".into(),
            identity: "local:fixture".into(),
            title: "Lecture".into(),
            ..Source::default()
        };
        let cached = read_subtitle_in(
            cache.path(),
            &source,
            &c2m_source::subtitle::file_track(path.clone(), None),
            Arc::new(AtomicBool::new(false)),
        )
        .unwrap();
        assert_eq!(cached.source_identity, source.identity);
        assert_eq!(cached.events[0].text, "Bonjour le monde");
        assert_ne!(cached.path, path);
        assert!(
            c2m_source::subtitle::read_subtitle_text(&cached.path)
                .unwrap()
                .contains("Bonjour le monde")
        );
        assert!(
            c2m_source::subtitle::read_subtitle_text(&path)
                .unwrap()
                .starts_with("WEBVTT")
        );
        assert_eq!(source.input, "original.mp4");
        std::fs::write(&path, "invalid subtitles").unwrap();
        assert!(matches!(
            read_subtitle_in(
                cache.path(),
                &source,
                &c2m_source::subtitle::file_track(path, None),
                Arc::new(AtomicBool::new(false))
            ),
            Err(c2m_source::subtitle::SubtitleReadError::NoReadableText { .. })
        ));
        assert_eq!(cached.events[0].text, "Bonjour le monde");
        std::fs::remove_file(cached.path).unwrap();
    }

    #[test]
    fn local_discovery_distinguishes_text_subtitles_from_unsupported_images() {
        let dir = tempfile::tempdir().unwrap();
        let video = dir.path().join("lecture.mkv");
        let metadata = serde_json::json!({"streams":[{"index":0,"codec_type":"video"},{"index":2,"codec_type":"subtitle","codec_name":"hdmv_pgs_subtitle"}]});
        assert!(matches!(
            local_subtitle_evidence(&video, &metadata, "fixture"),
            c2m_source::subtitle::SubtitleEvidence::Unsupported { .. }
        ));
        let metadata = serde_json::json!({"streams":[{"index":3,"codec_type":"subtitle","codec_name":"subrip","tags":{"language":"fra"}}]});
        let evidence = local_subtitle_evidence(&video, &metadata, "fixture");
        assert_eq!(evidence.tracks().len(), 1);
        assert_eq!(
            c2m_source::subtitle::track_label(&evidence.tracks()[0]),
            "法语"
        );
        assert!(matches!(
            evidence.tracks()[0].origin,
            c2m_source::subtitle::SubtitleOrigin::Embedded {
                stream_index: 3,
                ..
            }
        ));
    }

    #[cfg(unix)]
    #[test]
    fn cancelling_a_running_read_terminates_the_child_and_rejects_its_result() {
        let cancel = Arc::new(AtomicBool::new(false));
        let worker_cancel = cancel.clone();
        let worker = std::thread::spawn(move || {
            command("sh", &["-c", "sleep 5; echo stale-result"], &worker_cancel)
        });
        std::thread::sleep(Duration::from_millis(100));
        let start = Instant::now();
        cancel.store(true, Ordering::Relaxed);
        let error = worker.join().unwrap().unwrap_err();
        assert!(error.to_string().contains("已取消"));
        assert!(start.elapsed() < Duration::from_secs(2));
    }

    #[test]
    #[ignore = "requires yt-dlp and public network access"]
    fn online_previews_resolve_real_titles_and_decodable_covers() {
        for url in [
            "https://www.youtube.com/watch?v=YE7VzlLtp-4",
            "https://www.bilibili.com/video/BV1pb8o6yE8f",
        ] {
            let source = single_video(url.into(), true, Arc::new(AtomicBool::new(false))).unwrap();
            assert!(!source.title.is_empty());
            assert!(!source.author.is_empty());
            assert!(source.duration > 0.);
            let cover = source
                .cover
                .as_ref()
                .unwrap_or_else(|| panic!("{url}: {:?}", source.cover_error));
            let image = image::open(cover).unwrap();
            assert!(image.width() > 100 && image.height() > 100);
            let output = tempfile::tempdir().unwrap();
            save_cover(&source, output.path()).unwrap();
            assert!(image::open(output.path().join("cover.jpg")).is_ok());
            std::fs::remove_file(cover).unwrap();
        }
    }
    #[test]
    #[ignore = "requires ffmpeg and ffprobe"]
    fn local_preview_reads_video_and_rejects_non_video_files() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("Lecture.mp4");
        let cancel = Arc::new(AtomicBool::new(false));
        command(
            "ffmpeg",
            &[
                "-v",
                "error",
                "-f",
                "lavfi",
                "-i",
                "color=c=blue:s=320x180:d=1",
                "-metadata",
                "title=Local lecture",
                "-y",
                path.to_str().unwrap(),
            ],
            &cancel,
        )
        .unwrap();
        let source = single_video(path.display().to_string(), false, cancel.clone()).unwrap();
        assert_eq!(source.title, "Local lecture");
        assert!(source.author.is_empty());
        assert!(source.duration > 0.);
        let cover = source.cover.unwrap();
        assert!(image::open(&cover).is_ok());
        std::fs::remove_file(cover).unwrap();
        let text = dir.path().join("not-video.txt");
        std::fs::write(&text, "not a video").unwrap();
        assert!(single_video(text.display().to_string(), false, cancel).is_err());
    }
    #[test]
    fn cancelled_or_expired_preview_does_not_spawn() {
        let cancel = AtomicBool::new(true);
        assert!(
            command("tool-that-does-not-exist", &[], &cancel)
                .unwrap_err()
                .to_string()
                .contains("已取消")
        );
        assert!(
            check_preview_deadline(
                &AtomicBool::new(false),
                Instant::now() - Duration::from_secs(46)
            )
            .is_err()
        );
    }

    #[test]
    #[ignore = "requires yt-dlp and Bilibili network access"]
    fn bilibili_example_preview() {
        let source = single_video(
            "https://www.bilibili.com/video/BV1pb8o6yE8f".into(),
            true,
            Arc::new(AtomicBool::new(false)),
        )
        .unwrap();
        assert!(source.title.contains("欢迎来到未来"));
        assert!(source.duration > 0.);
        let cover = source
            .cover
            .unwrap_or_else(|| panic!("{:?}", source.cover_error));
        assert!(image::open(&cover).is_ok());
        std::fs::remove_file(cover).unwrap();
    }

    #[test]
    fn unsupported_source_is_rejected_before_running_tools() {
        assert!(
            single_video(
                "file:///private/file".into(),
                true,
                Arc::new(AtomicBool::new(false))
            )
            .is_err()
        );
    }
    #[test]
    fn text_glued_to_a_link_is_not_part_of_it() {
        for (input, expected) in [
            ("https://b23.tv/abc，看这个", vec!["https://b23.tv/abc"]),
            ("【课】https://b23.tv/abc。", vec!["https://b23.tv/abc"]),
            ("看「https://b23.tv/abc」吧", vec!["https://b23.tv/abc"]),
            ("(https://b23.tv/abc),", vec!["https://b23.tv/abc"]),
            (
                "https://b23.tv/a，https://b23.tv/b；http://b23.tv/c",
                vec!["https://b23.tv/a", "https://b23.tv/b", "http://b23.tv/c"],
            ),
            // Not punctuation: part of the path.
            (
                "https://example.com/课程/1?p=2",
                vec!["https://example.com/课程/1?p=2"],
            ),
            ("no link here", vec![]),
        ] {
            assert_eq!(video_links(input), expected, "{input}");
        }
    }

    #[test]
    fn standalone_bilibili_ids_resolve_to_video_links() {
        let bv_url = "https://www.bilibili.com/video/BV1WCyGzqE3h";
        let av_url = "https://www.bilibili.com/video/av170001";
        for (input, expected) in [
            ("BV1WCyGzqE3h", bv_url),
            ("  bv1WCyGzqE3h\n", bv_url),
            ("av170001", av_url),
            (" AV170001 ", av_url),
        ] {
            assert_eq!(video_links(input), [expected], "{input}");
        }
        for input in [
            "BV123",
            "BV12345678901",
            "BV123456789!",
            "av",
            "av12x",
            "av１２",
            "170001",
            "see av170001",
        ] {
            assert!(video_links(input).is_empty(), "{input}");
        }
    }

    #[test]
    fn local_subtitle_tracks_put_the_interface_language_first() {
        let metadata = serde_json::json!({"streams": [
            {"index": 1, "codec_type": "subtitle", "codec_name": "subrip", "tags": {"language": "zh-Hant"}},
            {"index": 2, "codec_type": "subtitle", "codec_name": "subrip", "tags": {"language": "zh-Hans"}},
        ]});
        let directory = tempfile::tempdir().unwrap();
        let evidence =
            local_subtitle_evidence(&directory.path().join("video.mp4"), &metadata, "local:id");
        let c2m_source::subtitle::SubtitleEvidence::Found { tracks, .. } = evidence else {
            panic!("expected tracks");
        };
        assert_eq!(c2m_i18n::i18n::lang().code(), "zh-Hans");
        assert_eq!(tracks[0].language.as_deref(), Some("zh-Hans"));
    }

    #[test]
    fn cache_names_do_not_depend_on_the_toolchain() {
        assert_eq!(cache_name("key", "jpg"), "2c70e12b7a0646f9.jpg");
    }

    #[test]
    fn a_cache_hit_keeps_the_file_from_aging_out() {
        let directory = tempfile::tempdir().unwrap();
        let file = directory.path().join("cover.jpg");
        assert!(!cache_hit(&file));
        std::fs::write(&file, b"cover").unwrap();
        let old = SystemTime::now() - CACHE_MAX_AGE * 2;
        std::fs::File::options()
            .write(true)
            .open(&file)
            .unwrap()
            .set_modified(old)
            .unwrap();
        assert!(cache_hit(&file));
        let modified = std::fs::metadata(&file).unwrap().modified().unwrap();
        assert!(modified > SystemTime::now() - CACHE_MAX_AGE);
    }
}
