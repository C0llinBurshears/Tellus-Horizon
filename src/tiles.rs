//! Vector map tiles: finding one in a PMTiles file by byte ranges, and reading what is in it
//! (Mapbox Vector Tile 2). Both formats are little; this is only what Overture's tiles use.
use miniz_oxide::inflate::decompress_to_vec_with_limit;
use serde_json::Value;
use std::collections::HashMap;

/// No tile or directory unpacks to more than this.
const MOST: usize = 128 << 20;

pub fn gunzip(bytes: &[u8]) -> Result<Vec<u8>, String> {
    let bad = || "damaged gzip data".to_owned();
    if !bytes.starts_with(&[0x1f, 0x8b, 8]) {
        return Err(bad());
    }
    let flags = *bytes.get(3).ok_or_else(bad)?;
    let mut at = 10;
    if flags & 4 != 0 {
        let len = bytes.get(at..at + 2).ok_or_else(bad)?;
        at += 2 + usize::from(u16::from_le_bytes([len[0], len[1]]));
    }
    // A name and a comment, each ending in a zero.
    for flag in [8, 16] {
        if flags & flag != 0 {
            let rest = bytes.get(at..).ok_or_else(bad)?;
            at += rest.iter().position(|b| *b == 0).ok_or_else(bad)? + 1;
        }
    }
    if flags & 2 != 0 {
        at += 2;
    }
    decompress_to_vec_with_limit(bytes.get(at..).ok_or_else(bad)?, MOST).map_err(|_| bad())
}

/// Reads numbers off the front of some bytes.
#[derive(Clone, Copy)]
struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    fn varint(&mut self) -> Result<u64, String> {
        let mut value = 0;
        for shift in (0..64).step_by(7) {
            let (byte, rest) = self.0.split_first().ok_or("a tile ends too soon")?;
            self.0 = rest;
            value |= u64::from(byte & 0x7f) << shift;
            if byte & 0x80 == 0 {
                return Ok(value);
            }
        }
        Err("a tile has a number that is too long".into())
    }
    fn take(&mut self, len: u64) -> Result<&'a [u8], String> {
        let len = usize::try_from(len).map_err(|e| e.to_string())?;
        let (taken, rest) = self.0.split_at_checked(len).ok_or("a tile ends too soon")?;
        self.0 = rest;
        Ok(taken)
    }
    /// The next field of a message: its number, and its value or its bytes.
    fn field(&mut self) -> Result<Option<(u64, Field<'a>)>, String> {
        if self.0.is_empty() {
            return Ok(None);
        }
        let key = self.varint()?;
        let value = match key & 7 {
            0 => Field::Number(self.varint()?),
            1 => Field::Bytes(self.take(8)?),
            2 => {
                let len = self.varint()?;
                Field::Bytes(self.take(len)?)
            }
            5 => Field::Bytes(self.take(4)?),
            kind => return Err(format!("a tile has a field of type {kind}")),
        };
        Ok(Some((key >> 3, value)))
    }
}
enum Field<'a> {
    Number(u64),
    Bytes(&'a [u8]),
}

fn signed(v: u64) -> i64 {
    (v >> 1) as i64 ^ -((v & 1) as i64)
}

/// The start of a PMTiles 3 file.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Header {
    pub root: (u64, u64),
    pub leaves: u64,
    pub tiles: u64,
    pub zoom: u8,
}
pub const HEADER: usize = 127;

