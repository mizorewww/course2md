//! A note as Markdown for Kit's `TextView`: prose escaped so it stays as written,
//! formulas where `math::pieces` finds them, typeset by two small plugins, and
//! figures as image paragraphs a third plugin hands to the reader.
//!
//! One document holds a whole note, so selection, find and scrolling cross its
//! paragraphs inside one virtualized list. Copying yields its source: a formula
//! with its delimiters, a list item as `- item`, paragraphs a blank line apart.
use crate::math::{self, Formula, Piece, piece_sources};
use gpui::{prelude::*, *};
use gpui_base::text::markdown_ast::Node;
use gpui_base::{
    h_flex,
    text::{
        InlineElement, InlineRenderContext, MarkdownExtensions, MarkdownNode, MarkdownParseContext,
        MarkdownPlugin, TextViewStyle,
    },
    v_flex,
};
use gpui_kit::component::scroll::Scrollbar;
use gpui_kit_material::{color::ColorRole, icons::Icon, prelude::*};
use std::{
    ops::Range,
    sync::{
        Arc,
        atomic::{AtomicU32, Ordering},
    },
};

/// A link whose text starts with this is the control that plays the source from a
/// section's time; what follows it, such as the time, shows in the control.
pub const SOURCE_LINK_LABEL: &str = "▶";

/// The control that plays the source from a moment, `time` its Markdown text.
pub fn source_link(time: &str, url: &str) -> String {
    if time.is_empty() {
        format!("[{SOURCE_LINK_LABEL}]({url})")
    } else {
        format!("[{SOURCE_LINK_LABEL} {time}]({url})")
    }
}

/// The widest one formula image is drawn, in device pixels: GPUI rasterises an SVG
/// at twice that size and draws none wider than 8192 pixels, so a wider formula is
/// drawn as several tiles side by side.
const MAX_FORMULA_PIXELS: f32 = 4000.;

/// Text as it reads once Markdown has parsed it. `dollars` escapes `$` too, for text
/// where [`dollars_pair`]; elsewhere a stray pair stays literal through [`formula_of`].
/// Only what could start markup is escaped, because whole paragraphs copy as their source.
fn escape(text: &str, dollars: bool, out: &mut String) {
    let mut lines = text.split('\n').peekable();
    while let Some(line) = lines.next() {
        let more = lines.peek().is_some();
        // Space beside a formula stays; at a line's ends it means nothing, or a block.
        let line = if more { line.trim_end() } else { line };
        if out.is_empty() || out.ends_with('\n') {
            let line = line.trim_start();
            // What opens a block at a line's start. A numbered list's delimiter is after
            // its digits.
            let digits = line.bytes().take_while(u8::is_ascii_digit).count();
            let (number, rest) = line.split_at(digits);
            out.push_str(number);
            if rest.starts_with(['#', '>', '=', '|'])
                || rest.starts_with("- ")
                || rest.starts_with("+ ")
                || rest.starts_with("---")
                || (digits > 0 && rest.starts_with(['.', ')']))
            {
                out.push('\\');
            }
            escape_inline(rest, dollars, out);
        } else {
            escape_inline(line, dollars, out);
        }
        // Two spaces hold the source's line break.
        if more && !out.is_empty() {
            out.push_str("  \n");
        }
    }
}

/// Whether Markdown could take dollars in the prose of `text`, split into `pieces`, for a
/// formula's: beside a formula, or two that read as one without the text around them, as
/// in "$5，$6", where only the digit after the second says that they are prices.
fn dollars_pair(text: &str, pieces: &[Piece]) -> bool {
    let formula = |pieces: &[Piece]| {
        pieces
            .iter()
            .any(|piece| matches!(piece, Piece::Math { .. }))
    };
    let dollars: Vec<usize> = text.match_indices('$').map(|(at, _)| at).collect();
    formula(pieces)
        || dollars
            .windows(2)
            .any(|pair| formula(&math::pieces(&text[pair[0]..=pair[1]])))
}

