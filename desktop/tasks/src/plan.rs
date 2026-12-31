//! What a task plan is built from, and the checks it has to pass.
use crate::{backend::Done, import::ImportSession, source};
use anyhow::{Context as _, Result, ensure};
use c2m_config::config::{AsrProvider, TranscriptSource};
use desktop_prefs::{environment::Environment, preferences};
use desktop_store::{
    library::LibraryState,
    locations::{LocationCheck, LocationChecks},
    notes::Course,
    organize,
    workspace::{self, TaskPlan},
};
use std::{path::PathBuf, rc::Rc};

/// The name a draft's note is saved under: the video's own, or its link or file
/// where it has none. `None` only before anything was entered.
pub fn note_title(draft: &workspace::Draft) -> Option<String> {
    draft
        .source
        .as_ref()
        .map(|source| source.title.trim())
        .filter(|title| !title.is_empty())
        .or_else(|| Some(draft.input.trim()).filter(|input| !input.is_empty()))
        .map(str::to_owned)
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum PlanValidation {
    Preview,
    Submission,
}

/// A plan check still waiting for background work (a location check, a
/// folder index); the workbench shows it as progress, not as a failure.
#[derive(Debug)]
pub struct PlanPending(pub &'static str);

impl std::fmt::Display for PlanPending {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.0)
    }
}

impl std::error::Error for PlanPending {}

/// The finished component check, or the wait for it.
pub(crate) fn plan_environment(environment: Option<&Environment>) -> Result<&Environment> {
    Ok(environment.ok_or(PlanPending(c2m_i18n::tr!("正在检查所需组件…")))?)
}

pub(crate) fn validate_plan_storage(
    validation: PlanValidation,
    library: &workspace::LibraryLocation,
    folder: Option<u64>,
    cached: Option<&LocationCheck>,
    index: Option<&organize::Library>,
) -> Result<()> {
    let folder_exists = match validation {
        PlanValidation::Preview => {
            let check = cached.ok_or(PlanPending(c2m_i18n::tr!("正在检查保存位置，请稍候")))?;
            ensure!(
                check.available,
                c2m_i18n::tr!("保存位置不可访问，请连接磁盘或选择其他位置")
            );
            ensure!(
                !check.needs_reassociation,
                c2m_i18n::tr!("保存位置需要重新关联")
            );
            if let Some(problem) = &check.problem {
                anyhow::bail!("{problem}");
            }
            match folder {
                Some(folder) => index
                    .ok_or(PlanPending(c2m_i18n::tr!("正在读取文件夹信息，请稍候")))?
                    .folders
                    .contains_key(&folder),
                None => true,
            }
        }
        PlanValidation::Submission => {
            ensure!(
                library.root.is_dir(),
                c2m_i18n::tr!("保存位置不可访问，请连接磁盘或选择其他位置")
            );
            workspace::check_library(library)?;
            match folder {
                Some(folder) => organize::Library::load(&library.root)?
                    .folders
                    .contains_key(&folder),
                None => true,
            }
        }
    };
    ensure!(
        folder_exists,
        c2m_i18n::tr!("文件夹已删除。请选择其他文件夹，或保存到未分类。")
    );
    Ok(())
}

/// Records the form's link or file, and what was read from it.
pub fn update_draft_source(
    draft: &mut workspace::Draft,
    input: String,
    source: Option<source::Source>,
) {
    draft.change_source(input);
    if let Some(source) = source {
        draft.source = Some(source);
    }
}

/// The single write path for the current draft: apply `edit` to a copy and
/// commit it in one workspace transaction. An edit that changes nothing
/// neither writes nor moves the timestamp. Returns whether a write happened.
pub fn edit_current_draft(
    workspace: &mut workspace::Workspace,
    edit: impl FnOnce(&mut workspace::Draft),
) -> Result<bool> {
    edit_current_draft_inner(workspace, edit, false)
}

/// Like [`edit_current_draft`], flushing on the ordered coalescing background writer.
pub fn edit_current_draft_async(
    workspace: &mut workspace::Workspace,
    edit: impl FnOnce(&mut workspace::Draft),
) -> Result<bool> {
    edit_current_draft_inner(workspace, edit, true)
}

fn edit_current_draft_inner(
    workspace: &mut workspace::Workspace,
    edit: impl FnOnce(&mut workspace::Draft),
    async_save: bool,
) -> Result<bool> {
    let current = workspace
        .state
        .draft()
        .context(c2m_i18n::tr!("当前输入记录暂时不可用"))?;
    let mut next = current.clone();
    edit(&mut next);
    next.updated = current.updated;
    if next == *current {
        return Ok(false);
    }
    next.updated = workspace::now();
    let apply = |state: &mut workspace::State| {
        *state
            .draft_mut()
            .context(c2m_i18n::tr!("没有可保存的输入"))? = next;
        Ok(())
    };
    if async_save {
        workspace.transaction_async(apply)?;
    } else {
        workspace.transaction(apply)?;
    }
    Ok(true)
}

