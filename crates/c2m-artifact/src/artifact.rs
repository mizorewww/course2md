//! A course has one note: a folder with a manifest. A retry, repair or regenerate
//! builds the new note beside it and swaps it into place, so a crash leaves either
//! the old note or the new one. Work directories and diagnostic logs are not notes.
//!
//! Beside the notes of a library folder, `.course2md/` holds what is not a note:
//! `locks/<note>.lock`, `swap/<note>/` (the note being built and the note being
//! replaced) and `work/<task>` (task progress).

pub use crate::outcome::{FailureKind, FirstFailure, Outcome, Outcomes, Status};
use crate::tr;
use crate::{
    digest::file_digest,
    dispatch::TaskControl,
    fsio::atomic_write_shared,
    meta::Summary,
    meta::VideoMeta,
    render,
    timeline::{FrameEvent, Section},
};
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Component, Path, PathBuf};

/// The manifest schema this app writes. Schema 1 was a manifest inside
/// `versions/<id>/`; it is read only to flatten such a course.
pub const MANIFEST_SCHEMA: u32 = 2;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Document {
    pub schema: u32,
    pub meta: VideoMeta,
    pub sections: Vec<Section>,
    pub summary: Option<Summary>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Asset {
    pub path: String,
    pub bytes: u64,
    pub sha256: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Manifest {
    pub schema: u32,
    /// The task whose result this note is.
    pub task_id: String,
    pub course_id: String,
    pub source_id: String,
    pub title: String,
    pub created_at_ms: u64,
    pub document: String,
    pub markdown: String,
    pub frames: Vec<FrameEvent>,
    pub assets: Vec<Asset>,
    pub outputs: Vec<String>,
    pub outcomes: Outcomes,
    pub partial: bool,
    /// Unique to this publication of the note (two notes of one task differ):
    /// what proves, after a stopped replacement, that the note in place is the
    /// one that replacement made. Empty in a note written before it was recorded.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub publication: String,
    /// Schema 1 only, read and never written; empty in a schema 2 note.
    #[serde(default, skip_serializing)]
    pub version_id: String,
    /// Schema 1 only, read and never written; 0 in a schema 2 note.
    #[serde(default, skip_serializing)]
    pub revision: u64,
}

/// A schema 1 course's `current.json`, which named its current version. Read only
/// to flatten such a course.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CurrentVersion {
    pub schema: u32,
    pub course_id: String,
    pub version_id: String,
    pub manifest: String,
}

/// 发布/校验阶段的文件 I/O 并行度（复制、fsync、SHA-256）：
/// 小文件居多，8 路即可吃满磁盘/CPU，又不至于进程风暴。
const IO_PARALLELISM: usize = 8;

/// How long a publication waits for another writer of the same note.
const LOCK_WAIT: std::time::Duration = std::time::Duration::from_secs(30);

fn parallel_map<T: Sync, R: Send>(
    items: &[T],
    control: &TaskControl,
    f: impl Fn(&T) -> Result<R> + Sync,
) -> Result<Vec<R>> {
    crate::pool::map_pool(items.iter().collect(), IO_PARALLELISM, control, f)
}

/// Where a task publishes its note.
#[derive(Debug, Clone)]
pub struct Target {
    pub task_id: String,
    pub course_id: String,
    pub source_id: String,
    /// The note folder.
    pub course_dir: PathBuf,
}

/// A manifest written by a newer app. Unlike damage, it is neither read as this
/// app's nor replaced.
#[derive(Debug)]
pub struct NewerSchema;

impl std::fmt::Display for NewerSchema {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(tr!(
            "此笔记需要更新版本的软件 / This note needs a newer version of course2md"
        ))
    }
}

impl std::error::Error for NewerSchema {}

fn check_schema(schema: u32, newest: u32) -> Result<()> {
    if schema > newest {
        return Err(NewerSchema.into());
    }
    anyhow::ensure!(schema >= 1, tr!("笔记清单损坏 / Invalid note manifest"));
    Ok(())
}

pub fn read_manifest(path: &Path) -> Result<Manifest> {
    let value: Manifest = serde_json::from_slice(&std::fs::read(path)?)
        .context(tr!("笔记清单损坏 / Invalid note manifest"))?;
    check_schema(value.schema, MANIFEST_SCHEMA)?;
    Ok(value)
}

/// A schema 1 course's `current.json`, refused when a newer app wrote it.
pub fn read_current(path: &Path) -> Result<CurrentVersion> {
    let value: CurrentVersion = serde_json::from_slice(&std::fs::read(path)?)?;
    check_schema(value.schema, 1)?;
    Ok(value)
}

/// The note folder's manifest; `None` when it has none.
pub fn note_manifest(note_dir: &Path) -> Result<Option<Manifest>> {
    let path = note_dir.join("manifest.json");
    if !path.is_file() {
        return Ok(None);
    }
    read_manifest(&path).map(Some)
}

/// Refuses before any work when a newer app wrote the note: replacing it would
/// fail only after the requests were paid for. Damage is not refused here;
/// publishing may still replace what is broken.
pub fn refuse_newer(note_dir: &Path) -> Result<()> {
    let checks = [
        note_dir
            .join("manifest.json")
            .is_file()
            .then(|| note_manifest(note_dir).map(drop)),
        note_dir
            .join("current.json")
            .is_file()
            .then(|| read_current(&note_dir.join("current.json")).map(drop)),
    ];
    for check in checks.into_iter().flatten() {
        if let Err(error) = check
            && error.is::<NewerSchema>()
        {
            return Err(error);
        }
    }
    Ok(())
}

/// The note in `note_dir` when task `task_id` published it and it is intact:
/// that task's work is done, and running it again must send nothing.
pub fn published_by(note_dir: &Path, task_id: &str) -> Result<Option<Manifest>> {
    let manifest = match note_manifest(note_dir) {
        Ok(Some(manifest)) => manifest,
        Ok(None) => return Ok(None),
        Err(error) if error.is::<NewerSchema>() => return Err(error),
        // A damaged note is nobody's finished work.
        Err(_) => return Ok(None),
    };
    Ok(
        (manifest.task_id == task_id && validate_note(note_dir, &manifest).is_ok())
            .then_some(manifest),
    )
}

/// A course folder in the schema 1 layout: `current.json` and `versions/`, no
/// manifest of its own.
pub fn is_legacy(note_dir: &Path) -> bool {
    !note_dir.join("manifest.json").exists()
        && (note_dir.join("current.json").is_file() || note_dir.join("versions").is_dir())
}

/// `<library>/.course2md`: beside the note, on the same volume.
pub fn library_dir(note_dir: &Path) -> Result<PathBuf> {
    Ok(note_parent(note_dir)?.join(".course2md"))
}

/// Where a task's work directory lives: outside the note, which is replaced as a whole.
pub fn work_dir(note_dir: &Path, task_id: &str) -> Result<PathBuf> {
    Ok(library_dir(note_dir)?.join("work").join(task_id))
}

fn note_parent(note_dir: &Path) -> Result<PathBuf> {
    note_dir
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .map(Path::to_path_buf)
        .context(tr!("笔记位置无效 / Invalid note location"))
}

fn note_name(note_dir: &Path) -> Result<String> {
    note_dir
        .file_name()
        .and_then(|name| name.to_str())
        .map(str::to_owned)
        .context(tr!("笔记位置无效 / Invalid note location"))
}

/// The real folder of a note reached through a link: it is replaced beside its
/// target, on the target's volume, so the link keeps pointing at the note.
fn resolve_note(note_dir: &Path) -> Result<PathBuf> {
    // Read, not followed: while the note is moved aside its target is missing,
    // and recovery must still find where it lives.
    let mut path = note_dir.to_path_buf();
    for _ in 0..8 {
        if !std::fs::symlink_metadata(&path).is_ok_and(|m| m.file_type().is_symlink()) {
            return Ok(path);
        }
        let target = std::fs::read_link(&path)?;
        path = if target.is_absolute() {
            target
        } else {
            note_parent(&path)?.join(target)
        };
    }
    anyhow::bail!(tr!(
        "笔记文件夹是一个无法打开的链接：{} / The note folder is a link that cannot be followed: {}",
        note_dir.display(),
        note_dir.display()
    ))
}

/// Held by a task from before its first paid request until it ends: a second
/// task for the same note, from this app or the command line, stops at once
/// instead of finding the note taken only after it paid for its requests.
pub fn claim_note(note_dir: &Path) -> Result<crate::runtime::FileLock> {
    let note_dir = resolve_note(note_dir)?;
    let locks = library_dir(&note_dir)?.join("locks");
    let path = locks.join(format!("{}.task.lock", note_name(&note_dir)?));
    let opened =
        std::fs::create_dir_all(&locks).and_then(|()| crate::runtime::try_lock_file(&path));
    match opened {
        Ok(Some(lock)) => Ok(lock),
        Ok(None) => Err(crate::outcome::NoteBusy(
            tr!(
                "另一个任务正在处理这份笔记，请等它结束后再试 / Another task is working on this note; try again when it ends"
            )
            .to_string(),
        )
        .into()),
        Err(error) => Err(anyhow::Error::new(error).context(tr!(
            "无法打开这份笔记的任务锁：{} / Could not open the note's task lock: {}",
            path.display(),
            path.display()
        ))),
    }
}

