//! LLM 视频摘要：基于带时间戳字幕生成 TL;DR / 核心要点 / 内容大纲 / 术语表。
//!
//! 支持超长视频：字幕超过阈值时自动 map-reduce（分段摘要 → 合并）。
//! 幻觉防护：仅以字幕为输入、temperature=0、纯文本分区 Markdown 输出、要点带时间戳可溯源。

use crate::brief::{
    self, BRIEF_CONCURRENCY, CHUNK_CHAR_LIMIT, DIRECT_CHAR_LIMIT, GlobalBrief, PER_EVENT_OVERHEAD,
};
use crate::llm::{self, LlmSettings};
use crate::meta::VideoMeta;
pub use crate::meta::{OutlineItem, Summary};
use crate::timeline::{Section, TranscriptEvent};
use crate::tr;
use anyhow::{Context, Result, bail};

/// One requested brief scope. A protocol failure is retained, never hidden by another paid request.
fn request_brief(
    chat: &llm::Chat<'_>,
    s: &LlmSettings,
    system: &str,
    user: &str,
    description: &str,
    max_sections: Option<usize>,
) -> Result<(String, bool)> {
    let body = crate::provider::chat_body(s, system, user, llm::CHAT_MAX_TOKENS);
    chat.send(
        &body,
        description,
        chat.initial_delivery(None),
        false,
        &|content, _| {
            anyhow::ensure!(
                brief::parse_brief(content, max_sections).is_some(),
                tr!("服务返回的摘要结构无效 / Invalid summary structure")
            );
            Ok(())
        },
    )
    .map(|answer| (answer.content, !answer.replayed))
    .context(tr!("生成摘要请求失败 / Summary request failed"))
}

/// Show the actionable cause once. Provider bodies never reach these errors;
/// their safe status classification is produced by the request ledger.
pub fn failure_message(error: &anyhow::Error) -> String {
    let message = error
        .downcast_ref::<crate::dispatch::Failure>()
        .map(|failure| failure.message.clone())
        .unwrap_or_else(|| error.chain().last().unwrap_or(error.as_ref()).to_string());
    message.trim().to_string()
}

/// 主入口：对全部字幕生成摘要；超长自动 map-reduce。
pub async fn summarize(
    s: &LlmSettings,
    events: &[TranscriptEvent],
    meta: &VideoMeta,
    control: &crate::dispatch::TaskControl,
) -> Result<Summary> {
    let section = Section {
        t: events.first().map_or(0.0, |e| e.start),
        end: events.last().map_or(0.0, |e| e.end),
        image: String::new(),
        speech: events.to_vec(),
    };
    brief_sections(
        s,
        &[section],
        meta,
        false,
        true,
        control,
        crate::provider::Capabilities::new(),
    )
    .await
    .map(|global| global.summary)
}

/// Pass 0 全局简报：单次（或超长 map-reduce）生成摘要、术语表及可选的视觉页码筛选。
pub async fn brief_sections(
    s: &LlmSettings,
    sections: &[Section],
    meta: &VideoMeta,
    request_visual: bool,
    emit_progress: bool,
    control: &crate::dispatch::TaskControl,
    capabilities: crate::provider::Capabilities,
) -> Result<GlobalBrief> {
    // 空转写直接报错：发给模型只会得到编造内容或报错，浪费请求
    if sections.iter().all(|sec| sec.speech.is_empty()) {
        bail!(tr!(
            "转写为空，无法摘要 / Transcript is empty; cannot summarize"
        ));
    }
    llm::validate(s)?;
    let (s, sections, meta, control) =
        (s.clone(), sections.to_vec(), meta.clone(), control.clone());
    tokio::task::spawn_blocking(move || {
        brief_blocking(
            &s,
            &sections,
            &meta,
            request_visual,
            emit_progress,
            &control,
            capabilities,
        )
    })
    .await
    .context(tr!(
        "生成摘要时意外中断 / Summary generation was interrupted"
    ))?
}