/// A batch task's note title: the episode title shown in the candidate row; a bare link falls back to
/// 「合集 视频 N」 (the collection name comes from the probe; placeholder hints never enter a title).
pub fn batch_note_title(
    candidate: &source::SourceCandidate,
    collection: Option<&str>,
    index: usize,
) -> String {
    let title = candidate.title.trim();
    if !title.is_empty() && title != candidate.input.trim() {
        return title.to_owned();
    }
    match collection.map(str::trim).filter(|title| !title.is_empty()) {
        Some(collection) => c2m_i18n::tr!("{} 视频 {}", collection, index + 1),
        None => c2m_i18n::tr!("视频 {}", index + 1),
    }
}

/// Local recognition check; build_plan and build_batch_plan share its exact messages.
pub(crate) fn ensure_asr_capability(
    environment: &Environment,
    provider: c2m_config::config::AsrProvider,
) -> Result<()> {
    use c2m_config::config::AsrProvider;
    match provider {
        AsrProvider::Coreml => ensure!(
            environment.apple,
            c2m_i18n::tr!("Apple 识别组件不可用，请选择其他识别方式")
        ),
        AsrProvider::Gpu => ensure!(
            environment.llama && environment.gpu.is_some(),
            c2m_i18n::tr!("没有检测到可用的 GPU 识别引擎。请选择 CPU 或其他本机识别方式。")
        ),
        AsrProvider::Cpu => ensure!(
            environment.llama,
            c2m_i18n::tr!("CPU 识别引擎尚未安装。请在设置的「关于应用」中查看安装方法。")
        ),
        AsrProvider::Npu => ensure!(
            environment.npu(),
            c2m_i18n::tr!("没有检测到可用的 Intel NPU 识别环境。请选择其他本机识别方式。")
        ),
        AsrProvider::Api => (),
    }
    Ok(())
}

/// Without an explicit model, fill in the default for the recognition engine.
/// The workbench's model status and every run share this rule.
pub fn fill_default_asr_model(
    config: &mut c2m_config::settings::ConfigFile,
    provider: c2m_config::config::AsrProvider,
) {
    use c2m_config::config::AsrProvider;
    // Automatic engine selection keeps the saved model, which may be a
    // Qwen3 choice from 2.0.0 that the NPU this machine resolved to never ran.
    c2m_config::config::migrate_retired_npu_model(Some(provider), &mut config.defaults.asr_model);
    if provider != AsrProvider::Api
        && config
            .defaults
            .asr_model
            .as_deref()
            .is_none_or(|model| model.trim().is_empty())
    {
        config.defaults.asr_model = Some(c2m_config::config::default_model(provider).into());
    }
}

/// Refuses a source whose note in `root` a newer app wrote: this app cannot replace
/// it. A preview asks the last scan; a submission also reads the note's manifest.
pub(crate) fn refuse_newer_note(
    library: &LibraryState,
    root: &std::path::Path,
    identity: &str,
    validation: PlanValidation,
) -> Result<()> {
    let dir = root.join(workspace::course_dir_name(identity));
    let newer = library.newer_notes.contains(&dir)
        || (validation == PlanValidation::Submission && desktop_store::notes::note_is_newer(&dir));
    ensure!(!newer, desktop_store::notes::newer_note_refusal());
    Ok(())
}

pub(crate) fn validate_plan_config(
    source: &str,
    config: &c2m_config::settings::ConfigFile,
) -> Result<()> {
    let resolved = c2m_engine::options::resolve(source.to_owned(), &Default::default(), config)?;
    resolved.validate()?;
    if resolved.transcript_source != c2m_config::config::TranscriptSource::Subtitle {
        // Credentials belong to the service vault, not this static model/provider check.
        resolved.validate_asr_with_auth(false, false)?;
    }
    Ok(())
}