/// A note in a folder of notes whose interrupted replacement could not be completed.
#[derive(Debug, Clone, PartialEq)]
pub enum NoteAttention {
    /// Recovery could not run (permissions, a full disk).
    Failed { note: PathBuf, message: String },
}

/// Completes the interrupted replacements of every note whose swap folder is in
/// `folder/.course2md/swap`, and returns those whose recovery failed due to I/O errors.
pub fn recover_folder(folder: &Path) -> Vec<NoteAttention> {
    let Ok(entries) = std::fs::read_dir(folder.join(".course2md").join("swap")) else {
        return Vec::new();
    };
    entries
        .flatten()
        .filter_map(|entry| note_attention(&folder.join(entry.file_name())))
        .collect()
}

/// Completes an interrupted replacement of the note, returning `Some` only on I/O error.
pub fn note_attention(note: &Path) -> Option<NoteAttention> {
    match recover(note) {
        Err(error) => Some(NoteAttention::Failed {
            note: note.to_path_buf(),
            message: format!("{error:#}"),
        }),
        Ok(_) => None,
    }
}

/// The folder that holds a note's replacement and the note it replaces.
fn swap_dir(note_dir: &Path) -> Result<PathBuf> {
    Ok(library_dir(note_dir)?
        .join("swap")
        .join(note_name(note_dir)?))
}

/// One writer of a note at a time: publications, export writes, recovery, flattening.
fn lock_note(note_dir: &Path) -> Result<crate::runtime::FileLock> {
    let locks = library_dir(note_dir)?.join("locks");
    std::fs::create_dir_all(&locks)?;
    crate::runtime::lock_file_within(
        &locks.join(format!("{}.lock", note_name(note_dir)?)),
        LOCK_WAIT,
    )
}

fn is_symlink_or_reparse(meta: &std::fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
        meta.file_type().is_symlink()
            || (meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0)
    }
    #[cfg(not(windows))]
    {
        meta.file_type().is_symlink()
    }
}

/// Validates that `relative` stays within an already-canonicalized `canonical_root`
/// and returns the canonical path to the existing asset.
///
/// Fast-paths ordinary non-symlink paths via `symlink_metadata()` on each component
/// prefix (avoiding `O(depth)` `canonicalize()` syscalls) and falls back to full
/// `canonicalize()` + `starts_with(canonical_root)` whenever any symlink or Windows
/// reparse point is encountered.
pub fn safe_asset_path_under_canonical(canonical_root: &Path, relative: &str) -> Result<PathBuf> {
    let mut verified_dirs = std::collections::HashSet::new();
    safe_asset_path_under_canonical_cached(canonical_root, relative, &mut verified_dirs)
}

/// Like [`safe_asset_path_under_canonical`], reusing a caller-owned set of already
/// verified non-symlink relative parent directories across a batch of assets under the
/// same `canonical_root` (for example, all `frames/*.jpg` in one note).
pub fn safe_asset_path_under_canonical_cached<'a>(
    canonical_root: &Path,
    relative: &'a str,
    verified_dirs: &mut std::collections::HashSet<&'a Path>,
) -> Result<PathBuf> {
    let path = Path::new(relative);
    anyhow::ensure!(
        !relative.is_empty() && path.components().all(|c| matches!(c, Component::Normal(_))),
        tr!("笔记包含无效资源路径 / Invalid note asset path")
    );
    let parent = path.parent().filter(|p| !p.as_os_str().is_empty());
    if let Some(parent) = parent
        && verified_dirs.contains(parent)
    {
        let full = canonical_root.join(path);
        let meta = std::fs::symlink_metadata(&full)?;
        if !is_symlink_or_reparse(&meta) {
            return Ok(full);
        }
        let canonical = full.canonicalize()?;
        anyhow::ensure!(
            canonical.starts_with(canonical_root),
            tr!("资源位置超出此笔记 / Asset escapes note directory")
        );
        return Ok(canonical);
    }
    let mut cur = canonical_root.to_path_buf();
    let mut has_symlink = false;
    let mut components = path.components().peekable();
    let mut dir_has_symlink = false;
    while let Some(component) = components.next() {
        cur.push(component);
        let meta = std::fs::symlink_metadata(&cur)?;
        if is_symlink_or_reparse(&meta) {
            has_symlink = true;
            if components.peek().is_some() {
                dir_has_symlink = true;
            }
            break;
        }
    }
    if !dir_has_symlink
        && let Some(parent) = parent
        && !has_symlink
    {
        verified_dirs.insert(parent);
    }
    if has_symlink {
        let full = canonical_root.join(path);
        let canonical = full.canonicalize()?;
        anyhow::ensure!(
            canonical.starts_with(canonical_root),
            tr!("资源位置超出此笔记 / Asset escapes note directory")
        );
        return Ok(canonical);
    }
    Ok(cur)
}

pub fn safe_asset_path(root: &Path, relative: &str) -> Result<PathBuf> {
    let path = Path::new(relative);
    anyhow::ensure!(
        !relative.is_empty() && path.components().all(|c| matches!(c, Component::Normal(_))),
        tr!("笔记包含无效资源路径 / Invalid note asset path")
    );
    let canonical_root = root.canonicalize()?;
    safe_asset_path_under_canonical(&canonical_root, relative)?;
    Ok(root.join(path))
}

fn verified_digest_canonical(canonical_path: &Path) -> Result<String> {
    use std::sync::{Mutex, OnceLock};
    use std::time::UNIX_EPOCH;
    type Cache = std::collections::HashMap<PathBuf, (u64, u128, String)>;
    static CACHE: OnceLock<Mutex<Cache>> = OnceLock::new();
    let metadata = std::fs::metadata(canonical_path)?;
    let modified = metadata
        .modified()?
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    // One entry per file a long-running desktop process has verified; the
    // library can be large, so the cache is dropped once it reaches this size.
    const MAX_ENTRIES: usize = 16_384;
    let cache = CACHE.get_or_init(Default::default);
    if let Some((_, _, digest)) = crate::runtime::lock_recover(cache)
        .get(canonical_path)
        .filter(|(len, stamp, _)| *len == metadata.len() && *stamp == modified)
    {
        return Ok(digest.clone());
    }
    let digest = file_digest(canonical_path)?;
    let mut cache = crate::runtime::lock_recover(cache);
    if cache.len() >= MAX_ENTRIES {
        cache.clear();
    }
    cache.insert(
        canonical_path.to_path_buf(),
        (metadata.len(), modified, digest.clone()),
    );
    Ok(digest)
}

/// Verifies a note outside a task.
pub fn validate_note(dir: &Path, manifest: &Manifest) -> Result<()> {
    validate_note_in_task(dir, manifest, &TaskControl::default())
}

/// Verifies a note whose `document.json` has already been read and parsed by the caller,
/// avoiding a redundant parse of `document.json` on the reader open path.
pub fn validate_note_with_document(
    dir: &Path,
    manifest: &Manifest,
    document: &Document,
) -> Result<()> {
    let canonical_dir = dir.canonicalize()?;
    validate_note_assets_in_task(&canonical_dir, manifest, &TaskControl::default())?;
    safe_asset_path_under_canonical(&canonical_dir, &manifest.document)?;
    anyhow::ensure!(
        has_readable_body(&document.sections),
        tr!("笔记没有可读正文 / Note has no readable body")
    );
    Ok(())
}

fn validate_note_assets_in_task(
    canonical_dir: &Path,
    manifest: &Manifest,
    control: &TaskControl,
) -> Result<()> {
    let required: Vec<&Asset> = manifest
        .assets
        .iter()
        .filter(|asset| !asset.path.starts_with("exports/") && asset.path != manifest.markdown)
        .collect();
    parallel_map(&required, control, |asset| {
        let path = safe_asset_path_under_canonical(canonical_dir, &asset.path)?;
        anyhow::ensure!(
            std::fs::metadata(&path)?.len() == asset.bytes
                && verified_digest_canonical(&path)? == asset.sha256,
            "笔记文件已更改或损坏：{} / Note asset changed",
            asset.path
        );
        Ok(())
    })?;
    let mut verified_dirs = std::collections::HashSet::new();
    for frame in &manifest.frames {
        safe_asset_path_under_canonical_cached(canonical_dir, &frame.image, &mut verified_dirs)?;
    }
    Ok(())
}

/// Verifies the files a note is read and repaired from: its document, metadata,
/// transcript and screenshots. Its Markdown and exports are presentation files a
/// person may edit; an edit leaves the note intact.
pub fn validate_note_in_task(dir: &Path, manifest: &Manifest, control: &TaskControl) -> Result<()> {
    let canonical_dir = dir.canonicalize()?;
    validate_note_assets_in_task(&canonical_dir, manifest, control)?;
    let doc_path = safe_asset_path_under_canonical(&canonical_dir, &manifest.document)?;
    let body: Document = serde_json::from_slice(&std::fs::read(doc_path)?)?;
    anyhow::ensure!(
        has_readable_body(&body.sections),
        tr!("笔记没有可读正文 / Note has no readable body")
    );
    Ok(())
}

