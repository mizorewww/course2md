//! Hashline line-anchored plain-text protocol for LLM proofreading and translation.

use std::collections::{BTreeSet, HashMap};

use sha2::{Digest, Sha256};

/// Sentinel reply returned when proofreading requires no edits.
pub const NO_CHANGES: &str = "NO_CHANGES";

/// Parsed result of a sparse proofreading reply.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ProofreadReply {
    NoChanges,
    Edits {
        valid: Vec<(usize, String)>,
        invalid_ids: Vec<usize>,
        truncated_from: Option<usize>,
    },
}

/// Parsed result of a translation reply.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TranslationReply {
    pub valid: Vec<(usize, String)>,
    pub complete: bool,
}

struct Record<'a> {
    id: usize,
    hash: &'a str,
    text: String,
}

/// Replaces line breaks with single spaces and trims outer whitespace.
pub fn normalize_input(text: &str) -> String {
    text.replace("\r\n", " ")
        .replace(['\r', '\n'], " ")
        .trim()
        .to_owned()
}

/// Computes the 2-character lowercase hex prefix of the SHA-256 digest of trimmed text.
pub fn line_hash(text: &str) -> String {
    let digest = Sha256::digest(text.trim().as_bytes());
    format!("{:02x}", digest[0])
}

/// Formats indexed items with 2-hex hashes and optional 1-based slide section headers.
pub fn format_lines(items: &[&str], slide_labels: &[(usize, usize)]) -> String {
    let mut labels_by_offset: HashMap<usize, Vec<usize>> = HashMap::new();
    for &(offset, slide_number) in slide_labels {
        labels_by_offset
            .entry(offset)
            .or_default()
            .push(slide_number);
    }

    let mut lines = Vec::with_capacity(items.len() + slide_labels.len());
    for (i, item) in items.iter().enumerate() {
        if let Some(slides) = labels_by_offset.get(&i) {
            for &slide_number in slides {
                lines.push(format!("### Slide {slide_number}"));
            }
        }
        let normalized = normalize_input(item);
        let hash = line_hash(&normalized);
        lines.push(format!("{}#{hash}|{normalized}", i + 1));
    }

    lines.join("\n")
}

/// Parses a proofreading reply into either `NoChanges` or validated sparse edits.
pub fn parse_proofread(content: &str, items: &[&str], truncated: bool) -> Option<ProofreadReply> {
    let stripped = strip_code_fence(content);
    if !truncated && stripped.trim().eq_ignore_ascii_case(NO_CHANGES) {
        return Some(ProofreadReply::NoChanges);
    }

    let mut records = scan_records(stripped);
    if records.is_empty() {
        return None;
    }

    let popped_id = if truncated {
        let popped = records.pop()?;
        if records.is_empty() {
            return None;
        }
        Some(popped.id)
    } else {
        None
    };

    let counts = count_in_range_indices(&records, items.len());
    let mut valid = Vec::new();
    let mut invalid_set = BTreeSet::new();

    for rec in records {
        if !(1..=items.len()).contains(&rec.id) {
            continue;
        }
        let idx = rec.id - 1;
        if counts[&idx] > 1 {
            invalid_set.insert(idx);
            continue;
        }
        let expected = line_hash(&normalize_input(items[idx]));
        if !rec.hash.eq_ignore_ascii_case(&expected) {
            invalid_set.insert(idx);
            continue;
        }
        valid.push((idx, rec.text.trim().to_owned()));
    }

    if valid.is_empty() {
        return None;
    }

    let truncated_from = popped_id.map(|id| {
        if (1..=items.len()).contains(&id) {
            id - 1
        } else {
            let max_kept = valid.iter().map(|(idx, _)| *idx).max().unwrap_or(0);
            (max_kept + 1).min(items.len())
        }
    });

    Some(ProofreadReply::Edits {
        valid,
        invalid_ids: invalid_set.into_iter().collect(),
        truncated_from,
    })
}

/// Parses a translation reply into validated non-empty line translations.
pub fn parse_translation(
    content: &str,
    items: &[&str],
    truncated: bool,
) -> Option<TranslationReply> {
    let stripped = strip_code_fence(content);
    let mut records = scan_records(stripped);
    if records.is_empty() {
        return None;
    }

    if truncated {
        records.pop()?;
        if records.is_empty() {
            return None;
        }
    }

    let counts = count_in_range_indices(&records, items.len());
    let mut valid = Vec::new();

    for rec in records {
        if !(1..=items.len()).contains(&rec.id) {
            continue;
        }
        let idx = rec.id - 1;
        if counts[&idx] > 1 {
            continue;
        }
        let expected = line_hash(&normalize_input(items[idx]));
        if !rec.hash.eq_ignore_ascii_case(&expected) {
            continue;
        }
        let trimmed = rec.text.trim();
        if trimmed.is_empty() {
            continue;
        }
        valid.push((idx, trimmed.to_owned()));
    }

    if valid.is_empty() {
        return None;
    }

    let complete = !truncated && valid.len() == items.len();
    Some(TranslationReply { valid, complete })
}

