use imagetwin::{open_image, scan_with_control, scan_without_people, Exclusions, ScanControl};
use serde_json::json;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
    time::Instant,
};

#[derive(Default)]
struct Confusion {
    tp: usize,
    fp: usize,
    tn: usize,
    fn_: usize,
}

impl Confusion {
    fn record(&mut self, expected: bool, predicted: bool) {
        match (expected, predicted) {
            (true, true) => self.tp += 1,
            (false, true) => self.fp += 1,
            (false, false) => self.tn += 1,
            (true, false) => self.fn_ += 1,
        }
    }

    fn report(&self) -> serde_json::Value {
        let ratio = |denominator| (denominator != 0).then(|| self.tp as f64 / denominator as f64);
        json!({
            "tp": self.tp, "fp": self.fp, "tn": self.tn, "fn": self.fn_,
            "precision": ratio(self.tp + self.fp), "recall": ratio(self.tp + self.fn_),
        })
    }
}

fn file_name(path: &Path) -> &str {
    path.file_name().unwrap().to_str().unwrap()
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args_os().skip(1).map(PathBuf::from);
    let dataset = args.next().ok_or("expected extracted coco128 path")?;
    let visual = args
        .next()
        .ok_or("expected new visual fixtures directory")?;
    if args.next().is_some() {
        return Err("usage: quality_evaluation COCO128 NEW_FIXTURE_DIRECTORY".into());
    }
    let originals = dataset.join("images/train2017");
    let labels = dataset.join("labels/train2017");
    let mut photos: Vec<_> = fs::read_dir(&originals)?
        .map(|entry| entry.map(|entry| entry.path()))
        .collect::<Result<_, _>>()?;
    photos.retain(|path| path.extension().is_some_and(|ext| ext == "jpg"));
    photos.sort();
    if photos.len() != 128 {
        return Err("expected 128 COCO128 JPEGs".into());
    }

    let people_start = Instant::now();
    let people = scan_without_people(&[originals], Exclusions::default(), &ScanControl::default())?;
    let people_seconds = people_start.elapsed().as_secs_f64();
    if people.errors != 0 || people.discovered != photos.len() || people.cancelled {
        return Err("person scan did not evaluate all fixtures".into());
    }
    let no_person: BTreeSet<_> = people
        .groups
        .iter()
        .map(|group| file_name(&group.items[0].path))
        .collect();
    let mut person_confusion = Confusion::default();
    let mut person_mismatches = Vec::new();
    for photo in &photos {
        let label_path = labels
            .join(photo.file_stem().unwrap())
            .with_extension("txt");
        let expected = match fs::read_to_string(label_path) {
            Ok(labels) => labels
                .lines()
                .any(|line| line.split_whitespace().next() == Some("0")),
            // COCO128 uses absent label files for images without annotated objects.
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => false,
            Err(error) => return Err(error.into()),
        };
        let name = file_name(photo);
        let predicted = !no_person.contains(name);
        person_confusion.record(expected, predicted);
        if expected != predicted {
            person_mismatches.push(json!({"file": name, "annotated_person": expected}));
        }
    }

    fs::create_dir(&visual)?;
    let mut fixture_ids = BTreeMap::new();
    for (index, photo) in photos.iter().enumerate() {
        let raw_name = file_name(photo);
        fs::copy(photo, visual.join(raw_name))?;
        fixture_ids.insert(raw_name.to_owned(), index);
        let image = open_image(photo)?;
        let variant = image.resize(
            (image.width() / 2).max(1),
            (image.height() / 2).max(1),
            image::imageops::FilterType::Triangle,
        );
        let resized_name = format!("resized-{raw_name}");
        variant.save(visual.join(&resized_name))?;
        fixture_ids.insert(resized_name, index);
    }
    let visual_start = Instant::now();
    let matches = scan_with_control(&[visual], true, 4, None, &ScanControl::default());
    if matches.errors != 0 || matches.discovered != fixture_ids.len() || matches.cancelled {
        return Err("visual scan did not evaluate all fixtures".into());
    }
    let mut predicted_pairs = BTreeSet::new();
    for group in &matches.groups {
        let mut names: Vec<_> = group
            .items
            .iter()
            .map(|item| file_name(&item.path))
            .collect();
        names.sort_unstable();
        for (index, first) in names.iter().enumerate() {
            for second in &names[index + 1..] {
                predicted_pairs.insert((*first, *second));
            }
        }
    }
    let entries: Vec<_> = fixture_ids.iter().collect();
    let mut visual_confusion = Confusion::default();
    let mut visual_mismatches = Vec::new();
    for (index, (first, first_id)) in entries.iter().enumerate() {
        for (second, second_id) in &entries[index + 1..] {
            let expected = first_id == second_id;
            let predicted = predicted_pairs.contains(&(first.as_str(), second.as_str()));
            visual_confusion.record(expected, predicted);
            if expected != predicted {
                visual_mismatches.push(json!({"files": [first, second], "same_source": expected}));
            }
        }
    }

    println!(
        "{}",
        serde_json::to_string_pretty(&json!({
            "dataset": "COCO128 (128 labeled photographs)",
            "platform": std::env::consts::OS,
            "people": {
                "positive": "COCO class 0 annotated; predicted when absent from No person detected",
                "seconds": people_seconds,
                "metrics": person_confusion.report(), "mismatches": person_mismatches,
            },
            "visual": {
                "positive": "the original and 50% resized JPEG share a source",
                "prediction": "both images are in an exact or visual result group",
                "threshold": 4,
                "seconds": visual_start.elapsed().as_secs_f64(),
                "metrics": visual_confusion.report(), "mismatches": visual_mismatches,
            },
        }))?
    );
    Ok(())
}
