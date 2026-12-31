//! Screenshots that show nothing: the black picture of a cut or a fade, which the
//! detector takes for a slide like any other change of picture.

use crate::dispatch::TaskControl;
use crate::timeline::FrameEvent;
use anyhow::{Context, Result};
use image::{GrayImage, imageops::FilterType};
use slide_detect::Roi;
use std::path::Path;

/// Luma at or below this is black: compression noise and a fade's last steps stay
/// under it.
const BLACK: u8 = 32;
/// A black picture may have this share of brighter pixels. A dark terminal showing one
/// short command has several times more.
const BRIGHT_SHARE: f64 = 0.0002;
/// Pictures are compared as the detector compares them, at its width.
const COMPARE_WIDTH: u32 = 640;
/// Images read at once.
const LANES: usize = 4;

fn is_black(image: &GrayImage) -> bool {
    let bright = image.as_raw().iter().filter(|luma| **luma > BLACK).count();
    bright as f64 <= image.as_raw().len() as f64 * BRIGHT_SHARE
}

fn read(path: &Path) -> Result<GrayImage> {
    let image = image::open(path)
        .with_context(|| format!("read {}", path.display()))?
        .to_luma8();
    Ok(image)
}

/// The part of the picture the detector watches, at its size.
fn watched(image: &GrayImage, roi: Option<Roi>) -> GrayImage {
    let height = (u64::from(image.height()) * u64::from(COMPARE_WIDTH)
        / u64::from(image.width().max(1))) as u32;
    let small = image::imageops::resize(
        image,
        COMPARE_WIDTH,
        (height & !1).max(2),
        FilterType::Triangle,
    );
    let Some(roi) = roi else { return small };
    let (x1, y1, x2, y2) = roi.pixels(small.width(), small.height());
    image::imageops::crop_imm(&small, x1, y1, x2 - x1, y2 - y1).to_image()
}

fn same_picture(a: &GrayImage, b: &GrayImage, similarity: f64) -> bool {
    image_compare::gray_similarity_structure(&image_compare::Algorithm::MSSIMSimple, a, b)
        .is_ok_and(|compared| compared.score >= similarity)
}

/// `frames` without the black ones, whose text then joins the picture before them. A
/// picture that only comes back after the black (a fade out and in) is not taken a
/// second time. A video that is black throughout keeps its frames: they are all it has.
pub(crate) fn without_black(
    frames: Vec<FrameEvent>,
    dir: &Path,
    similarity: f64,
    roi: Option<Roi>,
    control: &TaskControl,
) -> Result<Vec<FrameEvent>> {
    let black = crate::pool::map_pool(frames.iter().collect(), LANES, control, |frame| {
        // An image that cannot be read is not known to be black.
        Ok(read(&dir.join(&frame.image)).is_ok_and(|image| is_black(&image)))
    })?;
    if !black.contains(&true) || !black.contains(&false) {
        return Ok(frames);
    }
    let mut kept: Vec<FrameEvent> = Vec::with_capacity(frames.len());
    let mut after_black = false;
    let mut dropped = 0;
    for (frame, black) in frames.into_iter().zip(black) {
        let repeats = || {
            let before = kept.last()?;
            let picture =
                |frame: &FrameEvent| Some(watched(&read(&dir.join(&frame.image)).ok()?, roi));
            Some(same_picture(
                &picture(before)?,
                &picture(&frame)?,
                similarity,
            ))
        };
        if black || (after_black && repeats() == Some(true)) {
            after_black = true;
            dropped += 1;
            let _ = std::fs::remove_file(dir.join(&frame.image));
            continue;
        }
        after_black = false;
        kept.push(frame);
    }
    tracing::info!(dropped, kept = kept.len(), "black screenshots left out");
    Ok(kept)
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Luma;

    fn page(seed: u32) -> GrayImage {
        GrayImage::from_fn(1280, 720, |x, y| {
            Luma([(((x / 80) * seed) ^ ((y / 60) * (seed + 3))).wrapping_mul(37) as u8 | 64])
        })
    }

    fn black() -> GrayImage {
        GrayImage::from_fn(1280, 720, |x, y| Luma([((x * 7 + y * 13) % 20) as u8]))
    }

    /// Runs the filter over `images`, one every 10 s; returns the times kept.
    fn kept(images: &[GrayImage]) -> Vec<f64> {
        let dir = tempfile::tempdir().unwrap();
        let frames = images
            .iter()
            .enumerate()
            .map(|(index, image)| {
                let name = format!("slide_{index}.jpg");
                image.save(dir.path().join(&name)).unwrap();
                FrameEvent {
                    t: index as f64 * 10.0,
                    image: name,
                }
            })
            .collect();
        let kept = without_black(frames, dir.path(), 0.9, None, &TaskControl::default()).unwrap();
        for frame in &kept {
            assert!(dir.path().join(&frame.image).is_file());
        }
        kept.into_iter().map(|frame| frame.t).collect()
    }

    #[test]
    fn black_pictures_are_left_out_wherever_they_are() {
        assert_eq!(
            kept(&[black(), page(1), black(), page(5), black()]),
            [10.0, 30.0]
        );
    }

    #[test]
    fn a_picture_that_returns_after_black_is_taken_once() {
        assert_eq!(
            kept(&[page(1), black(), page(1), page(5), page(1)]),
            [0.0, 30.0, 40.0]
        );
    }

    #[test]
    fn a_video_that_is_black_throughout_keeps_its_pictures() {
        assert_eq!(kept(&[black(), black()]), [0.0, 10.0]);
    }

    #[test]
    fn a_terminal_with_one_short_command_is_not_black() {
        let mut terminal = black();
        // "$ git status" at 20 px: some 650 lit pixels on 1280 by 720.
        for (x, y, pixel) in terminal.enumerate_pixels_mut() {
            if (20..150).contains(&x) && (20..35).contains(&y) && x % 3 == 0 {
                *pixel = Luma([200]);
            }
        }
        assert_eq!(kept(&[page(1), terminal]), [0.0, 10.0]);
    }

    #[test]
    fn a_dark_slide_with_one_line_of_text_is_not_black() {
        let mut slide = black();
        // About 20 characters, 12 by 24 pixels with a third of them inked.
        for (x, y, pixel) in slide.enumerate_pixels_mut() {
            if (400..640).contains(&x) && (340..364).contains(&y) && x % 3 == 0 {
                *pixel = Luma([230]);
            }
        }
        assert!(!is_black(&slide));
        assert_eq!(kept(&[page(1), slide]), [0.0, 10.0]);
    }
}
