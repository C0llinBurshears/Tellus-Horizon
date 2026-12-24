//! What the Earth is like at a place: its height, sea floor and land cover, downloaded in tiles
//! from the services the original uses.
use crate::{
    climate,
    cog::{self, Level},
    geo::{CIRCUMFERENCE, Place},
    net::{self, Closing, Lru, Reply},
};
use std::sync::{Arc, OnceLock};

/// What terrain is made from; the tests bring an Earth of their own.
pub trait Earth: Sync {
    /// Metres above the sea of the land here; 0 where the map has only sea.
    fn land(&self, place: Place) -> Result<f64, Closing>;
    /// Metres above the sea (so negative) of the sea floor, or None where it isn't charted.
    fn sea_floor(&self, place: Place) -> Result<Option<f64>, Closing>;
    /// The land cover class; 0 is no data, which near a coast is open sea. None where WorldCover
    /// has no map at all: the open oceans and Antarctica.
    fn cover(&self, place: Place) -> Result<Option<u8>, Closing>;
    /// The lowest and highest land within some 10 to 30 km, changing gently from place to place.
    fn around(&self, _: Place) -> Result<[f64; 2], Closing> {
        Ok([0.0; 2])
    }
}

/// Mapterhorn covers the whole Earth to this zoom, and some countries beyond it.
const GLOBAL_ZOOM: u8 = 12;
const FINEST_ZOOM: u8 = 17;
const SEA_FLOOR_ZOOM: u8 = 10;
const SIDE: i64 = 512;
/// Terrarium's value for a transparent (absent) pixel; no real height comes near it.
const NO_HEIGHT: f32 = -32768.0;

type HeightTile = Option<Arc<[f32]>>;

/// Height tiles in Terrarium colours: 512 pixel lossless WebP on the usual z/x/y grid.
struct Heights {
    name: &'static str,
    url: String,
    tiles: Lru<(u8, u32, u32), HeightTile>,
}

fn terrarium(bytes: &[u8]) -> Result<Arc<[f32]>, String> {
    let mut decoder = image_webp::WebPDecoder::new(std::io::Cursor::new(bytes))
        .map_err(|e| format!("damaged height tile: {e}"))?;
    if decoder.dimensions() != (SIDE as u32, SIDE as u32) {
        return Err(format!("a height tile is {:?}", decoder.dimensions()));
    }
    let channels = if decoder.has_alpha() { 4 } else { 3 };
    let mut pixels = vec![0; (SIDE * SIDE) as usize * channels];
    decoder
        .read_image(&mut pixels)
        .map_err(|e| format!("damaged height tile: {e}"))?;
    Ok(pixels
        .chunks_exact(channels)
        .map(|p| {
            if channels == 4 && p[3] == 0 {
                return NO_HEIGHT;
            }
            f32::from(p[0]) * 256.0 + f32::from(p[1]) + f32::from(p[2]) / 256.0 - 32768.0
        })
        .collect())
}