pub fn has_readable_body(sections: &[Section]) -> bool {
    sections
        .iter()
        .flat_map(|s| &s.speech)
        .any(|e| !e.text.trim().is_empty())
}

/// A published note, and the files of the note it replaced that were kept beside
/// it under another name because the new note has a file of the same name: a
/// hand-edited `course.md` is kept as `course.edited.md`.
#[derive(Debug, Clone)]
pub struct Publication {
    pub manifest: Manifest,
    pub kept_edits: Vec<String>,
}

/// [`publish`] outside a task.
pub fn publish_blocking(
    target: &Target,
    work_dir: &Path,
    meta: &VideoMeta,
    sections: &[Section],
    summary: Option<&Summary>,
    formats: &[crate::config::OutputFormat],
    outcomes: Outcomes,
) -> Result<Manifest> {
    publish(
        target,
        work_dir,
        meta,
        sections,
        summary,
        formats,
        outcomes,
        &TaskControl::default(),
    )
    .map(|publication| publication.manifest)
}

/// Builds and syncs the whole note in the swap folder on the note's volume, then
/// replaces the note with two renames. The files of the old note that are not its
/// own (added by hand, or edited) come along.
#[allow(clippy::too_many_arguments)]
pub fn publish(
    target: &Target,
    work_dir: &Path,
    meta: &VideoMeta,
    sections: &[Section],
    summary: Option<&Summary>,
    formats: &[crate::config::OutputFormat],
    mut outcomes: Outcomes,
    control: &TaskControl,
) -> Result<Publication> {
    anyhow::ensure!(
        has_readable_body(sections),
        tr!(
            "文字未生成，已保留可用素材 / No readable text; available materials are retained in the task"
        )
    );
    let note = &resolve_note(&target.course_dir)?;
    let _lock = lock_note(note)?;
    recover_locked(note)?;
    let older_app = flatten_and_hold(note)?;
    salvage_work(note, &note.join(".work"))?;
    let old = match note_manifest(note) {
        Ok(manifest) => manifest,
        Err(error) if error.is::<NewerSchema>() => return Err(error),
        Err(_) => None,
    };
    let preserved_summary = if summary.is_none() && outcomes.summary.is_incomplete() {
        old.as_ref().and_then(|old_manifest| {
            let path = safe_asset_path(note, &old_manifest.document).ok()?;
            let doc: Document = serde_json::from_slice(&std::fs::read(path).ok()?).ok()?;
            doc.summary
        })
    } else {
        None
    };
    let summary = summary.or(preserved_summary.as_ref());
    // The note keeps every export it had, made again from the new content.
    let mut formats = formats.to_vec();
    for format in old.iter().flat_map(|old| export_formats(&old.outputs)) {
        if !formats.contains(&format) {
            formats.push(format);
        }
    }
    let formats = &formats[..];
    let swap = swap_dir(note)?;
    std::fs::create_dir_all(&swap).map_err(|error| disk_full(error.into()))?;
    let staging = swap.join(format!("new-{}", target.task_id));
    remove_tree(&staging)?;
    std::fs::create_dir(&staging).map_err(|error| disk_full(error.into()))?;
    let stamp = new_publication(&target.task_id);
    let built = (|| {
        let mut frames = Vec::new();
        let mut copied = std::collections::HashSet::new();
        for section in sections.iter().filter(|s| !s.image.is_empty()) {
            copied.insert(section.image.clone());
            frames.push(FrameEvent {
                t: section.t,
                image: section.image.clone(),
            });
        }
        // 截图复制并行；目标目录先在主线程建好，
        // frames 列表仍按 section 顺序生成，产物内容与串行版一致。
        let images: Vec<&String> = copied.iter().collect();
        for image in &images {
            let dest = staging.join(image.as_str());
            std::fs::create_dir_all(dest.parent().unwrap())?;
        }
        if !images.is_empty() {
            let canonical_work = work_dir.canonicalize()?;
            parallel_map(&images, control, |image| {
                let source = safe_asset_path_under_canonical(&canonical_work, image.as_str())?;
                std::fs::copy(source, staging.join(image.as_str()))?;
                Ok(())
            })?;
        }
        let document = Document {
            schema: 1,
            meta: meta.clone(),
            sections: sections.to_vec(),
            summary: summary.cloned(),
        };
        atomic_write_shared(
            &staging.join("document.json"),
            &serde_json::to_vec_pretty(&document)?,
        )?;
        let mut markdown = render::render_markdown(meta, sections);
        if let Some(summary) = summary {
            markdown = crate::summary_doc::insert_into_md(&markdown, summary);
        }
        atomic_write_shared(&staging.join("course.md"), markdown.as_bytes())?;
        meta.save(&staging.join("meta.json"))?;
        // Preserve original fine-grained transcript for later independent local/AI work.
        if work_dir.join("timeline.jsonl").is_file() {
            std::fs::copy(
                work_dir.join("timeline.jsonl"),
                staging.join("timeline.jsonl"),
            )?;
        }
        let mut outputs = Vec::new();
        let mut precomputed_digests: HashMap<String, (u64, String)> = HashMap::new();
        if !formats.is_empty() {
            let portable_images =
                crate::portable::load_images_parallel(&staging, &document, control);
            if let Ok(images) = &portable_images {
                for (path, asset) in images {
                    precomputed_digests.insert(
                        path.clone(),
                        (asset.bytes.len() as u64, asset.sha256.clone()),
                    );
                }
            }
            for format in formats {
                let name = crate::portable::file_name(*format);
                let path = staging.join("exports").join(name);
                match &portable_images {
                    Ok(images) => match crate::portable::write_document_with_images(
                        &document, images, *format, &path,
                    ) {
                        Ok(_) => {
                            outputs.push(format!("exports/{name}"));
                            outcomes
                                .exports
                                .insert(format.to_string(), Outcome::succeeded());
                        }
                        Err(error) => {
                            outcomes
                                .exports
                                .insert(format.to_string(), Outcome::from_error(&error));
                        }
                    },
                    Err(error) => {
                        outcomes
                            .exports
                            .insert(format.to_string(), Outcome::from_error(error));
                    }
                }
            }
        }
        let mut paths = vec![
            "document.json".to_string(),
            "course.md".to_string(),
            "meta.json".to_string(),
        ];
        if staging.join("timeline.jsonl").is_file() {
            paths.push("timeline.jsonl".into());
        }
        paths.extend(copied);
        paths.extend(outputs.iter().cloned());
        paths.sort();
        paths.dedup();
        // 逐文件 fsync + SHA-256 并行，结果按 paths 顺序写回（已为导出算过摘要的截图直接复用）
        let assets = parallel_map(&paths, control, |path| {
            let full = staging.join(path);
            sync_file(&full).with_context(|| tr!("无法同步笔记文件：{}", path))?;
            if let Some((bytes, sha256)) = precomputed_digests.get(path) {
                return Ok(Asset {
                    bytes: *bytes,
                    sha256: sha256.clone(),
                    path: path.clone(),
                });
            }
            Ok(Asset {
                bytes: std::fs::metadata(&full)?.len(),
                sha256: file_digest(&full)?,
                path: path.clone(),
            })
        })?;
        let (kept_edits, kept_exports) = if note.is_dir() {
            // The lock a flatten or an older app left in the note is not the
            // person's file.
            carry_over(
                note,
                old.as_ref(),
                &staging,
                &|relative| relative == LEGACY_PUBLISH_LOCK,
                true,
            )?
        } else {
            Default::default()
        };
        // An export the new note could not make again stays the note's own file.
        let mut assets = assets;
        for asset in kept_exports {
            outputs.push(asset.path.clone());
            assets.push(asset);
        }
        assets.sort_by(|a, b| a.path.cmp(&b.path));
        outputs.sort();
        let manifest = Manifest {
            schema: MANIFEST_SCHEMA,
            task_id: target.task_id.clone(),
            course_id: target.course_id.clone(),
            source_id: target.source_id.clone(),
            title: meta.title.clone(),
            created_at_ms: std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)?
                .as_millis()
                .try_into()?,
            document: "document.json".into(),
            markdown: "course.md".into(),
            frames,
            assets,
            outputs,
            partial: outcomes.is_partial(),
            outcomes: outcomes.clone(),
            publication: stamp.clone(),
            version_id: String::new(),
            revision: 0,
        };
        atomic_write_shared(
            &staging.join("manifest.json"),
            &serde_json::to_vec_pretty(&manifest)?,
        )?;
        sync_tree_dirs(&staging)?;
        fail_point(FailPoint::Staged)?;
        Ok(Publication {
            manifest,
            kept_edits,
        })
    })();
    let publication = match built {
        Ok(publication) => publication,
        Err(error) => {
            if !simulated_crash(&error) {
                let _ = remove_tree(&staging);
            }
            return Err(disk_full(error));
        }
    };
    // Windows refuses to rename a folder with a file open inside it. In the gap
    // between letting go and the rename an older app may take the lock (it does
    // not wait for it): it then holds the lock file open in the note, so the
    // rename is refused and the note is unchanged, and the task says the note is
    // in use. Its whole save, a version written and its pointer moved, cannot
    // fit in that gap of one call, so it is never swapped away finished.
    #[cfg(windows)]
    drop(older_app);
    swap_in(note, &staging, &target.task_id, &stamp)?;
    #[cfg(not(windows))]
    drop(older_app);
    Ok(publication)
}