fn escape_inline(line: &str, dollars: bool, out: &mut String) {
    let mut chars = line.chars().peekable();
    let mut before = None;
    while let Some(c) = chars.next() {
        let next = chars.peek().copied();
        let markup = match c {
            // `\$` already is a literal dollar, in the source and in Markdown.
            '\\' => next != Some('$'),
            '`' | '[' | ']' | '~' => true,
            '$' => dollars && before != Some('\\'),
            '*' => {
                !(next.is_none_or(char::is_whitespace) && before.is_none_or(char::is_whitespace))
            }
            '_' => {
                !(next.is_some_and(char::is_alphanumeric)
                    && before.is_some_and(char::is_alphanumeric))
            }
            '<' => next.is_some_and(|next| next.is_alphabetic() || "/!?".contains(next)),
            '&' => next.is_some_and(|next| next.is_alphanumeric() || next == '#'),
            _ => false,
        };
        if markup {
            out.push('\\');
        }
        out.push(c);
        before = Some(c);
    }
}

/// `$…$`. Inside it a backslash is no escape, so a `\$` would end it: then `$$…$$`.
/// The formula stays on one line: a line inside it would be parsed for blocks before
/// the formula is found, so a line opening with `#`, `>` or a surface fence would
/// start one. LaTeX reads a line break as a space.
fn inline_formula(latex: &str, display: bool, out: &mut String) {
    let fence = if display || latex.contains('$') {
        "$$"
    } else {
        "$"
    };
    // A dollar beside the fence would lengthen it.
    let pad = if latex.starts_with('$') || latex.ends_with('$') {
        " "
    } else {
        ""
    };
    out.push_str(fence);
    out.push_str(pad);
    for (index, line) in latex.lines().enumerate() {
        if index > 0 {
            out.push(' ');
        }
        out.push_str(line.trim());
    }
    out.push_str(pad);
    out.push_str(fence);
}

/// `text` as Markdown blocks, each one top-level block: its paragraphs and display
/// formulas. A formula Markdown could not hold stays prose.
pub fn blocks(text: &str) -> Vec<String> {
    let pieces = math::pieces(text);
    let dollars = dollars_pair(text, &pieces);
    let mut blocks = Vec::new();
    let mut paragraph = String::new();
    let mut pieces = pieces.into_iter().peekable();
    let mut in_sentence = false;
    while let Some(piece) = pieces.next() {
        match piece {
            Piece::Text(prose) => {
                let prose = if std::mem::take(&mut in_sentence) {
                    prose.trim_start()
                } else {
                    prose
                };
                let mut parts = prose.split("\n\n");
                if let Some(first) = parts.next() {
                    escape(first, dollars, &mut paragraph);
                }
                for part in parts {
                    flush(&mut paragraph, &mut blocks);
                    escape(part.trim_start(), dollars, &mut paragraph);
                }
            }
            Piece::Math { latex, .. } if latex.contains("\n\n") => {
                escape(latex, true, &mut paragraph);
            }
            Piece::Math { latex, display } => {
                // Closing punctuation stays in the sentence: a display formula it follows
                // is laid out inline, so a line never starts with it.
                let closes = |c: char| "，。、；：！？）」』”’》〉】,.;:!?)]}".contains(c);
                in_sentence = display
                    && matches!(
                        pieces.peek(),
                        Some(Piece::Text(next)) if next.trim_start().starts_with(closes)
                    );
                if display && !in_sentence {
                    flush(&mut paragraph, &mut blocks);
                    blocks.push(format!("$$\n{latex}\n$$"));
                } else {
                    inline_formula(latex, display, &mut paragraph);
                }
            }
        }
    }
    flush(&mut paragraph, &mut blocks);
    blocks
}

fn flush(paragraph: &mut String, blocks: &mut Vec<String>) {
    let block = paragraph.trim_end();
    if !block.is_empty() {
        blocks.push(block.to_owned());
    }
    paragraph.clear();
}