/// Published task state and its visible card change together. A full library
/// scan can include slow locations, so its old manifest cannot be the only
/// source of the card while the note just replaced is already readable.
pub fn update_published_course(
    library: &mut LibraryState,
    done: &Done,
    manifest: &c2m_artifact::artifact::Manifest,
    thumbnail: Option<PathBuf>,
) {
    let mut course = Course {
        dir: done.out_dir.clone(),
        title: manifest.title.clone(),
        modified: std::time::UNIX_EPOCH + std::time::Duration::from_millis(manifest.created_at_ms),
        slides: manifest.frames.len(),
        thumbnail,
        manifest: Some(manifest.clone()),
        warning: None,
        duration: desktop_store::notes::note_duration(&done.out_dir),
    };
    if let Some(previous) = library
        .courses
        .iter()
        .find(|previous| previous.dir == course.dir)
    {
        // A user-facing library alias belongs to the note, whichever task wrote it.
        if previous
            .manifest
            .as_ref()
            .is_some_and(|manifest| previous.title != manifest.title)
        {
            course.title = previous.title.clone();
        }
    }
    let courses = &mut library.courses;
    courses.retain(|previous| previous.dir != course.dir);
    courses.push(Rc::new(course));
    courses.sort_by_key(|course| std::cmp::Reverse(course.modified));
    // The notes' positions changed: what was sorted from them no longer holds.
    library.touch();
}

/// The local engine to suggest for this machine.
pub fn recommended_local_provider(environment: Option<&Environment>) -> AsrProvider {
    match environment {
        Some(environment) if environment.supports(AsrProvider::Coreml) => AsrProvider::Coreml,
        Some(environment) if environment.supports(AsrProvider::Gpu) => AsrProvider::Gpu,
        Some(environment) if environment.supports(AsrProvider::Npu) && !environment.llama => {
            AsrProvider::Npu
        }
        Some(_) => AsrProvider::Cpu,
        // Detection runs in the background. A temporary display hint must
        // not scan Linux devices or PATH while the interface is rendering.
        None if c2m_asr::asr::apple_native_available() => AsrProvider::Coreml,
        None => AsrProvider::Cpu,
    }
}

/// How long queued tasks wait for this machine's check before starting without it.
pub const DETECTION_WAIT: std::time::Duration = std::time::Duration::from_secs(12);

/// Queued tasks wait for this machine's check, so an automatic speech engine is
/// resolved from it rather than guessed, but never for long: once the check
/// failed or `DETECTION_WAIT` passed they start with the fallback engine
/// (`recommended_local_provider(None)`), and the speech progress a task saved
/// decides by its own identity whether it can be reused.
#[derive(Clone, Copy, Debug)]
pub struct DetectionWait {
    started: std::time::Instant,
    failed: bool,
}

impl DetectionWait {
    pub fn new(started: std::time::Instant) -> Self {
        Self {
            started,
            failed: false,
        }
    }

    /// The check ended without a result.
    pub fn fail(&mut self) {
        self.failed = true;
    }

    /// Whether queued tasks may start: the check finished, failed, or took too long.
    pub fn may_start(&self, detected: bool, now: std::time::Instant) -> bool {
        detected || self.failed || now.duration_since(self.started) >= DETECTION_WAIT
    }
}

/// What a plan is built from.
pub struct PlanInputs<'a> {
    pub preferences: &'a preferences::Store,
    pub workspace: Option<&'a workspace::Workspace>,
    pub environment: Option<&'a Environment>,
    pub import: &'a ImportSession,
    pub library: &'a LibraryState,
    pub locations: &'a LocationChecks,
    /// Why ordinary preferences stop a submission.
    pub preferences_issue: Option<String>,
}