fn strip_code_fence(content: &str) -> &str {
    let trimmed = content.trim();
    if !trimmed.starts_with("```") {
        return trimmed;
    }
    let Some(first_nl) = trimmed.find('\n') else {
        return "";
    };
    let after_open = &trimmed[first_nl + 1..];
    let body = after_open.trim_end();
    if let Some(last_nl) = body.rfind('\n') {
        if body[last_nl + 1..].trim() == "```" {
            return body[..last_nl].trim_end_matches('\r');
        }
    } else if body.trim() == "```" {
        return "";
    }
    after_open
}

fn parse_record_header(line: &str) -> Option<(usize, &str, &str)> {
    let rest = line.trim_start();
    let hash_pos = rest.find('#')?;
    let id_str = &rest[..hash_pos];
    if id_str.is_empty() || !id_str.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let after_hash = &rest[hash_pos + 1..];
    if after_hash.len() < 3 {
        return None;
    }
    let bytes = after_hash.as_bytes();
    if !bytes[0].is_ascii_hexdigit() || !bytes[1].is_ascii_hexdigit() || bytes[2] != b'|' {
        return None;
    }
    let id = id_str.parse::<usize>().unwrap_or(usize::MAX);
    Some((id, &after_hash[..2], &after_hash[3..]))
}

fn scan_records(body: &str) -> Vec<Record<'_>> {
    let mut records: Vec<Record<'_>> = Vec::new();
    for line in body.lines() {
        if let Some((id, hash, text)) = parse_record_header(line) {
            records.push(Record {
                id,
                hash,
                text: text.to_owned(),
            });
        } else if line.trim() != "```"
            && let Some(active) = records.last_mut()
        {
            active.text.push('\n');
            active.text.push_str(line);
        }
    }
    records
}

