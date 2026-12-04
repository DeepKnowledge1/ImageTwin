use crate::{
    excluded_path, image_dimensions, open_image, supported, Exclusions, Group, Item, Report,
    ScanControl, Snapshot,
};
use image::{imageops::FilterType, DynamicImage};
use std::{collections::HashSet, io::Cursor, path::PathBuf, sync::atomic::Ordering};
use tract_onnx::prelude::*;
use walkdir::WalkDir;

const SIDE: usize = 416;
const ANCHORS: usize = 3549;
const FIELDS: usize = 85;
const PERSON_THRESHOLD: f32 = 0.15;
pub const NO_PERSON: &str = "No person detected";

#[cfg(imagetwin_people_model)]
const MODEL: Option<&[u8]> = Some(include_bytes!("../assets/yolox_tiny.onnx"));
#[cfg(not(imagetwin_people_model))]
const MODEL: Option<&[u8]> = None;

fn input(image: &DynamicImage) -> TractResult<Tensor> {
    let resized = image
        .resize(SIDE as u32, SIDE as u32, FilterType::Triangle)
        .to_rgb8();
    let plane_size = SIDE * SIDE;
    let mut data = vec![114.0_f32; 3 * plane_size];
    for (x, y, pixel) in resized.enumerate_pixels() {
        let index = y as usize * SIDE + x as usize;
        data[index] = f32::from(pixel[2]);
        data[plane_size + index] = f32::from(pixel[1]);
        data[2 * plane_size + index] = f32::from(pixel[0]);
    }
    Tensor::from_shape(&[1, 3, SIDE, SIDE], &data)
}

fn yolo26_input(image: &DynamicImage) -> TractResult<Tensor> {
    let resized = image
        .resize(SIDE as u32, SIDE as u32, FilterType::Triangle)
        .to_rgb8();
    let left = (SIDE - resized.width() as usize) / 2;
    let top = (SIDE - resized.height() as usize) / 2;
    let plane = SIDE * SIDE;
    let mut data = vec![114.0_f32 / 255.0; 3 * plane];
    for (x, y, pixel) in resized.enumerate_pixels() {
        let index = (top + y as usize) * SIDE + left + x as usize;
        for channel in 0..3 {
            data[channel * plane + index] = f32::from(pixel[channel]) / 255.0;
        }
    }
    Tensor::from_shape(&[1, 3, SIDE, SIDE], &data)
}

fn yolo26_person_detected(shape: &[usize], scores: &[f32]) -> TractResult<bool> {
    if shape != [1, 300, 6] || scores.len() != 300 * 6 {
        return Err(TractError::msg(format!(
            "Expected YOLO26n end-to-end output [1, 300, 6], got {shape:?}"
        )));
    }
    let mut detected = false;
    for row in scores.as_chunks::<6>().0 {
        let (confidence, class) = (row[4], row[5]);
        if !(0.0..=1.0).contains(&confidence)
            || !(0.0..80.0).contains(&class)
            || class.fract() != 0.0
        {
            return Err(TractError::msg("Invalid YOLO26n confidence or COCO class"));
        }
        detected |= class == 0.0 && confidence >= PERSON_THRESHOLD;
    }
    Ok(detected)
}

fn person_detected(shape: &[usize], scores: &[f32]) -> TractResult<bool> {
    if shape != [1, ANCHORS, FIELDS] || scores.len() != ANCHORS * FIELDS {
        return Err(TractError::msg(format!(
            "Unexpected YOLOX output shape: {shape:?}"
        )));
    }
    let mut detected = false;
    for anchor in scores.as_chunks::<FIELDS>().0 {
        let (objectness, person) = (anchor[4], anchor[5]);
        if !(-1e-6..=1.000001).contains(&objectness) || !(-1e-6..=1.000001).contains(&person) {
            return Err(TractError::msg(format!(
                "Invalid YOLOX confidence: {objectness}, {person}"
            )));
        }
        detected |= objectness.clamp(0.0, 1.0) * person.clamp(0.0, 1.0) >= PERSON_THRESHOLD;
    }
    Ok(detected)
}

pub fn scan_without_people(
    roots: &[PathBuf],
    exclusions: Exclusions,
    control: &ScanControl,
) -> Result<Report, String> {
    let external_model = std::env::var_os("IMAGETWIN_YOLO26_MODEL").map(PathBuf::from);
    scan_with_model(roots, exclusions, control, external_model.as_deref())
}