impl Heights {
    fn new(name: &'static str, url: String) -> Self {
        Self {
            name,
            url,
            tiles: Lru::new(96),
        }
    }
    fn tile(&self, z: u8, x: u32, y: u32) -> Result<HeightTile, Closing> {
        self.tiles.get(&(z, x, y), || {
            net::persist(self.name, || {
                let path = format!("{}/{z}/{x}/{y}.webp", self.name);
                let bytes = net::cached(&path, || {
                    match net::get(&format!("{}/{z}/{x}/{y}.webp", self.url), None)? {
                        Reply::Found(bytes) if bytes.is_empty() => Err("an empty tile".into()),
                        Reply::Found(bytes) => Ok(Some(bytes)),
                        Reply::Missing => Ok(None),
                        Reply::Forbidden => Err("HTTP status 403".into()),
                    }
                })?;
                bytes
                    .map(|bytes| terrarium(&bytes).inspect_err(|_| net::forget(&path)))
                    .transpose()
            })
        })
    }
    /// One pixel, from a coarser tile where there is no fine one.
    fn pixel(&self, z: u8, x: i64, y: i64) -> Result<Option<f32>, Closing> {
        let across = SIDE << z;
        let (x, y) = (x.rem_euclid(across), y.clamp(0, across - 1));
        match self.tile(z, (x / SIDE) as u32, (y / SIDE) as u32)? {
            Some(tile) => {
                let height = tile[(y % SIDE * SIDE + x % SIDE) as usize];
                Ok((height > NO_HEIGHT).then_some(height))
            }
            None if z > GLOBAL_ZOOM => self.pixel(z - 1, x / 2, y / 2),
            None => Ok(None),
        }
    }
    /// The finest zoom up to `wanted` with a tile here, asking coarse to fine so an absent tile
    /// costs one request for everything below it.
    fn zoom_at(&self, place: Place, wanted: u8) -> Result<u8, Closing> {
        let mut zoom = wanted.min(GLOBAL_ZOOM);
        while zoom < wanted {
            let across = f64::from(1u32 << (zoom + 1));
            let (x, y) = ((place.u * across) as u32, (place.v * across) as u32);
            if self.tile(zoom + 1, x, y)?.is_none() {
                break;
            }
            zoom += 1;
        }
        Ok(zoom)
    }
    /// The height between pixels. Catmull-Rom, so a coarse map makes rounded hills and not
    /// facets. None if any pixel it needs is absent.
    fn sample(&self, place: Place, z: u8) -> Result<Option<f64>, Closing> {
        let across = (SIDE << z) as f64;
        let (x, y) = (place.u * across - 0.5, place.v * across - 0.5);
        let (wx, wy) = (weights(x - x.floor()), weights(y - y.floor()));
        let (x, y) = (x.floor() as i64, y.floor() as i64);
        let mut sum = 0.0;
        // Nearly always all sixteen are in one tile.
        let (left, top) = (x - 1, y - 1);
        let inside = |v: i64| v.rem_euclid(SIDE) + 3 < SIDE;
        if inside(left)
            && inside(top)
            && (0..SIDE << z).contains(&left)
            && (0..SIDE << z).contains(&top)
            && let Some(tile) = self.tile(z, (left / SIDE) as u32, (top / SIDE) as u32)?
        {
            let first = (top % SIDE * SIDE + left % SIDE) as usize;
            for (row, wy) in wy.iter().enumerate() {
                let from = first + row * SIDE as usize;
                for (height, wx) in tile[from..from + 4].iter().zip(&wx) {
                    if *height <= NO_HEIGHT {
                        return Ok(None);
                    }
                    sum += wx * wy * f64::from(*height);
                }
            }
            return Ok(Some(sum));
        }
        for (dy, wy) in (-1..).zip(wy) {
            for (dx, wx) in (-1..).zip(wx) {
                let Some(height) = self.pixel(z, x + dx, y + dy)? else {
                    return Ok(None);
                };
                sum += wx * wy * f64::from(height);
            }
        }
        Ok(Some(sum))
    }
}

fn weights(t: f64) -> [f64; 4] {
    let (t2, t3) = (t * t, t * t * t);
    [
        (-t3 + 2.0 * t2 - t) / 2.0,
        (3.0 * t3 - 5.0 * t2 + 2.0) / 2.0,
        (-3.0 * t3 + 4.0 * t2 + t) / 2.0,
        (t3 - t2) / 2.0,
    ]
}

/// The coarsest zoom whose pixels are no bigger than a block.
fn zoom_for(metres: f64) -> u8 {
    (CIRCUMFERENCE / SIDE as f64 / metres)
        .log2()
        .ceil()
        .clamp(0.0, FINEST_ZOOM.into()) as u8
}

/// The zoom of the height tiles that [`Ranges`] are taken from, and the cells along a tile.
const RANGE_ZOOM: u8 = 7;
const CELLS: usize = 32;
type Range = [f32; 2];