impl PlanInputs<'_> {
    /// What both plan builders require first: no unreadable preferences, then the
    /// workspace and its draft.
    fn plan_draft(&self) -> Result<(&workspace::Workspace, &workspace::Draft)> {
        if let Some(issue) = &self.preferences_issue {
            anyhow::bail!("{issue}");
        }
        let workspace = self
            .workspace
            .context(c2m_i18n::tr!("输入与任务记录尚未恢复"))?;
        let draft = workspace
            .state
            .draft()
            .context(c2m_i18n::tr!("当前输入尚未准备好"))?;
        Ok((workspace, draft))
    }

    /// The plan builders' shared tool check: the engine and FFmpeg always; an `online` source also needs
    /// yt-dlp (batch plans are always online; a single plan follows its confirmed source).
    /// A check still in progress is [`PlanPending`], not a failure.
    fn ensure_plan_environment(&self, online: bool) -> Result<&Environment> {
        let environment = plan_environment(self.environment)?;
        ensure!(environment.engine, c2m_i18n::tr!("生成引擎无法启动"));
        ensure!(
            environment.ffmpeg && environment.ffprobe,
            c2m_i18n::tr!("缺少视频处理组件，请在设置中查看")
        );
        ensure!(
            !online || environment.ytdlp,
            c2m_i18n::tr!("缺少在线视频下载组件，请在设置中查看")
        );
        Ok(environment)
    }

    /// The default library, still registered and writable: where a new note goes.
    fn plan_library<'w>(
        &self,
        workspace: &'w workspace::Workspace,
        validation: PlanValidation,
    ) -> Result<&'w workspace::LibraryLocation> {
        let library = workspace
            .state
            .library(&workspace.state.default_library)
            .context(c2m_i18n::tr!("保存位置已不在笔记库中，请选择保存位置"))?;
        validate_plan_storage(
            validation,
            library,
            None,
            self.locations.get(library),
            self.library.indexes.get(&library.root),
        )?;
        Ok(library)
    }

    /// What both builders end with: the plan, checked against the settings it
    /// would run with now (with `fallback` as the reason local recognition is
    /// needed, when it is only a fallback). The plan does not keep them: the
    /// task runs with the settings current when it starts.
    fn finish_plan(
        &self,
        plan: TaskPlan,
        validation: PlanValidation,
        environment: &Environment,
        fallback: Option<&'static str>,
    ) -> Result<TaskPlan> {
        let config = crate::run::current_config(
            self.preferences,
            &plan,
            recommended_local_provider(self.environment),
        );
        if config.defaults.transcript_source != Some(TranscriptSource::Subtitle)
            && let Some(provider) = config.defaults.provider
        {
            let capability = ensure_asr_capability(environment, provider);
            match fallback {
                Some(reason) => capability.context(reason)?,
                None => capability?,
            }
        }
        let refs = self.preferences.default_refs();
        let config = match validation {
            PlanValidation::Preview => self.preferences.config_for_preview(&config, &refs)?,
            PlanValidation::Submission => self.preferences.config_for_refs(&config, &refs)?,
        };
        validate_plan_config(&plan.source.input, &config)?;
        // A note a newer app wrote cannot take a new version: say so before anything
        // is downloaded or sent, not when publishing refuses after paid requests.
        if let Some(location) = self
            .workspace
            .and_then(|workspace| workspace.state.library(&plan.library_id))
        {
            refuse_newer_note(self.library, &location.root, &plan.source_id, validation)?;
        }
        if validation == PlanValidation::Submission && !plan.source.online {
            ensure!(
                std::path::Path::new(&plan.source.input).is_file(),
                c2m_i18n::tr!("原视频已移动或无法读取，请重新选择视频")
            );
        }
        Ok(plan)
    }

    pub fn build_plan(&self, validation: PlanValidation) -> Result<TaskPlan> {
        let (workspace, draft) = self.plan_draft()?;
        ensure!(
            !draft.input.is_empty(),
            if draft.online {
                c2m_i18n::tr!("请输入视频链接（http:// 或 https://）、BV 号或 AV 号")
            } else {
                c2m_i18n::tr!("先选择一个视频")
            }
        );
        ensure!(
            !self.import.subtitle_loading && self.import.preview_cancel.is_none(),
            c2m_i18n::tr!("正在确认来源，请等待读取完成")
        );
        ensure!(
            self.import.source_preview.is_some(),
            c2m_i18n::tr!("还没读取到视频信息，请重新预览")
        );
        ensure!(
            !self.import.subtitle_failed(),
            c2m_i18n::tr!("字幕还没读取完成，请重新读取，或改用语音识别")
        );
        let source = draft
            .source
            .clone()
            .context(c2m_i18n::tr!("请先读取并确认视频"))?;
        let environment = self.ensure_plan_environment(source.online)?;
        let mode = self
            .preferences
            .generation()
            .options
            .transcript_source
            .unwrap_or_default();
        ensure!(
            mode == TranscriptSource::Asr
                || (source.subtitle_request.is_none() && source.subtitle_read_error.is_none()),
            c2m_i18n::tr!("所选字幕还未确认，请继续读取或明确选择其他文字来源。")
        );
        ensure!(
            !source.identity.is_empty(),
            c2m_i18n::tr!("无法识别这个视频，请重新预览")
        );
        let title = note_title(draft).context(c2m_i18n::tr!("还没读取到视频信息，请重新预览"))?;
        let library = self.plan_library(workspace, validation)?;
        let using_subtitle = mode != TranscriptSource::Asr
            && (source.selected_subtitle.is_some() || draft.subtitle.is_some());
        if using_subtitle {
            if let Some(subtitle) = &source.selected_subtitle {
                ensure!(
                    subtitle.source_identity == source.identity,
                    c2m_i18n::tr!("所选字幕与当前视频不匹配，请重新读取字幕")
                );
            }
        } else {
            use c2m_source::subtitle::SubtitleEvidence;
            ensure!(
                mode == TranscriptSource::Asr
                    || (mode == TranscriptSource::Auto
                        && matches!(
                            source.subtitles,
                            SubtitleEvidence::NoneFound
                                | SubtitleEvidence::Unsupported { .. }
                                | SubtitleEvidence::Failed { .. }
                        )),
                c2m_i18n::tr!("字幕还未确认。请读取字幕，或明确选择语音识别。")
            );
        }
        let subtitle_events = source
            .selected_subtitle
            .as_ref()
            .filter(|sub| !sub.events.is_empty())
            .map(|sub| sub.events.clone());
        let existing_note = self
            .library
            .courses
            .iter()
            .find(|course| {
                course.dir
                    == library
                        .root
                        .join(workspace::course_dir_name(&source.identity))
            })
            .map(|course| course.dir.clone());
        let plan = TaskPlan {
            library_id: library.id.clone(),
            source_id: source.identity.clone(),
            title_from_probe: source.online && source.title.trim().is_empty(),
            source,
            title,
            subtitle: draft.subtitle.clone(),
            subtitle_events,
            target_folder: None,
            note_dir: existing_note,
            run_mode: workspace::RunMode::Resume,
        };
        self.finish_plan(plan, validation, environment, None)
    }

    /// The batch plan for selected candidates. Tools and destination resolve as in build_plan;
    /// subtitles are found when each task runs (the pipeline probes by transcript_source), so the desktop
    /// need not read every video first. Titles are the episode titles shown in the candidate rows.
    pub fn build_batch_plan(
        &self,
        candidate: &source::SourceCandidate,
        title: String,
    ) -> Result<TaskPlan> {
        let (workspace, _) = self.plan_draft()?;
        let identity = c2m_source::fetch::candidate_identity(candidate)
            .context(c2m_i18n::tr!("还无法确认这个视频的身份，请单独打开后转换"))?;
        let environment = self.ensure_plan_environment(true)?;
        let library = self.plan_library(workspace, PlanValidation::Submission)?;
        let probed_title = {
            let trimmed = candidate.title.trim();
            (!trimmed.is_empty() && trimmed != candidate.input.trim()).then(|| trimmed.to_owned())
        };
        let existing_title = self.library.courses.iter().find_map(|course| {
            let manifest = course.manifest.as_ref()?;
            (manifest.source_id == identity && !course.title.trim().is_empty())
                .then(|| course.title.clone())
        });
        let display_title = probed_title.clone().or(existing_title).unwrap_or(title);
        let source = source::Source {
            input: candidate.input.clone(),
            title: probed_title.unwrap_or_default(),
            duration: candidate
                .duration
                .filter(|value| value.is_finite() && *value > 0.)
                .unwrap_or_default(),
            cover: self
                .import
                .source_candidate_covers
                .get(&candidate.input)
                .cloned(),
            identity,
            online: true,
            ..source::Source::default()
        };
        let existing_note = self
            .library
            .courses
            .iter()
            .find(|course| {
                course.dir
                    == library
                        .root
                        .join(workspace::course_dir_name(&source.identity))
            })
            .map(|course| course.dir.clone());
        let plan = TaskPlan {
            library_id: library.id.clone(),
            source_id: source.identity.clone(),
            title_from_probe: source.online && source.title.trim().is_empty(),
            source,
            title: display_title,
            subtitle: None,
            subtitle_events: None,
            target_folder: None,
            note_dir: existing_note,
            run_mode: workspace::RunMode::Resume,
        };
        // Subtitles-only never reaches speech recognition; other modes may fall back to it
        // when a video has none, so local recognition is checked as well.
        self.finish_plan(
            plan,
            PlanValidation::Submission,
            environment,
            Some(c2m_i18n::tr!(
                "部分视频可能没有字幕，需要语音识别能力作为后备"
            )),
        )
    }
}