fn scan_with_model(
    roots: &[PathBuf],
    exclusions: Exclusions,
    control: &ScanControl,
    external_model: Option<&std::path::Path>,
) -> Result<Report, String> {
    let yolo26 = external_model.is_some();
    let detector = if yolo26 { "YOLO26n" } else { "YOLOX-Tiny" };
    let onnx = tract_onnx::onnx();
    let model = if let Some(path) = external_model {
        onnx.model_for_path(path)
    } else {
        let model_data = MODEL.ok_or(
            "This build has no person detector. Use the Windows installer built with the model.",
        )?;
        onnx.model_for_read(&mut Cursor::new(model_data))
    };
    let model = model
        .and_then(|model| model.into_optimized())
        .and_then(|model| model.into_runnable())
        .map_err(|error| format!("Could not load {detector}: {error:#}"))?;

    let detect = |image: &DynamicImage| -> TractResult<bool> {
        let tensor = if yolo26 {
            yolo26_input(image)?
        } else {
            input(image)?
        };
        let outputs = model.run(tvec!(tensor.into()))?;
        let output = outputs
            .first()
            .ok_or_else(|| TractError::msg("Detector did not return scores"))?;
        let scores = output.as_slice::<f32>()?;
        if yolo26 {
            yolo26_person_detected(output.shape(), scores)
        } else {
            person_detected(output.shape(), scores)
        }
    };
    if yolo26 {
        let probe = DynamicImage::new_rgb8(SIDE as u32, SIDE as u32);
        detect(&probe).map_err(|error| format!("YOLO26n model validation failed: {error:#}"))?;
    }
    Ok(scan(roots, exclusions, control, detect))
}

