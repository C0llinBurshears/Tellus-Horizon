//! Just enough GeoTIFF to read single blocks out of ESA WorldCover's cloud-optimised files:
//! little-endian TIFF or BigTIFF, 8-bit, one sample, tiled, stored or deflated.
use miniz_oxide::inflate::decompress_to_vec_zlib_with_limit;

/// One resolution of the picture.
#[derive(Clone, Debug, PartialEq)]
pub struct Level {
    pub width: u32,
    pub height: u32,
    pub block: [u32; 2],
    offsets: Vec<u64>,
    sizes: Vec<u64>,
    compression: u64,
    predictor: u64,
}

/// Reads `len` bytes at an offset; fewer at the end of the file.
pub type Read<'a> = &'a mut dyn FnMut(u64, usize) -> Result<Vec<u8>, String>;

fn uint(bytes: &[u8]) -> u64 {
    bytes.iter().rev().fold(0, |v, &b| v << 8 | u64::from(b))
}

fn exact(read: Read<'_>, at: u64, len: usize) -> Result<Vec<u8>, String> {
    let bytes = read(at, len)?;
    if bytes.len() == len {
        Ok(bytes)
    } else {
        Err("the TIFF ends too soon".into())
    }
}

/// The picture's resolutions, finest first.
pub fn levels(read: Read<'_>) -> Result<Vec<Level>, String> {
    let head = exact(read, 0, 16)?;
    let big = match (&head[..2], uint(&head[2..4])) {
        (b"II", 42) => false,
        (b"II", 43) => true,
        _ => return Err("not a little-endian TIFF".into()),
    };
    // Sizes of an entry count, an entry and a value field.
    let (count_len, entry_len, value_len) = if big { (8, 20, 8) } else { (2, 12, 4) };
    let mut next = if big {
        uint(&head[8..16])
    } else {
        uint(&head[4..8])
    };
    let mut levels = Vec::new();
    // A crafted file could loop; WorldCover has 7.
    for _ in 0..32 {
        if next == 0 {
            break;
        }
        let entries = uint(&exact(read, next, count_len)?) as usize;
        if entries > 512 {
            return Err("too many TIFF tags".into());
        }
        let table = exact(
            read,
            next + count_len as u64,
            entries * entry_len + value_len,
        )?;
        let mut values = |tag: u64| -> Result<Vec<u64>, String> {
            let Some(entry) = table[..entries * entry_len]
                .chunks_exact(entry_len)
                .find(|entry| uint(&entry[..2]) == tag)
            else {
                return Ok(Vec::new());
            };
            let size = match uint(&entry[2..4]) {
                1 => 1,
                3 => 2,
                4 => 4,
                16 => 8,
                other => return Err(format!("TIFF tag {tag} has type {other}")),
            };
            let count = uint(&entry[4..entry_len - value_len]) as usize;
            if count > 1 << 20 {
                return Err(format!("TIFF tag {tag} is too long"));
            }
            let field = &entry[entry_len - value_len..];
            let bytes = if size * count <= value_len {
                field[..size * count].to_vec()
            } else {
                exact(read, uint(field), size * count)?
            };
            Ok(bytes.chunks_exact(size).map(uint).collect())
        };
        let mut one = |tag, default: Option<u64>| -> Result<u64, String> {
            values(tag)?
                .first()
                .copied()
                .or(default)
                .ok_or_else(|| format!("TIFF tag {tag} is missing"))
        };
        // Bit 4 of NewSubfileType marks a transparency mask, not a picture.
        if one(254, Some(0))? & 4 == 0 {
            let (bits, samples) = (one(258, Some(1))?, one(277, Some(1))?);
            if (bits, samples) != (8, 1) {
                return Err(format!("{samples} samples of {bits} bits"));
            }
            let level = Level {
                width: one(256, None)? as u32,
                height: one(257, None)? as u32,
                block: [one(322, None)? as u32, one(323, None)? as u32],
                compression: one(259, Some(1))?,
                predictor: one(317, Some(1))?,
                offsets: values(324)?,
                sizes: values(325)?,
            };
            let [bw, bh] = level.block;
            if !(1..=4096).contains(&bw) || !(1..=4096).contains(&bh) {
                return Err("odd TIFF block size".into());
            }
            let blocks = level.width.div_ceil(bw) as usize * level.height.div_ceil(bh) as usize;
            if blocks == 0 || level.offsets.len() != blocks || level.sizes.len() != blocks {
                return Err("the TIFF's block table doesn't match its size".into());
            }
            levels.push(level);
        }
        next = uint(&table[entries * entry_len..]);
    }
    levels.sort_by_key(|level| std::cmp::Reverse(level.width));
    if levels.is_empty() {
        Err("the TIFF holds no picture".into())
    } else {
        Ok(levels)
    }
}