/// `text` as one Markdown document.
pub fn markdown(text: &str) -> String {
    blocks(text).join("\n\n")
}

/// `text` with its lines and paragraphs run together: a space between them, except
/// beside full-width punctuation, which carries its own ("做的。移项", not "做的。 移项").
pub fn one_line(text: &str) -> String {
    let spaced = join_lines(text, |_, _| true);
    let joined = join_lines(text, needs_space);
    // The space can be what keeps a price from opening a formula: "$5。 $x$".
    if joined.contains('$') && formula_sources(&joined) != formula_sources(&spaced) {
        return spaced;
    }
    joined
}

/// The formulas in `text`, whatever their spacing.
fn formula_sources(text: &str) -> Vec<String> {
    math::pieces(text)
        .into_iter()
        .filter_map(|piece| match piece {
            Piece::Math { latex, .. } => Some(latex.split_whitespace().collect()),
            Piece::Text(_) => None,
        })
        .collect()
}

/// Whether a line that begins with `after` needs a space from the text before it.
fn needs_space(text: &str, after: char) -> bool {
    let Some(before) = text.chars().next_back() else {
        return true;
    };
    // A web address goes on until a space.
    let word = text.rsplit(char::is_whitespace).next().unwrap_or_default();
    if word.contains("://") || word.contains("www.") {
        return true;
    }
    let wide_mark = |c: char| {
        matches!(c,
            '\u{3001}'..='\u{3003}' | '\u{3008}'..='\u{3011}' | '\u{3014}'..='\u{301f}'
            | '\u{ff01}'..='\u{ff0f}' | '\u{ff1a}'..='\u{ff20}' | '\u{ff3b}'..='\u{ff40}'
            | '\u{ff5b}'..='\u{ff65}')
    };
    let wide_letter = |c: char| {
        matches!(c,
            '\u{3040}'..='\u{30ff}' | '\u{3400}'..='\u{4dbf}' | '\u{4e00}'..='\u{9fff}'
            | '\u{f900}'..='\u{faff}' | '\u{20000}'..='\u{3ffff}')
    };
    // Chinese shares these with English; the letter on the other side tells which it is.
    let shared_mark = |c: char| matches!(c, '“' | '”' | '‘' | '’' | '…' | '—');
    !(wide_mark(before)
        || wide_mark(after)
        || shared_mark(before) && wide_letter(after)
        || wide_letter(before) && shared_mark(after))
}

fn join_lines(text: &str, space: impl Fn(&str, char) -> bool) -> String {
    let mut out = String::with_capacity(text.len());
    let mut lines = text.split('\n');
    out.push_str(lines.next().unwrap_or_default());
    for line in lines {
        let line = line.trim_start();
        out.truncate(out.trim_end().len());
        // After a blank line, the next one decides.
        if line.chars().next().is_some_and(|after| space(&out, after)) {
            out.push(' ');
        }
        out.push_str(line);
    }
    out
}

/// `text` on one line, for a list item or a part of an excerpt: its formulas stay in it.
pub fn inline_markdown(text: &str) -> String {
    let flat = one_line(text);
    let pieces = math::pieces(&flat);
    let dollars = dollars_pair(&flat, &pieces);
    let mut out = String::new();
    for piece in pieces {
        match piece {
            Piece::Text(prose) => escape_inline(prose, dollars, &mut out),
            Piece::Math { latex, .. } => inline_formula(latex, false, &mut out),
        }
    }
    out
}

/// A heading or title: never a formula, always the text as written.
pub fn plain_inline_markdown(text: &str) -> String {
    let mut out = String::new();
    escape_inline(&one_line(text), true, &mut out);
    out
}

/// The formula a math node's source really is, by the note's own rule: Markdown pairs
/// any two dollars (`$5 and $10`), `math::pieces` does not.
fn formula_of(source: &str, display: bool) -> Option<Formula> {
    let [Piece::Math { latex, .. }] = math::pieces(source)[..] else {
        return None;
    };
    math::formula(latex, display)
}

