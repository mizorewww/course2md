//! 时间线：事件类型、frame/speech 合并成 Section、timeline.jsonl 读写。

use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::path::Path;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct FrameEvent {
    /// 帧对应的视频时间（秒）
    pub t: f64,
    /// 相对输出目录的图片路径，如 "frames/slide_0001.jpg"
    pub image: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct TranscriptEvent {
    pub start: f64,
    pub end: f64,
    /// 展示文本（LLM 校对后的）；未校对时与 raw 相同
    pub text: String,
    /// ASR 原始文本（provenance；校对后保留）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub raw: Option<String>,
    /// AI translation into the note's target language (bilingual notes).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub translation: Option<String>,
}

/// 一张截图 + 展示期间的语音。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Section {
    pub t: f64,
    /// 本截图覆盖的结束时间（下一张截图起点；最后一段为媒体时长）
    #[serde(default)]
    pub end: f64,
    pub image: String,
    pub speech: Vec<TranscriptEvent>,
}

/// Where a transcript may be cut when a slide changes or a paragraph grows long.
/// Kept with the transcript it was used for: the paragraphs are what the AI steps
/// send, so a task or note made with one rule goes on with it, and what it already
/// paid for is found again.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Cuts {
    /// At any punctuation or space near the slide change, as up to 3.0.3.
    #[default]
    Words,
    /// Between sentences; without a sentence end in reach, between subtitles.
    Sentences,
}

impl Cuts {
    fn is_words(&self) -> bool {
        *self == Self::Words
    }
}

/// 段落组织：同一截图内相邻片段间隔超过此值则分段。
const PARAGRAPH_GAP_SECS: f64 = 3.5;
/// 段落组织：单段最大字符数（超过则强制分段）。
const MAX_PARAGRAPH_CHARS: usize = 420;
/// How long a paragraph may grow past [`MAX_PARAGRAPH_CHARS`] to finish its sentence.
const MAX_SENTENCE_PARAGRAPH_CHARS: usize = 630;
/// How far from a slide change, in seconds, its sentence may end for the text to be
/// cut there. Half of a long spoken sentence.
const SENTENCE_REACH_SECS: f64 = 15.0;
/// A silence this long between two subtitles ends a sentence without punctuation.
const SENTENCE_PAUSE_SECS: f64 = 1.5;

/// timeline.jsonl 的一行。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum TimelineEvent {
    Frame(FrameEvent),
    Speech(SpeechLine),
}

/// A speech line of timeline.jsonl. Versions that do not know `cuts` ignore it.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SpeechLine {
    #[serde(flatten)]
    pub event: TranscriptEvent,
    #[serde(default, skip_serializing_if = "Cuts::is_words")]
    pub cuts: Cuts,
}

/// 合并算法：
/// 每条语音按中点归属「时间 ≤ 中点的最后一张截图」；首张之前的归首张。
/// 跨截图边界的语音只在边界附近找到句读/空格时才拆分（保持图文对应）；
/// 找不到自然断点则整段保留——宁可晚一页，也不按字符比例从词中间截断。
///
/// With [`Cuts::Sentences`] the text is instead cut once per slide change, at the
/// sentence end nearest to it, so a slide's text starts and ends with whole sentences.
pub fn merge(
    frames: Vec<FrameEvent>,
    speech: Vec<TranscriptEvent>,
    media_end: f64,
    cuts: Cuts,
) -> Vec<Section> {
    if frames.is_empty() {
        return vec![];
    }
    let mut sections: Vec<Section> = frames
        .into_iter()
        .map(|f| Section {
            t: f.t,
            end: 0.0,
            image: f.image,
            speech: vec![],
        })
        .collect();
    // 每段的结束时间 = 下一段起点；末段用媒体时长（未知时退化为自身起点）
    for i in 0..sections.len() {
        let next = sections.get(i + 1).map(|s| s.t).unwrap_or(f64::INFINITY);
        sections[i].end = next.min(media_end.max(sections[i].t));
    }
    let boundaries: Vec<f64> = sections.iter().map(|s| s.t).collect();
    if cuts == Cuts::Sentences {
        let parts = cut_between_sentences(speech, &boundaries[1..]);
        for (section, speech) in sections.iter_mut().zip(parts) {
            section.speech = speech;
        }
        return sections;
    }
    for ev in speech {
        for piece in split_at_natural_boundaries(ev, &boundaries) {
            let mid = (piece.start + piece.end) / 2.0;
            let idx = match sections[..].binary_search_by(|s| s.t.total_cmp(&mid)) {
                Ok(i) => i,
                Err(0) => 0, // 首张截图之前
                Err(i) => i - 1,
            };
            sections[idx].speech.push(piece);
        }
    }
    sections
}

/// A place the transcript can be cut: before character `at` of event `event` (an
/// `at` of 0 is before the whole event), said between `from` and `to`.
#[derive(Clone, Copy, Debug)]
struct CutPoint {
    event: usize,
    at: usize,
    from: f64,
    to: f64,
}