/// The lowest and highest land around the corners of a coarse grid.
struct Ranges {
    cells: Lru<(u32, u32), Arc<Vec<Range>>>,
    corners: Lru<(u32, u32), Arc<Vec<Range>>>,
}
impl Ranges {
    fn new() -> Self {
        Self {
            cells: Lru::new(48),
            corners: Lru::new(24),
        }
    }
    fn cells(&self, land: &Heights, x: u32, y: u32) -> Result<Arc<Vec<Range>>, Closing> {
        self.cells.get(&(x, y), || {
            let mut all = vec![[0.0f32; 2]; CELLS * CELLS];
            if let Some(tile) = land.tile(RANGE_ZOOM, x, y)? {
                let side = SIDE as usize;
                let wide = side / CELLS;
                all.fill([f32::MAX, 0.0]);
                for (i, height) in tile.iter().enumerate() {
                    let cell = &mut all[i / side / wide * CELLS + i % side / wide];
                    let height = height.max(0.0);
                    *cell = [cell[0].min(height), cell[1].max(height)];
                }
            }
            Ok(Arc::new(all))
        })
    }
    /// A tile's corners, those on its far edges included. Each covers two cells every way, so
    /// that the corners around a cell all know of what is in it.
    fn corners(&self, land: &Heights, x: u32, y: u32) -> Result<Arc<Vec<Range>>, Closing> {
        self.corners.get(&(x, y), || {
            let across = 1i64 << RANGE_ZOOM;
            let mut near = Vec::new();
            for dy in -1..=1 {
                for dx in -1..=1 {
                    let row = i64::from(y) + dy;
                    near.push(if (0..across).contains(&row) {
                        let column = (i64::from(x) + dx).rem_euclid(across) as u32;
                        Some(self.cells(land, column, row as u32)?)
                    } else {
                        None
                    });
                }
            }
            let mut all = Vec::with_capacity((CELLS + 1) * (CELLS + 1));
            for row in 0..=CELLS {
                for column in 0..=CELLS {
                    let mut range = [f32::MAX, 0.0f32];
                    for cy in row + CELLS - 2..row + CELLS + 2 {
                        for cx in column + CELLS - 2..column + CELLS + 2 {
                            if let Some(tile) = &near[cy / CELLS * 3 + cx / CELLS] {
                                let [low, high] = tile[cy % CELLS * CELLS + cx % CELLS];
                                range = [range[0].min(low), range[1].max(high)];
                            }
                        }
                    }
                    all.push([range[0].min(range[1]), range[1]]);
                }
            }
            Ok(Arc::new(all))
        })
    }
    fn at(&self, land: &Heights, place: Place) -> Result<[f64; 2], Closing> {
        let across = f64::from(1u32 << RANGE_ZOOM);
        let (u, v) = (place.u * across, place.v * across);
        let corners = self.corners(land, u as u32, v as u32)?;
        let [x, y] = [u, v].map(|t| t.fract() * CELLS as f64);
        let (cx, cy) = (x as usize, y as usize);
        let (tx, ty) = (x.fract(), y.fract());
        Ok([0, 1].map(|i| {
            let at =
                |dx: usize, dy: usize| f64::from(corners[(cy + dy) * (CELLS + 1) + cx + dx][i]);
            let upper = at(0, 0) * (1.0 - tx) + at(1, 0) * tx;
            let lower = at(0, 1) * (1.0 - tx) + at(1, 1) * tx;
            upper * (1.0 - ty) + lower * ty
        }))
    }
}

/// ESA WorldCover: a cloud-optimised GeoTIFF for every 3 by 3 degrees with land in it.
struct Cover {
    url: String,
    files: Lru<(i16, i16), Option<Arc<Vec<Level>>>>,
    blocks: Lru<(i16, i16, u8, u32), Arc<[u8]>>,
}

const PAGE: u64 = 1 << 16;

fn file_name(south: i16, west: i16) -> String {
    format!(
        "ESA_WorldCover_10m_2021_v200_{}{:02}{}{:03}_Map",
        if south < 0 { 'S' } else { 'N' },
        south.abs(),
        if west < 0 { 'W' } else { 'E' },
        west.abs()
    )
}

/// Whether the climate map has land in a 3 by 3 degree square.
fn has_land(south: i16, west: i16) -> bool {
    (0..60).any(|i| {
        (0..60).any(|j| {
            let place = Place::from_lat_lon(
                f64::from(south) + (f64::from(i) + 0.5) / 20.0,
                f64::from(west) + (f64::from(j) + 0.5) / 20.0,
            );
            climate::class(place) != 0
        })
    })
}