/// A formula at `em`, drawn in `ink`: one SVG, or tiles when too wide for one.
fn formula_image(formula: &Formula, em: Pixels, ink: Hsla, window: &Window) -> AnyElement {
    let width = em * formula.width;
    let height = em * (formula.height + formula.depth);
    let tiles =
        ((f32::from(width) * window.scale_factor() / MAX_FORMULA_PIXELS).ceil() as usize).max(1);
    h_flex()
        .flex_none()
        .items_start()
        .children((0..tiles).map(|tile| {
            svg()
                .path(math::tile(&formula.path, tile, tiles))
                .flex_none()
                .w(width / tiles as f32)
                .h(height)
                .text_color(ink)
        }))
        .into_any_element()
}

/// A row as wide as its parent that scrolls a wider formula sideways, its scrollbar
/// shown so it never looks complete when it is not.
fn scrolling_row(id: ElementId, image: AnyElement, window: &mut Window, cx: &mut App) -> Div {
    let scroll = window
        .use_keyed_state(
            ElementId::NamedChild(Arc::new(id.clone()), "scroll".into()),
            cx,
            |_, _| ScrollHandle::new(),
        )
        .read(cx)
        .clone();
    div()
        .relative()
        .w_full()
        .min_w_0()
        .child(
            div()
                .id(id)
                .w_full()
                .flex()
                .overflow_x_scroll()
                // A vertical wheel keeps scrolling the note around it.
                .restrict_scroll_to_axis()
                .track_scroll(&scroll)
                .child(div().flex_none().mx_auto().child(image)),
        )
        .child(Scrollbar::horizontal(&scroll))
}

/// `$…$` in a sentence, or `$$…$$` where the sentence goes on after it.
struct InlineFormula {
    line_width: Arc<AtomicU32>,
}

impl MarkdownPlugin for InlineFormula {
    fn name(&self) -> &str {
        "formula"
    }

    fn parse(&self, node: &Node, cx: &MarkdownParseContext<'_>) -> Option<MarkdownNode> {
        let Node::InlineMath(math) = node else {
            return None;
        };
        let source = cx.node_source(node)?;
        let formula = formula_of(source, source.starts_with("$$"))?;
        Some(MarkdownNode::new("formula", formula).text(math.value.clone()))
    }

    fn render_inline(
        &self,
        node: &MarkdownNode,
        context: &InlineRenderContext,
        window: &mut Window,
        cx: &mut App,
    ) -> Option<InlineElement> {
        let formula = node.data::<Formula>()?;
        let em = context.font_size();
        let image = formula_image(formula, em, context.text_style().color, window);
        let line = px(self.line_width.load(Ordering::Relaxed) as f32);
        // A box as tall as the line, so a selection over it has no notches and a formula
        // without depth keeps its baseline inside the box, as `TextView` requires. The
        // text's baseline sits about 0.35 em below the middle of the line.
        let ascent = em * formula.height;
        let above = (context.line_height() / 2. + em * 0.35 - ascent).max(px(0.));
        let height = (above + em * (formula.height + formula.depth)).max(context.line_height());
        let content = if line > px(0.) && em * formula.width > line {
            // Wider than any line: it keeps its size and scrolls in a row of its own.
            let id = (
                "formula-row",
                node.source_range().map_or(0, |range| range.start),
            );
            scrolling_row(id.into(), image, window, cx)
                .w(line)
                .into_any_element()
        } else {
            image
        };
        Some(
            InlineElement::new(
                div()
                    .h(px(f32::from(height).ceil()))
                    .pt(above)
                    .child(content),
            )
            .with_baseline(above + ascent),
        )
    }
}

/// `$$…$$` on its own.
struct DisplayFormula;