impl CutPoint {
    fn distance(&self, time: f64) -> f64 {
        (self.from - time).max(time - self.to).max(0.0)
    }

    fn position(&self) -> (usize, usize) {
        (self.event, self.at)
    }
}

/// `speech` in `changes.len() + 1` parts, cut once for each time in `changes` (in
/// order). A cut goes to the nearest sentence end, or silence, within
/// [`SENTENCE_REACH_SECS`]; else between the nearest two subtitles in that reach;
/// else, inside one long unpunctuated stretch, to a word near the change. The two ends
/// of the transcript are no such places: a cut there would leave the first or the last
/// picture without the words said during it.
fn cut_between_sentences(
    mut speech: Vec<TranscriptEvent>,
    changes: &[f64],
) -> Vec<Vec<TranscriptEvent>> {
    speech.sort_by(|a, b| a.start.total_cmp(&b.start));
    let count = speech.len();
    let mut sentences = Vec::new();
    let mut subtitles = Vec::new();
    for (index, event) in speech.iter().enumerate() {
        let next = speech.get(index + 1);
        let between = CutPoint {
            event: index + 1,
            at: 0,
            from: event.end,
            to: next.map_or(f64::INFINITY, |next| next.start.max(event.end)),
        };
        if next.is_some() {
            subtitles.push(between);
        }
        let following = next.map_or("", |next| next.text.as_str());
        let ends = sentence_ends(&event.text, following);
        let length = event.text.chars().count();
        // A paragraph that carries its translation stays whole: neither half
        // could keep it.
        if event.translation.is_none() {
            let duration = event.end - event.start;
            sentences.extend(ends.iter().filter(|&&at| at < length).map(|&at| {
                let time = event.start + duration * at as f64 / length as f64;
                CutPoint {
                    event: index,
                    at,
                    from: time,
                    to: time,
                }
            }));
        }
        if next.is_some()
            && (ends.last() == Some(&length) || between.to - between.from >= SENTENCE_PAUSE_SECS)
        {
            sentences.push(between);
        }
    }
    let nearest = |points: &[CutPoint], time: f64| {
        points
            .iter()
            .min_by(|a, b| a.distance(time).total_cmp(&b.distance(time)))
            .copied()
    };
    let near = |points: &[CutPoint], time: f64| {
        nearest(points, time).filter(|point| point.distance(time) <= SENTENCE_REACH_SECS)
    };
    let mut cuts = Vec::with_capacity(changes.len());
    let mut last = (0, 0);
    let first_word = speech.first().map_or(f64::INFINITY, |event| event.start);
    let last_word = speech.iter().map(|event| event.end).fold(0.0, f64::max);
    for &time in changes {
        let cut = if time <= first_word {
            (0, 0)
        } else if time >= last_word {
            (count, 0)
        } else {
            near(&sentences, time)
                .or_else(|| near(&subtitles, time))
                .map(|point| point.position())
                .or_else(|| word_near(&speech, time))
                // One stretch with no place to cut it goes to the slide it is said during
                // for longer.
                .unwrap_or_else(|| {
                    let ends = [((0, 0), time - first_word), ((count, 0), last_word - time)];
                    let between = nearest(&subtitles, time)
                        .map(|point| (point.position(), point.distance(time)));
                    ends.into_iter()
                        .chain(between)
                        .min_by(|a, b| a.1.total_cmp(&b.1))
                        .map_or((count, 0), |(position, _)| position)
                })
        }
        .max(last);
        cuts.push(cut);
        last = cut;
    }
    let mut parts: Vec<Vec<TranscriptEvent>> = vec![Vec::new(); changes.len() + 1];
    for (index, event) in speech.into_iter().enumerate() {
        // The cuts inside this event, and the part its beginning belongs to.
        let first = cuts.partition_point(|cut| *cut <= (index, 0));
        let inside = &cuts[first..cuts.partition_point(|cut| cut.0 <= index)];
        if inside.is_empty() {
            parts[first].push(event);
            continue;
        }
        let chars: Vec<char> = event.text.chars().collect();
        let time_at = |at: usize| {
            event.start + (event.end - event.start) * at as f64 / chars.len().max(1) as f64
        };
        let mut from = 0;
        let ends = inside.iter().map(|cut| cut.1).chain([chars.len()]);
        for (part, to) in (first..).zip(ends) {
            let text: String = chars[from..to].iter().collect();
            if !text.trim().is_empty() {
                parts[part].push(TranscriptEvent {
                    start: time_at(from),
                    end: time_at(to),
                    text: text.trim().to_owned(),
                    raw: event.raw.clone(),
                    translation: None,
                });
            }
            from = to;
        }
    }
    parts
}

