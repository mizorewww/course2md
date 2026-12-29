//! Batch planning and high-resolution slide encoding for AI proofreading and translation.

use crate::timeline::Section;
use anyhow::{Context, Result};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use image::GenericImageView;
use image::codecs::jpeg::JpegEncoder;
use image::imageops::FilterType;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

pub const TARGET_BATCH_CHARS: usize = 2_500;
pub const MAX_BATCH_EVENTS: usize = 20;
pub const MAX_VISUAL_SLIDES_PER_BATCH: usize = 2;
pub const MAX_IMAGE_LONG_EDGE: u32 = 1440;
const JPEG_QUALITY: u8 = 85;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlannedBatch {
    pub coords: Vec<(usize, usize)>,
    pub slide_labels: Vec<(usize, usize)>,
    pub images: Vec<(usize, PathBuf)>,
}

struct BatchBuilder {
    coords: Vec<(usize, usize)>,
    slide_labels: Vec<(usize, usize)>,
    images: Vec<(usize, PathBuf)>,
    chars: usize,
}

impl BatchBuilder {
    fn new() -> Self {
        Self {
            coords: Vec::new(),
            slide_labels: Vec::new(),
            images: Vec::new(),
            chars: 0,
        }
    }

    fn is_empty(&self) -> bool {
        self.coords.is_empty()
    }

    fn would_overflow(&self, next_chars: usize) -> bool {
        self.coords.len() >= MAX_BATCH_EVENTS
            || self.chars.saturating_add(next_chars) > TARGET_BATCH_CHARS
    }

    fn push_event(&mut self, coord: (usize, usize), chars: usize) {
        self.coords.push(coord);
        self.chars = self.chars.saturating_add(chars);
    }

    fn attach_slide(&mut self, slide_number: usize, image_path: PathBuf) {
        self.slide_labels.push((self.coords.len(), slide_number));
        self.images.push((slide_number, image_path));
    }

    fn flush(&mut self, out: &mut Vec<PlannedBatch>) {
        if self.coords.is_empty() {
            return;
        }
        out.push(PlannedBatch {
            coords: std::mem::take(&mut self.coords),
            slide_labels: std::mem::take(&mut self.slide_labels),
            images: std::mem::take(&mut self.images),
        });
        self.chars = 0;
    }
}

pub fn plan_proofread_batches(
    sections: &[Section],
    frames_root: &Path,
    visual_sections: &BTreeSet<usize>,
) -> Vec<PlannedBatch> {
    let mut batches = Vec::new();
    let mut current = BatchBuilder::new();

    for (sec_idx, section) in sections.iter().enumerate() {
        if section.speech.is_empty() {
            continue;
        }
        let is_visual = visual_sections.contains(&sec_idx) && !section.image.is_empty();
        if !is_visual {
            for (event_idx, event) in section.speech.iter().enumerate() {
                let len = event.text.chars().count();
                if !current.is_empty() && current.would_overflow(len) {
                    current.flush(&mut batches);
                }
                current.push_event((sec_idx, event_idx), len);
            }
            continue;
        }

        let slide_number = sec_idx + 1;
        let image_path = frames_root.join(&section.image);
        if current.images.len() >= MAX_VISUAL_SLIDES_PER_BATCH {
            current.flush(&mut batches);
        }
        let first_len = section.speech[0].text.chars().count();
        if !current.is_empty() && current.would_overflow(first_len) {
            current.flush(&mut batches);
        }
        current.attach_slide(slide_number, image_path.clone());

        for (event_idx, event) in section.speech.iter().enumerate() {
            let len = event.text.chars().count();
            if !current.is_empty() && current.would_overflow(len) {
                current.flush(&mut batches);
                current.attach_slide(slide_number, image_path.clone());
            }
            current.push_event((sec_idx, event_idx), len);
        }
    }

    current.flush(&mut batches);
    batches
}