fn scan(
    roots: &[PathBuf],
    exclusions: Exclusions,
    control: &ScanControl,
    mut detect: impl FnMut(&DynamicImage) -> TractResult<bool>,
) -> Report {
    let mut report = Report::default();
    let mut seen = HashSet::new();
    control.set_phase(4);
    'folders: for root in roots {
        for entry in WalkDir::new(root).follow_links(false) {
            if !control.ready() {
                break 'folders;
            }
            let Ok(entry) = entry else {
                report.errors += 1;
                continue;
            };
            if !entry.file_type().is_file() || !supported(entry.path()) {
                continue;
            }
            let Ok(path) = entry.path().canonicalize() else {
                report.errors += 1;
                continue;
            };
            if !seen.insert(path.clone()) {
                continue;
            }
            let ext = path
                .extension()
                .and_then(|ext| ext.to_str())
                .unwrap_or_default();
            let skip = (|| -> TractResult<bool> {
                use std::{fs::File, io::BufReader};
                if ext.eq_ignore_ascii_case("gif") {
                    return Ok(true);
                }
                if ext.eq_ignore_ascii_case("webp") {
                    if image::codecs::webp::WebPDecoder::new(BufReader::new(File::open(&path)?))?
                        .has_animation()
                    {
                        return Ok(true);
                    }
                } else if ext.eq_ignore_ascii_case("png")
                    && image::codecs::png::PngDecoder::new(BufReader::new(File::open(&path)?))?
                        .is_apng()?
                {
                    return Ok(true);
                }
                Ok(exclusions.enabled
                    && (excluded_path(&path)
                        || image_dimensions(&path).is_some_and(|(w, h)| {
                            w < exclusions.threshold && h < exclusions.threshold
                        })))
            })();
            match skip {
                Ok(false) => {}
                Ok(true) => {
                    report.skipped += 1;
                    control.skipped.fetch_add(1, Ordering::Relaxed);
                    continue;
                }
                Err(_) => {
                    report.errors += 1;
                    continue;
                }
            }
            let result = (|| -> TractResult<_> {
                let bytes = entry.metadata()?.len();
                let ready = || control.ready();
                let before = Snapshot::capture(&path, bytes, &ready).ok();
                let image = open_image(&path)?;
                let has_person = detect(&image)?;
                let snapshot = before.filter(|before| {
                    !has_person
                        && Snapshot::capture(&path, bytes, &ready)
                            .is_ok_and(|after| &after == before)
                });
                Ok((has_person, bytes, (image.width(), image.height()), snapshot))
            })();
            match result {
                Ok((has_person, bytes, dimensions, snapshot)) => {
                    report.discovered += 1;
                    control.scanned.fetch_add(1, Ordering::Relaxed);
                    if !has_person {
                        report.groups.push(Group {
                            kind: NO_PERSON,
                            recommended: 0,
                            items: vec![Item {
                                path,
                                bytes,
                                dimensions: Some(dimensions),
                                snapshot,
                                modified: None,
                            }],
                        });
                        control.found.fetch_add(1, Ordering::Relaxed);
                    }
                }
                Err(_) => report.errors += 1,
            }
        }
    }
    report.cancelled = !control.ready();
    report
        .groups
        .sort_unstable_by(|a, b| a.items[0].path.cmp(&b.items[0].path));
    report
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn multiplies_objectness_and_person_probability() {
        let shape = [1, ANCHORS, FIELDS];
        let mut scores = vec![0.0; ANCHORS * FIELDS];
        scores[4] = 0.8;
        scores[6] = 0.9;
        assert!(!person_detected(&shape, &scores).unwrap());
        scores[5] = 0.3;
        assert!(person_detected(&shape, &scores).unwrap());
        scores[FIELDS + 5] = f32::NAN;
        assert!(person_detected(&shape, &scores).is_err());
    }

    #[test]
    fn yolo26_filters_coco_person_class_and_rejects_bad_outputs() {
        let shape = [1, 300, 6];
        let mut scores = vec![0.0; 300 * 6];
        scores[4] = 0.9;
        scores[5] = 1.0;
        assert!(!yolo26_person_detected(&shape, &scores).unwrap());
        scores[10] = PERSON_THRESHOLD;
        assert!(yolo26_person_detected(&shape, &scores).unwrap());
        scores[11] = f32::NAN;
        assert!(yolo26_person_detected(&shape, &scores).is_err());
        assert!(yolo26_person_detected(&[1, 84, 3549], &scores).is_err());
    }

    #[cfg(imagetwin_people_model)]
    #[test]
    fn embedded_detector_runs_and_does_not_detect_a_person_in_a_blank_image() {
        let folder = tempfile::tempdir().unwrap();
        image::RgbImage::from_pixel(200, 120, image::Rgb([100, 130, 160]))
            .save(folder.path().join("blank.jpg"))
            .unwrap();
        let report = scan_with_model(
            &[folder.path().into()],
            Exclusions::default(),
            &ScanControl::default(),
            None,
        )
        .unwrap();
        assert_eq!(report.errors, 0);
        assert_eq!(report.groups.len(), 1);
    }

    #[test]
    fn a_candidate_changed_during_detection_cannot_be_recycled() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("candidate.png");
        image::RgbImage::new(40, 20).save(&path).unwrap();
        let report = scan(
            &[folder.path().to_owned()],
            Exclusions::default(),
            &ScanControl::default(),
            |_| {
                std::fs::write(&path, b"changed during detection").unwrap();
                Ok(false)
            },
        );
        let candidate = &report.groups[0].items[0];
        assert!(candidate.snapshot.is_none());
        assert!(report
            .plan_removal(&HashSet::from([candidate.path.clone()]))
            .0
            .is_empty());
    }

    #[test]
    fn only_valid_images_without_detections_appear() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path();
        for (name, color) in [
            ("candidate.png", [0, 40, 80]),
            ("person.png", [255, 40, 80]),
        ] {
            image::RgbImage::from_pixel(40, 20, image::Rgb(color))
                .save(path.join(name))
                .unwrap();
        }
        std::fs::write(path.join("broken.png"), b"invalid image").unwrap();
        let roots = [path.to_owned()];
        let control = ScanControl::default();
        let result = scan(&roots, Exclusions::default(), &control, |image| {
            Ok(image.to_rgb8().get_pixel(0, 0)[0] != 0)
        });
        assert_eq!(result.discovered, 2);
        assert_eq!(result.errors, 1);
        assert_eq!(result.groups.len(), 1);
        assert_eq!(control.found.load(Ordering::Relaxed), 1);
        assert_eq!(
            result.groups[0].items[0].path.file_name().unwrap(),
            "candidate.png"
        );
        assert!(result.groups[0].items[0].snapshot.is_some());
    }
}