/// Flattens the note for a publication, and takes the lock an older app holds
/// while it saves into the note, when it has one: a save under way finishes
/// first, and none starts until the new note is in place. Returns that lock, to
/// hold across the swap. A version the older app saved meanwhile is flattened
/// before the lock is held.
fn flatten_and_hold(note: &Path) -> Result<Option<crate::runtime::FileLock>> {
    for _ in 0..3 {
        flatten_tolerant(note)?;
        // A lock left in the note is taken where it is, never removed and made
        // again: an older app that opened it but has not locked it yet would lock
        // a file no one else opens. The new note does not carry it.
        if note.join(LEGACY_PUBLISH_LOCK).symlink_metadata().is_err() {
            return Ok(None);
        }
        let lock = take_legacy_lock(note)?;
        if !resaved_by_older_app(note) {
            return Ok(Some(lock));
        }
    }
    Err(crate::outcome::NoteBusy(older_app_saving().to_string()).into())
}

fn older_app_saving() -> &'static str {
    tr!(
        "旧版应用正在保存这份笔记，请等它完成后重试 / An older version of the app is saving this note; try again when it finishes"
    )
}

/// The export formats whose files a note lists.
fn export_formats(outputs: &[String]) -> Vec<crate::config::OutputFormat> {
    use crate::config::OutputFormat;
    [OutputFormat::Md, OutputFormat::Html, OutputFormat::Json]
        .into_iter()
        .filter(|format| {
            let path = format!("exports/{}", crate::portable::file_name(*format));
            outputs.contains(&path)
        })
        .collect()
}

/// Replaces `note` with the finished `staging`, which is on the same volume.
/// Each step leaves a state [`recover`] completes or undoes.
/// `publication` is the one the new note's manifest records: recovery deletes the
/// replaced copy only when the note in place is that one.
fn swap_in(note: &Path, staging: &Path, label: &str, publication: &str) -> Result<()> {
    let parent = note_parent(note)?;
    let swap = swap_dir(note)?;
    if !note.exists() {
        crate::fsio::rename_retry(staging, note).context(tr!(
            "无法保存笔记；可稍后重试 / Could not save the note; try again later"
        ))?;
        sync_dir(&swap)?;
        sync_dir(&parent)?;
        let _ = std::fs::remove_dir(&swap);
        return Ok(());
    }
    // A copy an earlier replacement could not delete may hold this name.
    let name = (1..)
        .map(|n| match n {
            1 => format!("old-{label}"),
            n => format!("old-{label}-{n}"),
        })
        .find(|name| swap.join(name).symlink_metadata().is_err())
        .expect("an unused name");
    let old = swap.join(&name);
    // Names the copy that is the note while it is moved aside, before it is: only
    // that copy is ever put back, never one an earlier replacement left behind.
    let live = swap.join(LIVE_MARKER);
    if let Err(error) = serde_json::to_vec(&LiveRecord {
        copy: name.clone(),
        placed: None,
        publication: Some(publication.to_owned()),
    })
    .map_err(anyhow::Error::from)
    .and_then(|bytes| crate::fsio::atomic_write(&live, &bytes))
    .and_then(|()| sync_dir(&swap))
    {
        let _ = remove_tree(staging);
        // The record's own temporary file, which a failed write may leave.
        for entry in std::fs::read_dir(&swap).into_iter().flatten().flatten() {
            if entry.file_name().to_string_lossy().starts_with(".tmp") {
                let _ = std::fs::remove_file(entry.path());
            }
        }
        return Err(disk_full(error));
    }
    if let Err(error) = crate::fsio::rename_retry(note, &old) {
        let _ = std::fs::remove_file(&live);
        let _ = remove_tree(staging);
        return Err(replace_error(error));
    }
    let placed = fail_point(FailPoint::BetweenRenames).and_then(|()| {
        crate::fsio::rename_retry(staging, note).context(tr!(
            "无法保存笔记；原笔记未改动，可稍后重试 / Could not save the note; it is unchanged; try again later"
        ))
    });
    if let Err(error) = placed {
        if !simulated_crash(&error) {
            // Put the old note back; recovery does it later if this fails too.
            if crate::fsio::rename_retry(&old, note).is_ok() {
                let _ = std::fs::remove_file(&live);
                let _ = remove_tree(staging);
            }
        }
        return Err(error);
    }
    sync_dir(&swap)?;
    sync_dir(&parent)?;
    fail_point(FailPoint::AfterRenames)?;
    // The new note is in place: what is left is tidying, which recovery finishes
    // from the record if it fails here. The replaced note is now known to be
    // stale; only a stale copy is ever deleted.
    let stale = unused_name(&swap, &format!("stale-{}", &name["old-".len()..]));
    let tidied = crate::fsio::rename_retry(&old, &stale)
        .and_then(|()| sync_dir(&swap).map_err(std::io::Error::other))
        .and_then(|()| std::fs::remove_file(&live))
        .and_then(|()| sync_dir(&swap).map_err(std::io::Error::other));
    if let Err(error) = tidied {
        tracing::warn!(
            "新笔记已就位，旧笔记稍后清理 / The new note is in place; the replaced one is cleared later: {error}"
        );
        return Ok(());
    }
    fail_point(FailPoint::BeforeDeletingOld)?;
    discard_old(note, &stale);
    let _ = std::fs::remove_dir(&swap);
    Ok(())
}

/// The file in a note's swap folder that names the copy which is the note while
/// it is moved aside.
const LIVE_MARKER: &str = "live";

/// A full disk while the new note is written, in the words of every other step:
/// the note is unchanged.
fn disk_full(error: anyhow::Error) -> anyhow::Error {
    let full = error.chain().any(|cause| {
        cause
            .downcast_ref::<std::io::Error>()
            .is_some_and(|io| io.kind() == std::io::ErrorKind::StorageFull)
    });
    if full {
        error.context(tr!(
            "磁盘空间不足，无法保存新笔记；原笔记未改动 / Not enough disk space to save the new note; it is unchanged"
        ))
    } else {
        error
    }
}

/// Why the note could not be moved aside, in words that say what to do. The note
/// is unchanged in every case.
fn replace_error(error: std::io::Error) -> anyhow::Error {
    use std::io::ErrorKind;
    // Windows: ERROR_SHARING_VIOLATION, ERROR_LOCK_VIOLATION, ERROR_ACCESS_DENIED on
    // a file another program holds open.
    let held_open = cfg!(windows)
        && (matches!(error.raw_os_error(), Some(5 | 32 | 33))
            || error.kind() == ErrorKind::PermissionDenied);
    let message = if error.kind() == ErrorKind::StorageFull {
        tr!(
            "磁盘空间不足，无法替换笔记；原笔记未改动 / Not enough disk space to replace the note; it is unchanged"
        )
    } else if held_open || error.kind() == ErrorKind::ResourceBusy {
        tr!(
            "笔记正被其他程序使用，暂时无法替换；原笔记未改动，关闭后重试即可 / The note is in use by another program; it is unchanged; close it and try again"
        )
    } else if error.kind() == ErrorKind::PermissionDenied {
        tr!("没有权限替换笔记；原笔记未改动 / No permission to replace the note; it is unchanged")
    } else {
        tr!(
            "无法保存笔记；原笔记未改动，可稍后重试 / Could not save the note; it is unchanged; try again later"
        )
    };
    anyhow::Error::new(error).context(message)
}

