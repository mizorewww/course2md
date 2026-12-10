//! Global brief generation prompts, transcript formatting, and Markdown response parsing.

use crate::meta::{OutlineItem, Summary, VideoMeta};
use crate::timeline::{Section, TranscriptEvent, fmt_ts};
use std::collections::{BTreeSet, HashSet};
use std::fmt::Write as _;

pub const DIRECT_CHAR_LIMIT: usize = 25_000;
pub const CHUNK_CHAR_LIMIT: usize = 25_000;
pub const BRIEF_CONCURRENCY: usize = 4;
pub const PER_EVENT_OVERHEAD: usize = 16;

const BASE_SYSTEM_PROMPT: &str = "你是视频内容分析助手。根据提供的带时间戳字幕，为视频生成结构化全局摘要与术语表。\
严格要求：\
1) 只依据字幕内容，严禁编造字幕中不存在的事实、数字、人名、公式或观点；\
2) 对不确定的信息宁可省略也不要猜测；\
3) 摘要、要点、大纲与术语说明均使用视频原语言输出；\
4) 直接输出纯 Markdown 文本，不要添加外层代码围栏，不要输出多余说明；\
5) 数学公式、符号与表达式一律写成标准 LaTeX：行内公式用 $...$ 包围，独立成行的公式用 $$...$$ 包围（如 $f(x)=x^2$、$$\\int_a^b f(x)\\,dx$$）；口述的公式同样改写为 LaTeX；没有公式时不要添加 $。\n\n\
请严格按以下二级标题顺序输出：\n\
## TLDR\n\
不超过 120 字的一句话或一段概述。\n\n\
## KEY_POINTS\n\
3 至 6 条核心要点，每条以「- 」开头。\n\n\
## OUTLINE\n\
按时间顺序覆盖视频的 3 至 8 个章节，每条格式为「- [mm:ss] 章节标题 | 简述」。\n\n\
## GLOSSARY\n\
课程中反复出现或容易被语音识别写错的核心术语、专有名词与符号（最多 30 条），每条格式为「- 术语: 简要说明或标准拼写」。";

const VISUAL_SYSTEM_APPENDIX: &str = "\n\n## VISUAL_SECTIONS\n\
从字幕中的「### Slide N」编号中，列出需要结合课件截图核对的页码（1-based 逗号分隔正整数，如「1, 3, 7」）。\
仅挑选包含口述公式推导、代码、图表或幻灯片指代、或疑似技术术语语音识别错误的页面；若所有页面都不需要看图，只输出「NONE」。";

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct GlobalBrief {
    pub summary: Summary,
    pub glossary: Vec<String>,
    pub visual_sections: Vec<usize>,
}

impl Default for GlobalBrief {
    fn default() -> Self {
        Self {
            summary: Summary {
                tldr: String::new(),
                key_points: Vec::new(),
                outline: Vec::new(),
            },
            glossary: Vec::new(),
            visual_sections: Vec::new(),
        }
    }
}

impl GlobalBrief {
    pub fn shared_prefix(&self, meta: &VideoMeta) -> String {
        let mut blocks = Vec::new();

        let header = fallback_prefix(meta);
        if !header.is_empty() {
            blocks.push(header);
        }

        let tldr = self.summary.tldr.trim();
        if !tldr.is_empty() {
            blocks.push(format!("课程概述：{tldr}"));
        }

        let outline_titles: Vec<&str> = self
            .summary
            .outline
            .iter()
            .map(|item| item.title.trim())
            .filter(|title| !title.is_empty())
            .collect();
        if !outline_titles.is_empty() {
            let mut section = String::from("内容脉络：");
            for (idx, title) in outline_titles.iter().enumerate() {
                let _ = write!(section, "\n{}. {title}", idx + 1);
            }
            blocks.push(section);
        }

        let glossary_items: Vec<&str> = self
            .glossary
            .iter()
            .map(|entry| entry.trim())
            .filter(|entry| !entry.is_empty())
            .collect();
        if !glossary_items.is_empty() {
            let mut section = String::from("核心术语与符号表：");
            for item in glossary_items {
                let _ = write!(section, "\n- {item}");
            }
            blocks.push(section);
        }

        blocks.join("\n\n")
    }