fn count_in_range_indices(records: &[Record<'_>], item_count: usize) -> HashMap<usize, usize> {
    let mut counts = HashMap::new();
    for rec in records {
        if (1..=item_count).contains(&rec.id) {
            *counts.entry(rec.id - 1).or_insert(0) += 1;
        }
    }
    counts
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tag(items: &[&str], idx: usize) -> String {
        format!("{}#{}", idx + 1, line_hash(&normalize_input(items[idx])))
    }

    #[test]
    fn line_hash_matches_sha256_first_byte_of_trimmed_input() {
        assert_eq!(line_hash("hello"), "2c");
        assert_eq!(line_hash("  hello \t\n"), "2c");
        assert_eq!(normalize_input("  a\r\nb\rc\nd  "), "a b c d");
    }

    #[test]
    fn format_lines_inserts_slide_labels_and_normalizes_newlines() {
        let items = ["  first\r\nline  ", "second\nline\rhere", "third"];
        let formatted = format_lines(&items, &[(0, 1), (2, 2)]);

        let h0 = line_hash("first line");
        let h1 = line_hash("second line here");
        let h2 = line_hash("third");

        assert_eq!(
            formatted,
            format!(
                "### Slide 1\n1#{h0}|first line\n2#{h1}|second line here\n### Slide 2\n3#{h2}|third"
            )
        );
        assert_eq!(format_lines(&[], &[(0, 1)]), "");
    }

    #[test]
    fn parse_proofread_handles_no_changes_plain_and_fenced() {
        let items = ["Hello world"];
        assert_eq!(
            parse_proofread("NO_CHANGES", &items, false),
            Some(ProofreadReply::NoChanges)
        );
        assert_eq!(
            parse_proofread("  no_changes \n", &items, false),
            Some(ProofreadReply::NoChanges)
        );
        assert_eq!(
            parse_proofread("```text\nNO_CHANGES\n```", &items, false),
            Some(ProofreadReply::NoChanges)
        );
        assert_eq!(parse_proofread("NO_CHANGES", &items, true), None);
    }

    #[test]
    fn parse_proofread_handles_sparse_edits_and_filler_deletion() {
        let items = ["um first sentence", "uh filler", "third\r\nline"];
        let reply = format!(
            "{}|First sentence.\n{}|\n{}|Third line.",
            tag(&items, 0),
            tag(&items, 1),
            tag(&items, 2).to_uppercase()
        );

        assert_eq!(
            parse_proofread(&reply, &items, false),
            Some(ProofreadReply::Edits {
                valid: vec![
                    (0, "First sentence.".to_owned()),
                    (1, String::new()),
                    (2, "Third line.".to_owned()),
                ],
                invalid_ids: vec![],
                truncated_from: None,
            })
        );
    }

    #[test]
    fn parse_proofread_preserves_multiline_latex_without_escaping() {
        let items = ["ratio formula", "next sentence"];
        let reply = format!(
            "```\n{}|The ratio is:\n$$\n\\frac{{a}}{{b}}\n$$\n{}|Next sentence.\n```",
            tag(&items, 0),
            tag(&items, 1)
        );

        assert_eq!(
            parse_proofread(&reply, &items, false),
            Some(ProofreadReply::Edits {
                valid: vec![
                    (0, "The ratio is:\n$$\n\\frac{a}{b}\n$$".to_owned()),
                    (1, "Next sentence.".to_owned()),
                ],
                invalid_ids: vec![],
                truncated_from: None,
            })
        );

        let preamble_reply = format!(
            "Here are the edits:\n```\n  {}|The ratio is:\n$$\n\\frac{{a}}{{b}}\n$$\n```",
            tag(&items, 0),
        );
        assert_eq!(
            parse_proofread(&preamble_reply, &items, false),
            Some(ProofreadReply::Edits {
                valid: vec![(0, "The ratio is:\n$$\n\\frac{a}{b}\n$$".to_owned())],
                invalid_ids: vec![],
                truncated_from: None,
            })
        );
    }

    #[test]
    fn parse_proofread_rejects_hash_mismatch_duplicates_and_out_of_range() {
        let items = ["alpha", "beta", "gamma", "delta"];
        let wrong_hash = |s: &str| if line_hash(s) == "00" { "ff" } else { "00" };
        let bad_beta = wrong_hash("beta");
        let bad_delta = wrong_hash("delta");
        let reply = format!(
            "0#aa|zero\n\
             {}|Alpha.\n\
             2#{bad_beta}|Bad hash.\n\
             {}|Gamma first.\n\
             {}|Gamma duplicate.\n\
             4#{bad_delta}|Delta bad.\n\
             {}|Delta good.\n\
             99#bb|too high",
            tag(&items, 0),
            tag(&items, 2),
            tag(&items, 2),
            tag(&items, 3),
        );

        assert_eq!(
            parse_proofread(&reply, &items, false),
            Some(ProofreadReply::Edits {
                valid: vec![(0, "Alpha.".to_owned())],
                invalid_ids: vec![1, 2, 3],
                truncated_from: None,
            })
        );

        let only_bad = format!("2#{bad_beta}|Bad hash.");
        assert_eq!(parse_proofread(&only_bad, &items, false), None);
    }

    #[test]
    fn parse_proofread_drops_final_partial_record_when_truncated() {
        let items = ["one", "two", "three", "four"];
        let reply = format!(
            "```\n{}|One.\n{}|Three.\n{}|Fou",
            tag(&items, 0),
            tag(&items, 2),
            tag(&items, 3),
        );

        assert_eq!(
            parse_proofread(&reply, &items, true),
            Some(ProofreadReply::Edits {
                valid: vec![(0, "One.".to_owned()), (2, "Three.".to_owned())],
                invalid_ids: vec![],
                truncated_from: Some(3),
            })
        );

        let fallback_reply = format!(
            "{}|One.\n{}|Two.\n99#aa|partial",
            tag(&items, 0),
            tag(&items, 1)
        );
        assert_eq!(
            parse_proofread(&fallback_reply, &items, true),
            Some(ProofreadReply::Edits {
                valid: vec![(0, "One.".to_owned()), (1, "Two.".to_owned())],
                invalid_ids: vec![],
                truncated_from: Some(2),
            })
        );

        let clamped_reply = format!("{}|Four.\n0#aa|partial", tag(&items, 3));
        assert_eq!(
            parse_proofread(&clamped_reply, &items, true),
            Some(ProofreadReply::Edits {
                valid: vec![(3, "Four.".to_owned())],
                invalid_ids: vec![],
                truncated_from: Some(4),
            })
        );

        let single_truncated = format!("{}|On", tag(&items, 0));
        assert_eq!(parse_proofread(&single_truncated, &items, true), None);
    }

    #[test]
    fn parse_translation_handles_complete_partial_and_truncated_replies() {
        let items = ["First line", "Second\nline", "Third line"];

        let complete_reply = format!(
            "```markdown\n{}|第一行\n{}|第二行\n{}|第三行\n```",
            tag(&items, 0),
            tag(&items, 1),
            tag(&items, 2),
        );
        assert_eq!(
            parse_translation(&complete_reply, &items, false),
            Some(TranslationReply {
                valid: vec![
                    (0, "第一行".to_owned()),
                    (1, "第二行".to_owned()),
                    (2, "第三行".to_owned()),
                ],
                complete: true,
            })
        );

        let partial_reply = format!(
            "{}|第一行\n{}|   \n{}|第三行",
            tag(&items, 0),
            tag(&items, 1),
            tag(&items, 2),
        );
        assert_eq!(
            parse_translation(&partial_reply, &items, false),
            Some(TranslationReply {
                valid: vec![(0, "第一行".to_owned()), (2, "第三行".to_owned())],
                complete: false,
            })
        );

        let truncated_reply = format!(
            "{}|第一行\n{}|第二行\n{}|第",
            tag(&items, 0),
            tag(&items, 1),
            tag(&items, 2),
        );
        assert_eq!(
            parse_translation(&truncated_reply, &items, true),
            Some(TranslationReply {
                valid: vec![(0, "第一行".to_owned()), (1, "第二行".to_owned())],
                complete: false,
            })
        );

        let duplicate_reply = format!("{}|一\n{}|二", tag(&items, 0), tag(&items, 0));
        assert_eq!(parse_translation(&duplicate_reply, &items, false), None);
    }
}