pub fn plan_translate_batches(sections: &[Section]) -> Vec<PlannedBatch> {
    let mut batches = Vec::new();
    let mut current = BatchBuilder::new();

    for (sec_idx, section) in sections.iter().enumerate() {
        for (event_idx, event) in section.speech.iter().enumerate() {
            if event.text.trim().is_empty() || event.translation.is_some() {
                continue;
            }
            let len = event.text.chars().count();
            if !current.is_empty() && current.would_overflow(len) {
                current.flush(&mut batches);
            }
            current.push_event((sec_idx, event_idx), len);
        }
    }

    current.flush(&mut batches);
    batches
}

pub fn encode_high_res_slide(path: &Path) -> Result<String> {
    let bytes = std::fs::read(path)
        .with_context(|| format!("failed to read slide image {}", path.display()))?;
    let Ok(img) = image::load_from_memory(&bytes) else {
        return Ok(STANDARD.encode(&bytes));
    };
    let (w, h) = img.dimensions();
    if w <= MAX_IMAGE_LONG_EDGE && h <= MAX_IMAGE_LONG_EDGE && bytes.starts_with(&[0xFF, 0xD8]) {
        return Ok(STANDARD.encode(&bytes));
    }
    let resized = if w > MAX_IMAGE_LONG_EDGE || h > MAX_IMAGE_LONG_EDGE {
        img.resize(
            MAX_IMAGE_LONG_EDGE,
            MAX_IMAGE_LONG_EDGE,
            FilterType::Lanczos3,
        )
    } else {
        img
    };
    let rgb = resized.to_rgb8();
    let mut buf = Vec::new();
    let mut encoder = JpegEncoder::new_with_quality(&mut buf, JPEG_QUALITY);
    encoder
        .encode_image(&rgb)
        .with_context(|| format!("failed to encode slide image {}", path.display()))?;
    Ok(STANDARD.encode(&buf))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::timeline::TranscriptEvent;
    use image::{ImageFormat, Rgb, RgbImage};
    use tempfile::tempdir;

    fn event(text: &str) -> TranscriptEvent {
        TranscriptEvent {
            start: 0.0,
            end: 1.0,
            text: text.to_owned(),
            raw: None,
            translation: None,
        }
    }

    fn translated_event(text: &str, translation: &str) -> TranscriptEvent {
        TranscriptEvent {
            start: 0.0,
            end: 1.0,
            text: text.to_owned(),
            raw: None,
            translation: Some(translation.to_owned()),
        }
    }

    fn section(image: &str, speech: Vec<TranscriptEvent>) -> Section {
        Section {
            t: 0.0,
            end: 10.0,
            image: image.to_owned(),
            speech,
        }
    }

    #[test]
    fn proofread_packs_text_sections_across_boundaries() {
        let oversized = "x".repeat(TARGET_BATCH_CHARS + 50);
        let sections = vec![
            section("s1.jpg", vec![event("hello"), event("world")]),
            section("s2.jpg", vec![]),
            section("s3.jpg", vec![event("next")]),
            section("s4.jpg", vec![event(&oversized), event("tail")]),
        ];

        let batches = plan_proofread_batches(&sections, Path::new("/frames"), &BTreeSet::new());

        assert_eq!(batches.len(), 3);
        assert_eq!(batches[0].coords, vec![(0, 0), (0, 1), (2, 0)]);
        assert!(batches[0].slide_labels.is_empty());
        assert!(batches[0].images.is_empty());

        assert_eq!(batches[1].coords, vec![(3, 0)]);
        assert_eq!(batches[2].coords, vec![(3, 1)]);
    }

    #[test]
    fn proofread_respects_max_batch_events_for_text() {
        let speech = (0..(MAX_BATCH_EVENTS + 5))
            .map(|i| event(&format!("line {i}")))
            .collect();
        let sections = vec![section("s1.jpg", speech)];

        let batches = plan_proofread_batches(&sections, Path::new("/frames"), &BTreeSet::new());

        assert_eq!(batches.len(), 2);
        assert_eq!(batches[0].coords.len(), MAX_BATCH_EVENTS);
        assert_eq!(batches[1].coords.len(), 5);
    }

    #[test]
    fn proofread_batches_visual_sections_with_slide_limit_and_continuation() {
        let root = Path::new("/frames");
        let chunk = "a".repeat(1_500);
        let sections = vec![
            section("s1.jpg", vec![event("intro")]),
            section("s2.jpg", vec![event("slide two a"), event("slide two b")]),
            section("s3.jpg", vec![event("slide three")]),
            section("s4.jpg", vec![event("slide four")]),
            section("s5.jpg", vec![event(&chunk), event(&chunk), event(&chunk)]),
            section("", vec![event("no image")]),
        ];
        let visual: BTreeSet<usize> = [1, 2, 3, 4, 5].into_iter().collect();

        let batches = plan_proofread_batches(&sections, root, &visual);

        assert_eq!(
            batches,
            vec![
                PlannedBatch {
                    coords: vec![(0, 0), (1, 0), (1, 1), (2, 0)],
                    slide_labels: vec![(1, 2), (3, 3)],
                    images: vec![(2, root.join("s2.jpg")), (3, root.join("s3.jpg"))],
                },
                PlannedBatch {
                    coords: vec![(3, 0), (4, 0)],
                    slide_labels: vec![(0, 4), (1, 5)],
                    images: vec![(4, root.join("s4.jpg")), (5, root.join("s5.jpg"))],
                },
                PlannedBatch {
                    coords: vec![(4, 1)],
                    slide_labels: vec![(0, 5)],
                    images: vec![(5, root.join("s5.jpg"))],
                },
                PlannedBatch {
                    coords: vec![(4, 2), (5, 0)],
                    slide_labels: vec![(0, 5)],
                    images: vec![(5, root.join("s5.jpg"))],
                },
            ]
        );
    }

    #[test]
    fn translate_skips_empty_and_already_translated_events() {
        let half = "t".repeat(TARGET_BATCH_CHARS / 2);
        let sections = vec![
            section(
                "s1.jpg",
                vec![
                    event("   "),
                    translated_event("already done", "done"),
                    event(&half),
                ],
            ),
            section(
                "s2.jpg",
                vec![event(&half), event(""), event("overflow into batch two")],
            ),
        ];

        let batches = plan_translate_batches(&sections);

        assert_eq!(
            batches,
            vec![
                PlannedBatch {
                    coords: vec![(0, 2), (1, 0)],
                    slide_labels: vec![],
                    images: vec![],
                },
                PlannedBatch {
                    coords: vec![(1, 2)],
                    slide_labels: vec![],
                    images: vec![],
                },
            ]
        );
    }

    #[test]
    fn encode_high_res_slide_passes_through_small_jpeg() {
        let dir = tempdir().expect("tempdir");
        let path = dir.path().join("small.jpg");
        let img = RgbImage::from_pixel(320, 180, Rgb([40, 120, 200]));
        img.save_with_format(&path, ImageFormat::Jpeg)
            .expect("save jpeg");
        let raw = std::fs::read(&path).expect("read jpeg");

        let encoded = encode_high_res_slide(&path).expect("encode small jpeg");
        let decoded = STANDARD.decode(encoded).expect("decode base64");

        assert_eq!(decoded, raw);
    }

    #[test]
    fn encode_high_res_slide_downscales_large_image_preserving_aspect_ratio() {
        let dir = tempdir().expect("tempdir");
        let path = dir.path().join("large.png");
        let img = RgbImage::from_pixel(2880, 1620, Rgb([20, 80, 160]));
        img.save_with_format(&path, ImageFormat::Png)
            .expect("save png");

        let encoded = encode_high_res_slide(&path).expect("encode large image");
        let decoded = STANDARD.decode(encoded).expect("decode base64");
        assert!(decoded.starts_with(&[0xFF, 0xD8]));

        let out_img = image::load_from_memory(&decoded).expect("decode output jpeg");
        assert_eq!(out_img.dimensions(), (1440, 810));
    }

    #[test]
    fn encode_high_res_slide_falls_back_on_synthetic_bytes() {
        let dir = tempdir().expect("tempdir");
        let path = dir.path().join("synthetic.jpg");
        let synthetic = b"not-a-real-image-payload";
        std::fs::write(&path, synthetic).expect("write synthetic bytes");

        let encoded = encode_high_res_slide(&path).expect("encode fallback");

        assert_eq!(encoded, STANDARD.encode(synthetic));
    }
}