    pub fn visual_section_set(&self) -> BTreeSet<usize> {
        self.visual_sections.iter().copied().collect()
    }
}

pub fn fallback_prefix(meta: &VideoMeta) -> String {
    let title = meta.title.trim();
    if title.is_empty() {
        String::new()
    } else {
        format!("视频标题：{title}")
    }
}

pub fn system_prompt(request_visual: bool) -> String {
    if request_visual {
        format!("{BASE_SYSTEM_PROMPT}{VISUAL_SYSTEM_APPENDIX}")
    } else {
        BASE_SYSTEM_PROMPT.to_string()
    }
}

pub fn build_sectioned_transcript(sections: &[Section], include_slide_headers: bool) -> String {
    let mut out = String::new();
    let mut last_section: Option<usize> = None;
    for (section_idx, section) in sections.iter().enumerate() {
        for event in &section.speech {
            if include_slide_headers && last_section != Some(section_idx) {
                let _ = writeln!(out, "### Slide {}", section_idx + 1);
                last_section = Some(section_idx);
            }
            let _ = writeln!(out, "[{}] {}", fmt_ts(event.start), event.text);
        }
    }
    out
}

pub fn build_chunk_transcript(
    items: &[(usize, TranscriptEvent)],
    include_slide_headers: bool,
) -> String {
    let mut out = String::new();
    let mut last_section: Option<usize> = None;
    for (section_idx, event) in items {
        if include_slide_headers && last_section != Some(*section_idx) {
            let _ = writeln!(out, "### Slide {}", section_idx + 1);
            last_section = Some(*section_idx);
        }
        let _ = writeln!(out, "[{}] {}", fmt_ts(event.start), event.text);
    }
    out
}

pub fn user_prompt(meta: &VideoMeta, transcript: &str, request_visual: bool) -> String {
    let mut out = String::new();
    let header = fallback_prefix(meta);
    if !header.is_empty() {
        out.push_str(&header);
        out.push_str("\n\n");
    }
    out.push_str("以下是视频字幕（每行 [mm:ss] 为起始时间）：\n\n");
    out.push_str(transcript);
    if !transcript.is_empty() && !transcript.ends_with('\n') {
        out.push('\n');
    }
    out.push_str(
        "\n请严格使用以下二级标题输出：\n\
- ## TLDR：一句话或一段概述\n\
- ## KEY_POINTS：核心要点列表（每行以 - 开头）\n\
- ## OUTLINE：按时间顺序的章节列表，每行格式为 - [mm:ss] 章节标题 | 简述\n\
- ## GLOSSARY：核心术语与符号表，每行格式为 - 术语: 说明",
    );
    if request_visual {
        out.push_str(
            "\n- ## VISUAL_SECTIONS：需要结合课件截图核对的 1-based 页码（逗号分隔），无需看图则填 NONE",
        );
    }
    out
}