/// Copies into `staging` the files of the old note that are not its own: anything
/// its manifest does not list, and listed files that were changed since. A file
/// the new note also has is kept under an `.edited` name and reported. The old
/// note's own unchanged files are left behind: the new note replaces them, except
/// an export the new note could not make again, which stays. Folders that only
/// held the old note's own files are not recreated empty. Paths `skip` claims, and
/// what is below them, stay behind; with `keep_exports` off, so do the old note's
/// own exports.
fn carry_over(
    note: &Path,
    old: Option<&Manifest>,
    staging: &Path,
    skip: &dyn Fn(&str) -> bool,
    keep_exports: bool,
) -> Result<(Vec<String>, Vec<Asset>)> {
    let listed: HashMap<&str, &Asset> = old
        .map(|manifest| {
            manifest
                .assets
                .iter()
                .map(|asset| (asset.path.as_str(), asset))
                .collect()
        })
        .unwrap_or_default();
    let owned_dirs: std::collections::HashSet<&str> = listed
        .keys()
        .flat_map(|path| {
            path.match_indices('/')
                .map(move |(index, _)| &path[..index])
        })
        .collect();
    let mut kept_edits = Vec::new();
    let mut kept_exports = Vec::new();
    let mut skipped: Vec<String> = Vec::new();
    for (relative, kind) in walk(note)? {
        // Parents come before their children.
        if skipped
            .iter()
            .any(|dir| relative.starts_with(dir.as_str()) && relative[dir.len()..].starts_with('/'))
        {
            continue;
        }
        if skip(&relative) {
            skipped.push(relative);
            continue;
        }
        if kind == EntryKind::Dir {
            if !owned_dirs.contains(relative.as_str()) {
                std::fs::create_dir_all(staging.join(&relative))?;
            }
            continue;
        }
        if relative == "manifest.json" {
            continue;
        }
        let source = note.join(&relative);
        let own = listed.get(relative.as_str()).is_some_and(|asset| {
            std::fs::metadata(&source).is_ok_and(|m| m.len() == asset.bytes)
                && file_digest(&source).is_ok_and(|digest| digest == asset.sha256)
        });
        let existing = staging.join(&relative);
        if own {
            if keep_exports
                && relative.starts_with("exports/")
                && existing.symlink_metadata().is_err()
            {
                copy_entry(&source, &existing, kind)?;
                kept_exports.extend(listed.get(relative.as_str()).map(|asset| (*asset).clone()));
            }
            continue;
        }
        let destination = if existing.symlink_metadata().is_err() {
            relative.clone()
        } else if kind == EntryKind::File
            && existing.is_file()
            && file_digest(&existing)? == file_digest(&source)?
        {
            continue;
        } else {
            let kept = edited_name(&relative, |name| {
                staging.join(name).symlink_metadata().is_ok()
                    || note.join(name).symlink_metadata().is_ok()
            });
            kept_edits.push(kept.clone());
            kept
        };
        copy_entry(&source, &staging.join(&destination), kind)?;
    }
    Ok((kept_edits, kept_exports))
}

/// `course.md` → `course.edited.md`, then `course.edited-2.md`, … — the first name
/// `taken` does not claim.
fn edited_name(relative: &str, taken: impl Fn(&str) -> bool) -> String {
    let (dir, file) = relative
        .rsplit_once('/')
        .map_or(("", relative), |(dir, file)| (dir, file));
    let (stem, extension) = match file.rsplit_once('.') {
        Some((stem, extension)) if !stem.is_empty() => (stem, format!(".{extension}")),
        _ => (file, String::new()),
    };
    let prefix = if dir.is_empty() {
        String::new()
    } else {
        format!("{dir}/")
    };
    (1..)
        .map(|n| match n {
            1 => format!("{prefix}{stem}.edited{extension}"),
            n => format!("{prefix}{stem}.edited-{n}{extension}"),
        })
        .find(|name| !taken(name))
        .expect("an unused name")
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum EntryKind {
    Dir,
    File,
    Link,
}

/// Every entry below `root`, parents before children, as `/`-separated paths.
/// Links are listed, not followed.
fn walk(root: &Path) -> Result<Vec<(String, EntryKind)>> {
    let mut out = Vec::new();
    let mut pending = vec![(root.to_path_buf(), String::new(), 0usize)];
    while let Some((dir, prefix, depth)) = pending.pop() {
        anyhow::ensure!(
            depth <= 64,
            tr!("笔记目录层级过深 / Note directory depth exceeds the safe limit")
        );
        let mut entries: Vec<_> = std::fs::read_dir(&dir)?.collect::<std::io::Result<_>>()?;
        entries.sort_by_key(|entry| entry.file_name());
        for entry in entries {
            let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
                tracing::warn!(
                    "跳过名称无法读取的文件 / Skipped a file whose name is not valid Unicode: {}",
                    entry.path().display()
                );
                continue;
            };
            let relative = format!("{prefix}{name}");
            let kind = entry.file_type()?;
            if kind.is_dir() {
                out.push((relative.clone(), EntryKind::Dir));
                pending.push((entry.path(), format!("{relative}/"), depth + 1));
            } else if kind.is_symlink() {
                out.push((relative, EntryKind::Link));
            } else {
                out.push((relative, EntryKind::File));
            }
        }
    }
    out.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(out)
}

/// A hard link where the volume allows one (the source is about to be deleted,
/// and nothing writes into either name), otherwise a copy; then synced.
fn copy_entry(source: &Path, destination: &Path, kind: EntryKind) -> Result<()> {
    if let Some(parent) = destination.parent() {
        std::fs::create_dir_all(parent)?;
    }
    match kind {
        EntryKind::Dir => std::fs::create_dir_all(destination)?,
        EntryKind::Link => {
            #[cfg(unix)]
            std::os::unix::fs::symlink(std::fs::read_link(source)?, destination)?;
            #[cfg(not(unix))]
            if std::fs::metadata(source).is_ok_and(|m| m.is_file()) {
                std::fs::copy(source, destination)?;
            }
        }
        EntryKind::File => {
            if std::fs::hard_link(source, destination).is_err() {
                std::fs::copy(source, destination)?;
            }
            sync_file(destination)?;
        }
    }
    Ok(())
}

fn sync_file(path: &Path) -> Result<()> {
    // Windows FlushFileBuffers requires a writable handle; opening must not truncate.
    std::fs::File::options()
        .read(true)
        .write(cfg!(windows))
        .open(path)?
        .sync_all()?;
    Ok(())
}

/// Syncs every directory of a finished tree, so its entries survive power loss.
fn sync_tree_dirs(root: &Path) -> Result<()> {
    for (relative, kind) in walk(root)? {
        if kind == EntryKind::Dir {
            sync_dir(&root.join(relative))?;
        }
    }
    sync_dir(root)
}

fn remove_tree(path: &Path) -> Result<()> {
    match std::fs::remove_dir_all(path) {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(error.into()),
        _ => Ok(()),
    }
}

/// Deletes a replaced note once its replacement is in place. Task progress an
/// older app kept inside the note (`.work`) moves to the library's work folder
/// first. A failure only warns: the next recovery deletes it.
fn discard_old(note: &Path, old: &Path) {
    let result = salvage_work(note, &old.join(".work"))
        .and_then(|()| remove_tree(old))
        // Read-only files (a Windows attribute, a copied CD) refuse deletion until writable.
        .or_else(|_| {
            make_writable(old);
            remove_tree(old)
        });
    if let Err(error) = result {
        use std::sync::{Mutex, OnceLock};
        static WARNED: OnceLock<Mutex<std::collections::HashSet<PathBuf>>> = OnceLock::new();
        let first = crate::runtime::lock_recover(WARNED.get_or_init(Default::default))
            .insert(old.to_path_buf());
        if first {
            tracing::warn!(
                "旧笔记暂时无法删除，稍后会再次清理 / The replaced note could not be deleted yet: {}: {error:#}",
                old.display()
            );
        }
    }
}

/// Lets the owner delete everything below `root`.
fn make_writable(root: &Path) {
    let entries = walk(root).unwrap_or_default();
    for path in std::iter::once(root.to_path_buf())
        .chain(entries.into_iter().map(|(relative, _)| root.join(relative)))
    {
        let Ok(metadata) = std::fs::symlink_metadata(&path) else {
            continue;
        };
        if metadata.file_type().is_symlink() {
            continue;
        }
        let mut permissions = metadata.permissions();
        #[cfg(unix)]
        {
            use std::os::unix::fs::{MetadataExt, PermissionsExt};
            // Never chmod a file that is still hard-linked elsewhere (e.g. carried over
            // into the new note), and only grant execute permission to directories.
            if metadata.file_type().is_file() && metadata.nlink() > 1 {
                continue;
            }
            let mask = if metadata.file_type().is_dir() {
                0o700
            } else {
                0o200
            };
            permissions.set_mode(permissions.mode() | mask);
        }
        #[cfg(not(unix))]
        #[allow(clippy::permissions_set_readonly_false)]
        permissions.set_readonly(false);
        let _ = std::fs::set_permissions(&path, permissions);
    }
}

/// Moves each task folder of a schema 1 note's `.work` to `<library>/.course2md/work/`.
fn salvage_work(note: &Path, legacy: &Path) -> Result<()> {
    if !legacy.is_dir() {
        return Ok(());
    }
    let work = library_dir(note)?.join("work");
    std::fs::create_dir_all(&work)?;
    for entry in std::fs::read_dir(legacy)? {
        let entry = entry?;
        let mut destination = work.join(entry.file_name());
        if destination.exists() {
            destination = work.join(format!(
                "{}.moved-{}",
                entry.file_name().to_string_lossy(),
                std::process::id()
            ));
        }
        std::fs::rename(entry.path(), &destination)?;
    }
    remove_tree(legacy)
}

/// Completes or undoes a replacement that a crash interrupted: with the note
/// missing, the note it replaced is put back; otherwise the replaced note is
/// deleted. An unfinished new note is deleted. Returns `false` without waiting
/// when another writer holds the note (the leftovers are its own).
pub fn recover(note_dir: &Path) -> Result<bool> {
    let note_dir = &resolve_note(note_dir)?;
    let locks = library_dir(note_dir)?.join("locks");
    if !swap_dir(note_dir)?.exists() {
        return Ok(true);
    }
    std::fs::create_dir_all(&locks)?;
    let Some(_lock) =
        crate::runtime::try_lock_file(&locks.join(format!("{}.lock", note_name(note_dir)?)))?
    else {
        return Ok(false);
    };
    recover_locked(note_dir)?;
    Ok(true)
}