impl Header {
    pub fn read(bytes: &[u8]) -> Result<Self, String> {
        if bytes.len() < HEADER || !bytes.starts_with(b"PMTiles\x03") {
            return Err("not a PMTiles 3 file".into());
        }
        let long = |at: usize| {
            let mut eight = [0; 8];
            eight.copy_from_slice(&bytes[at..at + 8]);
            u64::from_le_bytes(eight)
        };
        // Directories and tiles in gzip, and tiles of the vector kind.
        if bytes[97..100] != [2, 2, 1] {
            return Err("a PMTiles file of another kind".into());
        }
        Ok(Self {
            root: (long(8), long(16)),
            leaves: long(40),
            tiles: long(56),
            zoom: bytes[101],
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Entry {
    id: u64,
    offset: u64,
    length: u64,
    /// How many tiles in a row are this one; 0 points at another directory.
    run: u64,
}
/// Where a tile is, or the directory that knows.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Found {
    Tile(u64, u64),
    Directory(u64, u64),
    Nothing,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Directory(Vec<Entry>);
impl Directory {
    pub fn read(packed: &[u8]) -> Result<Self, String> {
        let bytes = gunzip(packed)?;
        let mut reader = Reader(&bytes);
        let count = reader.varint()?;
        // Four numbers of at least a byte each.
        if count > bytes.len() as u64 / 4 {
            return Err("a damaged tile directory".into());
        }
        let mut entries = Vec::with_capacity(count as usize);
        let mut id = 0u64;
        for _ in 0..count {
            id = id.wrapping_add(reader.varint()?);
            entries.push(Entry {
                id,
                offset: 0,
                length: 0,
                run: 0,
            });
        }
        for entry in &mut entries {
            entry.run = reader.varint()?;
        }
        for entry in &mut entries {
            entry.length = reader.varint()?;
        }
        let mut end = 0u64;
        for entry in &mut entries {
            entry.offset = match reader.varint()? {
                0 => end,
                offset => offset - 1,
            };
            end = entry.offset.wrapping_add(entry.length);
        }
        Ok(Self(entries))
    }
    pub fn find(&self, id: u64) -> Found {
        let after = self.0.partition_point(|entry| entry.id <= id);
        match after.checked_sub(1).map(|n| self.0[n]) {
            Some(e) if e.run == 0 => Found::Directory(e.offset, e.length),
            Some(e) if id - e.id < e.run => Found::Tile(e.offset, e.length),
            _ => Found::Nothing,
        }
    }
}

/// A tile's number: all the coarser zooms first, then along a Hilbert curve.
pub fn number(zoom: u8, x: u32, y: u32) -> u64 {
    let mut id = ((1u64 << (2 * zoom)) - 1) / 3;
    let (mut x, mut y) = (i64::from(x), i64::from(y));
    for bit in (0..zoom).rev() {
        let side = 1i64 << bit;
        let (right, down) = (x & side != 0, y & side != 0);
        id += match (right, down) {
            (false, false) => 0,
            (false, true) => 1,
            (true, true) => 2,
            (true, false) => 3,
        } << (2 * bit);
        if !down {
            if right {
                (x, y) = (side - 1 - x, side - 1 - y);
            }
            (x, y) = (y, x);
        }
    }
    id
}

/// Points of a tile, which is [`SIDE`] of them wide. Some lie outside it: a tile also shows a
/// strip of its neighbours.
pub type Point = [f64; 2];
pub const SIDE: f64 = 4096.0;

#[derive(Clone, Debug, PartialEq)]
pub enum Shape {
    Points(Vec<Point>),
    Lines(Vec<Vec<Point>>),
    /// All rings, holes too: what is inside an odd number of them is inside.
    Area(Vec<Vec<Point>>),
}
#[derive(Clone, Debug, PartialEq)]
pub struct Feature {
    pub shape: Shape,
    tags: HashMap<String, Value>,
}
impl Feature {
    /// As if only these tags had been read.
    #[cfg(test)]
    pub fn keep(mut self, keys: &[&str]) -> Self {
        self.tags.retain(|key, _| keys.contains(&key.as_str()));
        self
    }
    pub fn text(&self, key: &str) -> Option<&str> {
        self.tags.get(key)?.as_str()
    }
    pub fn number(&self, key: &str) -> Option<f64> {
        self.tags.get(key)?.as_f64().filter(|v| v.is_finite())
    }
    pub fn is(&self, key: &str) -> bool {
        self.tags.get(key).and_then(Value::as_bool) == Some(true)
    }
    /// A structured value, which these tiles hold as text.
    pub fn json(&self, key: &str) -> Value {
        self.text(key)
            .and_then(|text| serde_json::from_str(text).ok())
            .unwrap_or_default()
    }
    /// The tags alone.
    pub fn without_shape(&self) -> Self {
        Self {
            shape: Shape::Points(Vec::new()),
            tags: self.tags.clone(),
        }
    }
    #[cfg(test)]
    pub fn new(shape: Shape, tags: &[(&str, Value)]) -> Self {
        let tags = tags.iter().map(|(k, v)| ((*k).to_owned(), v.clone()));
        Self {
            shape,
            tags: tags.collect(),
        }
    }
}

/// The features of the layers `wanted`, with the tags `keys`.
pub fn features(
    tile: &[u8],
    wanted: &[&str],
    keys: &[&str],
) -> Result<Vec<(String, Feature)>, String> {
    let mut all = Vec::new();
    let mut tile = Reader(tile);
    while let Some((number, field)) = tile.field()? {
        if let (3, Field::Bytes(layer)) = (number, field) {
            read_layer(layer, wanted, keys, &mut all)?;
        }
    }
    Ok(all)
}

fn read_layer(
    bytes: &[u8],
    wanted: &[&str],
    keep: &[&str],
    all: &mut Vec<(String, Feature)>,
) -> Result<(), String> {
    let mut name = "";
    let (mut features, mut keys, mut values) = (Vec::new(), Vec::new(), Vec::new());
    let mut extent = SIDE;
    let mut layer = Reader(bytes);
    while let Some(field) = layer.field()? {
        match field {
            (1, Field::Bytes(b)) => {
                name = std::str::from_utf8(b).map_err(|e| e.to_string())?;
                if !wanted.contains(&name) {
                    return Ok(());
                }
            }
            (2, Field::Bytes(b)) => features.push(b),
            (3, Field::Bytes(b)) => {
                let key = String::from_utf8_lossy(b);
                keys.push(keep.contains(&&*key).then(|| key.into_owned()));
            }
            (4, Field::Bytes(b)) => values.push(b),
            (5, Field::Number(n)) if n > 0 => extent = n as f64,
            _ => {}
        }
    }
    for bytes in features {
        let mut feature = Reader(bytes);
        let (mut kind, mut tags, mut geometry) = (0, Reader(&[]), Reader(&[]));
        while let Some(field) = feature.field()? {
            match field {
                (2, Field::Bytes(b)) => tags = Reader(b),
                (3, Field::Number(n)) => kind = n,
                (4, Field::Bytes(b)) => geometry = Reader(b),
                _ => {}
            }
        }
        let mut kept = HashMap::new();
        while !tags.0.is_empty() {
            let (key, value) = (tags.varint()? as usize, tags.varint()? as usize);
            let (key, value) = (keys.get(key), values.get(value));
            let (Some(key), Some(value)) = (key, value) else {
                return Err("a feature has a tag that isn't there".into());
            };
            if let Some(key) = key {
                kept.insert(key.clone(), read_value(value)?);
            }
        }
        let paths = read_paths(geometry, SIDE / extent)?;
        let shape = match kind {
            1 => Shape::Points(paths.concat()),
            2 => Shape::Lines(paths),
            3 => Shape::Area(paths),
            _ => continue,
        };
        all.push((name.to_owned(), Feature { shape, tags: kept }));
    }
    Ok(())
}

fn read_value(bytes: &[u8]) -> Result<Value, String> {
    let mut reader = Reader(bytes);
    let short = || "a number in a tile is too short".to_owned();
    Ok(match reader.field()? {
        Some((1, Field::Bytes(b))) => String::from_utf8_lossy(b).into(),
        Some((2, Field::Bytes(b))) => {
            f64::from(f32::from_le_bytes(b.try_into().map_err(|_| short())?)).into()
        }
        Some((3, Field::Bytes(b))) => f64::from_le_bytes(b.try_into().map_err(|_| short())?).into(),
        Some((4, Field::Number(n))) => (n as i64).into(),
        Some((5, Field::Number(n))) => n.into(),
        Some((6, Field::Number(n))) => signed(n).into(),
        Some((7, Field::Number(n))) => (n != 0).into(),
        _ => Value::Null,
    })
}

fn read_paths(mut geometry: Reader<'_>, scale: f64) -> Result<Vec<Vec<Point>>, String> {
    let mut paths: Vec<Vec<Point>> = Vec::new();
    let (mut x, mut y) = (0i64, 0i64);
    while !geometry.0.is_empty() {
        let command = geometry.varint()?;
        let start = match command & 7 {
            1 => true,
            2 => false,
            7 => continue,
            other => return Err(format!("a shape has the command {other}")),
        };
        for _ in 0..command >> 3 {
            x = x.wrapping_add(signed(geometry.varint()?));
            y = y.wrapping_add(signed(geometry.varint()?));
            let point = [x as f64 * scale, y as f64 * scale];
            match paths.last_mut() {
                Some(path) if !start => path.push(point),
                _ => paths.push(vec![point]),
            }
        }
    }
    Ok(paths)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn varint(mut v: u64, out: &mut Vec<u8>) {
        while v > 127 {
            out.push(v as u8 | 0x80);
            v >>= 7;
        }
        out.push(v as u8);
    }
    fn field(number: u64, bytes: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        varint(number << 3 | 2, &mut out);
        varint(bytes.len() as u64, &mut out);
        out.extend(bytes);
        out
    }
    fn packed(numbers: &[u64]) -> Vec<u8> {
        let mut out = Vec::new();
        numbers.iter().for_each(|n| varint(*n, &mut out));
        out
    }
    fn gzip(bytes: &[u8]) -> Vec<u8> {
        let mut out = vec![0x1f, 0x8b, 8, 0, 0, 0, 0, 0, 0, 255];
        out.extend(miniz_oxide::deflate::compress_to_vec(bytes, 6));
        out.extend([0; 8]);
        out
    }

    /// Numbers that a PMTiles viewer shows for Overture's own file.
    #[test]
    fn tiles_are_numbered_as_in_real_files() {
        for (id, zoom, x, y) in [
            (0, 0, 0, 0),
            (3440, 6, 35, 38),
            (311_631, 9, 287, 131),
            (4_676_066, 11, 1781, 726),
            (13_332_925, 12, 1222, 2734),
            (19_010_526, 12, 3323, 1690),
        ] {
            assert_eq!(number(zoom, x, y), id);
        }
    }

    #[test]
    fn a_directory_leads_to_a_tile() {
        // Ids 5, 6-8 (a run), and a leaf from 20; the second tile follows the first.
        let raw = packed(&[3, 5, 1, 14, 1, 3, 0, 10, 20, 30, 1, 0, 101]);
        let directory = Directory::read(&gzip(&raw)).unwrap();
        assert_eq!(directory.find(4), Found::Nothing);
        assert_eq!(directory.find(5), Found::Tile(0, 10));
        assert_eq!(directory.find(8), Found::Tile(10, 20));
        assert_eq!(directory.find(9), Found::Nothing);
        assert_eq!(directory.find(99), Found::Directory(100, 30));
        for cut in 0..raw.len() {
            assert!(Directory::read(&gzip(&raw[..cut])).is_err());
        }
    }

    #[test]
    fn a_header_says_where_things_are() {
        let mut bytes = b"PMTiles\x03".to_vec();
        for n in 1u64..=11 {
            bytes.extend((n * 1000).to_le_bytes());
        }
        bytes.extend([1, 2, 2, 1, 0, 14]);
        bytes.resize(HEADER, 0);
        let header = Header::read(&bytes).unwrap();
        assert_eq!(header.root, (1000, 2000));
        assert_eq!((header.leaves, header.tiles, header.zoom), (5000, 7000, 14));
        bytes[98] = 4;
        assert!(Header::read(&bytes).is_err());
        assert!(Header::read(b"<html>").is_err());
    }

    #[test]
    fn features_come_with_their_shapes_and_tags() {
        // A square from 2, 2 to 12, 12 with extent 2048, so twice that here.
        let square = packed(&[9, 4, 4, 26, 20, 0, 0, 20, 19, 0, 15]);
        let feature = [
            field(2, &packed(&[0, 0, 1, 1, 2, 2])),
            vec![3 << 3, 3],
            field(4, &square),
        ]
        .concat();
        let height = [vec![3 << 3 | 1], 12.5f64.to_le_bytes().to_vec()].concat();
        let mut layer = [
            field(1, b"building"),
            field(2, &feature),
            field(3, b"class"),
            field(3, b"height"),
            field(3, b"other"),
            field(4, &field(1, b"house")),
            field(4, &height),
            field(4, &[7 << 3, 1]),
        ]
        .concat();
        layer.push(5 << 3);
        varint(2048, &mut layer);
        let tile = [field(3, &layer), field(3, &field(1, b"unknown"))].concat();
        let all = features(&tile, &["building"], &["class", "height"]).unwrap();
        assert_eq!(all.len(), 1);
        let (name, feature) = &all[0];
        assert_eq!(name, "building");
        assert_eq!(feature.text("class"), Some("house"));
        assert_eq!(feature.number("height"), Some(12.5));
        assert!(!feature.is("other"));
        let ring = vec![[4.0, 4.0], [24.0, 4.0], [24.0, 24.0], [4.0, 24.0]];
        assert_eq!(feature.shape, Shape::Area(vec![ring]));
        for cut in 0..tile.len() {
            let _ = features(&tile[..cut], &["building"], &["class"]);
        }
    }

    #[test]
    fn gzip_headers_may_hold_a_name() {
        let mut bytes = gzip(b"hello");
        bytes[3] = 8;
        bytes.splice(10..10, *b"name\0");
        assert_eq!(gunzip(&bytes).unwrap(), b"hello");
        for cut in 0..12 {
            assert!(gunzip(&bytes[..cut]).is_err());
        }
    }
}