/// The punctuation or space nearest to `time` inside the event spoken then.
fn word_near(speech: &[TranscriptEvent], time: f64) -> Option<(usize, usize)> {
    let index = speech
        .iter()
        .position(|event| event.start < time && time < event.end)?;
    let event = &speech[index];
    if event.translation.is_some() {
        return None;
    }
    let chars: Vec<char> = event.text.chars().collect();
    let share = (time - event.start) / (event.end - event.start);
    let ideal = (chars.len() as f64 * share).round() as usize;
    snap_to_natural_break(&chars, ideal, 1, chars.len().saturating_sub(1)).map(|at| (index, at))
}

/// Words a period follows without ending the sentence, in lower case.
const ABBREVIATIONS: [&str; 16] = [
    "mr", "mrs", "ms", "dr", "prof", "st", "vs", "e.g", "i.e", "fig", "eq", "vol", "jr", "sr",
    "al", "approx",
];

/// Where sentences end in `text`, as character positions just after each (so the
/// last one is the text's length when it ends with a sentence). `following` is what
/// is said next, which tells an abbreviation from a sentence at the end of `text`.
fn sentence_ends(text: &str, following: &str) -> Vec<usize> {
    const WIDE: &str = "。！？…";
    const CLOSING: &str = "\"'”’」』）)】]》";
    let chars: Vec<char> = text.trim_end().chars().collect();
    let mut ends = Vec::new();
    let mut index = 0;
    while index < chars.len() {
        let first = index;
        while index < chars.len() && (WIDE.contains(chars[index]) || ".!?".contains(chars[index])) {
            index += 1;
        }
        if index == first {
            index += 1;
            continue;
        }
        let run = &chars[first..index];
        while index < chars.len() && CLOSING.contains(chars[index]) {
            index += 1;
        }
        if !run.iter().any(|c| WIDE.contains(*c)) {
            // "3.14", "example.com", "Node.js"
            if chars.get(index).is_some_and(|c| c.is_ascii_alphanumeric()) {
                continue;
            }
            let next = chars[index..]
                .iter()
                .copied()
                .chain(following.chars())
                .find(|c| c.is_alphanumeric());
            if run.iter().all(|c| *c == '.') {
                let word: String = chars[..first]
                    .iter()
                    .rev()
                    .take_while(|c| c.is_alphanumeric() || **c == '.')
                    .collect::<Vec<_>>()
                    .into_iter()
                    .rev()
                    .collect();
                let initial =
                    word.rsplit('.').next().is_some_and(|last| {
                        last.len() == 1 && last.chars().all(char::is_uppercase)
                    }) && word != "I";
                if next.is_some_and(char::is_lowercase)
                    || initial
                    || ABBREVIATIONS.contains(&word.to_lowercase().as_str())
                {
                    continue;
                }
            }
        }
        ends.push(index);
    }
    // Counted in `text` itself: spaces after the last sentence belong to it.
    if ends.last() == Some(&chars.len()) {
        *ends.last_mut().expect("just checked") = text.chars().count();
    }
    ends
}

/// 仅在边界附近找到句读或空格时才拆分文字。
///
/// 时间与字符位置没有可靠的一一映射：找不到自然断点时，宁可让整段留在
/// 一张截图下，也不按比例从词中间截断；多边界事件只要有任一边界无法安全
/// 切分，就完整保留，避免产生半自然的混合结果。
fn split_at_natural_boundaries(event: TranscriptEvent, boundaries: &[f64]) -> Vec<TranscriptEvent> {
    let inner: Vec<f64> = boundaries
        .iter()
        .copied()
        .filter(|&b| b > event.start + 0.3 && b < event.end - 0.3)
        .collect();
    if inner.is_empty() {
        return vec![event];
    }

    let points = std::iter::once(event.start)
        .chain(inner)
        .chain(std::iter::once(event.end))
        .collect::<Vec<_>>();
    let chars: Vec<char> = event.text.chars().collect();
    let total = event.end - event.start;
    let mut char_pos = 0usize;
    let mut cut_positions = Vec::with_capacity(points.len() - 1);

    for (index, window) in points.windows(2).enumerate() {
        let end_char = if index + 2 == points.len() {
            chars.len()
        } else {
            let ideal = (chars.len() as f64 * ((window[1] - event.start) / total)).round() as usize;
            match snap_to_natural_break(&chars, ideal, char_pos + 1, chars.len()) {
                Some(p) => p,
                // 任一边界找不到自然断点：整段保留
                None => return vec![event],
            }
        };
        cut_positions.push(end_char);
        char_pos = end_char;
    }

    let mut start_char = 0usize;
    points
        .windows(2)
        .zip(cut_positions)
        .map(|(window, end_char)| {
            let text: String = chars[start_char..end_char].iter().collect();
            start_char = end_char;
            TranscriptEvent {
                start: window[0],
                end: window[1],
                text,
                raw: event.raw.clone(),
                translation: None,
            }
        })
        .collect()
}