impl MarkdownPlugin for DisplayFormula {
    fn is_block(&self) -> bool {
        true
    }

    fn name(&self) -> &str {
        "display-formula"
    }

    fn parse(&self, node: &Node, cx: &MarkdownParseContext<'_>) -> Option<MarkdownNode> {
        let Node::Math(math) = node else {
            return None;
        };
        let formula = math::formula(&math.value, true)?;
        let source = cx.node_source(node).unwrap_or_default();
        Some(
            MarkdownNode::new("display-formula", formula)
                .text(math.value.clone())
                .markdown(source.to_owned()),
        )
    }

    fn render(&self, node: &MarkdownNode, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let id = (
            "formula",
            node.source_range().map_or(0, |range| range.start),
        );
        let Some(formula) = node.data::<Formula>() else {
            return div().into_any_element();
        };
        let style = window.text_style();
        let em = style.font_size.to_pixels(window.rem_size());
        let image = formula_image(formula, em, style.color, window);
        scrolling_row(id.into(), image, window, cx)
            .py(rems(0.5))
            .into_any_element()
    }
}

/// What a reader paragraph draws, keyed by its image's address.
pub type RenderBlock = Arc<dyn Fn(&str, &mut Window, &mut App) -> AnyElement + Send + Sync>;

/// A paragraph that is one image: the reader draws it. Its source is real Markdown,
/// which `notes::without_image_references` removes from a copy.
struct ReaderBlock {
    render: RenderBlock,
}

impl MarkdownPlugin for ReaderBlock {
    fn is_block(&self) -> bool {
        true
    }

    fn name(&self) -> &str {
        "reader-block"
    }

    fn parse(&self, node: &Node, _: &MarkdownParseContext<'_>) -> Option<MarkdownNode> {
        let Node::Paragraph(paragraph) = node else {
            return None;
        };
        let [Node::Image(image)] = &paragraph.children[..] else {
            return None;
        };
        Some(MarkdownNode::new("reader-block", image.url.clone()))
    }

    fn render(&self, node: &MarkdownNode, window: &mut Window, cx: &mut App) -> impl IntoElement {
        match node.data::<String>() {
            Some(address) => (self.render)(address, window, cx),
            None => div().into_any_element(),
        }
    }
}

/// `[▶ 00:00](url)` as a section's heading, or `[▶](url)` after one: the control that
/// plays the source from there, one tonal pill with the time it starts at.
struct SourceLink {
    open: OpenLink,
}

/// What a 从此处观看 pill does with its address: a web page opens in the browser, a
/// local video in the reader's own way.
pub type OpenLink = Arc<dyn Fn(&str, &mut Window, &mut App) + Send + Sync>;

impl MarkdownPlugin for SourceLink {
    fn name(&self) -> &str {
        "source-link"
    }

    fn parse(&self, node: &Node, _: &MarkdownParseContext<'_>) -> Option<MarkdownNode> {
        let Node::Link(link) = node else {
            return None;
        };
        let [Node::Text(text)] = &link.children[..] else {
            return None;
        };
        let time = text.value.strip_prefix(SOURCE_LINK_LABEL)?;
        (time.is_empty() || time.starts_with(' ')).then(|| {
            MarkdownNode::new("source-link", (link.url.clone(), time.trim().to_owned()))
                .text(text.value.clone())
        })
    }

    fn render_inline(
        &self,
        node: &MarkdownNode,
        context: &InlineRenderContext,
        _: &mut Window,
        _: &mut App,
    ) -> Option<InlineElement> {
        let (url, time) = node.data::<(String, String)>()?.clone();
        let open = self.open.clone();
        let at = node.source_range().map_or(0, |range| range.start);
        let label = c2m_i18n::tr!("从此处观看");
        let label: SharedString = if time.is_empty() {
            label.into()
        } else {
            format!("{time} · {label}").into()
        };
        // Centred on the text beside it: a Latin x-height above the baseline.
        let middle =
            CONTROL_HEIGHT.to_pixels(context.rem_size()) * 0.4 + context.font_size() * 0.35;
        Some(
            InlineElement::new(
                material_button(("source-link", at), ButtonVariant::Tonal)
                    .button_size(ButtonSize::ExtraSmall)
                    .icon(crate::symbols::play_arrow())
                    .child(label)
                    .on_click(move |_, window, cx| open(&url, window, cx)),
            )
            .with_baseline(middle),
        )
    }
}