impl Level {
    /// Where the block holding pixel `x`, `y` lies in the file, and its number. A zero length is
    /// a block the file leaves out because it is all zeros.
    pub fn locate(&self, x: u32, y: u32) -> (usize, u64, u64) {
        let [bw, bh] = self.block;
        let index = (y / bh * self.width.div_ceil(bw) + x / bw) as usize;
        (index, self.offsets[index], self.sizes[index])
    }
    /// The pixels of a stored block, row by row.
    pub fn decode(&self, stored: &[u8]) -> Result<Vec<u8>, String> {
        let [bw, bh] = self.block.map(|v| v as usize);
        let mut pixels = match self.compression {
            1 => stored.to_vec(),
            8 | 32946 => decompress_to_vec_zlib_with_limit(stored, bw * bh)
                .map_err(|e| format!("damaged TIFF block: {e}"))?,
            other => return Err(format!("TIFF compression {other}")),
        };
        if pixels.len() != bw * bh {
            return Err("a TIFF block has the wrong size".into());
        }
        match self.predictor {
            1 => {}
            2 => {
                for row in pixels.chunks_exact_mut(bw) {
                    for i in 1..bw {
                        row[i] = row[i].wrapping_add(row[i - 1]);
                    }
                }
            }
            other => return Err(format!("TIFF predictor {other}")),
        }
        Ok(pixels)
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;

    /// Write a tiled, deflated TIFF with one level per entry of `sizes`; pixels from `pixel`.
    pub fn tiff(
        big: bool,
        predictor: u8,
        block: u32,
        sizes: &[u32],
        pixel: impl Fn(usize, u32, u32) -> u8,
    ) -> Vec<u8> {
        let mut out = if big {
            [&b"II"[..], &43u16.to_le_bytes(), &[8, 0, 0, 0], &[0; 8]].concat()
        } else {
            [&b"II"[..], &42u16.to_le_bytes(), &[0; 4]].concat()
        };
        let mut link = if big { 8 } else { 4 };
        let word = |v: u64| v.to_le_bytes()[..if big { 8 } else { 4 }].to_vec();
        for (n, &size) in sizes.iter().enumerate() {
            let across = size.div_ceil(block);
            let (mut offsets, mut lengths) = (vec![], vec![]);
            for by in 0..across {
                for bx in 0..across {
                    let mut raw = vec![];
                    for y in 0..block {
                        let mut last = 0;
                        for x in 0..block {
                            let v = pixel(n, bx * block + x, by * block + y);
                            raw.push(if predictor == 2 {
                                v.wrapping_sub(last)
                            } else {
                                v
                            });
                            last = v;
                        }
                    }
                    let packed = miniz_oxide::deflate::compress_to_vec_zlib(&raw, 6);
                    offsets.push(out.len() as u64);
                    lengths.push(packed.len() as u64);
                    out.extend(packed);
                }
            }
            let kind = if big { 16u16 } else { 4 };
            let mut array = |values: &[u64]| {
                if values.len() == 1 {
                    return word(values[0]);
                }
                let at = out.len() as u64;
                out.extend(values.iter().flat_map(|&v| word(v)));
                word(at)
            };
            let count = offsets.len() as u64;
            let (offsets, lengths) = (array(&offsets), array(&lengths));
            let tags: Vec<(u16, u16, u64, Vec<u8>)> = vec![
                (254, 4, 1, word(u64::from(n > 0))),
                (256, 4, 1, word(size.into())),
                (257, 4, 1, word(size.into())),
                (258, 3, 1, word(8)),
                (259, 3, 1, word(8)),
                (277, 3, 1, word(1)),
                (317, 3, 1, word(predictor.into())),
                (322, 3, 1, word(block.into())),
                (323, 3, 1, word(block.into())),
                (324, kind, count, offsets),
                (325, kind, count, lengths),
            ];
            let at = word(out.len() as u64);
            out[link..link + at.len()].copy_from_slice(&at);
            if big {
                out.extend((tags.len() as u64).to_le_bytes());
            } else {
                out.extend((tags.len() as u16).to_le_bytes());
            }
            for (tag, kind, count, value) in tags {
                out.extend(tag.to_le_bytes());
                out.extend(kind.to_le_bytes());
                out.extend(word(count));
                out.extend(value);
            }
            link = out.len();
            out.extend(word(0));
        }
        out
    }

    fn slice(file: &[u8], at: u64, len: usize) -> Vec<u8> {
        let at = (at as usize).min(file.len());
        file[at..(at + len).min(file.len())].to_vec()
    }

    #[test]
    fn every_pixel_of_every_level_comes_back() {
        let pixel = |n: usize, x: u32, y: u32| (n as u32 * 50 + x * 3 + y * 7) as u8;
        for (big, predictor) in [(false, 1), (false, 2), (true, 1), (true, 2)] {
            let file = tiff(big, predictor, 16, &[60, 30, 15], pixel);
            let levels = levels(&mut |at, len| Ok(slice(&file, at, len))).unwrap();
            assert_eq!(
                levels.iter().map(|l| l.width).collect::<Vec<_>>(),
                [60, 30, 15]
            );
            for (n, level) in levels.iter().enumerate() {
                for (x, y) in [(0, 0), (14, 3), (level.width - 1, level.height - 1)] {
                    let (_, at, len) = level.locate(x, y);
                    let block = level.decode(&slice(&file, at, len as usize)).unwrap();
                    let found = block[(y % 16 * 16 + x % 16) as usize];
                    assert_eq!(found, pixel(n, x, y), "big {big} predictor {predictor}");
                }
            }
        }
    }

    #[test]
    fn damaged_files_are_errors_not_panics() {
        let file = tiff(false, 1, 16, &[60], |_, x, _| x as u8);
        for cut in 0..file.len() {
            let _ = levels(&mut |at, len| Ok(slice(&file[..cut], at, len)));
        }
        for i in (0..file.len()).rev().take(400) {
            let mut bad = file.clone();
            bad[i] ^= 0xff;
            let _ = levels(&mut |at, len| Ok(slice(&bad, at, len)));
        }
    }
}