pub fn merge_user_prompt(meta: &VideoMeta, partials: &[GlobalBrief]) -> String {
    let mut out = String::new();
    let header = fallback_prefix(meta);
    if !header.is_empty() {
        out.push_str(&header);
        out.push_str("\n\n");
    }
    out.push_str("以下是各分段的局部摘要与术语表（时间已按原视频绝对时间标注）：\n\n");
    for (idx, partial) in partials.iter().enumerate() {
        let _ = writeln!(out, "== 第 {} 段 ==", idx + 1);
        let tldr = partial.summary.tldr.trim();
        if !tldr.is_empty() {
            let _ = writeln!(out, "概述：{tldr}");
        }
        if !partial.summary.key_points.is_empty() {
            out.push_str("要点：\n");
            for point in &partial.summary.key_points {
                let point = point.trim();
                if !point.is_empty() {
                    let _ = writeln!(out, "- {point}");
                }
            }
        }
        if !partial.summary.outline.is_empty() {
            out.push_str("大纲：\n");
            for item in &partial.summary.outline {
                let title = item.title.trim();
                let detail = item.detail.trim();
                if detail.is_empty() {
                    let _ = writeln!(out, "- [{}] {title}", fmt_ts(item.t));
                } else {
                    let _ = writeln!(out, "- [{}] {title} | {detail}", fmt_ts(item.t));
                }
            }
        }
        if !partial.glossary.is_empty() {
            out.push_str("术语：\n");
            for term in &partial.glossary {
                let term = term.trim();
                if !term.is_empty() {
                    let _ = writeln!(out, "- {term}");
                }
            }
        }
        out.push('\n');
    }
    out.push_str(
        "请将以上分段结果去重合并为整个视频的统一全局摘要与术语表，严格使用以下二级标题输出：\n\
- ## TLDR：不超过 150 字的整体概述\n\
- ## KEY_POINTS：整个视频的 3 至 8 条核心要点（每行以 - 开头）\n\
- ## OUTLINE：覆盖全片的章节大纲，每行格式为 - [mm:ss] 章节标题 | 简述\n\
- ## GLOSSARY：去重合并后的核心术语与符号表，每行格式为 - 术语: 说明",
    );
    out
}

pub fn split_section_events(
    sections: &[Section],
    char_limit: usize,
) -> Vec<Vec<(usize, TranscriptEvent)>> {
    let mut chunks = Vec::new();
    let mut cur = Vec::new();
    let mut cur_chars = 0usize;
    for (section_idx, section) in sections.iter().enumerate() {
        for event in &section.speech {
            let cost = event.text.chars().count() + PER_EVENT_OVERHEAD;
            if !cur.is_empty() && cur_chars + cost > char_limit {
                chunks.push(std::mem::take(&mut cur));
                cur_chars = 0;
            }
            cur.push((section_idx, event.clone()));
            cur_chars += cost;
        }
    }
    if !cur.is_empty() {
        chunks.push(cur);
    }
    chunks
}