#[cfg(test)]
pub mod tests {
    use super::{
        PlanValidation, batch_note_title, edit_current_draft, note_title, update_draft_source,
        validate_plan_config, validate_plan_storage,
    };

    #[test]
    fn a_plan_tells_an_obstacle_from_a_check_still_running() {
        use super::{PlanInputs, PlanPending};
        use crate::import::ImportSession;
        use desktop_prefs::{credentials::MemoryCredentialVault, preferences};
        use desktop_store::{
            library::LibraryState, locations::LocationChecks, workspace::Workspace,
        };
        let dir = tempfile::tempdir().unwrap();
        let store = preferences::Store::open(
            dir.path().join("preferences"),
            std::sync::Arc::new(MemoryCredentialVault::new()),
        );
        let root = dir.path().join("library");
        let mut workspace =
            Workspace::open_at_inline(dir.path().join("workspace.json"), root.clone()).unwrap();
        workspace
            .transaction(|state| {
                let draft = state.draft_mut().unwrap();
                draft.input = "https://example.test/video".into();
                draft.source = Some(source("https://example.test/video", "课程"));
                Ok(())
            })
            .unwrap();
        let import = ImportSession {
            source_preview: Some(source("https://example.test/video", "课程")),
            ..Default::default()
        };
        let library = LibraryState::new(root);
        let locations = LocationChecks::default();
        let inputs = |preferences_issue: Option<&str>| PlanInputs {
            preferences: &store,
            workspace: Some(&workspace),
            environment: None,
            import: &import,
            library: &library,
            locations: &locations,
            preferences_issue: preferences_issue.map(str::to_owned),
        };
        let error = inputs(Some("生成选项暂时无法读取"))
            .build_plan(super::PlanValidation::Preview)
            .err()
            .unwrap();
        assert_eq!(error.to_string(), "生成选项暂时无法读取");
        assert!(error.downcast_ref::<PlanPending>().is_none());
        let waiting = inputs(None)
            .build_plan(super::PlanValidation::Preview)
            .err()
            .unwrap();
        assert!(waiting.downcast_ref::<PlanPending>().is_some());
    }