/// The plugins of note text. `line_width` is the note's text column, in pixels.
pub fn extensions(line_width: Arc<AtomicU32>) -> MarkdownExtensions {
    MarkdownExtensions::default()
        .parser_revision(1)
        .plugin(InlineFormula { line_width })
        .plugin(DisplayFormula)
}

/// The block surface a note's summary is drawn in.
pub const SUMMARY_SURFACE: &str = "summary";

/// `blocks` as one block surface named `name`: a blockquote opening with its
/// `[!name]` marker line, whose quoted blocks stay the note's text.
pub fn surface(name: &str, blocks: &str) -> String {
    let mut quoted = format!("> [!{name}]");
    for line in blocks.lines() {
        quoted.push_str(if line.is_empty() { "\n>" } else { "\n> " });
        quoted.push_str(line);
    }
    quoted
}

/// The summary's panel: the secondary container, with its title and sparkle. The title
/// is the panel's, not the note's text, so a copy or a find does not take it.
fn summary_panel(window: &mut Window, _: &mut App) -> Div {
    let compact = window.viewport_size().width < px(600.);
    let title = TypeRole::TitleSmall.scale();
    v_flex()
        .w_full()
        .min_w_0()
        .px(if compact { rem(16.) } else { rem(24.) })
        .py(rem(20.))
        .rounded(RADIUS_LARGE_INCREASED)
        .bg(color(ColorRole::SECONDARY_CONTAINER))
        .text_color(color(ColorRole::ON_SECONDARY_CONTAINER))
        .child(
            h_flex()
                .gap(rem(8.))
                .pb(rem(12.))
                .items_center()
                .child(
                    Icon::from(crate::symbols::auto_awesome())
                        .size(rem(18.))
                        .color(color(ColorRole::ON_SECONDARY_CONTAINER)),
                )
                .child(
                    accessible_text("note-summary-title", c2m_i18n::tr!("摘要"))
                        .role(Role::Heading)
                        .text_size(title.font_size)
                        .line_height(title.line_height)
                        .font_weight(FontWeight::SEMIBOLD),
                ),
        )
}

/// [`extensions`], plus what only a whole note holds.
pub fn note_extensions(
    line_width: Arc<AtomicU32>,
    render: RenderBlock,
    open: OpenLink,
) -> MarkdownExtensions {
    extensions(line_width)
        .parser_revision(5)
        .plugin(ReaderBlock { render })
        .plugin(SourceLink { open })
        .block_surface(SUMMARY_SURFACE, summary_panel)
}

/// How note text reads: the kit's type roles on the note's surface.
pub fn note_style(cx: &App) -> TextViewStyle {
    TextViewStyle::from_theme(&gpui_base::Theme::global(cx))
        .with_foreground(color(ColorRole::ON_SURFACE).into())
        .with_muted_foreground(color(ColorRole::ON_SURFACE_VARIANT).into())
        .with_link(color(ColorRole::PRIMARY).into())
        .with_selection(color(ColorRole::READING_SELECTION).into())
        .with_border(color(ColorRole::OUTLINE_VARIANT).into())
        .with_paragraph_gap(rems(1.))
        .with_heading(|level| {
            let role = match level {
                1 => TypeRole::HeadlineMedium,
                2 => TypeRole::TitleLarge,
                _ => TypeRole::TitleSmall,
            };
            let scale = role.scale();
            let style = StyleRefinement::default()
                .text_size(scale.font_size)
                .line_height(scale.line_height)
                .font_weight(FontWeight(scale.font_weight as f32));
            // A section's 从此处观看 pill heads its paragraphs with room to breathe,
            // not sitting on their first line.
            if level >= 3 {
                style.pb(rems(0.5))
            } else {
                style
            }
        })
}