pub fn merge_visual_sections(partials: &[GlobalBrief], max_sections: usize) -> Vec<usize> {
    partials
        .iter()
        .flat_map(|partial| partial.visual_sections.iter().copied())
        .filter(|&idx| idx < max_sections)
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Heading {
    Tldr,
    KeyPoints,
    Outline,
    Glossary,
    VisualSections,
}

pub fn parse_brief(content: &str, max_sections: Option<usize>) -> Option<GlobalBrief> {
    let body = strip_code_fence(content);

    let mut tldr_lines = Vec::new();
    let mut key_point_lines = Vec::new();
    let mut outline_lines = Vec::new();
    let mut glossary_lines = Vec::new();
    let mut visual_lines = Vec::new();
    let mut current: Option<Heading> = None;

    for line in body.lines() {
        if let Some(heading) = parse_heading(line) {
            current = Some(heading);
            continue;
        }
        match current {
            Some(Heading::Tldr) => tldr_lines.push(line),
            Some(Heading::KeyPoints) => key_point_lines.push(line),
            Some(Heading::Outline) => outline_lines.push(line),
            Some(Heading::Glossary) => glossary_lines.push(line),
            Some(Heading::VisualSections) => visual_lines.push(line),
            None => {}
        }
    }

    let tldr = tldr_lines
        .into_iter()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect::<Vec<_>>()
        .join("\n");

    let key_points: Vec<String> = key_point_lines
        .into_iter()
        .map(strip_list_marker)
        .filter(|line| !line.is_empty())
        .map(str::to_string)
        .collect();

    let outline: Vec<OutlineItem> = outline_lines
        .into_iter()
        .filter_map(parse_outline_line)
        .collect();

    let mut seen_glossary = HashSet::new();
    let mut glossary = Vec::new();
    for line in glossary_lines {
        let item = strip_list_marker(line);
        if !item.is_empty() && seen_glossary.insert(item) {
            glossary.push(item.to_string());
        }
    }

    if tldr.is_empty() && key_points.is_empty() && outline.is_empty() && glossary.is_empty() {
        return None;
    }

    let visual_sections = parse_visual_sections(&visual_lines, max_sections);

    Some(GlobalBrief {
        summary: Summary {
            tldr,
            key_points,
            outline,
        },
        glossary,
        visual_sections,
    })
}

fn strip_code_fence(content: &str) -> &str {
    let trimmed = content.trim();
    let Some(rest) = trimmed.strip_prefix("```") else {
        return trimmed;
    };
    let Some(newline) = rest.find('\n') else {
        return trimmed;
    };
    let body = &rest[newline + 1..];
    let body_end = body.trim_end();
    if let Some(last_nl) = body_end.rfind('\n') {
        let last_line = body_end[last_nl + 1..].trim();
        if last_line.starts_with("```") && last_line.chars().all(|c| c == '`') {
            return body_end[..last_nl].trim();
        }
    } else {
        let only_line = body_end.trim();
        if only_line.starts_with("```") && only_line.chars().all(|c| c == '`') {
            return "";
        }
    }
    body.trim()
}

fn parse_heading(line: &str) -> Option<Heading> {
    let trimmed = line.trim();
    let hashes = trimmed.bytes().take_while(|&b| b == b'#').count();
    if !(1..=3).contains(&hashes) {
        return None;
    }
    let rest = trimmed[hashes..]
        .trim()
        .trim_end_matches('#')
        .trim()
        .trim_end_matches([':', '：'])
        .trim();
    match rest.to_ascii_uppercase().as_str() {
        "TLDR" => Some(Heading::Tldr),
        "KEY_POINTS" | "KEY POINTS" => Some(Heading::KeyPoints),
        "OUTLINE" => Some(Heading::Outline),
        "GLOSSARY" => Some(Heading::Glossary),
        "VISUAL_SECTIONS" | "VISUAL SECTIONS" => Some(Heading::VisualSections),
        _ => None,
    }
}

fn strip_list_marker(line: &str) -> &str {
    let s = line.trim();
    for prefix in ["- ", "* ", "+ ", "• ", "· "] {
        if let Some(rest) = s.strip_prefix(prefix) {
            return rest.trim();
        }
    }
    let digits = s.bytes().take_while(u8::is_ascii_digit).count();
    if digits > 0 {
        let after = &s[digits..];
        if let Some(rest) = after
            .strip_prefix(". ")
            .or_else(|| after.strip_prefix(") "))
            .or_else(|| after.strip_prefix('、'))
            .or_else(|| after.strip_prefix('．'))
        {
            return rest.trim();
        }
    }
    s
}

fn parse_outline_line(line: &str) -> Option<OutlineItem> {
    let item = strip_list_marker(line);
    if item.is_empty() {
        return None;
    }
    let (t, rest) = parse_leading_timestamp(item);
    let (title, detail) = split_title_detail(rest);
    if title.is_empty() && detail.is_empty() {
        return None;
    }
    Some(OutlineItem { t, title, detail })
}

fn parse_leading_timestamp(s: &str) -> (f64, &str) {
    if let Some(after_open) = s.strip_prefix('[')
        && let Some(close) = after_open.find(']')
    {
        let bracketed = &s[..=close + 1];
        let inner = &after_open[..close];
        if let Some(t) = subtitle_parse::parse_timestamp(bracketed)
            .or_else(|| subtitle_parse::parse_timestamp(inner))
            && t.is_finite()
            && t >= 0.0
        {
            return (t, strip_post_timestamp_sep(&after_open[close + 1..]));
        }
    }

    let (token, rest) = match s.find(char::is_whitespace) {
        Some(pos) => (&s[..pos], s[pos..].trim_start()),
        None => (s, ""),
    };
    let cleaned = token.trim_end_matches([':', '：']);
    if looks_like_bare_timestamp(cleaned)
        && let Some(t) = subtitle_parse::parse_timestamp(cleaned)
        && t.is_finite()
        && t >= 0.0
    {
        return (t, strip_post_timestamp_sep(rest));
    }

    (0.0, s)
}

fn looks_like_bare_timestamp(token: &str) -> bool {
    if token.contains(':') && token.bytes().next().is_some_and(|b| b.is_ascii_digit()) {
        return true;
    }
    token
        .strip_suffix(['s', 'S'])
        .is_some_and(|num| !num.is_empty() && num.bytes().all(|b| b.is_ascii_digit() || b == b'.'))
}

fn strip_post_timestamp_sep(s: &str) -> &str {
    let trimmed = s.trim_start();
    if let Some(rest) = trimmed
        .strip_prefix(':')
        .or_else(|| trimmed.strip_prefix('：'))
        .or_else(|| trimmed.strip_prefix("- "))
        .or_else(|| trimmed.strip_prefix("— "))
        .or_else(|| trimmed.strip_prefix("– "))
    {
        rest.trim_start()
    } else {
        trimmed
    }
}

fn split_title_detail(s: &str) -> (String, String) {
    let split = find_separator_outside_math(s, &['|', '｜'])
        .or_else(|| find_separator_outside_math(s, &['：', ':']));
    match split {
        Some((pos, ch)) => (
            s[..pos].trim().to_string(),
            s[pos + ch.len_utf8()..].trim().to_string(),
        ),
        None => (s.trim().to_string(), String::new()),
    }
}

fn find_separator_outside_math(s: &str, targets: &[char]) -> Option<(usize, char)> {
    let bytes = s.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'\\' {
            i += 1;
            if i < bytes.len() {
                i += s[i..].chars().next().map_or(0, char::len_utf8);
            }
            continue;
        }
        if bytes[i] == b'$' {
            let delim = if s[i..].starts_with("$$") { "$$" } else { "$" };
            if let Some(end_rel) = find_closing_math(&s[i + delim.len()..], delim) {
                i += delim.len() + end_rel + delim.len();
                continue;
            }
        }
        let ch = s[i..].chars().next()?;
        if targets.contains(&ch) {
            return Some((i, ch));
        }
        i += ch.len_utf8();
    }
    None
}