impl Cover {
    fn new(url: String) -> Self {
        Self {
            url,
            files: Lru::new(32),
            blocks: Lru::new(96),
        }
    }
    fn range(&self, name: &str, at: u64, len: u64) -> Result<Reply, String> {
        net::get(&format!("{}/{name}.tif", self.url), Some((at, len)))
    }
    fn file(&self, south: i16, west: i16) -> Result<Option<Arc<Vec<Level>>>, Closing> {
        // WorldCover stops at 60° S; don't ask for the rest.
        if south < -60 {
            return Ok(None);
        }
        self.files.get(&(south, west), || {
            let name = file_name(south, west);
            net::persist("worldcover", || {
                let page = |n: u64| {
                    net::cached(&format!("worldcover/{name}/head-{n}"), || {
                        match self.range(&name, n * PAGE, PAGE)? {
                            Reply::Found(bytes) if n == 0 && bytes.is_empty() => {
                                Err("an empty file".into())
                            }
                            Reply::Found(bytes) => Ok(Some(bytes)),
                            Reply::Missing => Ok(None),
                            // A bucket may answer 403 for a file it doesn't have.
                            Reply::Forbidden if !has_land(south, west) => Ok(None),
                            Reply::Forbidden => Err("HTTP status 403".into()),
                        }
                    })
                };
                if page(0)?.is_none() {
                    return Ok(None);
                }
                let mut used = 0;
                let levels = cog::levels(&mut |at, len| {
                    let mut out = Vec::with_capacity(len);
                    while out.len() < len {
                        let from = at
                            .checked_add(out.len() as u64)
                            .ok_or("a bad TIFF offset")?;
                        used = used.max(from / PAGE);
                        let page = page(from / PAGE)?.unwrap_or_default();
                        let rest = page.get((from % PAGE) as usize..).unwrap_or_default();
                        if rest.is_empty() {
                            break;
                        }
                        out.extend(&rest[..rest.len().min(len - out.len())]);
                    }
                    Ok(out)
                });
                levels
                    .map(|levels| Some(Arc::new(levels)))
                    .inspect_err(|_| {
                        for n in 0..=used.min(64) {
                            net::forget(&format!("worldcover/{name}/head-{n}"));
                        }
                    })
            })
        })
    }
    fn class(&self, place: Place, metres: f64) -> Result<Option<u8>, Closing> {
        let (lat, lon) = (place.lat(), place.lon());
        let corner = |degrees: f64| ((degrees / 3.0).floor() * 3.0) as i16;
        let (south, west) = (corner(lat), corner(lon));
        let Some(levels) = self.file(south, west)? else {
            return Ok(None);
        };
        // The coarsest picture whose pixels are no bigger than a block.
        let degree = CIRCUMFERENCE / 360.0;
        let fits = |level: &Level| 3.0 * degree / f64::from(level.width) <= metres * 1.05;
        let n = levels.iter().rposition(fits).unwrap_or(0);
        let level = &levels[n];
        let along = |t: f64, size: u32| ((t / 3.0 * f64::from(size)) as u32).min(size - 1);
        let x = along(lon - f64::from(west), level.width);
        let y = along(f64::from(south) + 3.0 - lat, level.height);
        let (index, at, len) = level.locate(x, y);
        if len == 0 {
            return Ok(Some(0));
        }
        let block = self.blocks.get(&(south, west, n as u8, index as u32), || {
            net::persist("worldcover", || {
                let name = file_name(south, west);
                let path = format!("worldcover/{name}/{n}-{index}");
                let stored = net::cached(&path, || match self.range(&name, at, len)? {
                    Reply::Found(bytes) if bytes.len() as u64 == len => Ok(Some(bytes)),
                    other => Err(match other {
                        Reply::Found(_) => "a block ended too soon".into(),
                        _ => "a file disappeared".to_owned(),
                    }),
                })?;
                level
                    .decode(&stored.unwrap_or_default())
                    .map(Arc::from)
                    .inspect_err(|_| net::forget(&path))
            })
        })?;
        let [bw, bh] = level.block;
        Ok(Some(block[(y % bh * bw + x % bw) as usize]))
    }
}