fn recover_locked(note: &Path) -> Result<()> {
    let swap = swap_dir(note)?;
    recover_in(note, &swap).with_context(|| {
        tr!(
            "无法完成这份笔记的恢复，所有文件都已保留；请检查 {} 的权限和可用空间后重试",
            swap.display()
        )
    })
}

fn recover_in(note: &Path, swap: &Path) -> Result<()> {
    if !swap.is_dir() {
        return Ok(());
    }
    let record = read_record(swap);
    let mut olds = Vec::new();
    for entry in std::fs::read_dir(swap)? {
        let entry = entry?;
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with("old-") {
            olds.push((name, entry.path()));
        }
    }
    if !holds_note(note) {
        let named_copy = match &record {
            Record::Names { copy, .. } => {
                let path = swap.join(copy);
                holds_note(&path).then_some(path)
            }
            Record::None | Record::Damaged => None,
        };
        let chosen = named_copy.or_else(|| {
            olds.iter()
                .filter(|(_, path)| holds_note(path))
                .max_by_key(|(name, path)| {
                    let created = note_manifest(path)
                        .ok()
                        .flatten()
                        .map_or(0, |m| m.created_at_ms);
                    let modified = std::fs::metadata(path).and_then(|m| m.modified()).ok();
                    (created, modified, name.clone())
                })
                .map(|(_, path)| path.clone())
        });
        if let Some(copy_path) = chosen {
            restore(note, &copy_path, swap)?;
        }
    }
    clean_swap(note, swap);
    Ok(())
}

fn clean_swap(note: &Path, swap: &Path) {
    let live = swap.join(LIVE_MARKER);
    if let Ok(meta) = std::fs::symlink_metadata(&live) {
        if meta.file_type().is_dir() {
            discard_old(note, &live);
        } else {
            let _ = std::fs::remove_file(&live);
        }
    }
    let Ok(entries) = std::fs::read_dir(swap) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let path = entry.path();
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        if ["old-", "stale-", "new-"]
            .iter()
            .any(|prefix| name.starts_with(prefix))
        {
            if kind.is_dir() {
                discard_old(note, &path);
            } else {
                let _ = std::fs::remove_file(&path);
            }
        } else if name.starts_with("displaced") {
            // Preserve displaced user files; only remove empty directories or ones
            // containing solely OS folder-metadata files (.DS_Store, Thumbs.db, desktop.ini).
            if kind.is_dir() && is_ignorable_displaced_dir(&path) {
                let _ = remove_tree(&path);
            }
        } else if kind.is_file() && name.starts_with(".tmp") {
            let _ = std::fs::remove_file(&path);
        }
    }
    let _ = std::fs::remove_dir(swap);
}

fn is_ignorable_displaced_dir(root: &Path) -> bool {
    let Ok(entries) = walk(root) else {
        return false;
    };
    entries.into_iter().all(|(relative, kind)| match kind {
        EntryKind::Dir => true,
        EntryKind::Link => false,
        EntryKind::File => {
            let name = relative.rsplit('/').next().unwrap_or(&relative);
            name == ".DS_Store"
                || name.eq_ignore_ascii_case("thumbs.db")
                || name.eq_ignore_ascii_case("desktop.ini")
        }
    })
}

/// A token unique to one publication of a note: the task, the time, this process
/// and a counter, digested.
fn new_publication(task: &str) -> String {
    use std::sync::atomic::{AtomicU64, Ordering};
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|time| time.as_nanos())
        .unwrap_or_default();
    let seed = format!(
        "{task}:{nanos}:{}:{}",
        std::process::id(),
        COUNTER.fetch_add(1, Ordering::Relaxed)
    );
    crate::digest::digest(seed.as_bytes())[..32].to_owned()
}

/// What a replacement records before it moves the note aside.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct LiveRecord {
    /// The copy that holds the note while it is moved aside.
    copy: String,
    /// The task id of the new note, as an earlier build recorded it: not proof,
    /// since two notes of one task share it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    placed: Option<String>,
    /// The publication the new note's manifest records.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    publication: Option<String>,
}

/// What a note's swap folder records about a replacement in progress.
enum Record {
    None,
    /// The copy that holds the note while it is moved aside.
    Names {
        copy: String,
    },
    /// A record that exists but cannot be trusted.
    Damaged,
}

fn read_record(swap: &Path) -> Record {
    let path = swap.join(LIVE_MARKER);
    let metadata = match std::fs::symlink_metadata(&path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Record::None,
        Err(_) => return Record::Damaged,
        Ok(metadata) => metadata,
    };
    if !metadata.file_type().is_file() || metadata.len() > 1024 {
        return Record::Damaged;
    }
    let Ok(Ok(text)) = std::fs::read(&path).map(String::from_utf8) else {
        return Record::Damaged;
    };
    if let Ok(record) = serde_json::from_str::<LiveRecord>(&text) {
        let valid = |id: &Option<String>| id.as_deref().is_none_or(valid_placed);
        return if is_copy_name(&record.copy) && valid(&record.placed) && valid(&record.publication)
        {
            Record::Names { copy: record.copy }
        } else {
            Record::Damaged
        };
    }
    // An earlier build wrote the copy's name alone; one line ending is allowed.
    let name = text.strip_suffix('\n').unwrap_or(&text);
    if is_copy_name(name) {
        Record::Names {
            copy: name.to_owned(),
        }
    } else {
        Record::Damaged
    }
}

/// A task id as a record holds it.
fn valid_placed(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 160
        && id != "."
        && id != ".."
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
}

/// `old-<task>` or `old-<task>-<n>`, as a replacement names the copy it moves aside.
fn is_copy_name(name: &str) -> bool {
    name.strip_prefix("old-").is_some_and(|rest| {
        !rest.is_empty()
            && !rest.contains("..")
            && rest
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
    })
}

/// A folder holding a note this or a newer app can recognize: one with a
/// manifest, or a course in the layout of versions (what flattening moves aside).
/// An empty folder, or one a sync tool made, is not one.
fn holds_note(dir: &Path) -> bool {
    std::fs::symlink_metadata(dir).is_ok_and(|m| m.is_dir())
        && (is_legacy(dir)
            || match read_manifest(&dir.join("manifest.json")) {
                Ok(_) => true,
                Err(error) => error.is::<NewerSchema>(),
            })
}

/// Puts the copy back as the note. Whatever stands at the note path instead is
/// moved aside into the swap folder, never deleted.
fn restore(note: &Path, copy: &Path, swap: &Path) -> Result<()> {
    if note.symlink_metadata().is_ok() {
        let aside = unused_name(swap, "displaced");
        crate::fsio::rename_retry(note, &aside)?;
        tracing::warn!(
            "笔记位置上的文件夹不是笔记，已移到 / The folder at the note's place was not a note; moved to {}",
            aside.display()
        );
    }
    crate::fsio::rename_retry(copy, note)?;
    sync_dir(swap)?;
    sync_dir(&note_parent(note)?)
}

/// `<dir>/<base>`, or `<base>-2`, … — the first that does not exist.
fn unused_name(dir: &Path, base: &str) -> PathBuf {
    (1..)
        .map(|n| match n {
            1 => dir.join(base),
            n => dir.join(format!("{base}-{n}")),
        })
        .find(|path| path.symlink_metadata().is_err())
        .expect("an unused name")
}

/// Makes `note_dir` ready for a task, before any paid work: completes an
/// interrupted replacement, flattens a schema 1 course, moves task progress an
/// older app kept inside the note out of it, and refuses a newer app's note.
pub fn prepare_note(note_dir: &Path) -> Result<()> {
    let note_dir = &resolve_note(note_dir)?;
    refuse_newer(note_dir)?;
    if !note_dir.exists() && !swap_dir(note_dir)?.exists() {
        return Ok(());
    }
    let _lock = lock_note(note_dir)?;
    recover_locked(note_dir)?;
    flatten_tolerant(note_dir)?;
    // The publication takes an older app's lock left in the note: one it cannot
    // open stops the task now, before its work, not after. One that is held is
    // waited for then.
    let lock = note_dir.join(LEGACY_PUBLISH_LOCK);
    if lock.symlink_metadata().is_ok() {
        refuse_odd_lock(&lock)?;
        if let Err(error) = crate::runtime::try_lock_file(&lock) {
            return Err(legacy_lock_error(&lock, error));
        }
    }
    salvage_work(note_dir, &note_dir.join(".work"))?;
    // A folder an older app made for a task that never published.
    if note_dir.is_dir() && std::fs::read_dir(note_dir)?.next().is_none() {
        let _ = std::fs::remove_dir(note_dir);
    }
    refuse_newer(note_dir)
}