fn find_closing_math(s: &str, delim: &str) -> Option<usize> {
    let bytes = s.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'\\' {
            i += 1;
            if i < bytes.len() {
                i += s[i..].chars().next().map_or(0, char::len_utf8);
            }
            continue;
        }
        if s[i..].starts_with(delim) {
            if delim == "$" && s[i..].starts_with("$$") {
                i += 2;
                continue;
            }
            return Some(i);
        }
        i += s[i..].chars().next().map_or(1, char::len_utf8);
    }
    None
}

fn parse_visual_sections(lines: &[&str], max_sections: Option<usize>) -> Vec<usize> {
    let mut set = BTreeSet::new();
    for &line in lines {
        let trimmed = strip_list_marker(line).trim();
        if trimmed.is_empty() {
            continue;
        }
        let upper = trimmed.to_ascii_uppercase();
        if upper == "NONE"
            || upper.starts_with("NONE ")
            || upper.starts_with("NONE(")
            || upper.starts_with("NONE（")
            || trimmed == "无"
            || trimmed.starts_with("无(")
            || trimmed.starts_with("无（")
            || trimmed.starts_with("无需")
        {
            continue;
        }
        for token in trimmed.split(|c: char| !c.is_ascii_digit()) {
            if token.is_empty() {
                continue;
            }
            if let Ok(one_based) = token.parse::<usize>()
                && one_based > 0
            {
                let zero_based = one_based - 1;
                if max_sections.is_none_or(|max| zero_based < max) {
                    set.insert(zero_based);
                }
            }
        }
    }
    set.into_iter().collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_meta(title: &str, uploader: &str) -> VideoMeta {
        VideoMeta {
            title: title.to_string(),
            uploader: uploader.to_string(),
            duration: 0.0,
            webpage_url: String::new(),
            extractor: String::new(),
            id: String::new(),
        }
    }

    fn sample_event(start: f64, end: f64, text: &str) -> TranscriptEvent {
        TranscriptEvent {
            start,
            end,
            text: text.to_string(),
            raw: None,
            translation: None,
        }
    }

    fn sample_section(t: f64, end: f64, speech: Vec<TranscriptEvent>) -> Section {
        Section {
            t,
            end,
            image: format!("slide_{t:.0}.jpg"),
            speech,
        }
    }

    #[test]
    fn parse_full_markdown_brief_with_visual_sections() {
        let response = "\
## TLDR
本节课讲解梯度下降与反向传播的核心推导。

## KEY_POINTS
- 定义均方误差损失函数 $L(\\theta)$
2. 推导链式法则计算梯度
* 比较 SGD 与 Adam 优化器

## OUTLINE
- [00:00] 课程引入 | 介绍优化目标
- [02:30] 反向传播 | 利用链式法则求偏导
- [08:45] 实验对比 | 收敛速度分析

## GLOSSARY
- SGD: Stochastic Gradient Descent
- Adam: Adaptive Moment Estimation
- SGD: Stochastic Gradient Descent

## VISUAL_SECTIONS
0, 5, 2, 5, 1, 99
";
        let brief = parse_brief(response, Some(6)).expect("brief should parse");
        assert_eq!(
            brief.summary.tldr,
            "本节课讲解梯度下降与反向传播的核心推导。"
        );
        assert_eq!(
            brief.summary.key_points,
            vec![
                "定义均方误差损失函数 $L(\\theta)$",
                "推导链式法则计算梯度",
                "比较 SGD 与 Adam 优化器",
            ]
        );
        assert_eq!(brief.summary.outline.len(), 3);
        assert!((brief.summary.outline[0].t - 0.0).abs() < 1e-6);
        assert_eq!(brief.summary.outline[0].title, "课程引入");
        assert_eq!(brief.summary.outline[0].detail, "介绍优化目标");
        assert!((brief.summary.outline[1].t - 150.0).abs() < 1e-6);
        assert!((brief.summary.outline[2].t - 525.0).abs() < 1e-6);
        assert_eq!(
            brief.glossary,
            vec![
                "SGD: Stochastic Gradient Descent",
                "Adam: Adaptive Moment Estimation",
            ]
        );
        assert_eq!(brief.visual_sections, vec![0, 1, 4]);
        assert_eq!(
            brief.visual_section_set(),
            BTreeSet::from([0usize, 1usize, 4usize])
        );
    }

    #[test]
    fn parse_visual_sections_handles_none_and_chinese_none() {
        let resp_none = "## TLDR\n概述\n\n## VISUAL_SECTIONS\nNONE\n";
        let brief = parse_brief(resp_none, Some(10)).expect("should parse");
        assert!(brief.visual_sections.is_empty());

        let resp_zh = "## TLDR\n概述\n\n### visual sections:\n- 无（无需看图，共 5 页）\n";
        let brief_zh = parse_brief(resp_zh, Some(10)).expect("should parse");
        assert!(brief_zh.visual_sections.is_empty());
    }

    #[test]
    fn parse_brief_tolerates_outer_code_fence() {
        let fenced = "\
```markdown
# tldr:
介绍编译器前端设计。

### Key Points:
- 词法分析与正则表达式

## OUTLINE：
- [01:30] 词法分析 | DFA 构造

## GLOSSARY
- DFA: Deterministic Finite Automaton
```";
        let brief = parse_brief(fenced, None).expect("fenced brief should parse");
        assert_eq!(brief.summary.tldr, "介绍编译器前端设计。");
        assert_eq!(brief.summary.key_points, vec!["词法分析与正则表达式"]);
        assert_eq!(brief.summary.outline.len(), 1);
        assert!((brief.summary.outline[0].t - 90.0).abs() < 1e-6);
        assert_eq!(brief.glossary, vec!["DFA: Deterministic Finite Automaton"]);
    }

    #[test]
    fn parse_outline_timestamp_variations_and_separators() {
        let response = "\
## OUTLINE
- [01:30] 章节一 | 竖线分隔
- [90s] 章节二：中文冒号分隔
- 00:05 章节三: 英文冒号分隔
1. 01:02:03 章节四｜全角竖线分隔
- [00:10] 仅标题无简述
";
        let brief = parse_brief(response, None).expect("outline should parse");
        let outline = &brief.summary.outline;
        assert_eq!(outline.len(), 5);

        assert!((outline[0].t - 90.0).abs() < 1e-6);
        assert_eq!(outline[0].title, "章节一");
        assert_eq!(outline[0].detail, "竖线分隔");

        assert!((outline[1].t - 90.0).abs() < 1e-6);
        assert_eq!(outline[1].title, "章节二");
        assert_eq!(outline[1].detail, "中文冒号分隔");

        assert!((outline[2].t - 5.0).abs() < 1e-6);
        assert_eq!(outline[2].title, "章节三");
        assert_eq!(outline[2].detail, "英文冒号分隔");

        assert!((outline[3].t - 3723.0).abs() < 1e-6);
        assert_eq!(outline[3].title, "章节四");
        assert_eq!(outline[3].detail, "全角竖线分隔");

        assert!((outline[4].t - 10.0).abs() < 1e-6);
        assert_eq!(outline[4].title, "仅标题无简述");
        assert_eq!(outline[4].detail, "");
    }

    #[test]
    fn parse_brief_preserves_verbatim_latex() {
        let response = "\
## TLDR
推导贝叶斯公式 $$P(A\\mid B) = \\frac{P(B\\mid A)P(A)}{P(B)}$$ 以及矩阵 $\\begin{pmatrix} a & b \\\\ c & d \\end{pmatrix}$。

## OUTLINE
- [01:00] 线性映射 $f: X \\to Y$ | 核空间与范数 $\\|x\\|$
- [02:00] 范数 $|x|$: 定义与性质

## GLOSSARY
- $\\nabla_\\theta J(\\theta)$: 参数梯度
";
        let brief = parse_brief(response, None).expect("latex brief should parse");
        assert_eq!(
            brief.summary.tldr,
            "推导贝叶斯公式 $$P(A\\mid B) = \\frac{P(B\\mid A)P(A)}{P(B)}$$ 以及矩阵 $\\begin{pmatrix} a & b \\\\ c & d \\end{pmatrix}$。"
        );
        assert_eq!(brief.summary.outline[0].title, "线性映射 $f: X \\to Y$");
        assert_eq!(brief.summary.outline[0].detail, "核空间与范数 $\\|x\\|$");
        assert_eq!(brief.summary.outline[1].title, "范数 $|x|$");
        assert_eq!(brief.summary.outline[1].detail, "定义与性质");
        assert_eq!(
            brief.glossary,
            vec!["$\\nabla_\\theta J(\\theta)$: 参数梯度"]
        );
    }

    #[test]
    fn parse_brief_rejects_empty_and_garbage() {
        assert_eq!(parse_brief("", None), None);
        assert_eq!(parse_brief("   \n\n  ", Some(3)), None);
        assert_eq!(
            parse_brief("Here is some random text without headings.", None),
            None
        );
        assert_eq!(
            parse_brief("```markdown\n## VISUAL_SECTIONS\n1, 2\n```", Some(5)),
            None
        );
    }

    #[test]
    fn shared_prefix_is_deterministic_and_handles_empty() {
        let empty_meta = sample_meta("  ", "");
        let empty_brief = GlobalBrief::default();
        assert_eq!(empty_brief.shared_prefix(&empty_meta), "");
        assert_eq!(fallback_prefix(&empty_meta), "");

        let meta = sample_meta(" 线性代数第一讲 ", " 3Blue1Brown ");
        let brief = GlobalBrief {
            summary: Summary {
                tldr: "讲解向量空间与线性变换。".to_string(),
                key_points: vec!["基变换".to_string()],
                outline: vec![
                    OutlineItem {
                        t: 0.0,
                        title: "向量定义".to_string(),
                        detail: "几何与代数视角".to_string(),
                    },
                    OutlineItem {
                        t: 120.0,
                        title: "矩阵乘法".to_string(),
                        detail: "复合变换".to_string(),
                    },
                ],
            },
            glossary: vec!["span: 张成空间".to_string(), "det(A): 行列式".to_string()],
            visual_sections: vec![0, 2],
        };

        let first = brief.shared_prefix(&meta);
        let second = brief.shared_prefix(&meta);
        assert_eq!(first, second);
        assert_eq!(
            first,
            "视频标题：线性代数第一讲\n\n\
课程概述：讲解向量空间与线性变换。\n\n\
内容脉络：\n\
1. 向量定义\n\
2. 矩阵乘法\n\n\
核心术语与符号表：\n\
- span: 张成空间\n\
- det(A): 行列式"
        );
        assert_eq!(fallback_prefix(&meta), "视频标题：线性代数第一讲");
    }

    #[test]
    fn split_section_events_and_transcript_formatting() {
        let sections = vec![
            sample_section(
                0.0,
                30.0,
                vec![
                    sample_event(0.0, 10.0, "12345"),
                    sample_event(10.0, 20.0, "67890"),
                ],
            ),
            sample_section(30.0, 60.0, vec![]),
            sample_section(60.0, 90.0, vec![sample_event(65.0, 75.0, "abcde")]),
        ];

        let chunks = split_section_events(&sections, 25);
        assert_eq!(chunks.len(), 3);
        assert_eq!(chunks[0].len(), 1);
        assert_eq!(chunks[0][0].0, 0);
        assert_eq!(chunks[1][0].0, 0);
        assert_eq!(chunks[2][0].0, 2);

        let all_items: Vec<(usize, TranscriptEvent)> = chunks.into_iter().flatten().collect();
        assert_eq!(
            build_sectioned_transcript(&sections, true),
            build_chunk_transcript(&all_items, true)
        );
        assert_eq!(
            build_sectioned_transcript(&sections, true),
            "### Slide 1\n[00:00] 12345\n[00:10] 67890\n### Slide 3\n[01:05] abcde\n"
        );
        assert_eq!(
            build_sectioned_transcript(&sections, false),
            "[00:00] 12345\n[00:10] 67890\n[01:05] abcde\n"
        );
    }

    #[test]
    fn merge_visual_sections_dedups_sorts_and_bounds_checks() {
        let partials = vec![
            GlobalBrief {
                visual_sections: vec![4, 1, 9],
                ..GlobalBrief::default()
            },
            GlobalBrief {
                visual_sections: vec![2, 1, 5, 0],
                ..GlobalBrief::default()
            },
        ];
        assert_eq!(merge_visual_sections(&partials, 5), vec![0, 1, 2, 4]);
        assert_eq!(merge_visual_sections(&partials, 0), Vec::<usize>::new());
    }

    #[test]
    fn prompts_toggle_visual_section_instructions() {
        let sys_plain = system_prompt(false);
        assert!(sys_plain.contains("## TLDR"));
        assert!(sys_plain.contains("## KEY_POINTS"));
        assert!(sys_plain.contains("## OUTLINE"));
        assert!(sys_plain.contains("## GLOSSARY"));
        assert!(!sys_plain.contains("## VISUAL_SECTIONS"));

        let sys_visual = system_prompt(true);
        assert!(sys_visual.contains("## VISUAL_SECTIONS"));
        assert!(sys_visual.contains("NONE"));

        let meta = sample_meta("测试课程", "讲师");
        let u_plain = user_prompt(&meta, "[00:00] hello\n", false);
        assert!(u_plain.contains("视频标题：测试课程"));
        assert!(!u_plain.contains("VISUAL_SECTIONS"));

        let u_visual = user_prompt(&meta, "### Slide 1\n[00:00] hello\n", true);
        assert!(u_visual.contains("VISUAL_SECTIONS"));

        let merged = merge_user_prompt(
            &meta,
            &[GlobalBrief {
                summary: Summary {
                    tldr: "第一段概述".to_string(),
                    key_points: vec!["要点一".to_string()],
                    outline: vec![OutlineItem {
                        t: 65.0,
                        title: "节一".to_string(),
                        detail: "内容".to_string(),
                    }],
                },
                glossary: vec!["API: 接口".to_string()],
                visual_sections: vec![0],
            }],
        );
        assert!(merged.contains("[01:05] 节一 | 内容"));
        assert!(merged.contains("API: 接口"));
        assert!(!merged.contains("VISUAL_SECTIONS"));
    }
}