/// 在理想切点附近（±WINDOW 字符）找最近的句读或空格，切点落在标点之后。
fn snap_to_natural_break(chars: &[char], ideal: usize, lo: usize, hi: usize) -> Option<usize> {
    const WINDOW: i32 = 6;
    const BREAKS: &str = "。！？；：，、,.!?;: ";
    for offset in 0..=WINDOW {
        for candidate in [ideal as i32 - offset, ideal as i32 + offset] {
            if candidate < lo as i32 || candidate > hi as i32 {
                continue;
            }
            let index = candidate as usize;
            if index >= 1 && index <= chars.len() && BREAKS.contains(chars[index - 1]) {
                return Some(index);
            }
        }
    }
    None
}

/// 将同一截图下连续的 ASR 片段组织为可阅读的段落。
///
/// 只作用于供渲染与可选 LLM 校对使用的 Section；调用方应在此之前把细粒度
/// ASR 事件写入 timeline.jsonl，保留原始时间线与可追溯性。
/// 独立的无语义填充词不单独成段；嵌在有效语句中的文本不会被删除。
///
/// With [`Cuts::Sentences`] a paragraph that is long enough goes on until its sentence
/// ends, up to [`MAX_SENTENCE_PARAGRAPH_CHARS`].
pub fn coalesce_sections(sections: &mut [Section], cuts: Cuts) {
    let unfinished = |paragraph: &str, next: &str| {
        cuts == Cuts::Sentences
            && sentence_ends(paragraph, next)
                .last()
                .is_some_and(|end| *end < paragraph.chars().count())
    };
    for section in sections {
        let mut paragraphs: Vec<TranscriptEvent> = Vec::new();
        let mut current: Option<TranscriptEvent> = None;

        for event in std::mem::take(&mut section.speech) {
            let text = event.text.trim();
            if text.is_empty() || is_standalone_filler(text) {
                continue;
            }

            let should_break = current.as_ref().is_some_and(|paragraph| {
                let length = paragraph.text.chars().count() + text.chars().count();
                event.start - paragraph.end > PARAGRAPH_GAP_SECS
                    || length > MAX_SENTENCE_PARAGRAPH_CHARS
                    || (length > MAX_PARAGRAPH_CHARS && !unfinished(&paragraph.text, text))
            });
            if should_break {
                paragraphs.push(current.take().expect("paragraph exists when breaking"));
            }

            match current.as_mut() {
                Some(paragraph) => {
                    append_text(&mut paragraph.text, text);
                    paragraph.end = event.end;
                }
                None => {
                    current = Some(TranscriptEvent {
                        start: event.start,
                        end: event.end,
                        text: text.to_string(),
                        raw: None,
                        translation: None,
                    });
                }
            }
        }
        if let Some(paragraph) = current {
            paragraphs.push(paragraph);
        }
        section.speech = paragraphs;
    }
}

/// Whether a transcript has any text worth publishing or reusing.
pub fn has_readable_events(events: &[TranscriptEvent]) -> bool {
    events.iter().any(|event| !event.text.trim().is_empty())
}

/// 保留拉丁文字的词间/句间空格；中文、日文和连字符内的片段直接相连。
fn append_text(paragraph: &mut String, next: &str) {
    fn is_cjk(c: char) -> bool {
        matches!(
            c as u32,
            0x3000..=0x303f
                | 0x3040..=0x30ff
                | 0x3400..=0x4dbf
                | 0x4e00..=0x9fff
                | 0xac00..=0xd7af
                | 0xf900..=0xfaff
                | 0xff00..=0xffef
        )
    }
    // Spacing is needed between words in Latin, Cyrillic, Greek, etc.; CJK,
    // kana and hangul are written without spaces.
    let latin_word = |c: char| c.is_alphanumeric() && !is_cjk(c);
    let previous_is_word = paragraph
        .trim_end_matches(['.', ',', '!', '?', ':', ';', ')', ']', '}', '»', '”', '"'])
        .chars()
        .next_back()
        .is_some_and(latin_word);
    let next_is_word = next.chars().next().is_some_and(latin_word);
    if previous_is_word && next_is_word {
        paragraph.push(' ');
    }
    paragraph.push_str(next);
}

/// 独立成条的纯语气词（剥掉标点后整条只剩这些字）。
fn is_standalone_filler(text: &str) -> bool {
    let normalized = text.trim_matches(|c: char| {
        c.is_whitespace() || " ，。！？、,.!?：:；;“”‘’'\"（）()【】[]".contains(c)
    });
    matches!(
        normalized,
        "嗯" | "呃" | "额" | "啊" | "哦" | "唔" | "唉" | "诶" | "噢"
    )
}