fn brief_blocking(
    s: &LlmSettings,
    sections: &[Section],
    meta: &VideoMeta,
    request_visual: bool,
    emit_progress: bool,
    control: &crate::dispatch::TaskControl,
    capabilities: crate::provider::Capabilities,
) -> Result<GlobalBrief> {
    let chat = llm::Chat::with_capabilities(s, llm::Purpose::Summary, control, capabilities);
    let invalid = || tr!("服务返回的摘要结构无效 / Invalid summary response");
    let max_sections = request_visual.then_some(sections.len());
    let system = brief::system_prompt(request_visual);
    let edge = |event: Option<&TranscriptEvent>, at: fn(&TranscriptEvent) -> f64| {
        event
            .map(|e| crate::timeline::fmt_ts(at(e)))
            .unwrap_or_default()
    };
    let brief_of = |transcript: &str, description: &str| -> Result<(GlobalBrief, bool)> {
        let user = brief::user_prompt(meta, transcript, request_visual);
        let (content, sent) = request_brief(&chat, s, &system, &user, description, max_sections)?;
        let parsed = brief::parse_brief(&content, max_sections).context(invalid())?;
        Ok((parsed, sent))
    };
    let total_chars: usize = sections
        .iter()
        .flat_map(|sec| sec.speech.iter())
        .map(|e| e.text.chars().count() + PER_EVENT_OVERHEAD)
        .sum();
    if total_chars <= DIRECT_CHAR_LIMIT {
        let first = edge(
            sections.iter().flat_map(|sec| sec.speech.iter()).next(),
            |e| e.start,
        );
        let last = edge(
            sections
                .iter()
                .rev()
                .flat_map(|sec| sec.speech.iter().rev())
                .next(),
            |e| e.end,
        );
        let transcript = brief::build_sectioned_transcript(sections, request_visual);
        return brief_of(
            &transcript,
            &tr!(
                "生成整篇摘要（{}–{}） / Generate the full summary ({}–{})",
                first,
                last,
                first,
                last
            ),
        )
        .map(|(parsed, _)| parsed);
    }
    // ---- map-reduce：分段按 BRIEF_CONCURRENCY 并发 ----
    let chunks = brief::split_section_events(sections, CHUNK_CHAR_LIMIT);
    tracing::info!(
        chunks = chunks.len(),
        chars = total_chars,
        "summary map-reduce"
    );
    let total = chunks.len();
    // The parts answered so far, for the desktop to time the rest by; the merge
    // that follows is the stage's finishing step.
    let pb = emit_progress.then(|| {
        let bar = crate::progress::Bar::new(crate::progress::Stage::Summary, total as u64)
            .with_template("{spinner:.green} summary {pos}/{len} [{bar:32.cyan/blue}] {msg}")
            .with_unit(crate::progress::Unit::Batches);
        crate::progress::workers(
            crate::progress::Stage::Summary,
            BRIEF_CONCURRENCY.min(total),
        );
        bar.set_position(0);
        bar
    });
    let run_chunk =
        |(index, chunk): (usize, Vec<(usize, TranscriptEvent)>)| -> Result<GlobalBrief> {
            let first = edge(chunk.first().map(|(_, e)| e), |e| e.start);
            let last = edge(chunk.last().map(|(_, e)| e), |e| e.end);
            let transcript = brief::build_chunk_transcript(&chunk, request_visual);
            let outcome = brief_of(
                &transcript,
                &tr!(
                    "生成第 {}/{} 部分摘要（{}–{}） / Generate summary part {}/{} ({}–{})",
                    index + 1,
                    total,
                    first,
                    last,
                    index + 1,
                    total,
                    first,
                    last
                ),
            );
            let sent = match &outcome {
                Ok((_, sent)) => *sent,
                Err(error) => error
                    .chain()
                    .find_map(|cause| cause.downcast_ref::<crate::dispatch::Failure>())
                    .is_some_and(|failure| failure.sent),
            };
            if let Some(pb) = &pb {
                if sent {
                    pb.advance(1);
                } else {
                    pb.advance_replayed(1);
                }
            }
            outcome.map(|(parsed, _)| parsed)
        };
    let mut indexed = chunks.into_iter().enumerate();
    let mut partials = Vec::with_capacity(total);
    // Warm up session capabilities on the first chunk before concurrent fan-out.
    if let Some(first_chunk) = indexed.next() {
        partials.push(run_chunk(first_chunk)?);
    }
    let rest: Vec<_> = indexed.collect();
    if !rest.is_empty() {
        partials.extend(crate::pool::map_pool(
            rest,
            BRIEF_CONCURRENCY,
            control,
            run_chunk,
        )?);
    }
    if let Some(pb) = pb {
        pb.finish();
    }
    // 合并分段摘要
    let visual_sections = if request_visual {
        brief::merge_visual_sections(&partials, sections.len())
    } else {
        Vec::new()
    };
    let merge_system = brief::system_prompt(false);
    let merge_user = brief::merge_user_prompt(meta, &partials);
    let (combined, _) = request_brief(
        &chat,
        s,
        &merge_system,
        &merge_user,
        tr!("将全部分段摘要合并为整篇摘要 / Merge all partial summaries into the full summary"),
        None,
    )?;
    let mut merged = brief::parse_brief(&combined, None).context(tr!(
        "摘要合并未完成，已保存各段已确认结果 / Summary merge failed; completed parts retained"
    ))?;
    merged.visual_sections = visual_sections;
    Ok(merged)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn empty_transcript_bails() {
        let s = LlmSettings::default();
        let meta = VideoMeta {
            title: "t".into(),
            uploader: String::new(),
            duration: 0.0,
            webpage_url: String::new(),
            extractor: String::new(),
            id: String::new(),
        };
        let err = summarize(&s, &[], &meta, &Default::default())
            .await
            .unwrap_err();
        assert!(err.to_string().contains("转写为空"));
    }
}