    #[test]
    fn queued_tasks_wait_for_the_machine_check_but_never_for_long() {
        use super::{DETECTION_WAIT, DetectionWait};
        let started = std::time::Instant::now();
        let mut wait = DetectionWait::new(started);
        // While the check runs, tasks wait for it.
        assert!(!wait.may_start(false, started));
        assert!(!wait.may_start(false, started + DETECTION_WAIT / 2));
        // Finished, they start.
        assert!(wait.may_start(true, started));
        // Taking too long, they start with the fallback engine.
        assert!(wait.may_start(false, started + DETECTION_WAIT));
        // Failed outright, they start at once.
        wait.fail();
        assert!(wait.may_start(false, started));
        // Without a check, the fallback engine is fixed for this machine.
        assert_eq!(
            super::recommended_local_provider(None),
            super::recommended_local_provider(None)
        );
    }

    #[test]
    fn an_automatic_engine_resolving_to_the_npu_does_not_keep_qwen3() {
        use c2m_config::config::AsrProvider;
        let mut config = c2m_config::settings::ConfigFile::default();
        config.defaults.asr_model = Some("qwen3-1.7b".into());
        super::fill_default_asr_model(&mut config, AsrProvider::Npu);
        assert_eq!(config.defaults.asr_model.as_deref(), Some("whisper"));
        config.defaults.asr_model = Some("qwen3-1.7b".into());
        super::fill_default_asr_model(&mut config, AsrProvider::Cpu);
        assert_eq!(config.defaults.asr_model.as_deref(), Some("qwen3-1.7b"));
    }

    #[test]
    fn batch_titles_come_from_candidate_rows() {
        let candidate = crate::source::SourceCandidate {
            input: "https://www.bilibili.com/video/BV1CAxaeHEeH?p=2".into(),
            title: "视频与图书介绍".into(),
            identity: None,
            duration: None,
            thumbnail: None,
        };
        assert_eq!(
            batch_note_title(&candidate, Some("合集"), 1),
            "视频与图书介绍"
        );
        // A bare link candidate falls back to 「合集 视频 N」, as its list row shows it.
        let bare = crate::source::SourceCandidate {
            title: candidate.input.clone(),
            ..candidate.clone()
        };
        assert_eq!(
            batch_note_title(&bare, Some("《高等数学》"), 1),
            "《高等数学》 视频 2"
        );
        assert_eq!(batch_note_title(&bare, None, 0), "视频 1");
        let blank = crate::source::SourceCandidate {
            title: "  ".into(),
            ..candidate.clone()
        };
        assert_eq!(
            batch_note_title(&blank, Some("《高等数学》"), 4),
            "《高等数学》 视频 5"
        );
    }