/// The three services, shared by every scale.
struct Services {
    land: Heights,
    sea: Heights,
    cover: Cover,
    ranges: Ranges,
}

/// The real Earth, seen at one scale.
pub struct RealEarth {
    services: &'static Services,
    metres: f64,
    zoom: u8,
}

impl RealEarth {
    pub fn new(metres: f64) -> Self {
        static SERVICES: OnceLock<Services> = OnceLock::new();
        let services = SERVICES.get_or_init(|| Services {
            land: Heights::new("mapterhorn", "https://tiles.mapterhorn.com".into()),
            sea: Heights::new("openwaters", "https://tiles.openwaters.io/seascape".into()),
            cover: Cover::new(
                "https://esa-worldcover.s3.eu-central-1.amazonaws.com/v200/2021/map".into(),
            ),
            ranges: Ranges::new(),
        });
        Self::with(services, metres)
    }
    fn with(services: &'static Services, metres: f64) -> Self {
        Self {
            services,
            metres,
            zoom: zoom_for(metres),
        }
    }
}

impl Earth for RealEarth {
    fn land(&self, place: Place) -> Result<f64, Closing> {
        let heights = &self.services.land;
        let zoom = heights.zoom_at(place, self.zoom)?;
        Ok(heights.sample(place, zoom)?.unwrap_or(0.0))
    }
    fn sea_floor(&self, place: Place) -> Result<Option<f64>, Closing> {
        self.services
            .sea
            .sample(place, self.zoom.min(SEA_FLOOR_ZOOM))
    }
    fn cover(&self, place: Place) -> Result<Option<u8>, Closing> {
        self.services.cover.class(place, self.metres)
    }
    fn around(&self, place: Place) -> Result<[f64; 2], Closing> {
        let [low, high] = self.services.ranges.at(&self.services.land, place)?;
        // A pixel of the coarse map is 600 m wide: summits are higher than it says.
        Ok([low, high * 1.04 + 120.0])
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::net::tests::server;

    fn webp(height: impl Fn(i64, i64) -> f64) -> Vec<u8> {
        let mut rgb = vec![];
        for y in 0..SIDE {
            for x in 0..SIDE {
                let v = ((height(x, y) + 32768.0) * 256.0).round() as u32;
                rgb.extend([(v >> 16) as u8, (v >> 8) as u8, v as u8]);
            }
        }
        let mut out = vec![];
        image_webp::WebPEncoder::new(&mut out)
            .encode(&rgb, SIDE as u32, SIDE as u32, image_webp::ColorType::Rgb8)
            .unwrap();
        out
    }

    /// A disk cache of the tests' own, emptied once.
    fn scratch() {
        static ONCE: std::sync::Once = std::sync::Once::new();
        ONCE.call_once(|| {
            let dir = std::env::temp_dir().join(format!("tellus-test-{}", std::process::id()));
            // SAFETY: only these tests touch the variable, and all of them come through here first.
            unsafe { std::env::set_var("TELLUS_DIR", dir) };
        });
    }

    #[test]
    fn the_zoom_matches_the_scale() {
        // 512 px tiles: zoom 12 is 19.1 m a pixel at the equator, zoom 11 is 38.2 m.
        assert_eq!(zoom_for(30.0), 12);
        assert_eq!(zoom_for(100.0), 10);
        assert_eq!(zoom_for(10.0), 13);
        assert_eq!(zoom_for(1.0), 17);
    }

    #[test]
    fn heights_are_continuous_across_tiles_and_fall_back_to_the_coarse_map() {
        scratch();
        // The world is a slope of one metre per zoom 12 pixel; zoom 13 exists for one tile only.
        let base = server(|path, _| {
            let mut parts = path.trim_matches('/').trim_end_matches(".webp").split('/');
            let mut next = || parts.next().unwrap().parse::<i64>().unwrap();
            let (z, x, _) = (next(), next(), next());
            match z {
                12 => (200, webp(|px, _| ((x - 2000) * SIDE + px) as f64)),
                13 if x == 4001 => (
                    200,
                    webp(|px, _| ((x - 4000) * SIDE + px) as f64 / 2.0 - 0.25),
                ),
                _ => (404, vec![]),
            }
        });
        let heights = Heights::new("test-slope", base);
        let at = |px: f64| Place {
            u: (2000.0 * 512.0 + px) / (4096.0 * 512.0),
            v: 0.3,
        };
        for (px, zoom) in [(100.3, 12), (300.7, 13), (511.9, 13), (512.1, 12)] {
            assert_eq!(heights.zoom_at(at(px), 13).unwrap(), zoom, "at {px}");
            let height = heights.sample(at(px), zoom).unwrap().unwrap();
            assert!((height - (px - 0.5)).abs() < 0.6, "{height} at {px}");
        }
    }

    #[test]
    fn an_absent_height_tile_is_sea() {
        scratch();
        let heights = Heights::new("test-absent", server(|_, _| (404, vec![])));
        assert_eq!(heights.sample(Place { u: 0.5, v: 0.5 }, 12), Ok(None));
    }

    #[test]
    fn land_cover_is_read_through_ranges_at_the_right_size() {
        scratch();
        // Level 0 has 1200 pixels a side, so the pixel at (300, 900) is 0.75° E, 2.25° S of the
        // tile's north-west corner. Each level answers with a class of its own.
        let file = crate::cog::tests::tiff(false, 1, 256, &[1200, 600], |n, x, y| {
            if x * 4 / [1200, 600][n] == 1 && y * 4 / [1200, 600][n] == 3 {
                10 + n as u8
            } else {
                0
            }
        });
        let base = server(move |path, range| {
            let (from, to) = range.unwrap();
            if !path.contains("N36W120") {
                (404, vec![])
            } else if from >= file.len() {
                (416, vec![])
            } else {
                (206, file[from..=to.min(file.len() - 1)].to_vec())
            }
        });
        let cover = Cover::new(base);
        let place = Place::from_lat_lon(39.0 - 2.4, -120.0 + 0.9);
        assert_eq!(cover.class(place, 300.0), Ok(Some(10)), "278 m pixels");
        assert_eq!(cover.class(place, 600.0), Ok(Some(11)), "557 m pixels");
        assert_eq!(
            cover.class(Place::from_lat_lon(38.9, -119.9), 300.0),
            Ok(Some(0))
        );
        assert_eq!(
            cover.class(Place::from_lat_lon(10.0, -40.0), 300.0),
            Ok(None)
        );
    }

    #[test]
    fn worldcover_files_are_named_after_their_south_west_corner() {
        assert_eq!(
            file_name(36, -120),
            "ESA_WorldCover_10m_2021_v200_N36W120_Map"
        );
        assert_eq!(file_name(-3, 6), "ESA_WorldCover_10m_2021_v200_S03E006_Map");
        assert!(has_land(27, 84) && !has_land(0, -30));
    }

    #[test]
    fn the_range_around_a_place_holds_its_heights_and_changes_gently() {
        scratch();
        // Hills all over, and one summit.
        let url = server(|path, _| {
            let summit = path.contains("/7/66/45.webp");
            (
                200,
                webp(move |x, y| {
                    let hill = ((x / 7 + y / 9) % 40) as f64 * 10.0;
                    if summit && (x, y) == (300, 260) {
                        4_000.0
                    } else {
                        500.0 + hill
                    }
                }),
            )
        });
        let land = Heights::new("mapterhorn-range", url);
        let ranges = Ranges::new();
        let at = |x: f64, y: f64| {
            let place = Place {
                u: (66.0 + x / 512.0) / 128.0,
                v: (45.0 + y / 512.0) / 128.0,
            };
            ranges.at(&land, place).unwrap()
        };
        let [low, high] = at(300.5, 260.5);
        assert!((3_999.0..4_001.0).contains(&high) && (499.0..800.0).contains(&low));
        assert!(at(20.0, 20.0)[1] < 1_000.0);
        let mut last = at(0.0, 260.5)[1];
        for x in 1..1024 {
            let here = at(f64::from(x) / 2.0, 260.5)[1];
            assert!((here - last).abs() < 130.0, "a step from {last} to {here}");
            last = here;
        }
        // Over the edge between two tiles too.
        assert!((at(511.99, 100.0)[1] - at(512.01, 100.0)[1]).abs() < 2.0);
    }
}
