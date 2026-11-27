use image::{imageops::FilterType, DynamicImage, ImageReader, Limits};
use std::{collections::HashMap, path::Path, sync::OnceLock};

#[derive(Clone)]
pub(crate) struct Signature {
    pub phash: u64,
    pub dhash: u64,
    pub width: u32,
    pub height: u32,
    pub rgb: [u8; 192],
}

pub fn open_image(path: &Path) -> image::ImageResult<DynamicImage> {
    let mut reader = ImageReader::open(path)?.with_guessed_format()?;
    let mut limits = Limits::default();
    limits.max_image_width = Some(12_000);
    limits.max_image_height = Some(12_000);
    limits.max_alloc = Some(96 * 1024 * 1024);
    reader.limits(limits);
    let mut decoder = reader.into_decoder()?;
    use image::ImageDecoder;
    if decoder.total_bytes() > 96 * 1024 * 1024 {
        return Err(image::ImageError::Limits(
            image::error::LimitError::from_kind(image::error::LimitErrorKind::InsufficientMemory),
        ));
    }
    let orientation = decoder.orientation()?;
    let mut image = DynamicImage::from_decoder(decoder)?;
    image.apply_orientation(orientation);
    Ok(image)
}

pub(crate) fn signature(path: &Path) -> Option<Signature> {
    let image = open_image(path).ok()?;
    let small = image.resize_exact(32, 32, FilterType::Triangle).to_luma8();
    static COSINE: OnceLock<[[f32; 32]; 8]> = OnceLock::new();
    let cosine = COSINE.get_or_init(|| {
        std::array::from_fn(|frequency| {
            std::array::from_fn(|x| {
                ((x as f32 + 0.5) * frequency as f32 * std::f32::consts::PI / 32.0).cos()
            })
        })
    });

    let horizontal: [[f32; 8]; 32] = std::array::from_fn(|y| {
        std::array::from_fn(|u| {
            small.as_raw()[y * 32..(y + 1) * 32]
                .iter()
                .zip(&cosine[u])
                .map(|(&pixel, &weight)| f32::from(pixel) * weight)
                .sum()
        })
    });
    let coefficients: [f32; 64] = std::array::from_fn(|i| {
        horizontal
            .iter()
            .zip(&cosine[i / 8])
            .map(|(row, weight)| row[i % 8] * weight)
            .sum()
    });
    let mut ordered = coefficients;
    let (_, median, _) = ordered[1..].select_nth_unstable_by(31, f32::total_cmp);
    let phash = coefficients[1..].iter().fold(0, |hash, &value| {
        (hash << 1) | u64::from(value > *median && value.abs() > 0.01)
    });

    let gradient = image.resize_exact(9, 8, FilterType::Triangle).to_luma8();
    let mut dhash = 0;
    for row in gradient.as_raw().chunks_exact(9) {
        for pair in row.windows(2) {
            dhash = (dhash << 1) | u64::from(pair[0] > pair[1]);
        }
    }
    let rgb = image.resize_exact(8, 8, FilterType::Triangle).to_rgb8();
    Some(Signature {
        phash,
        dhash,
        width: image.width(),
        height: image.height(),
        rgb: rgb.into_raw().try_into().ok()?,
    })
}

impl Signature {
    pub(crate) fn distance(&self, other: &Self, threshold: u32) -> Option<u32> {
        let p = (self.phash ^ other.phash).count_ones();
        let d = (self.dhash ^ other.dhash).count_ones();
        if p > threshold || d > threshold + 8 {
            return None;
        }
        let a = u64::from(self.width) * u64::from(other.height);
        let b = u64::from(other.width) * u64::from(self.height);
        if a.abs_diff(b) * 100 > a.max(b) * 8 {
            return None;
        }
        let color_difference: u32 = self
            .rgb
            .iter()
            .zip(&other.rgb)
            .map(|(a, b)| u32::from(a.abs_diff(*b)))
            .sum();
        (color_difference <= 24 * 192).then_some(p + d)
    }
}

#[derive(Default)]
pub(crate) struct VisualIndex {
    buckets: HashMap<(usize, u64), Vec<usize>>,
}

impl VisualIndex {
    fn bands(hash: u64, threshold: u32) -> impl Iterator<Item = (usize, u64, usize)> {
        let count = (threshold as usize / 2 + 1).max(2);
        (0..count).map(move |band| {
            let start = band * 64 / count;
            let end = (band + 1) * 64 / count;
            let width = end - start;
            let mask = u64::MAX >> (64 - width);
            (band, (hash >> start) & mask, width)
        })
    }

    pub(crate) fn insert(&mut self, signature: &Signature, threshold: u32, index: usize) {
        for (band, value, _) in Self::bands(signature.phash, threshold) {
            self.buckets.entry((band, value)).or_default().push(index);
        }
    }

    pub(crate) fn candidates(
        &self,
        signature: &Signature,
        threshold: u32,
    ) -> impl Iterator<Item = usize> + '_ {
        // With more than threshold / 2 bands, some band has at most one mismatch.
        // At thresholds below two, at least one of the two bands is identical.
        Self::bands(signature.phash, threshold)
            .flat_map(move |(band, value, width)| {
                let flips = if threshold < 2 { 0 } else { width };
                std::iter::once((band, value))
                    .chain((0..flips).map(move |bit| (band, value ^ (1 << bit))))
            })
            .filter_map(|key| self.buckets.get(&key))
            .flatten()
            .copied()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn band_lookup_covers_every_bit_at_threshold_one() {
        let signature = |hash| Signature {
            phash: hash,
            dhash: hash,
            width: 1,
            height: 1,
            rgb: [0; 192],
        };
        let mut index = VisualIndex::default();
        index.insert(&signature(0), 1, 0);
        for bit in 0..64 {
            assert!(index.candidates(&signature(1 << bit), 1).any(|id| id == 0));
        }
    }
}