    #[test]
    fn a_published_repair_replaces_the_stale_card_before_a_library_scan() {
        use crate::backend::Done as Completed;
        use c2m_artifact::artifact::{Manifest, Outcome, Outcomes};
        use desktop_store::notes::Course;
        use std::{
            path::PathBuf,
            time::{Duration, UNIX_EPOCH},
        };

        let outcomes = Outcomes {
            transcript: Outcome::succeeded(),
            proofreading: Outcome::failed("服务拒绝凭据"),
            ..Default::default()
        };
        let old_manifest = Manifest {
            schema: 2,
            task_id: "old".into(),
            course_id: "course".into(),
            source_id: "same-source".into(),
            publication: String::new(),
            version_id: String::new(),
            title: "原始课程名".into(),
            created_at_ms: 1_000,
            revision: 0,
            document: "document.json".into(),
            markdown: "course.md".into(),
            frames: Vec::new(),
            assets: Vec::new(),
            outputs: Vec::new(),
            outcomes,
            partial: true,
        };
        let old = Course {
            dir: "/library/course".into(),
            title: "用户命名".into(),
            modified: UNIX_EPOCH + Duration::from_secs(1),
            slides: 0,
            thumbnail: Some("/old-cover.jpg".into()),
            manifest: Some(old_manifest.clone()),
            warning: None,
            duration: None,
        };
        let mut other_library = old.clone();
        other_library.dir = "/other-library/course".into();
        let mut library = desktop_store::library::LibraryState::new("library".into());
        library.courses = vec![
            std::rc::Rc::new(old.clone()),
            std::rc::Rc::new(other_library.clone()),
        ];
        let revision = library.revision;
        let mut repaired = old_manifest;
        repaired.task_id = "repair".into();
        repaired.created_at_ms = 2_000;
        repaired.partial = false;
        repaired.outcomes.proofreading = Outcome::succeeded();
        let done = Completed {
            out_dir: "/library/course".into(),
            title: repaired.title.clone(),
            ..Default::default()
        };
        super::update_published_course(
            &mut library,
            &done,
            &repaired,
            Some(PathBuf::from("/new-cover.jpg")),
        );
        // A view that sorted the notes sorts them again.
        assert_ne!(library.revision, revision);
        let courses = &library.courses;
        assert_eq!(courses.len(), 2);
        let current = &courses[0];
        assert_eq!(current.dir, done.out_dir);
        assert_eq!(current.title, "用户命名");
        assert_eq!(
            current.thumbnail.as_deref(),
            Some(std::path::Path::new("/new-cover.jpg"))
        );
        assert!(!current.incomplete());
        assert_eq!(current.manifest.as_ref().unwrap().task_id, "repair");
        assert_eq!(courses[1].dir, other_library.dir);
        assert!(courses[1].incomplete());
        assert!(old.manifest.as_ref().unwrap().partial);
    }

    /// A note a newer app wrote is refused when the plan is made, before any
    /// download or request, in the interface language.
    #[test]
    fn a_note_a_newer_app_wrote_is_refused_before_any_work() {
        use desktop_store::{library::LibraryState, notes, workspace::course_dir_name};
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("library");
        let mut library = LibraryState::new(root.clone());
        let check = |library: &LibraryState, validation| {
            super::refuse_newer_note(library, &root, "local:sha256:abc", validation)
        };
        check(&library, PlanValidation::Submission).unwrap();
        let note = root.join(course_dir_name("local:sha256:abc"));
        std::fs::create_dir_all(&note).unwrap();
        std::fs::write(
            note.join("current.json"),
            r#"{"schema":2,"course_id":"c","version_id":"v","manifest":"versions/v/manifest.json"}"#,
        )
        .unwrap();
        // Before a scan saw it, the submission's own read refuses it.
        check(&library, PlanValidation::Preview).unwrap();
        let error = check(&library, PlanValidation::Submission).unwrap_err();
        assert_eq!(error.to_string(), notes::newer_note_refusal());
        let scan = notes::scan_library(&root).unwrap();
        assert_eq!(scan.newer, std::slice::from_ref(&note));
        library.newer_notes.extend(scan.newer);
        assert!(check(&library, PlanValidation::Preview).is_err());
        // Another video's note is not this one.
        super::refuse_newer_note(
            &library,
            &root,
            "local:sha256:other",
            PlanValidation::Submission,
        )
        .unwrap();
    }

