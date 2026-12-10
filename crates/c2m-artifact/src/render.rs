//! 笔记渲染：Markdown 与独立 HTML。

use crate::meta::VideoMeta;
use crate::timeline::Section;
pub use crate::timeline::fmt_ts;
use crate::tr;
use std::fmt::Write as _;
use std::path::Path;

const HTML_STYLE: &str = "\
:root { color-scheme: light dark; --bg: #ffffff; --surface: #f4f6fa; --fg: #1a1b20; --muted: #555861; --link: #1d4ed8; --border: #ccd2dd; }
@media (prefers-color-scheme: dark) { :root { --bg: #121418; --surface: #1c1f26; --fg: #e4e6ec; --muted: #a6aab5; --link: #93b4ff; --border: #333a45; } }
body { max-width: 680px; margin: 0 auto; padding: 2rem 1.25rem 3rem; background: var(--bg); color: var(--fg); font-family: system-ui, -apple-system, sans-serif; line-height: 1.7; }
header { margin-bottom: 2rem; padding-bottom: 1.25rem; border-bottom: 1px solid var(--border); }
header h1 { font-size: 1.75rem; font-weight: 700; line-height: 1.2; letter-spacing: -0.02em; margin: 0 0 0.5rem; }
header p { color: var(--muted); font-size: 0.875rem; line-height: 1.5; margin: 0; }
section { margin: 2.5rem 0; }
section h2 { font-size: 1.25rem; font-weight: 600; line-height: 1.25; margin: 0 0 0.75rem; }
a { color: var(--link); }
section h2 a { text-decoration: none; }
section h3 { font-size: 1rem; font-weight: 600; line-height: 1.3; margin: 1.25rem 0 0.5rem; }
section.summary { background: var(--surface); border: 1px solid var(--border); border-radius: 12px; padding: 1.5rem; margin: 0 0 2.5rem; }
section.summary h2 { margin: 0 0 0.6rem; }
section.summary p.mute { color: var(--muted); font-size: 0.9375rem; line-height: 1.65; margin: 0 0 1rem; }
.mute { color: var(--muted); }
img { display: block; max-width: 100%; border: 1px solid var(--border); border-radius: 8px; margin: 0 0 1rem; }
p { margin: 0 0 0.9rem; }
p:has(+ p.translation) { margin-bottom: 0.25rem; }
p.translation { color: var(--muted); font-size: 0.9375rem; line-height: 1.65; margin: 0 0 1.2rem; padding-left: 0.75rem; border-left: 2px solid var(--border); }
ul { padding-left: 1.25rem; margin: 0 0 0.75rem; }
li { margin: 0.35rem 0; line-height: 1.6; }
.math { display: inline-block; }
.math svg { display: block; }
.math.display { display: block; margin: 0.6rem auto; max-width: 100%; }
";

fn source_url(meta: &VideoMeta) -> String {
    let source = meta.webpage_url.trim();
    if meta.extractor == "local" {
        let path = Path::new(source)
            .canonicalize()
            .unwrap_or_else(|_| source.into());
        if let Ok(url) = url::Url::from_file_path(path) {
            return url.into();
        }
    }
    source.to_string()
}

/// Pre-parses `source` once per render and removes any existing `t` query param
/// or fragment (for non-`file` URLs) so per-section timestamp URLs only clone and
/// append `t`.
fn prepare_ts_base(source: &str) -> Option<url::Url> {
    let mut url = parse_url(source)?;
    if url.scheme() != "file" {
        let pairs: Vec<_> = url
            .query_pairs()
            .filter(|(key, _)| key != "t")
            .map(|(key, value)| (key.into_owned(), value.into_owned()))
            .collect();
        url.set_query(None);
        if !pairs.is_empty() {
            url.query_pairs_mut().extend_pairs(pairs);
        }
        url.set_fragment(None);
    }
    Some(url)
}

fn ts_url_from_base(source: &str, base: Option<&url::Url>, sec: f64) -> String {
    let Some(base) = base else {
        return source.to_string();
    };
    let mut url = base.clone();
    let seconds = (sec.max(0.0).floor() as u64).to_string();
    if url.scheme() == "file" {
        url.set_fragment(Some(&format!("t={seconds}")));
    } else {
        url.query_pairs_mut().append_pair("t", &seconds);
    }
    url.into()
}

/// Existing timestamps and fragments must not mask the requested seek time.
/// `source` is resolved by the caller (canonicalize runs once per render,
/// not once per section).
#[cfg(test)]
fn ts_url_from(source: &str, sec: f64) -> String {
    let base = prepare_ts_base(source);
    ts_url_from_base(source, base.as_ref(), sec)
}

/// md 侧的最小转义策略：标题/作者等内联元信息只 strip 换行（换行会截断 ATX
/// 标题与列表行）与行首 `#`（防伪造标题）。其余 markdown 特殊字符不转义——
/// 最坏是渲染偏差，不破坏文档结构；html 侧则由 esc 全量转义。
fn md_inline(s: &str) -> String {
    s.replace(['\n', '\r'], " ")
        .trim_start_matches('#')
        .to_string()
}

/// Link text: a Windows path's backslashes (`C:\a\[1].mp4`) and brackets
/// would otherwise act as Markdown escapes or end the text early.
fn md_link_text(s: &str) -> String {
    let mut out = String::new();
    for c in md_inline(s).chars() {
        if matches!(c, '\\' | '[' | ']') {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

/// A URL, but not a Windows path: `C:\a.mp4` parses as a URL with scheme `c`.
fn parse_url(value: &str) -> Option<url::Url> {
    url::Url::parse(value)
        .ok()
        .filter(|url| url.scheme().len() > 1)
}

/// Only web and local file URLs may become clickable HTML links (`href`).
fn safe_html_href(url: &str) -> Option<&str> {
    let parsed = parse_url(url)?;
    matches!(parsed.scheme(), "http" | "https" | "file").then_some(url)
}

/// Link destination: a URL as is; anything else (a path that is not a file
/// URL here, such as a note made on another system) inside `<...>`, so spaces
/// and parentheses stay part of the destination.
fn md_link_target(target: &str) -> String {
    if parse_url(target).is_some() || !target.contains([' ', '(', ')', '<', '>']) {
        target.to_string()
    } else {
        format!("<{}>", target.replace(['<', '>'], ""))
    }
}

pub fn render_markdown(meta: &VideoMeta, sections: &[Section]) -> String {
    let title = md_inline(&meta.title);
    let uploader = if meta.uploader.is_empty() {
        String::new()
    } else {
        format!("- {}\n", tr!("作者 {}", md_inline(&meta.uploader)))
    };
    // 本地来源的 canonicalize 和 URL 解析每次渲染只算一次
    let source = source_url(meta);
    let base_url = prepare_ts_base(&source);
    let mut md = String::new();
    // 写 String 不会失败，unwrap 安全
    write!(md, "# {title}\n\n").unwrap();
    md.push_str(&uploader);
    if meta.duration > 0. {
        writeln!(md, "- {}", tr!("时长 {}", fmt_ts(meta.duration))).unwrap();
    }
    if !meta.webpage_url.is_empty() {
        writeln!(
            md,
            "- {} [{}]({})",
            tr!("来源"),
            md_link_text(&meta.webpage_url),
            md_link_target(&source)
        )
        .unwrap();
    }
    writeln!(
        md,
        "- {} · {}\n",
        tr!("由 course2md 生成"),
        tr!(
            "{} 张截图 / {} 段文字",
            sections.iter().filter(|s| !s.image.is_empty()).count(),
            sections.iter().map(|s| s.speech.len()).sum::<usize>()
        )
    )
    .unwrap();
    md.push_str("---\n\n");
    for s in sections {
        if meta.webpage_url.is_empty() {
            write!(md, "## {}\n\n", fmt_ts(s.t)).unwrap();
        } else {
            write!(
                md,
                "## [{}]({})\n\n",
                fmt_ts(s.t),
                md_link_target(&ts_url_from_base(&source, base_url.as_ref(), s.t))
            )
            .unwrap();
        }
        if !s.image.is_empty() {
            write!(
                md,
                "![{}]({})\n\n",
                tr!("视频 {} 的截图", fmt_ts(s.t)),
                s.image
            )
            .unwrap();
        }
        for ev in &s.speech {
            write!(md, "{}\n\n", ev.text).unwrap();
            // Bilingual notes quote the translation under its original.
            if let Some(translation) = &ev.translation {
                write!(md, "> {}\n\n", md_inline(translation)).unwrap();
            }
        }
    }
    md
}

#[cfg(test)]
pub(crate) fn render_html(meta: &VideoMeta, sections: &[Section]) -> String {
    let mut math_cache = crate::math::MathHtmlCache::new();
    render_html_with_cache(meta, sections, &mut math_cache)
}

pub(crate) fn render_html_with_cache(
    meta: &VideoMeta,
    sections: &[Section],
    math_cache: &mut crate::math::MathHtmlCache,
) -> String {
    let mut body = String::new();
    let mut details = Vec::new();
    // 本地来源的 canonicalize 和 URL 解析每次渲染只算一次
    let source = source_url(meta);
    let base_url = prepare_ts_base(&source);
    if !meta.uploader.is_empty() {
        details.push(tr!("作者 {}", esc(&meta.uploader)));
    }
    if meta.duration > 0. {
        details.push(tr!("时长 {}", fmt_ts(meta.duration)));
    }
    if !meta.webpage_url.is_empty() {
        if let Some(href) = safe_html_href(&source) {
            details.push(format!(
                "<a href=\"{}\">{}</a>",
                esc(href),
                esc(tr!("源视频"))
            ));
        } else {
            details.push(esc(&meta.webpage_url));
        }
    }
    details.push(tr!(
        "{} 张截图 / {} 段文字",
        sections.iter().filter(|s| !s.image.is_empty()).count(),
        sections.iter().map(|s| s.speech.len()).sum::<usize>()
    ));
    writeln!(
        body,
        "<header><h1>{}</h1><p>{}</p></header>",
        esc(&meta.title),
        details.join(" · ")
    )
    .unwrap();
    for s in sections {
        write!(body, "<section id=\"t{}\"><h2>", s.t.floor() as u64).unwrap();
        if meta.webpage_url.is_empty() {
            write!(body, "{}", esc(&fmt_ts(s.t))).unwrap();
        } else {
            let ts_url = ts_url_from_base(&source, base_url.as_ref(), s.t);
            if let Some(href) = safe_html_href(&ts_url) {
                write!(
                    body,
                    "<a href=\"{}\" target=\"_blank\" rel=\"noopener noreferrer\">{}</a>",
                    esc(href),
                    esc(&fmt_ts(s.t))
                )
                .unwrap();
            } else {
                write!(body, "{}", esc(&fmt_ts(s.t))).unwrap();
            }
        }
        body.push_str("</h2>\n");
        if !s.image.is_empty() {
            writeln!(
                body,
                "<img loading=\"lazy\" src=\"{}\" alt=\"{}\">",
                esc(&s.image),
                esc(&tr!("视频 {} 的截图", fmt_ts(s.t)))
            )
            .unwrap();
        }
        for ev in &s.speech {
            writeln!(body, "<p>{}</p>", rich_cached(&ev.text, math_cache)).unwrap();
            if let Some(translation) = &ev.translation {
                writeln!(
                    body,
                    "<p class=\"translation\">{}</p>",
                    rich_cached(translation, math_cache)
                )
                .unwrap();
            }
        }
        body.push_str("</section>\n");
    }
    format!(
        "<!DOCTYPE html>\n<html lang=\"{lang}\">\n<head>\n<meta charset=\"utf-8\">\n<meta name=\"viewport\" content=\"width=device-width,initial-scale=1\">\n<title>{title}</title>\n<style>\n{style}</style>\n</head>\n<body>\n{body}</body>\n</html>\n",
        title = esc(&meta.title),
        lang = document_language(sections),
        style = HTML_STYLE,
    )
}

/// The language most of the page is in: the transcript's when it can be judged,
/// otherwise the interface language its headings and captions use.
fn document_language(sections: &[Section]) -> &'static str {
    let sample: String = sections
        .iter()
        .flat_map(|section| &section.speech)
        .map(|event| event.text.as_str())
        .take(200)
        .collect::<Vec<_>>()
        .join(" ");
    crate::language::detect(&sample).unwrap_or_else(|| crate::i18n::lang().code())
}

/// Note text with its formulas typeset; everything else escaped.
pub(crate) fn rich_cached(s: &str, math_cache: &mut crate::math::MathHtmlCache) -> String {
    crate::math::html_cached(s, esc, math_cache)
}

pub(crate) fn esc(s: &str) -> String {
    // 单趟扫描：四趟 replace 会反复分配与搬移整串
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            c => out.push(c),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_source_link_keeps_windows_paths_literal() {
        assert_eq!(
            md_link_text(r"C:\课程\[1] a_b.mp4"),
            r"C:\\课程\\\[1\] a_b.mp4"
        );
        assert_eq!(
            md_link_target("https://example.com/v?id=1"),
            "https://example.com/v?id=1"
        );
        assert_eq!(
            md_link_target("file:///C:/%E8%AF%BE/a.mp4"),
            "file:///C:/%E8%AF%BE/a.mp4"
        );
        assert_eq!(md_link_target("lectures/a (1).mp4"), "<lectures/a (1).mp4>");
        // A Windows path read on another system parses as a URL with scheme "c".
        assert_eq!(md_link_target(r"C:\a b\(1).mp4"), r"<C:\a b\(1).mp4>");
        assert_eq!(ts_url_from(r"C:\a b.mp4", 65.), r"C:\a b.mp4");
    }
    use crate::timeline::TranscriptEvent;

    #[test]
    fn timestamp_replaces_existing_seek_and_encodes_local_paths() {
        let mut meta = VideoMeta {
            title: "test".into(),
            uploader: String::new(),
            duration: 10.0,
            webpage_url: "https://www.youtube.com/watch?v=abc&t=99#old".into(),
            extractor: "youtube".into(),
            id: "abc".into(),
        };
        assert_eq!(
            ts_url_from(&source_url(&meta), 4.0),
            "https://www.youtube.com/watch?v=abc&t=4"
        );
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a lesson.mp4");
        std::fs::write(&path, b"video").unwrap();
        meta.webpage_url = path.display().to_string();
        meta.extractor = "local".into();
        let link = ts_url_from(&source_url(&meta), 4.0);
        assert!(link.starts_with("file://"));
        assert!(link.ends_with("a%20lesson.mp4#t=4"));
    }

    /// A video played from a playlist, a part or a short is played there, only later.
    #[test]
    fn timestamps_keep_where_the_video_plays() {
        for (source, expected) in [
            (
                "https://www.youtube.com/watch?v=abc&list=PLx&index=3",
                "https://www.youtube.com/watch?v=abc&list=PLx&index=3&t=90",
            ),
            (
                "https://youtu.be/abc?list=PLx",
                "https://youtu.be/abc?list=PLx&t=90",
            ),
            (
                "https://www.youtube.com/shorts/abc",
                "https://www.youtube.com/shorts/abc?t=90",
            ),
            (
                "https://www.bilibili.com/video/BV1xx?p=2",
                "https://www.bilibili.com/video/BV1xx?p=2&t=90",
            ),
            (
                "https://www.youtube.com/watch?v=abc&t=4&list=PLx#old",
                "https://www.youtube.com/watch?v=abc&list=PLx&t=90",
            ),
        ] {
            assert_eq!(ts_url_from(source, 90.9), expected, "{source}");
        }
    }

    #[test]
    fn render_basics() {
        let m = VideoMeta {
            title: "测试<课>".into(),
            uploader: "up".into(),
            duration: 3725.0,
            webpage_url: "https://www.bilibili.com/video/BV1xx".into(),
            extractor: "bilibili".into(),
            id: "BV1xx".into(),
        };
        assert_eq!(fmt_ts(65.4), "01:05");
        assert_eq!(fmt_ts(3725.0), "1:02:05");
        assert_eq!(
            ts_url_from(&source_url(&m), 61.9),
            "https://www.bilibili.com/video/BV1xx?t=61"
        );
        let s = [Section {
            t: 10.0,
            end: 60.0,
            image: "frames/slide_0001.jpg".into(),
            speech: vec![TranscriptEvent {
                start: 10.2,
                end: 12.5,
                text: "你好".into(),
                raw: None,
                translation: None,
            }],
        }];
        let md = render_markdown(&m, &s);
        assert!(md.contains("你好") && md.contains("frames/slide_0001.jpg"));
        let html = render_html(&m, &s);
        assert!(html.contains("&lt;课&gt;"));
        assert!(
            html.contains("<p>你好</p>"),
            "正文直接成段，不再用「」对话包裹"
        );
        assert!(!html.contains("「你好」"));
    }

    #[test]
    fn both_schemes_keep_wcag_aa_contrast() {
        let (light, dark) = HTML_STYLE
            .split_once("@media (prefers-color-scheme: dark)")
            .expect("dark scheme override");
        for (scheme, block) in [("light", light), ("dark", dark)] {
            let color = |name: &str| {
                let key = format!("--{name}: #");
                let start =
                    block.find(&key).unwrap_or_else(|| panic!("{scheme} {key}")) + key.len();
                block[start..start + 6].to_string()
            };
            for ground in [color("bg"), color("surface")] {
                for name in ["fg", "muted", "link"] {
                    let ratio = contrast(&color(name), &ground);
                    assert!(ratio >= 4.5, "{scheme} --{name} on #{ground}: {ratio:.2}");
                }
            }
        }
    }

    fn contrast(a: &str, b: &str) -> f64 {
        let luminance = |hex: &str| {
            let channel = |at: usize| {
                let value = u8::from_str_radix(&hex[at..at + 2], 16).unwrap() as f64 / 255.;
                if value <= 0.03928 {
                    value / 12.92
                } else {
                    ((value + 0.055) / 1.055).powf(2.4)
                }
            };
            0.2126 * channel(0) + 0.7152 * channel(2) + 0.0722 * channel(4)
        };
        let (a, b) = (luminance(a), luminance(b));
        (a.max(b) + 0.05) / (a.min(b) + 0.05)
    }

    #[test]
    fn html_names_the_language_it_is_in() {
        let m = VideoMeta {
            id: "1".into(),
            title: "t".into(),
            uploader: "u".into(),
            webpage_url: "https://example.test".into(),
            duration: 1.0,
            extractor: "generic".into(),
        };
        let page = |text: &str| {
            render_html(
                &m,
                &[Section {
                    t: 0.0,
                    end: 1.0,
                    image: "a.jpg".into(),
                    speech: vec![TranscriptEvent {
                        start: 0.0,
                        end: 1.0,
                        text: text.into(),
                        raw: None,
                        translation: None,
                    }],
                }],
            )
        };
        let english = page(&"the lecture explains how compilers work and why ".repeat(4));
        assert!(english.contains("<html lang=\"en\">"), "{english}");
        let chinese = page(&"今天我们来讲一讲编译器是如何工作的以及它为什么重要".repeat(4));
        assert!(chinese.contains("<html lang=\"zh-Hans\">"), "{chinese}");
        let traditional = page(&"今天我們來講一講編譯器是如何工作的以及它為什麼重要".repeat(4));
        assert!(
            traditional.contains("<html lang=\"zh-Hant\">"),
            "{traditional}"
        );
        // The caption is translated like its Markdown counterpart, not fixed text.
        let caption = tr!("视频 {} 的截图", fmt_ts(0.0));
        assert!(
            english.contains(&format!("alt=\"{}\"", esc(&caption))),
            "{english}"
        );
    }

    #[test]
    fn html_rejects_unsafe_href_schemes_and_adds_rel_noopener() {
        let section = [Section {
            t: 12.0,
            end: 20.0,
            image: String::new(),
            speech: vec![TranscriptEvent {
                start: 12.0,
                end: 15.0,
                text: "hi".into(),
                raw: None,
                translation: None,
            }],
        }];
        for dangerous in [
            "javascript:alert(1)",
            "JAVASCRIPT:alert(1)",
            "data:text/html,<script>alert(1)</script>",
            "vbscript:msgbox(1)",
        ] {
            let m = VideoMeta {
                title: "unsafe".into(),
                uploader: String::new(),
                duration: 20.0,
                webpage_url: dangerous.into(),
                extractor: "generic".into(),
                id: "x".into(),
            };
            let html = render_html(&m, &section);
            assert!(
                !html.contains("<a href="),
                "unsafe scheme {dangerous} must not emit <a href>: {html}"
            );
            assert!(html.contains("<h2>00:12</h2>"), "{html}");
        }
        let safe = VideoMeta {
            title: "safe".into(),
            uploader: String::new(),
            duration: 20.0,
            webpage_url: "https://example.com/watch?v=1".into(),
            extractor: "generic".into(),
            id: "1".into(),
        };
        let html = render_html(&safe, &section);
        assert!(
            html.contains("target=\"_blank\" rel=\"noopener noreferrer\""),
            "{html}"
        );
    }
}
