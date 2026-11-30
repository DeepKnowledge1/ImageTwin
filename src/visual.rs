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
    decode(ImageReader::open(path)?)
}

fn decode(
    reader: ImageReader<impl std::io::BufRead + std::io::Seek>,
) -> image::ImageResult<DynamicImage> {
    let mut reader = reader.with_guessed_format()?;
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
    signature_for_image(open_image(path).ok()?)
}

pub(crate) fn signature_from_bytes(path: &Path, bytes: &[u8]) -> Option<Signature> {
    let mut reader = ImageReader::new(std::io::Cursor::new(bytes));
    if let Ok(format) = image::ImageFormat::from_path(path) {
        reader.set_format(format);
    }
    signature_for_image(decode(reader).ok()?)
}

fn signature_for_image(image: DynamicImage) -> Option<Signature> {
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
    for row in gradient.as_raw().as_chunks::<9>().0 {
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
    ids: HashMap<u64, usize>,
    hashes: Vec<(u64, Vec<usize>)>,
    visited: Vec<usize>,
    query: usize,
}

const fn interleave_table() -> [[u64; 256]; 8] {
    // Scatter adjacent DCT coefficients while preserving Hamming distance.
    let mut table = [[0; 256]; 8];
    let mut byte = 0;
    while byte < 8 {
        let mut value = 1;
        while value < 256 {
            let bit = usize::trailing_zeros(value) as usize;
            let position = (byte * 8 + bit) * 17 % 64;
            table[byte][value] = table[byte][value & (value - 1)] | (1 << position);
            value += 1;
        }
        byte += 1;
    }
    table
}

impl VisualIndex {
    fn bands(hash: u64, threshold: u32) -> impl Iterator<Item = (usize, u64, usize)> {
        static INTERLEAVE: [[u64; 256]; 8] = interleave_table();
        let hash = hash
            .to_le_bytes()
            .iter()
            .enumerate()
            .fold(0, |value, (i, &byte)| {
                value | INTERLEAVE[i][usize::from(byte)]
            });
        let count = (threshold as usize / 2 + 1).max(2);
        (0..count).map(move |band| {
            let start = band * 64 / count;
            let end = (band + 1) * 64 / count;
            let width = end - start;
            let mask = u64::MAX >> (64 - width);
            (band, (hash >> start) & mask, width)
        })
    }

    pub(crate) fn insert(&mut self, signature: &Signature, threshold: u32, representative: usize) {
        let hash = signature.phash;
        if let Some(&id) = self.ids.get(&hash) {
            self.hashes[id].1.push(representative);
            return;
        }
        let id = self.hashes.len();
        self.ids.insert(hash, id);
        self.hashes.push((hash, vec![representative]));
        self.visited.push(0);
        for (band, value, _) in Self::bands(hash, threshold) {
            self.buckets.entry((band, value)).or_default().push(id);
        }
    }

    pub(crate) fn candidates(
        &mut self,
        signature: &Signature,
        threshold: u32,
    ) -> impl Iterator<Item = usize> + '_ {
        self.query += 1;
        let (visited, buckets, hashes) = (&mut self.visited, &self.buckets, &self.hashes);
        let query = self.query;
        let hash = signature.phash;
        // Some band has at most one mismatch. Below distance two, at least one band is identical.
        Self::bands(hash, threshold)
            .flat_map(move |(band, value, width)| {
                let flips = if threshold < 2 { 0 } else { width };
                std::iter::once((band, value))
                    .chain((0..flips).map(move |bit| (band, value ^ (1 << bit))))
            })
            .filter_map(move |key| buckets.get(&key))
            .flatten()
            .filter_map(move |&id| {
                if visited[id] == query {
                    return None;
                }
                visited[id] = query;
                let (other, representatives) = &hashes[id];
                ((*other ^ hash).count_ones() <= threshold).then_some(representatives)
            })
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
    #[test]
    fn multi_probe_index_emits_each_eligible_representative_once() {
        let signature = |hash| Signature {
            phash: hash,
            dhash: 0,
            width: 1,
            height: 1,
            rgb: [0; 192],
        };
        let mut index = VisualIndex::default();
        index.insert(&signature(0), 4, 0);
        index.insert(&signature(0), 4, 1);
        index.insert(&signature(u64::MAX), 4, 2);
        for rotation in 0..64 {
            let changed = 0x0000_1000_0010_0101u64.rotate_left(rotation);
            assert_eq!(
                index.candidates(&signature(changed), 4).collect::<Vec<_>>(),
                vec![0, 1],
            );
        }
    }
}