    #[test]
    fn plan_preview_uses_loaded_storage_but_submission_rechecks_identity_and_folders() {
        let directory = tempfile::tempdir().unwrap();
        let location = desktop_store::workspace::LibraryLocation {
            id: "library".into(),
            name: "笔记库".into(),
            root: directory.path().to_owned(),
            previous_roots: Vec::new(),
        };
        let cached = desktop_store::locations::LocationCheck {
            available: true,
            needs_reassociation: false,
            problem: None,
        };
        let mut index = desktop_store::organize::Library::default();
        index.folders.insert(7, "复习".into());
        std::fs::write(
            location.root.join(".course2md-library-id"),
            "different-library",
        )
        .unwrap();
        validate_plan_storage(
            PlanValidation::Preview,
            &location,
            Some(7),
            Some(&cached),
            Some(&index),
        )
        .unwrap();
        assert!(
            validate_plan_storage(
                PlanValidation::Submission,
                &location,
                Some(7),
                Some(&cached),
                Some(&index)
            )
            .is_err()
        );
        std::fs::write(location.root.join(".course2md-library-id"), &location.id).unwrap();
        validate_plan_storage(
            PlanValidation::Submission,
            &location,
            None,
            Some(&cached),
            Some(&index),
        )
        .unwrap();
        assert!(
            validate_plan_storage(
                PlanValidation::Submission,
                &location,
                Some(7),
                Some(&cached),
                Some(&index)
            )
            .is_err(),
            "a removed folder cannot be authorized by an old preview"
        );
        let checking = super::plan_environment(None).err().unwrap();
        assert!(
            checking.downcast_ref::<super::PlanPending>().is_some(),
            "a component check still in progress is waiting, not a failure"
        );
        let waiting = validate_plan_storage(PlanValidation::Preview, &location, None, None, None)
            .unwrap_err();
        assert!(waiting.to_string().contains("正在检查"));
        assert!(
            waiting.downcast_ref::<super::PlanPending>().is_some(),
            "an unfinished location check is waiting, not a failure"
        );
    }

    #[test]
    fn a_note_is_named_after_its_video_and_a_new_source_keeps_the_submitted_task() {
        use desktop_store::workspace::{NewTask, RunMode, Workspace};
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("workspace.json");
        let root = dir.path().join("library");
        let mut workspace = Workspace::open_at_inline(file.clone(), root.clone()).unwrap();
        let a = source("https://example.test/video-a", "课程 A");
        let b = source("https://example.test/video-b", "课程 B");
        let id = workspace
            .transaction(|state| {
                update_draft_source(state.draft_mut().unwrap(), a.input.clone(), Some(a.clone()));
                assert_eq!(
                    note_title(state.draft().unwrap()).as_deref(),
                    Some("课程 A")
                );
                state.enqueue(NewTask::from_source(
                    state.default_library.clone(),
                    a.clone(),
                    a.title.clone(),
                    RunMode::Resume,
                ))
            })
            .unwrap();
        // Until B's metadata arrives the note would take its link as its name.
        workspace
            .transaction(|state| {
                update_draft_source(state.draft_mut().unwrap(), b.input.clone(), None);
                assert_eq!(
                    note_title(state.draft().unwrap()).as_deref(),
                    Some(b.input.as_str())
                );
                Ok(())
            })
            .unwrap();
        let mut workspace = Workspace::open_at_inline(file.clone(), root.clone()).unwrap();
        assert!(workspace.state.draft().unwrap().source.is_none());
        let unchanged = workspace.state.draft().unwrap().clone();
        assert!(
            !edit_current_draft(&mut workspace, |draft| {
                update_draft_source(draft, b.input.clone(), None)
            })
            .unwrap()
        );
        assert_eq!(workspace.state.draft().unwrap(), &unchanged);
        workspace
            .transaction(|state| {
                update_draft_source(state.draft_mut().unwrap(), b.input.clone(), Some(b.clone()));
                Ok(())
            })
            .unwrap();
        let restored = Workspace::open_at_inline(file, root).unwrap();
        let draft = restored.state.draft().unwrap();
        assert_eq!(note_title(draft).as_deref(), Some("课程 B"));
        assert_eq!(draft.source.as_ref().unwrap(), &b);
        let task = restored.state.task(&id).unwrap();
        assert_eq!(task.source, a);
        assert_eq!(task.title, "课程 A");
    }

    #[test]
    fn submit_validates_the_selected_model_only_when_speech_recognition_is_needed() {
        use c2m_config::config::{AsrProvider, TranscriptSource};
        let mut config = c2m_config::settings::ConfigFile::default();
        config.defaults.provider = Some(AsrProvider::Cpu);
        config.defaults.asr_model = Some("whisper".into());
        config.defaults.transcript_source = Some(TranscriptSource::Asr);
        assert!(validate_plan_config("video.mp4", &config).is_err());
        config.defaults.transcript_source = Some(TranscriptSource::Subtitle);
        validate_plan_config("video.mp4", &config).unwrap();
        config.defaults.provider = Some(AsrProvider::Coreml);
        config.defaults.asr_model = Some("qwen3-0.6b".into());
        config.defaults.transcript_source = Some(TranscriptSource::Asr);
        validate_plan_config("video.mp4", &config).unwrap();
    }

    pub fn source(input: &str, title: &str) -> crate::source::Source {
        crate::source::Source {
            input: input.into(),
            title: title.into(),
            identity: format!("online:{input}"),
            online: true,
            ..Default::default()
        }
    }
}