/// 原子写入 timeline.jsonl（该文件会被复制进发布版本，不能留半截）。
pub fn write_jsonl(
    path: &Path,
    frames: &[FrameEvent],
    speech: &[TranscriptEvent],
    cuts: Cuts,
) -> Result<()> {
    let mut events: Vec<TimelineEvent> = vec![];
    events.extend(frames.iter().cloned().map(TimelineEvent::Frame));
    events.extend(
        speech
            .iter()
            .cloned()
            .map(|event| TimelineEvent::Speech(SpeechLine { event, cuts })),
    );
    // total_cmp：对 NaN 也有全序定义，外部数据不会让排序 panic
    events.sort_by(|a, b| time_of(a).total_cmp(&time_of(b)));
    let mut bytes = Vec::new();
    for ev in &events {
        serde_json::to_writer(&mut bytes, ev)?;
        bytes.push(b'\n');
    }
    crate::fsio::atomic_write(path, &bytes)
}

/// The transcript in a timeline.jsonl, and how it was cut.
pub fn read_speech(path: &Path) -> Result<(Vec<TranscriptEvent>, Cuts)> {
    let mut speech = Vec::new();
    let mut cuts = Cuts::default();
    for line in std::fs::read_to_string(path)?
        .lines()
        .filter(|line| !line.trim().is_empty())
    {
        if let TimelineEvent::Speech(line) = serde_json::from_str(line)? {
            cuts = line.cuts;
            speech.push(line.event);
        }
    }
    Ok((speech, cuts))
}

fn time_of(e: &TimelineEvent) -> f64 {
    match e {
        TimelineEvent::Frame(f) => f.t,
        TimelineEvent::Speech(s) => s.event.start,
    }
}