/// Turns a schema 1 course (`current.json` naming one of `versions/<id>/`) into
/// one flat note: the current version (or, with the pointer damaged, the newest
/// intact one) becomes the note, its exports under `exports/<id>/<task>/` join the
/// note's `exports/`, and files added to the course folder come along. Every other
/// version is deleted, only once the flat note is in place. A crash at any point
/// leaves the course as it was or flat; running it again finishes the job.
///
/// A flat note into which an older app saved a newer version since is flattened the
/// same way: that version becomes the note, and the person's files come along.
/// Returns the flat note's manifest, or `None` when the folder needed neither.
pub fn flatten_legacy(note_dir: &Path) -> Result<Option<Manifest>> {
    let note_dir = &resolve_note(note_dir)?;
    if !note_dir.exists() && !swap_dir(note_dir)?.exists() {
        return Ok(None);
    }
    let _lock = lock_note(note_dir)?;
    recover_locked(note_dir)?;
    flatten_locked(note_dir)
}

/// [`flatten_locked`] for a task: a course with no readable version stays as it
/// is, and a new note is published beside its versions, which it keeps.
fn flatten_tolerant(note: &Path) -> Result<()> {
    match flatten_locked(note) {
        Err(error) if error.is::<NothingReadable>() => Ok(()),
        result => result.map(drop),
    }
}

fn flatten_locked(note: &Path) -> Result<Option<Manifest>> {
    let resaved = !is_legacy(note);
    if resaved && !resaved_by_older_app(note) {
        return Ok(None);
    }
    let older_app = take_legacy_lock(note)?;
    let flat = if resaved { note_manifest(note)? } else { None };
    let (version, mut manifest, passed_over) = current_version(note)?;
    let swap = swap_dir(note)?;
    std::fs::create_dir_all(&swap).map_err(|error| disk_full(error.into()))?;
    let staging = swap.join("new-flatten");
    let publication = new_publication("flatten");
    remove_tree(&staging)?;
    let versions = note.join("versions");
    let legacy_part = |relative: &str| {
        let mut parts = relative.split('/');
        let first = parts.next().unwrap_or_default();
        ["current.json", "versions", LEGACY_PUBLISH_LOCK, ".work"].contains(&first)
            || (first == "exports"
                && parts
                    .next()
                    .is_some_and(|id| id == version || versions.join(id).is_dir()))
    };
    let built = (|| {
        std::fs::create_dir(&staging)?;
        let source = note.join("versions").join(&version);
        for (relative, kind) in walk(&source)? {
            copy_entry(&source.join(&relative), &staging.join(&relative), kind)?;
        }
        let taken = |name: &str| staging.join(name).symlink_metadata().is_ok();
        // Exports made from this version later, for the tasks that made them.
        let exports = note.join("exports");
        let current_exports = exports.join(&version);
        if current_exports.is_dir() {
            for (relative, kind) in walk(&current_exports)? {
                if kind == EntryKind::Dir {
                    continue;
                }
                let (task, file) = relative.split_once('/').unwrap_or(("", &relative));
                let mut destination = format!("exports/{file}");
                if taken(&destination) {
                    let source = current_exports.join(&relative);
                    if file_digest(&source).ok() == file_digest(&staging.join(&destination)).ok() {
                        continue;
                    }
                    destination = labelled_name(&destination, task, taken);
                }
                copy_entry(
                    &current_exports.join(&relative),
                    &staging.join(destination),
                    kind,
                )?;
            }
        }
        if resaved {
            // The person's files come along into the flattened note.
            carry_over(note, flat.as_ref(), &staging, &legacy_part, false)?;
        }
        // Anything else a person put in the course folder.
        for entry in std::fs::read_dir(note)?.filter(|_| !resaved) {
            let entry = entry?;
            let name = entry.file_name().to_string_lossy().into_owned();
            if ["current.json", "versions", ".publish.lock", ".work"].contains(&name.as_str()) {
                continue;
            }
            let base = if name == "exports" {
                // Exports of the deleted versions go with them.
                for (relative, kind) in walk(&entry.path())? {
                    let first = relative.split('/').next().unwrap_or_default();
                    if note.join("versions").join(first).is_dir() || relative == version {
                        continue;
                    }
                    let mut destination = format!("exports/{relative}");
                    if taken(&destination) {
                        if kind == EntryKind::Dir {
                            continue;
                        }
                        destination = edited_name(&destination, taken);
                    }
                    copy_entry(
                        &entry.path().join(&relative),
                        &staging.join(destination),
                        kind,
                    )?;
                }
                continue;
            } else {
                name
            };
            let kind = entry.file_type()?;
            let kind = if kind.is_dir() {
                EntryKind::Dir
            } else if kind.is_symlink() {
                EntryKind::Link
            } else {
                EntryKind::File
            };
            let destination = if taken(&base) {
                edited_name(&base, taken)
            } else {
                base
            };
            if kind == EntryKind::Dir {
                for (relative, inner) in walk(&entry.path())? {
                    copy_entry(
                        &entry.path().join(&relative),
                        &staging.join(&destination).join(relative),
                        inner,
                    )?;
                }
                std::fs::create_dir_all(staging.join(&destination))?;
            } else {
                copy_entry(&entry.path(), &staging.join(&destination), kind)?;
            }
        }
        // The version the course pointed at, though unreadable, stays as it was.
        if let Some(pointed) = &passed_over {
            let source = note.join("versions").join(pointed);
            let name = format!("damaged-version-{pointed}");
            let destination = if taken(&name) {
                edited_name(&name, taken)
            } else {
                name
            };
            for (relative, kind) in walk(&source)? {
                copy_entry(
                    &source.join(&relative),
                    &staging.join(&destination).join(relative),
                    kind,
                )?;
            }
            std::fs::create_dir_all(staging.join(&destination))?;
        }
        manifest.schema = MANIFEST_SCHEMA;
        manifest.publication = publication.clone();
        atomic_write_shared(
            &staging.join("manifest.json"),
            &serde_json::to_vec_pretty(&manifest)?,
        )?;
        sync_tree_dirs(&staging)?;
        fail_point(FailPoint::Staged)
    })();
    if let Err(error) = built {
        if !simulated_crash(&error) {
            let _ = remove_tree(&staging);
        }
        return Err(disk_full(error));
    }
    let locked = fail_point(FailPoint::Locking)
        .and_then(|()| crate::runtime::lock_file(&staging.join(LEGACY_PUBLISH_LOCK)));
    let flat_lock = match locked {
        Ok(lock) => lock,
        Err(error) => {
            if !simulated_crash(&error) {
                let _ = remove_tree(&staging);
            }
            return Err(error);
        }
    };
    #[cfg(windows)]
    drop((older_app, flat_lock));
    swap_in(note, &staging, "flatten", &publication)?;
    let _ = std::fs::remove_file(note.join(LEGACY_PUBLISH_LOCK));
    #[cfg(not(windows))]
    drop((older_app, flat_lock));
    Ok(Some(manifest))
}

/// The lock an older app holds in a course while it publishes a version.
const LEGACY_PUBLISH_LOCK: &str = ".publish.lock";

/// Takes the lock an older app holds while it publishes a version, waiting for a
/// publication under way to finish. A lock that stays held is told apart from one
/// that cannot be opened.
fn take_legacy_lock(note: &Path) -> Result<crate::runtime::FileLock> {
    let path = note.join(LEGACY_PUBLISH_LOCK);
    let deadline = std::time::Instant::now() + LOCK_WAIT;
    loop {
        refuse_odd_lock(&path)?;
        match crate::runtime::try_lock_file(&path) {
            Ok(Some(lock)) if lock.is_at(&path) => return Ok(lock),
            // Removed or replaced between opening and locking: the lock is on a file
            // no one else opens. Open it again, within the same wait; or held.
            Ok(_) if std::time::Instant::now() < deadline => {
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
            // Another writer of the note, like a second task: the person waits.
            Ok(_) => {
                return Err(crate::outcome::NoteBusy(older_app_saving().to_string()).into());
            }
            Err(error) => return Err(legacy_lock_error(&path, error)),
        }
    }
}

/// Refuses a lock path that holds something other than a file (a link, a
/// folder): it is never followed or locked.
fn refuse_odd_lock(path: &Path) -> Result<()> {
    match std::fs::symlink_metadata(path) {
        Ok(metadata) if !metadata.is_file() => anyhow::bail!(tr!(
            "这份笔记的保存锁不是普通文件：{}，请移走它后重试 / The note's save lock is not a regular file: {}; move it away and try again",
            path.display(),
            path.display()
        )),
        _ => Ok(()),
    }
}

/// Why the older app's lock at `path` could not be opened, in words that say
/// what to do.
fn legacy_lock_error(path: &Path, error: std::io::Error) -> anyhow::Error {
    if matches!(
        error.kind(),
        std::io::ErrorKind::PermissionDenied | std::io::ErrorKind::ReadOnlyFilesystem
    ) {
        anyhow::Error::new(error).context(tr!(
            "没有权限打开这份笔记的保存锁 {}，请检查这个文件夹的权限后重试 / No permission to open the note's save lock {}; check the folder's permissions and try again",
            path.display(),
            path.display()
        ))
    } else {
        anyhow::Error::new(error).context(tr!(
            "无法打开这份笔记的保存锁 {} / Could not open the note's save lock {}",
            path.display(),
            path.display()
        ))
    }
}

/// A flat note into which an older app, run after this one flattened it, saved a
/// newer version (`current.json` and `versions/`, which this app does not read).
fn resaved_by_older_app(note: &Path) -> bool {
    if !(note.join("manifest.json").is_file()
        && note.join("current.json").is_file()
        && note.join("versions").is_dir())
    {
        return false;
    }
    let Ok(Some(flat)) = note_manifest(note) else {
        return false;
    };
    current_version(note).is_ok_and(|(_, version, _)| version.created_at_ms > flat.created_at_ms)
}

/// A course folder [`flatten_legacy`] turns into a flat note: one in the layout of
/// versions, or a flat note an older app saved a newer version into.
pub fn needs_flatten(note_dir: &Path) -> bool {
    is_legacy(note_dir) || resaved_by_older_app(note_dir)
}

/// A schema 1 course in which no version has a readable body. Flattening
/// leaves it as it is; a new note can still be published beside its versions.
#[derive(Debug)]
pub struct NothingReadable;

impl std::fmt::Display for NothingReadable {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(tr!(
            "这份笔记的各个版本都已损坏，已原样保留 / Every version of this note is damaged; it was left as it is"
        ))
    }
}