/// `text`, one line, as Markdown with `marks`, byte ranges of its prose, highlighted.
/// What is a formula is decided for the whole line: a part between marks can look like one.
pub fn marked_markdown(text: &str, marks: &[Range<usize>], highlight: Rgba) -> String {
    let pieces = piece_sources(text);
    let dollars = dollars_pair(text, &math::pieces(text));
    let mut out = String::new();
    for (range, piece) in pieces {
        if let Piece::Math { latex, .. } = piece {
            inline_formula(latex, false, &mut out);
            continue;
        }
        let mut end = range.start;
        // A mark that reaches into a formula would end it.
        for mark in marks
            .iter()
            .filter(|mark| range.start <= mark.start && mark.end <= range.end)
        {
            escape_inline(&text[end..mark.start], dollars, &mut out);
            out.push_str(&format!(
                "<mark color=\"#{:06x}\">",
                u32::from(highlight) >> 8
            ));
            escape_inline(&text[mark.clone()], dollars, &mut out);
            out.push_str("</mark>");
            end = mark.end;
        }
        escape_inline(&text[end..range.end], dollars, &mut out);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::{
        blocks, formula_of, inline_markdown, markdown, marked_markdown, one_line, piece_sources,
    };

    fn source_of(text: &str) -> Vec<&str> {
        piece_sources(text)
            .iter()
            .map(|(range, _)| &text[range.clone()])
            .collect()
    }

    #[test]
    fn lines_run_together_without_a_space_beside_full_width_punctuation() {
        assert_eq!(
            one_line("计算机是怎么做的。\n\n移项整理"),
            "计算机是怎么做的。移项整理"
        );
        assert_eq!(one_line("他说“好。”\n\n“行”"), "他说“好。” “行”");
        assert_eq!(one_line("他说“好”\n移项"), "他说“好”移项");
        // Subtitles often have no punctuation: the space is then all that parts them.
        assert_eq!(one_line("讲到这里\n\n下次继续"), "讲到这里 下次继续");
        assert_eq!(
            one_line("It works.\n\n  Next, “why”\nso"),
            "It works. Next, “why” so"
        );
        assert_eq!(one_line("해요.\n\n다음"), "해요. 다음");
        assert_eq!(inline_markdown("要点。\n$x$ 是"), "要点。$x$ 是");
        assert_eq!(
            one_line("见 https://a.b/c\n（第三章）"),
            "见 https://a.b/c （第三章）"
        );
        // A price must not pair with the formula after it, nor open one itself.
        for text in [
            "一件的售价是 $5。\n\n$x$ 是数量，得到 $y$。",
            "从 $5 涨到 $6。\n\n便宜。\n\n$x$ 是数量",
            "售价 5$\n（即$x$）",
        ] {
            let spaced = text.replace("\n\n", " ").replace('\n', " ");
            assert_eq!(source_of(&one_line(text)), source_of(&spaced));
        }
    }

    #[test]
    fn formulas_keep_their_delimiters_in_the_source() {
        let text = "收益率 $r = \\frac{P_1}{P_0}$，以及\n$$\nE = mc^2\n$$\n结束";
        assert_eq!(
            source_of(text),
            vec![
                "收益率 ",
                "$r = \\frac{P_1}{P_0}$",
                "，以及\n",
                "$$\nE = mc^2\n$$",
                "\n结束"
            ]
        );
        assert_eq!(source_of("$a$$$b$$"), vec!["$a$", "$$b$$"]);
    }

    #[test]
    fn prose_stays_as_written_and_only_markup_is_escaped() {
        assert_eq!(
            markdown("snake_case and 2 * 3 * 4"),
            "snake_case and 2 * 3 * 4"
        );
        assert_eq!(
            markdown("*强调* [链接](x) `代码` <b>粗</b>"),
            "\\*强调\\* \\[链接\\](x) \\`代码\\` \\<b>粗\\</b>"
        );
        assert_eq!(markdown("# 不是标题"), "\\# 不是标题");
        assert_eq!(markdown("- 不是列表"), "\\- 不是列表");
        assert_eq!(markdown("1. 不是列表"), "1\\. 不是列表");
        assert_eq!(markdown("> 不是引用"), "\\> 不是引用");
        assert_eq!(markdown("a & b &amp; c"), "a & b \\&amp; c");
        // A line break stays one; a blank line starts a paragraph.
        assert_eq!(blocks("一\n二\n\n三"), ["一  \n二", "三"]);
    }

    #[test]
    fn dollars_that_are_no_formula_stay_prose() {
        // `math::pieces` says no formula: left as written, the plugin declines it.
        assert_eq!(markdown("$5 and $10"), "$5 and $10");
        assert!(formula_of("$5 and $", false).is_none());
        // The plugin would not: it does not see the digit after the second one.
        assert_eq!(markdown("定价 $5，$6 起。"), "定价 \\$5，\\$6 起。");
        assert_eq!(
            inline_markdown("苹果 $5。\n$12 的是梨。"),
            "苹果 \\$5。\\$12 的是梨。"
        );
        // Beside a real formula, Markdown must not pair them differently.
        assert_eq!(markdown("$5 and $10 with $x$"), "\\$5 and \\$10 with $x$");
        assert_eq!(markdown("\\$5 and $x$"), "\\$5 and $x$");
    }

    #[test]
    fn a_display_formula_is_a_block_unless_the_sentence_goes_on() {
        assert_eq!(
            blocks("如下：\n$$E = mc^2$$\n 和后文"),
            ["如下：", "$$\nE = mc^2\n$$", "和后文"]
        );
        // Closing punctuation never starts a line.
        assert_eq!(
            blocks("如下\n$$E$$\n，以及后文"),
            ["如下  \n$$E$$，以及后文"]
        );
        // A formula holding a dollar cannot use one as its fence.
        assert_eq!(blocks("设 $a\\$b$ 为"), ["设 $$a\\$b$$ 为"]);
        assert_eq!(blocks("设 $a\\$$ 为"), ["设 $$ a\\$ $$ 为"]);
    }

    #[test]
    fn a_formula_keeps_to_one_line_so_its_lines_open_no_block() {
        // A line of a formula starting a block, such as an HTML comment, would end
        // the formula and the paragraph around it.
        assert_eq!(
            blocks("设 $a\n<!-- /surface -->$ 为"),
            ["设 $a <!-- /surface -->$ 为"]
        );
        assert_eq!(
            blocks("如下\n$$a\n# b$$\n，以及"),
            ["如下  \n$$a # b$$，以及"]
        );
    }

    #[test]
    fn a_list_item_keeps_its_formula_inline() {
        assert_eq!(inline_markdown("要点 $x$\n和 $$y$$"), "要点 $x$ 和 $y$");
    }

    #[test]
    fn marks_highlight_prose_and_leave_formulas_whole() {
        let highlight = gpui::rgb(0xffe082);
        let text = "a match $match$ *b*";
        let marks = [2..7, 9..14];
        assert_eq!(
            marked_markdown(text, &marks, highlight),
            "a <mark color=\"#ffe082\">match</mark> $match$ \\*b\\*"
        );
        // Cut before the 6, "$5，$" would be a formula.
        let text = "定价 $5，$6 起。";
        let marks: Vec<_> = text.match_indices('6').map(|(at, _)| at..at + 1).collect();
        assert_eq!(
            marked_markdown(text, &marks, highlight),
            "定价 \\$5，\\$<mark color=\"#ffe082\">6</mark> 起。"
        );
    }
}