/// mm:ss 或 h:mm:ss
pub fn fmt_ts(sec: f64) -> String {
    let s = sec.max(0.0).floor() as u64;
    let (h, m, s) = (s / 3600, (s % 3600) / 60, s % 60);
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m:02}:{s:02}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(t: f64) -> FrameEvent {
        FrameEvent {
            t,
            image: format!("f{t}.jpg"),
        }
    }

    fn sp(start: f64, end: f64) -> TranscriptEvent {
        TranscriptEvent {
            start,
            end,
            text: format!("{start}-{end}"),
            raw: None,
            translation: None,
        }
    }

    #[test]
    fn merge_uses_natural_breaks_or_keeps_complete_speech() {
        let frames = vec![frame(0.0), frame(60.0), frame(120.0)];
        let speech = vec![sp(10.0, 20.0), sp(50.0, 70.0), sp(5.0, 8.0)];
        let s = merge(frames, speech, 120.0, Cuts::Words);
        // sp(50,70) 文本无句读：整段保留，按中点归属 slide1（不从词中间截断）
        assert_eq!(s[0].speech.len(), 2);
        assert_eq!(s[1].speech.len(), 1);
        assert_eq!(s[1].speech[0].text, "50-70");
        assert_eq!(s[1].speech[0].start, 50.0);
        assert_eq!(s[1].speech[0].end, 70.0);
        assert!(merge(vec![], vec![sp(1.0, 2.0)], 10.0, Cuts::Words).is_empty());
    }

    #[test]
    fn merge_splits_at_punctuation_near_boundary() {
        let frames = vec![frame(0.0), frame(5.0)];
        let speech = vec![TranscriptEvent {
            start: 0.0,
            end: 10.0,
            text: "前半句，后半句。".into(),
            raw: None,
            translation: None,
        }];
        let s = merge(frames, speech, 10.0, Cuts::Words);
        // 边界 5s 附近有句读「，」：安全拆分，图文对应
        assert_eq!(s[0].speech.len(), 1);
        assert_eq!(s[1].speech.len(), 1);
        assert_eq!(s[0].speech[0].text, "前半句，");
        assert_eq!(s[1].speech[0].text, "后半句。");
    }

    #[test]
    fn no_punctuation_means_keep_whole() {
        // 无句读文本：无论多少边界，整段保留（不按比例词中截断）
        let ev = TranscriptEvent {
            start: 0.0,
            end: 10.0,
            text: "一二三四五六七八九十".into(),
            raw: None,
            translation: None,
        };
        let parts = split_at_natural_boundaries(ev.clone(), &[5.0]);
        assert_eq!(parts.len(), 1, "无句读不切分");
        assert_eq!(parts[0].text, ev.text);

        // 边界太靠近端点（<0.3s）也不拆
        let ev2 = TranscriptEvent {
            start: 0.0,
            end: 1.0,
            text: "abc".into(),
            raw: None,
            translation: None,
        };
        assert_eq!(split_at_natural_boundaries(ev2, &[0.1]).len(), 1);
    }

    #[test]
    fn split_snaps_to_nearest_punctuation() {
        // 比例切点 idx=5（「很」），最近的句读是 idx=3 的「，」→ 切在其后
        let ev = TranscriptEvent {
            start: 0.0,
            end: 10.0,
            text: "你好，世界很好。再见".into(),
            raw: None,
            translation: None,
        };
        let parts = split_at_natural_boundaries(ev.clone(), &[5.0]);
        assert_eq!(parts.len(), 2);
        assert_eq!(parts[0].text, "你好，");
        assert_eq!(parts[1].text, "世界很好。再见");

        // 英文：吸附到最近的空格，不切在单词中间
        let ev2 = TranscriptEvent {
            start: 0.0,
            end: 10.0,
            text: "compiler optimization lecture".into(),
            raw: None,
            translation: None,
        };
        let parts2 = split_at_natural_boundaries(ev2, &[5.0]);
        assert_eq!(parts2[0].text, "compiler ");
        assert_eq!(parts2[1].text, "optimization lecture");
    }

    #[test]
    fn multi_boundary_all_or_nothing() {
        // 两个边界：一个有句读一个没有 → 整段保留
        let ev = TranscriptEvent {
            start: 0.0,
            end: 30.0,
            text: "零一，二三四五六七八九十".into(),
            raw: None,
            translation: None,
        };
        let parts = split_at_natural_boundaries(ev.clone(), &[10.0, 20.0]);
        assert_eq!(parts.len(), 1, "任一边界无自然断点则整段保留：{parts:?}");
        assert_eq!(parts[0].text, ev.text);
    }

    #[test]
    fn coalesce_merges_fragments_into_paragraphs() {
        let sections = vec![Section {
            t: 0.0,
            end: 30.0,
            image: "f.jpg".into(),
            speech: vec![
                sp(0.0, 2.0),
                sp(2.5, 4.0),   // 与上段间隔 0.5s：合并
                sp(10.0, 12.0), // 间隔 6s > 3.5s：分段
                sp(12.1, 14.0), // 合并
            ],
        }];
        let mut sections = sections;
        coalesce_sections(&mut sections, Cuts::Words);
        assert_eq!(sections[0].speech.len(), 2, "两段");
        assert_eq!(sections[0].speech[0].text, "0-2 2.5-4");
        assert_eq!(sections[0].speech[1].text, "10-12 12.1-14");
        assert!((sections[0].speech[0].start - 0.0).abs() < 1e-9);
        assert!(
            (sections[0].speech[0].end - 4.0).abs() < 1e-9,
            "段落时间覆盖成员区间"
        );
    }

    #[test]
    fn coalesce_breaks_on_length_limit() {
        let long_text = "字".repeat(300);
        let speech = vec![
            TranscriptEvent {
                start: 0.0,
                end: 2.0,
                text: long_text.clone(),
                raw: None,
                translation: None,
            },
            TranscriptEvent {
                start: 2.1,
                end: 4.0,
                text: long_text.clone(),
                raw: None,
                translation: None,
            },
        ];
        let mut sections = vec![Section {
            t: 0.0,
            end: 10.0,
            image: "f.jpg".into(),
            speech,
        }];
        coalesce_sections(&mut sections, Cuts::Words);
        assert_eq!(sections[0].speech.len(), 2, "600 字 > 420 上限：分两段");
    }

    #[test]
    fn coalesce_drops_standalone_fillers_but_keeps_embedded() {
        let speech = vec![
            TranscriptEvent {
                start: 0.0,
                end: 1.0,
                text: "嗯，".into(),
                raw: None,
                translation: None,
            },
            TranscriptEvent {
                start: 1.1,
                end: 2.0,
                text: "啊".into(),
                raw: None,
                translation: None,
            },
            TranscriptEvent {
                start: 2.1,
                end: 4.0,
                text: "我们今天讲啊这个问题".into(),
                raw: None,
                translation: None,
            },
        ];
        let mut sections = vec![Section {
            t: 0.0,
            end: 10.0,
            image: "f.jpg".into(),
            speech,
        }];
        coalesce_sections(&mut sections, Cuts::Words);
        assert_eq!(sections[0].speech.len(), 1, "独立语气词被过滤");
        assert_eq!(
            sections[0].speech[0].text, "我们今天讲啊这个问题",
            "嵌在句中的「啊」保留"
        );
    }

    #[test]
    fn coalesce_joins_english_with_space() {
        let speech = vec![
            TranscriptEvent {
                start: 0.0,
                end: 2.0,
                text: "hello world".into(),
                raw: None,
                translation: None,
            },
            TranscriptEvent {
                start: 2.2,
                end: 4.0,
                text: "next sentence".into(),
                raw: None,
                translation: None,
            },
        ];
        let mut sections = vec![Section {
            t: 0.0,
            end: 10.0,
            image: "f.jpg".into(),
            speech,
        }];
        coalesce_sections(&mut sections, Cuts::Words);
        assert_eq!(sections[0].speech.len(), 1);
        assert_eq!(sections[0].speech[0].text, "hello world next sentence");
    }

    #[test]
    fn subtitle_boundaries_preserve_latin_sentences_without_separating_cjk_or_apostrophes() {
        for (left, right, expected) in [
            (
                "Le risque est limité.",
                "La suite.",
                "Le risque est limité. La suite.",
            ),
            ("café", "économique", "café économique"),
            ("A risk?", "Yes.", "A risk? Yes."),
            ("a word", ", next", "a word, next"),
            ("l’", "investissement", "l’investissement"),
            ("long-", "term", "long-term"),
            ("风险。", "收益。", "风险。收益。"),
            ("字幕は", "保持する。", "字幕は保持する。"),
        ] {
            let mut paragraph = left.to_owned();
            append_text(&mut paragraph, right);
            assert_eq!(paragraph, expected);
        }
    }

    #[test]
    fn section_end_is_next_frame_start_or_media_end() {
        let frames = vec![frame(0.0), frame(60.0)];
        let s = merge(frames, vec![], 95.0, Cuts::Words);
        assert_eq!(s[0].end, 60.0);
        assert_eq!(s[1].end, 95.0, "末段 end = 媒体时长");
        // 时长未知（0）时退化为自身起点，不 panic 不产生负区间
        let s2 = merge(vec![frame(5.0)], vec![], 0.0, Cuts::Words);
        assert_eq!(s2[0].end, 5.0);
    }

    fn said(start: f64, end: f64, text: &str) -> TranscriptEvent {
        TranscriptEvent {
            text: text.into(),
            ..sp(start, end)
        }
    }

    /// Each section's text, its pieces joined with "|".
    fn by_sentence(changes: &[f64], speech: Vec<TranscriptEvent>) -> Vec<String> {
        let frames = changes.iter().copied().map(frame).collect();
        merge(frames, speech, 1000.0, Cuts::Sentences)
            .iter()
            .map(|section| {
                let texts: Vec<_> = section.speech.iter().map(|e| e.text.as_str()).collect();
                texts.join("|")
            })
            .collect()
    }

    /// The report behind issue 110: captions cut mid-sentence, and a slide change
    /// inside one of them.
    #[test]
    fn a_slide_change_cuts_the_text_between_sentences() {
        let speech = vec![
            said(1790.0, 1794.0, "They radicalized virtue in at"),
            said(1794.0, 1798.0, "least four different directions. The first"),
            said(
                1798.0,
                1803.0,
                "way they radicalized it is to say, it's not just that",
            ),
            said(1803.0, 1807.0, "virtue is important. It's"),
            said(1807.0, 1811.0, "the only thing that is good."),
        ];
        assert_eq!(
            by_sentence(&[0.0, 1800.0], speech.clone()),
            [
                "They radicalized virtue in at|least four different directions.",
                "The first|way they radicalized it is to say, it's not just that|\
                 virtue is important. It's|the only thing that is good.",
            ]
        );
        // The old rule cut the same text at a space.
        let words = merge(vec![frame(0.0), frame(1800.0)], speech, 1811.0, Cuts::Words);
        assert!(!words[0].speech.last().unwrap().text.ends_with('.'));
    }

    #[test]
    fn a_cut_piece_keeps_its_share_of_the_time_and_no_text_is_lost() {
        let sections = merge(
            vec![frame(0.0), frame(5.0)],
            vec![said(0.0, 10.0, "一二三四。六七八九。")],
            10.0,
            Cuts::Sentences,
        );
        assert_eq!(sections[0].speech, [said(0.0, 5.0, "一二三四。")]);
        assert_eq!(sections[1].speech, [said(5.0, 10.0, "六七八九。")]);
        // Several slides within one sentence: it stays whole on one of them.
        assert_eq!(
            by_sentence(
                &[0.0, 11.0, 12.0, 13.0],
                vec![
                    said(0.0, 10.0, "之前。"),
                    said(10.0, 20.0, "很长的一句话。")
                ]
            ),
            ["之前。", "", "", "很长的一句话。"]
        );
    }

    #[test]
    fn captions_without_punctuation_are_cut_between_captions_or_at_a_silence() {
        let speech = vec![
            said(0.0, 4.0, "so today we look at"),
            said(4.0, 8.0, "matrices and what they"),
            said(8.0, 12.0, "do to a vector"),
            said(15.0, 18.0, "next page"),
        ];
        // Whole captions, never half of one.
        assert_eq!(
            by_sentence(&[0.0, 30.0], speech.clone())[0],
            "so today we look at|matrices and what they|do to a vector|next page"
        );
        // The silence before "next page" is a better place than between two captions.
        assert_eq!(by_sentence(&[0.0, 11.0], speech)[1], "next page");
        let run: Vec<_> = (0..20)
            .map(|i| {
                said(
                    f64::from(i) * 3.0,
                    f64::from(i) * 3.0 + 3.0,
                    "没有标点的字幕",
                )
            })
            .collect();
        let parts = by_sentence(&[0.0, 31.0], run);
        assert_eq!(parts[0].split('|').count(), 10);
        assert_eq!(parts[1].split('|').count(), 10);
    }

    /// The ends of the transcript are no sentence ends to move a slide's text to.
    #[test]
    fn the_first_and_last_slides_keep_what_is_said_during_them() {
        let captions = |text: &'static str| -> Vec<_> {
            (0..20)
                .map(|i| said(f64::from(i) * 3.0, f64::from(i) * 3.0 + 3.0, text))
                .collect()
        };
        let slides = [0.0, 10.0, 20.0, 30.0, 40.0, 50.0];
        for text in ["没有标点的字幕", "一句完整的话。"] {
            let parts = by_sentence(&slides, captions(text));
            let counts: Vec<_> = parts
                .iter()
                .map(|part| part.split('|').filter(|text| !text.is_empty()).count())
                .collect();
            assert!(
                counts.iter().all(|count| (3..=4).contains(count)),
                "{counts:?}"
            );
        }
        // One stretch that cannot be cut goes to the slide that has more of it.
        let stretch = || vec![said(0.0, 29.0, "一段没有标点也没有空格的很长的字幕文字")];
        assert_eq!(by_sentence(&[0.0, 3.0], stretch())[0], "");
        assert_eq!(by_sentence(&[0.0, 26.0], stretch())[1], "");
        // Before the first word and after the last there is nothing to share out.
        assert_eq!(
            by_sentence(&[0.0, 5.0, 40.0], vec![said(10.0, 20.0, "只有一句。")]),
            ["", "只有一句。", ""]
        );
    }

    #[test]
    fn one_long_unpunctuated_stretch_is_cut_at_a_word() {
        let text = "word ".repeat(40);
        let parts = by_sentence(&[0.0, 50.0], vec![said(0.0, 100.0, text.trim())]);
        assert_eq!(parts[0].split(' ').count(), 20, "{parts:?}");
        assert_eq!(parts[1].split(' ').count(), 20);
    }

    #[test]
    fn a_translated_paragraph_is_not_cut() {
        let translated = TranscriptEvent {
            translation: Some("第一句。第二句。".into()),
            ..said(0.0, 10.0, "One sentence. Another sentence.")
        };
        assert_eq!(
            by_sentence(&[0.0, 5.0], vec![translated.clone()]).join(""),
            translated.text
        );
    }

    #[test]
    fn periods_that_do_not_end_a_sentence() {
        let ends = |text: &str, following: &str| {
            let chars: Vec<char> = text.chars().collect();
            let mut from = 0;
            sentence_ends(text, following)
                .into_iter()
                .map(|to| {
                    let sentence: String = chars[from..to].iter().collect();
                    from = to;
                    sentence.trim().to_owned()
                })
                .collect::<Vec<_>>()
        };
        assert_eq!(
            ends("It is 3.14. See Node.js. Done", ""),
            ["It is 3.14.", "See Node.js."]
        );
        assert_eq!(
            ends("Ask Dr. Lee of the U.S. Army.", ""),
            ["Ask Dr. Lee of the U.S. Army."]
        );
        assert_eq!(
            ends("Well... maybe. So do I. Yes", ""),
            ["Well... maybe.", "So do I."]
        );
        assert_eq!(
            ends("他说：“走吧。”然后呢？！好", ""),
            ["他说：“走吧。”", "然后呢？！"]
        );
        // What follows decides at the end of a caption.
        assert!(ends("this is approx.", "five").is_empty());
        assert!(ends("ask Dr.", "Lee").is_empty());
        assert_eq!(ends("we are done. ", "Next"), ["we are done."]);
        assert!(ends("", "").is_empty());
    }

    #[test]
    fn a_long_paragraph_finishes_its_sentence() {
        let section = || Section {
            t: 0.0,
            end: 100.0,
            image: "a.jpg".into(),
            speech: vec![
                said(0.0, 1.0, &format!("Start. A{}", "a".repeat(400))),
                said(1.0, 2.0, "and this ends it here."),
                said(2.0, 3.0, "A new sentence."),
            ],
        };
        let mut words = [section()];
        coalesce_sections(&mut words, Cuts::Words);
        assert!(words[0].speech[0].text.ends_with('a'));
        let mut sentences = [section()];
        coalesce_sections(&mut sentences, Cuts::Sentences);
        assert!(sentences[0].speech[0].text.ends_with("ends it here."));
        assert_eq!(sentences[0].speech[1].text, "A new sentence.");
    }

    #[test]
    fn a_timeline_remembers_how_it_was_cut_and_older_ones_were_cut_at_words() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("timeline.jsonl");
        let speech = [said(1.0, 2.0, "Hello.")];
        for cuts in [Cuts::Words, Cuts::Sentences] {
            write_jsonl(&path, &[frame(0.0)], &speech, cuts).unwrap();
            let (read, how) = read_speech(&path).unwrap();
            assert_eq!((read.as_slice(), how), (&speech[..], cuts));
        }
        let old = r#"{"type":"speech","start":1.0,"end":2.0,"text":"Hello."}"#;
        std::fs::write(&path, format!("{old}\n")).unwrap();
        assert_eq!(read_speech(&path).unwrap(), (speech.to_vec(), Cuts::Words));
    }
}