impl std::error::Error for NothingReadable {}

/// The version a schema 1 course reads, as the reader of that app read it: the one
/// `current.json` names whenever its body is readable, whatever else in it was
/// changed by hand; otherwise the newest version with a readable body. Also
/// returns the pointed version when it was passed over, so it is kept.
fn current_version(note: &Path) -> Result<(String, Manifest, Option<String>)> {
    let readable = |version: &str| -> Result<Manifest> {
        let mut parts = Path::new(version).components();
        anyhow::ensure!(
            matches!(parts.next(), Some(Component::Normal(_))) && parts.next().is_none(),
            tr!("笔记位置无效 / Invalid note location")
        );
        let dir = note.join("versions").join(version);
        let manifest = read_manifest(&dir.join("manifest.json"))?;
        let body: Document =
            serde_json::from_slice(&std::fs::read(safe_asset_path(&dir, &manifest.document)?)?)?;
        anyhow::ensure!(
            has_readable_body(&body.sections),
            tr!("笔记没有可读正文 / Note has no readable body")
        );
        Ok(manifest)
    };
    let pointed = match read_current(&note.join("current.json")) {
        Ok(current) => Some(current.version_id),
        Err(error) if error.is::<NewerSchema>() => return Err(error),
        Err(_) => None,
    };
    if let Some(version) = &pointed {
        match readable(version) {
            Ok(manifest) => return Ok((version.clone(), manifest, None)),
            Err(error) if error.is::<NewerSchema>() => return Err(error),
            Err(_) => {}
        }
    }
    let mut newest: Option<(String, Manifest)> = None;
    if note.join("versions").is_dir() {
        for entry in std::fs::read_dir(note.join("versions"))? {
            let entry = entry?;
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.starts_with('.') || !entry.file_type()?.is_dir() {
                continue;
            }
            match readable(&name) {
                Ok(manifest) => {
                    let key = |m: &Manifest| (m.revision, m.created_at_ms);
                    if newest.as_ref().is_none_or(|(_, n)| key(&manifest) > key(n)) {
                        newest = Some((name, manifest));
                    }
                }
                Err(error) if error.is::<NewerSchema>() => return Err(error),
                Err(_) => {}
            }
        }
    }
    let (version, manifest) = newest.ok_or(NothingReadable)?;
    // A pointed version that is passed over is never deleted.
    let passed_over = pointed
        .filter(|pointed| pointed != &version && note.join("versions").join(pointed).is_dir());
    Ok((version, manifest, passed_over))
}

/// `exports/course.html` labelled `task` → `exports/course.task.html`, or with a
/// number when that is taken too.
fn labelled_name(relative: &str, label: &str, taken: impl Fn(&str) -> bool) -> String {
    let (head, extension) = match relative.rsplit_once('.') {
        Some((head, extension)) if !head.ends_with('/') => (head, format!(".{extension}")),
        _ => (relative, String::new()),
    };
    (1..)
        .map(|n| match n {
            1 => format!("{head}.{label}{extension}"),
            n => format!("{head}.{label}-{n}{extension}"),
        })
        .find(|name| !taken(name))
        .expect("an unused name")
}

/// One export written into the note.
#[derive(Debug, Clone)]
pub struct ExportWrite {
    /// The export, `<note>/exports/<name>`.
    pub path: PathBuf,
    /// Where the file it replaced was kept, relative to the note, when that file
    /// was not the note's own (added or edited by hand).
    pub kept_edit: Option<String>,
}

/// Writes `bytes` as the note's export in `format`, atomically, and lists it in
/// the note's manifest as the note's own file. A file already there that is the
/// note's own, or has these bytes, is replaced; any other is kept beside it under
/// an `.edited` name.
pub fn write_export(
    note_dir: &Path,
    format: crate::config::OutputFormat,
    bytes: &[u8],
) -> Result<ExportWrite> {
    let note_dir = &resolve_note(note_dir)?;
    let _lock = lock_note(note_dir)?;
    recover_locked(note_dir)?;
    let mut manifest =
        note_manifest(note_dir)?.context(tr!("笔记清单损坏 / Invalid note manifest"))?;
    let relative = format!("exports/{}", crate::portable::file_name(format));
    let path = note_dir.join(&relative);
    let digest = crate::digest::digest(bytes);
    let mut kept_edit = None;
    if path.symlink_metadata().is_ok() {
        let listed = manifest.assets.iter().find(|asset| asset.path == relative);
        let current = file_digest(&path).ok();
        let own = current.as_deref() == Some(digest.as_str())
            || listed.is_some_and(|asset| current.as_deref() == Some(asset.sha256.as_str()));
        if !own {
            let kept = edited_name(&relative, |name| {
                note_dir.join(name).symlink_metadata().is_ok()
            });
            std::fs::rename(&path, note_dir.join(&kept))?;
            kept_edit = Some(kept);
        }
    }
    atomic_write_shared(&path, bytes).map_err(disk_full)?;
    sync_dir(&note_dir.join("exports"))?;
    manifest.assets.retain(|asset| asset.path != relative);
    manifest.assets.push(Asset {
        path: relative.clone(),
        bytes: bytes.len() as u64,
        sha256: digest,
    });
    manifest.assets.sort_by(|a, b| a.path.cmp(&b.path));
    if !manifest.outputs.contains(&relative) {
        manifest.outputs.push(relative);
        manifest.outputs.sort();
    }
    manifest
        .outcomes
        .exports
        .insert(format.to_string(), Outcome::succeeded());
    manifest.partial = manifest.outcomes.is_partial();
    manifest.schema = MANIFEST_SCHEMA;
    atomic_write_shared(
        &note_dir.join("manifest.json"),
        &serde_json::to_vec_pretty(&manifest)?,
    )?;
    sync_dir(note_dir)?;
    Ok(ExportWrite { path, kept_edit })
}

pub fn sync_dir(path: &Path) -> Result<()> {
    #[cfg(unix)]
    std::fs::File::open(path)?.sync_all()?;
    #[cfg(not(unix))]
    let _ = path;
    Ok(())
}

/// Points where tests stop a publication as a crash would.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[cfg_attr(not(test), allow(dead_code))]
enum FailPoint {
    Staged,
    /// Before a flatten takes the lock the flat note carries.
    Locking,
    BetweenRenames,
    AfterRenames,
    BeforeDeletingOld,
}

#[cfg(test)]
thread_local! {
    static CRASH_AT: std::cell::Cell<Option<FailPoint>> = const { std::cell::Cell::new(None) };
}

#[derive(Debug)]
#[cfg_attr(not(test), allow(dead_code))]
struct SimulatedCrash;

impl std::fmt::Display for SimulatedCrash {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("simulated crash")
    }
}

impl std::error::Error for SimulatedCrash {}

#[cfg(test)]
thread_local! {
    /// A point where tests make an ordinary I/O error happen, which the code
    /// handles, unlike a crash.
    static IO_ERROR_AT: std::cell::RefCell<Vec<FailPoint>> = const { std::cell::RefCell::new(Vec::new()) };
}

#[cfg(test)]
fn fail_point(point: FailPoint) -> Result<()> {
    if CRASH_AT.with(|crash| crash.get()) == Some(point) {
        CRASH_AT.with(|crash| crash.set(None));
        return Err(SimulatedCrash.into());
    }
    let injected = IO_ERROR_AT.with(|points| {
        let mut points = points.borrow_mut();
        let found = points.iter().position(|at| *at == point);
        found.map(|index| points.remove(index)).is_some()
    });
    if injected {
        return Err(std::io::Error::other("injected I/O error").into());
    }
    Ok(())
}

#[cfg(not(test))]
#[inline]
fn fail_point(_: FailPoint) -> Result<()> {
    Ok(())
}

/// A crash leaves its state behind: nothing is cleaned up after a simulated one.
fn simulated_crash(error: &anyhow::Error) -> bool {
    error.is::<SimulatedCrash>()
}

#[cfg(test)]
mod tests;
