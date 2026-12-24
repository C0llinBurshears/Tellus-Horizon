//! What people built: which buildings, roads and rails are in a chunk, how high they lie, and
//! their blocks.
//!
//! The maps come in square tiles, each cut off a little outside its edge. Chunks on both sides of
//! an edge must agree, so whatever a building or a bridge needs to know about itself as a whole
//! is worked out from every tile that has a piece of it.
use crate::{
    climate::cover,
    earth::Earth,
    geo::{CIRCUMFERENCE, Place},
    heights::{self, Profile},
    house::{Building, Cell, Rings, Site, bounds, covers, nearest},
    net::{Closing, Lru, lock},
    overture::{Source, Theme, ZOOM},
    pieces::{Piece, SIDES},
    terrain::{self, Chunk, Kind, Scale},
    tiles::{Feature, Point, SIDE, Shape},
};
use Piece::*;
use serde_json::Value;
use std::{
    cmp::Ordering,
    collections::{HashMap, HashSet, VecDeque},
    sync::{Arc, Mutex},
};

/// Coarser than this, houses would be smaller than a block.
pub const COARSEST: f64 = 15.0;
/// Lamps would stand too close beyond this.
const COARSEST_LAMPS: f64 = 8.0;
/// How many tiles go round the world.
const AROUND: f64 = (1u32 << ZOOM) as f64;
/// Shapes that reach this far out of their tile are cut off there.
const CUT: f64 = 60.0;

/// A tile by its column and row. West of the date line columns go on below zero.
type Key = [i32; 2];

struct Outline {
    feature: Feature,
    rings: Rings,
    bounds: [f64; 4],
    cut: bool,
    id: u64,
    parent: Option<u64>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Way {
    Road,
    Walk,
    Rail,
}
struct Road {
    id: u64,
    way: Way,
    line: Vec<Point>,
    bounds: [f64; 4],
    /// Whether each end is only where the tile ends.
    cut: [bool; 2],
    /// Half its width in blocks.
    half: f64,
    /// More important roads lie over less important ones.
    rank: u8,
    surface: Piece,
    /// The line in the middle, if it has one.
    paint: Option<Piece>,
    stripes: bool,
    /// Pavements and lamps: always, or only in town.
    street: Option<bool>,
    bridge: bool,
    /// 0 on the ground, and for bridges which is over which.
    level: i32,
}

/// The heights of the roads in a part of a tile, by their place in it.
type Heights = HashMap<usize, Profile>;
/// A tile, and which of the parts it is divided in.
type Part = (Key, [i32; 2]);

/// A piece of ground of its own kind.
struct Area {
    rings: Rings,
    bounds: [f64; 4],
    /// What it is paved with. Nothing else than that grows no trees either.
    paving: Option<Piece>,
}

/// What an area is paved with, or None where trees may grow on it.
fn ground_kind(layer: &str, class: &str) -> Option<Option<Piece>> {
    Some(match (layer, class) {
        ("infrastructure", "parking" | "runway" | "taxiway" | "taxilane" | "stopway") => {
            Some(GrayConcrete)
        }
        ("infrastructure", "apron" | "helipad" | "bus_station") => Some(LightGrayConcrete),
        ("land_use", "plaza" | "pedestrian") => Some(StoneBricks),
        (
            "land_use",
            "pitch" | "track" | "playground" | "schoolyard" | "fairway" | "green" | "tee"
            | "driving_range" | "bunker" | "farmland" | "vineyard" | "meadow" | "grass"
            | "construction" | "brownfield" | "landfill" | "quarry" | "airfield" | "salt_pond"
            | "beach_resort" | "downhill" | "winter_sports" | "stadium",
        )
        | (
            "land",
            "sand" | "beach" | "bare_rock" | "rock" | "stone" | "scree" | "shingle" | "dune"
            | "grass" | "grassland" | "meadow" | "glacier" | "heath" | "tundra",
        ) => None,
        _ => return None,
    })
}

struct Tile {
    /// The area it is for, in blocks.
    area: [f64; 4],
    outlines: Vec<Outline>,
    roads: Vec<Road>,
    grounds: Vec<Area>,
    /// Single trees on the map.
    trees: Vec<Point>,
    /// Buildings that are drawn as their parts.
    split: HashSet<u64>,
}

/// A bridge and all that it is joined to: the places where it comes down to the ground with their
/// heights. None for a tangle.
struct Span {
    ends: Vec<(Point, f64)>,
}
type Ends = Option<Arc<Span>>;

impl Span {
    /// The height straight between the ends, and how far the nearest of them is.
    fn straight(&self, p: Point) -> (f64, f64) {
        let (mut sum, mut weight, mut closest) = (0.0, 0.0, f64::MAX);
        for (end, height) in &self.ends {
            let far = (p[0] - end[0]).hypot(p[1] - end[1]);
            closest = closest.min(far);
            let w = 1.0 / far.max(0.01);
            (sum, weight) = (sum + w * height, weight + w);
        }
        (sum / weight, closest)
    }
}
/// Metres from a road up to the one over it.
const CLEAR: f64 = 6.5;
/// How many joined pieces a bridge may have.
const TANGLE: usize = 2000;
/// Metres around a part of a tile that matter for its heights.
const MARGIN: f64 = 320.0;

pub struct Town {
    source: Box<dyn Source>,
    scale: Scale,
    roads: bool,
    buildings: bool,
    tiles: Lru<Key, Arc<Tile>>,
    raised: Lru<(u64, i32), Arc<Building>>,
    bridges: Mutex<HashMap<(Key, usize), Ends>>,
    heights: Lru<Part, Arc<Heights>>,
}

/// The heights of the land a chunk asks for, each worked out once.
struct Ground<'a> {
    earth: &'a dyn Earth,
    scale: &'a Scale,
    known: HashMap<Cell, (i32, bool)>,
}
impl Ground<'_> {
    /// The highest block of land or water, and whether it is water.
    fn at(&mut self, cell: Cell) -> Result<(i32, bool), Closing> {
        if let Some(known) = self.known.get(&cell) {
            return Ok(*known);
        }
        let mut spot = terrain::spot(self.earth, self.scale, cell[0], cell[1])?;
        let metres = terrain::height(self.earth, self.scale, &mut spot)?;
        let found = match spot.kind {
            Kind::Sea => (self.scale.sea, true),
            kind => (
                self.scale.level(metres, spot.place, false),
                kind == Kind::Fresh,
            ),
        };
        self.known.insert(cell, found);
        Ok(found)
    }
    /// The height to build at: dry.
    fn floor(&mut self, cell: Cell) -> Result<i32, Closing> {
        let (y, wet) = self.at(cell)?;
        Ok(y + i32::from(wet))
    }
}

fn cell_of(p: Point) -> Cell {
    p.map(|v| v.floor() as i32)
}
fn named(text: &str) -> u64 {
    text.bytes().fold(0xcbf2_9ce4_8422_2325, |h, b| {
        (h ^ u64::from(b)).wrapping_mul(0x100_0000_01b3)
    })
}
fn meets(a: [f64; 4], b: [f64; 4], reach: f64) -> bool {
    a[0] - reach < b[2] && b[0] < a[2] + reach && a[1] - reach < b[3] && b[1] < a[3] + reach
}
/// The direction of a line's piece that is changed most, and where on it a point is.
fn dominant(a: Point, b: Point, p: Point) -> f64 {
    if (b[0] - a[0]).abs() >= (b[1] - a[1]).abs() {
        p[0]
    } else {
        p[1]
    }
}

/// Where along a line, from 0 to 1, a flag holds.
fn spans(flags: &Value, flag: &str) -> Vec<[f64; 2]> {
    let rules = flags.as_array().map(Vec::as_slice).unwrap_or_default();
    let has = |rule: &&Value| {
        let values = rule["values"].as_array();
        values.is_some_and(|all| all.iter().any(|v| v == flag))
    };
    rules
        .iter()
        .filter(has)
        .map(|rule| {
            let end = |i: usize, all: f64| rule["between"][i].as_f64().unwrap_or(all);
            [end(0, 0.0), end(1, 1.0)]
        })
        .collect()
}
/// Which level a road is at, at a share of its length, or anywhere on it if that isn't known.
fn level_at(rules: &Value, share: Option<f64>) -> i32 {
    let rules = rules.as_array().map(Vec::as_slice).unwrap_or_default();
    let fits = |rule: &&Value| {
        let end = |i: usize, all: f64| rule["between"][i].as_f64().unwrap_or(all);
        share.is_none_or(|s| s >= end(0, 0.0) && s <= end(1, 1.0))
    };
    let values = rules
        .iter()
        .filter(fits)
        .filter_map(|r| r["value"].as_i64());
    values.max().unwrap_or(0).clamp(-9, 9) as i32
}
fn length(line: &[Point]) -> f64 {
    line.windows(2)
        .map(|w| (w[1][0] - w[0][0]).hypot(w[1][1] - w[0][1]))
        .sum()
}

/// For a line that its tile may have cut: the whole line's share, from 0 to 1, at its start and
/// per length. None when that can't be told.
fn shares(
    line: &[Point],
    cut: bool,
    connectors: &Value,
    places: &HashMap<&str, Point>,
) -> Option<[f64; 2]> {
    let all = length(line);
    if !cut {
        return (all > 0.0).then(|| [0.0, 1.0 / all]);
    }
    // Overture says how far along the junctions are, and the tile where they are.
    let mut known: Vec<[f64; 2]> = Vec::new();
    for junction in connectors.as_array()? {
        let place = junction["connector_id"]
            .as_str()
            .and_then(|id| places.get(id));
        let (Some(place), Some(at)) = (place, junction["at"].as_f64()) else {
            continue;
        };
        let mut before = 0.0;
        let mut best: Option<(f64, f64)> = None;
        for pair in line.windows(2) {
            let (on, far) = nearest(*place, pair[0], pair[1]);
            let here = before + (on[0] - pair[0][0]).hypot(on[1] - pair[0][1]);
            if far < 2.5 && best.is_none_or(|(least, _)| far < least) {
                best = Some((far, here));
            }
            before += length(pair);
        }
        known.extend(best.map(|(_, here)| [here, at]));
    }
    let first = known.iter().min_by(|a, b| a[0].total_cmp(&b[0]))?;
    let last = known.iter().max_by(|a, b| a[0].total_cmp(&b[0]))?;
    let per = (last[1] - first[1]) / (last[0] - first[0]);
    (per.is_finite() && per != 0.0).then(|| [first[1] - first[0] * per, per])
}

/// Follow a cut line through the tiles after it (or `back`, before it): how much longer it is.
/// `lines` gives the lines of the same road in a tile, by the tile's place among those around.
fn beyond(
    line: &[Point],
    back: bool,
    lines: &mut dyn FnMut([i32; 2]) -> Result<Vec<Vec<Point>>, Closing>,
) -> Result<Option<f64>, Closing> {
    let tip = |line: &[Point]| if back { line.first() } else { line.last() }.copied();
    let Some(mut end) = tip(line) else {
        return Ok(None);
    };
    let mut more = 0.0;
    for _ in 0..40 {
        let tile = end.map(|v| (v / SIDE).floor() as i32);
        let corner = tile.map(|t| f64::from(t) * SIDE);
        let mut next: Option<(f64, Point, bool)> = None;
        for line in lines(tile)? {
            let line: Vec<Point> = line
                .iter()
                .map(|p| [p[0] + corner[0], p[1] + corner[1]])
                .collect();
            let mut before = 0.0;
            let mut best = (2.5, 0.0);
            for pair in line.windows(2) {
                let (on, far) = nearest(end, pair[0], pair[1]);
                if far < best.0 {
                    best = (far, before + (on[0] - pair[0][0]).hypot(on[1] - pair[0][1]));
                }
                before += length(pair);
            }
            let Some(tip) = tip(&line).filter(|_| best.0 < 2.5) else {
                continue;
            };
            let rest = if back { best.1 } else { before - best.1 };
            let cut = (0..2).any(|i| tip[i] < corner[i] - CUT || tip[i] > corner[i] + SIDE + CUT);
            if next.is_none_or(|(most, ..)| rest > most) {
                next = Some((rest, tip, cut));
            }
        }
        let Some((rest, tip, cut)) = next else {
            return Ok(None);
        };
        more += rest;
        if !cut {
            return Ok(Some(more));
        }
        if rest < 1.0 {
            return Ok(None);
        }
        end = tip;
    }
    Ok(None)
}

/// The part of a line between two lengths along it.
fn part(line: &[Point], from: f64, to: f64) -> Vec<Point> {
    let mut out: Vec<Point> = Vec::new();
    let mut before = 0.0;
    for pair in line.windows(2) {
        let long = length(pair);
        let at = |s: f64| {
            let t = if long > 0.0 { (s - before) / long } else { 0.0 };
            [0, 1].map(|i| pair[0][i] + (pair[1][i] - pair[0][i]) * t)
        };
        if before + long > from && before < to {
            if out.is_empty() {
                out.push(at(from.max(before)));
            }
            out.push(at(to.min(before + long)));
        }
        before += long;
    }
    out
}

type Section = (Vec<Point>, [bool; 2], bool, Option<f64>);
/// A line in pieces, each with whether it is on a bridge and, where known, the share of the whole
/// line at its middle. Tunnels are left out.
fn pieces(
    line: &[Point],
    cut: [bool; 2],
    share: Option<[f64; 2]>,
    bridges: &[[f64; 2]],
    tunnels: &[[f64; 2]],
) -> Vec<Section> {
    let whole = |span: &[f64; 2]| span[0] <= 0.0 && span[1] >= 1.0;
    if tunnels.iter().any(whole) {
        return Vec::new();
    }
    if bridges.iter().any(whole) {
        let middle = share.map(|[start, per]| start + length(line) / 2.0 * per);
        return vec![(line.to_vec(), cut, true, middle)];
    }
    let Some([start, per]) = share.filter(|_| !(bridges.is_empty() && tunnels.is_empty())) else {
        return vec![(line.to_vec(), cut, false, None)];
    };
    let all = length(line);
    let marks = bridges.iter().chain(tunnels).flatten();
    let mut stops: Vec<f64> = marks.map(|share| (share - start) / per).collect();
    stops.retain(|s| *s > 0.01 && *s < all - 0.01);
    stops.extend([0.0, all]);
    stops.sort_by(f64::total_cmp);
    stops.dedup_by(|a, b| (*a - *b).abs() < 0.01);
    let last = stops.len().saturating_sub(2);
    let on = |spans: &[[f64; 2]], s: f64| {
        let share = start + s * per;
        spans.iter().any(|[a, b]| share > *a && share < *b)
    };
    let between = stops.windows(2).enumerate();
    between
        .filter(|(_, w)| !on(tunnels, f64::midpoint(w[0], w[1])))
        .map(|(i, w)| {
            let ends = [i == 0 && cut[0], i == last && cut[1]];
            let middle = f64::midpoint(w[0], w[1]);
            let share = Some(start + middle * per);
            (part(line, w[0], w[1]), ends, on(bridges, middle), share)
        })
        .filter(|(line, ..)| line.len() > 1)
        .collect()
}

/// Rank, width in metres, surface, middle line and pavements by class.
type Kindred = (u8, f64, Piece, bool, Option<bool>);
fn road_class(class: &str, subclass: &str) -> Kindred {
    match (class, subclass) {
        ("motorway" | "trunk" | "primary" | "secondary" | "tertiary", "link") => {
            (8, 5.0, GrayConcrete, false, None)
        }
        ("motorway", _) => (12, 11.0, GrayConcrete, true, None),
        ("trunk", _) => (11, 10.0, GrayConcrete, true, None),
        ("primary", _) => (10, 10.0, GrayConcrete, true, Some(false)),
        ("secondary", _) => (9, 9.0, GrayConcrete, true, Some(false)),
        ("tertiary", _) => (8, 8.0, GrayConcrete, true, Some(false)),
        ("residential", _) => (7, 7.0, GrayConcrete, false, Some(true)),
        ("living_street", _) => (6, 6.0, GrayConcrete, false, Some(true)),
        ("service", "driveway" | "alley") => (4, 3.0, GrayConcrete, false, None),
        ("service", _) => (4, 4.5, GrayConcrete, false, None),
        ("pedestrian", _) => (3, 5.0, StoneBricks, false, None),
        ("track", _) => (3, 3.0, CoarseDirt, false, None),
        ("cycleway", _) => (2, 2.2, GrayConcrete, false, None),
        ("footway", _) => (2, 2.0, SmoothStone, false, None),
        ("steps", _) => (2, 2.0, StoneBricks, false, None),
        ("path" | "bridleway", _) => (1, 1.4, DirtPath, false, None),
        _ => (5, 6.0, GrayConcrete, false, None),
    }
}

impl Town {
    pub fn new(source: Box<dyn Source>, scale: Scale, roads: bool, buildings: bool) -> Self {
        Self {
            source,
            scale,
            roads,
            buildings,
            tiles: Lru::new(24),
            raised: Lru::new(3000),
            bridges: Mutex::new(HashMap::new()),
            heights: Lru::new(160),
        }
    }

    /// Blocks in a metre here, along the ground and upwards.
    fn size(&self, place: Place) -> [f64; 2] {
        let stretch = place.stretch();
        let tall = if self.scale.stretch { stretch } else { 1.0 };
        [stretch / self.scale.metres, tall / self.scale.metres]
    }
    /// Blocks along a tile's side.
    fn side(&self) -> f64 {
        CIRCUMFERENCE / self.scale.metres / AROUND
    }
    fn key(&self, [x, z]: Point) -> Key {
        [x, z].map(|v| (v / self.side() + AROUND / 2.0).floor() as i32)
    }
    fn place(&self, [x, z]: Point) -> Place {
        Place::from_block(x, z, self.scale.metres)
    }

    fn tile(&self, key: Key) -> Result<Arc<Tile>, Closing> {
        self.tiles.get(&key, || self.load(key).map(Arc::new))
    }
    fn load(&self, [tx, tz]: Key) -> Result<Tile, Closing> {
        let side = self.side();
        let corner = [tx, tz].map(|t| (f64::from(t) - AROUND / 2.0) * side);
        let mut tile = Tile {
            area: [corner[0], corner[1], corner[0] + side, corner[1] + side],
            outlines: Vec::new(),
            roads: Vec::new(),
            grounds: Vec::new(),
            trees: Vec::new(),
            split: HashSet::new(),
        };
        if !(0..1 << ZOOM).contains(&tz) {
            return Ok(tile);
        }
        let (x, y) = (tx.rem_euclid(1 << ZOOM) as u32, tz as u32);
        let block = |p: &Point| [0, 1].map(|i| corner[i] + p[i] / SIDE * side);
        let outside = |p: &Point| p.iter().any(|v| *v < -CUT || *v > SIDE + CUT);
        if self.buildings {
            for (layer, feature) in self.source.features(Theme::Buildings, x, y)?.iter() {
                let Shape::Area(area) = &feature.shape else {
                    continue;
                };
                let rings: Rings = area
                    .iter()
                    .filter(|ring| ring.len() > 2)
                    .map(|ring| ring.iter().map(block).collect())
                    .collect();
                let below = feature.number("level").is_some_and(|level| level < 0.0);
                if rings.is_empty() || below || feature.is("is_underground") {
                    continue;
                }
                let parent = (layer == "building_part")
                    .then(|| feature.text("building_id").map(named))
                    .flatten();
                tile.split.extend(parent);
                tile.outlines.push(Outline {
                    bounds: bounds(rings.iter().flatten()),
                    cut: area.iter().flatten().any(outside),
                    id: feature.text("id").map_or_else(
                        || rings[0][0][0].to_bits() ^ rings[0][0][1].to_bits().rotate_left(9),
                        named,
                    ),
                    parent,
                    rings,
                    feature: feature.without_shape(),
                });
            }
        }
        // Doors look for roads even where none are drawn.
        let features = self.source.features(Theme::Transportation, x, y)?;
        let mut places: HashMap<&str, Point> = HashMap::new();
        for (_, feature) in features.iter().filter(|(layer, _)| layer == "connector") {
            if let (Shape::Points(points), Some(id)) = (&feature.shape, feature.text("id")) {
                places.extend(points.first().map(|p| (id, *p)));
            }
        }
        for (_, feature) in features.iter().filter(|(layer, _)| layer == "segment") {
            self.add_road(
                [tx, tz],
                feature,
                &places,
                &block,
                &outside,
                &mut tile.roads,
            )?;
        }
        self.add_grounds([tx, tz], &mut tile)?;
        Ok(tile)
    }

    /// Car parks, runways, pitches and single trees. Their tiles are twice as big.
    fn add_grounds(&self, key: Key, tile: &mut Tile) -> Result<(), Closing> {
        let zoom = Theme::Base.zoom();
        let side = self.side() * 2.0;
        let [px, pz] = key.map(|t| t.div_euclid(2));
        let corner = [px, pz].map(|t| (f64::from(t) - AROUND / 4.0) * side);
        let block = |p: &Point| [0, 1].map(|i| corner[i] + p[i] / SIDE * side);
        let (x, y) = (px.rem_euclid(1 << zoom) as u32, pz as u32);
        let area = tile.area;
        for (layer, feature) in self.source.features(Theme::Base, x, y)?.iter() {
            let class = feature.text("class").unwrap_or_default();
            if feature.number("level").is_some_and(|level| level < 0.0) {
                continue;
            }
            match &feature.shape {
                Shape::Points(points) if class == "tree" => {
                    let points = points.iter().map(block);
                    tile.trees
                        .extend(points.filter(|p| meets([p[0], p[1], p[0], p[1]], area, 8.0)));
                }
                Shape::Area(rings) => {
                    let Some(paving) = ground_kind(layer, class) else {
                        continue;
                    };
                    let rings: Rings = rings
                        .iter()
                        .filter(|ring| ring.len() > 2)
                        .map(|ring| ring.iter().map(block).collect())
                        .collect();
                    let bounds = bounds(rings.iter().flatten());
                    if !rings.is_empty() && meets(bounds, area, 8.0) {
                        tile.grounds.push(Area {
                            rings,
                            bounds,
                            paving,
                        });
                    }
                }
                Shape::Lines(lines) if layer == "infrastructure" => {
                    let metres = match class {
                        "runway" => 45.0,
                        "taxiway" | "taxilane" => 18.0,
                        _ => continue,
                    };
                    for line in lines.iter().filter(|line| line.len() > 1) {
                        let line: Vec<Point> = line.iter().map(block).collect();
                        let bounds = bounds(&line);
                        let [wide, _] = self.size(self.place(line[0]));
                        let half = metres * wide / 2.0;
                        if !meets(bounds, area, half + 8.0) {
                            continue;
                        }
                        let paint = if class == "runway" {
                            WhiteConcrete
                        } else {
                            YellowConcrete
                        };
                        tile.roads.push(Road {
                            // Where it is, as it has no name of its own here.
                            id: line[0][0].to_bits() ^ line[0][1].to_bits().rotate_left(9),
                            way: Way::Road,
                            line,
                            bounds,
                            cut: [true; 2],
                            half: half.max(0.5),
                            rank: 3,
                            surface: GrayConcrete,
                            paint: (half >= 3.0).then_some(paint),
                            stripes: false,
                            street: None,
                            bridge: false,
                            level: 0,
                        });
                    }
                }
                _ => {}
            }
        }
        Ok(())
    }

    /// The single trees on the map that would stand near a chunk, but not in a building or in
    /// the middle of a road.
    pub fn trees(&self, area: [f64; 4]) -> Result<Vec<Cell>, Closing> {
        let mut found = Vec::new();
        let (low, high) = (self.key([area[0], area[1]]), self.key([area[2], area[3]]));
        for tx in low[0]..=high[0] {
            for tz in low[1]..=high[1] {
                let tile = self.tile([tx, tz])?;
                for p in &tile.trees {
                    let here = [p[0], p[1], p[0], p[1]];
                    // A tree near an edge is in both tiles.
                    if self.key(*p) != [tx, tz] || !meets(here, area, 0.0) {
                        continue;
                    }
                    let cell = cell_of(*p);
                    let built = tile
                        .outlines
                        .iter()
                        .any(|o| meets(o.bounds, here, 1.0) && covers(&o.rings, cell));
                    let on_road = |road: &Road| {
                        Hit::on(road, *p).is_some_and(|hit| hit.far <= road.half + 0.7)
                    };
                    if !built && !tile.roads.iter().any(on_road) {
                        found.push(cell);
                    }
                }
            }
        }
        Ok(found)
    }

    fn add_road(
        &self,
        key: Key,
        feature: &Feature,
        places: &HashMap<&str, Point>,
        block: &dyn Fn(&Point) -> Point,
        outside: &dyn Fn(&Point) -> bool,
        roads: &mut Vec<Road>,
    ) -> Result<(), Closing> {
        let Shape::Lines(lines) = &feature.shape else {
            return Ok(());
        };
        let class = feature.text("class").unwrap_or_default();
        let subclass = feature.text("subclass").unwrap_or_default();
        let (way, flags) = match feature.text("subtype") {
            Some("road") => {
                let foot = matches!(
                    class,
                    "footway" | "steps" | "path" | "bridleway" | "cycleway"
                );
                let way = if foot { Way::Walk } else { Way::Road };
                (way, feature.json("road_flags"))
            }
            Some("rail") => (Way::Rail, feature.json("rail_flags")),
            _ => return Ok(()),
        };
        let has = |flag: &str| !spans(&flags, flag).is_empty();
        if ["is_under_construction", "is_abandoned", "is_indoor"]
            .into_iter()
            .any(has)
        {
            return Ok(());
        }
        let bridges = spans(&flags, "is_bridge");
        // Underground railways are, unless they are on a bridge.
        if way == Way::Rail && class == "subway" && bridges.is_empty() {
            return Ok(());
        }
        let (rank, mut metres, mut surface, paint, street) = match way {
            Way::Rail => (6, 3.0, Gravel, false, None),
            _ => road_class(class, subclass),
        };
        if way != Way::Rail {
            let rules = feature.json("width_rules");
            if let Some(width) = rules[0]["value"].as_f64() {
                metres = width.clamp(1.0, 30.0);
            }
            match feature.json("road_surface")[0]["value"].as_str() {
                Some("gravel") => surface = Gravel,
                Some("dirt" | "unpaved") if surface != DirtPath => surface = CoarseDirt,
                Some("paving_stones") => surface = StoneBricks,
                _ => {}
            }
        }
        let tunnels = spans(&flags, "is_tunnel");
        let connectors = feature.json("connectors");
        let levels = feature.json("level_rules");
        // One-way roads have no line between the ways.
        let one_way = feature
            .json("access_restrictions")
            .as_array()
            .is_some_and(|rules| {
                rules.iter().any(|rule| {
                    let when = &rule["when"];
                    rule["access_type"] == "denied"
                        && when["heading"] == "backward"
                        && when["mode"].is_null()
                        && when["using"].is_null()
                })
            });
        for line in lines.iter().filter(|line| line.len() > 1) {
            let cut = [line.first(), line.last()].map(|end| end.is_some_and(outside));
            let mut share = shares(line, cut[0] || cut[1], &connectors, places);
            let partly = bridges
                .iter()
                .chain(&tunnels)
                .any(|s| s[0] > 0.0 || s[1] < 1.0);
            if share.is_none() && partly {
                share = self.follow(key, feature, line, cut)?;
            }
            for (line, cut, bridge, share) in pieces(line, cut, share, &bridges, &tunnels) {
                let line: Vec<Point> = line.iter().map(block).collect();
                let place = self.place(line[line.len() / 2]);
                let half = (metres * self.size(place)[0] / 2.0).max(0.5);
                let yellow = (-170.0..-30.0).contains(&place.lon()) && !one_way;
                roads.push(Road {
                    id: named(feature.text("id").unwrap_or_default()),
                    way,
                    bounds: bounds(&line),
                    line,
                    cut,
                    half,
                    rank,
                    surface,
                    paint: (paint && half >= 3.0 && surface == GrayConcrete).then_some(if yellow {
                        YellowConcrete
                    } else {
                        WhiteConcrete
                    }),
                    stripes: subclass == "crosswalk" && half >= 0.9,
                    street: street.filter(|_| half >= 2.0),
                    bridge,
                    level: if bridge {
                        level_at(&levels, share).max(1)
                    } else {
                        0
                    },
                });
            }
        }
        Ok(())
    }

    /// [`shares`] for a line whose own tile doesn't show enough of it.
    fn follow(
        &self,
        [tx, tz]: Key,
        feature: &Feature,
        line: &[Point],
        cut: [bool; 2],
    ) -> Result<Option<[f64; 2]>, Closing> {
        let id = feature.text("id");
        let mut lines = |[dx, dz]: [i32; 2]| {
            let (x, z) = ((tx + dx).rem_euclid(1 << ZOOM), tz + dz);
            if !(0..1 << ZOOM).contains(&z) {
                return Ok(Vec::new());
            }
            let all = self
                .source
                .features(Theme::Transportation, x as u32, z as u32)?;
            let same = all.iter().filter(|(_, f)| f.text("id") == id);
            Ok(same
                .filter_map(|(_, f)| match &f.shape {
                    Shape::Lines(lines) => Some(lines.clone()),
                    _ => None,
                })
                .flatten()
                .collect())
        };
        let mut more = [0.0; 2];
        for (i, back) in [true, false].into_iter().enumerate() {
            if cut[i] {
                let Some(rest) = beyond(line, back, &mut lines)? else {
                    return Ok(None);
                };
                more[i] = rest;
            }
        }
        let all = more[0] + length(line) + more[1];
        Ok((all > 0.0).then(|| [more[0] / all, 1.0 / all]))
    }

    /// Every piece of a building that reaches over its tile's edge.
    fn gather(&self, key: Key, id: u64) -> Result<Vec<(Arc<Tile>, usize)>, Closing> {
        let mut found = Vec::new();
        let mut seen = HashSet::from([key]);
        let mut todo = VecDeque::from([key]);
        while let Some(key) = todo.pop_front() {
            let tile = self.tile(key)?;
            let Some(index) = tile.outlines.iter().position(|o| o.id == id) else {
                continue;
            };
            let b = tile.outlines[index].bounds;
            let (low, high) = (self.key([b[0], b[1]]), self.key([b[2], b[3]]));
            for x in low[0]..=high[0] {
                for z in low[1]..=high[1] {
                    if seen.len() < 64 && seen.insert([x, z]) {
                        todo.push_back([x, z]);
                    }
                }
            }
            found.push((key, tile, index));
        }
        found.sort_by_key(|(key, ..)| *key);
        Ok(found.into_iter().map(|(_, tile, i)| (tile, i)).collect())
    }

    fn building(
        &self,
        key: Key,
        index: usize,
        ground: &mut Ground<'_>,
    ) -> Result<Arc<Building>, Closing> {
        let tile = self.tile(key)?;
        let outline = &tile.outlines[index];
        let world = key[0].div_euclid(1 << ZOOM);
        self.raised.get(&(outline.id, world), || {
            let b = outline.bounds;
            let a = tile.area;
            let within = b[0] >= a[0] && b[1] >= a[1] && b[2] < a[2] && b[3] < a[3];
            let all = if within {
                vec![(tile.clone(), index)]
            } else {
                self.gather(key, outline.id)?
            };
            // The first tile that has all of it speaks for it everywhere.
            let whole = all.iter().find(|(tile, i)| !tile.outlines[*i].cut);
            let rings = match whole {
                Some((tile, i)) => tile.outlines[*i].rings.clone(),
                None => {
                    let parts = all.iter().flat_map(|(tile, i)| &tile.outlines[*i].rings);
                    parts.cloned().collect()
                }
            };
            let around = bounds(rings.iter().flatten());
            let middle = [
                f64::midpoint(around[0], around[2]),
                f64::midpoint(around[1], around[3]),
            ];
            let [wide, tall] = self.size(self.place(middle));
            let home = self.tile(self.key(middle))?;
            let near: Vec<&Road> = home
                .roads
                .iter()
                .filter(|r| r.way != Way::Rail && !r.bridge && meets(r.bounds, around, 60.0))
                .collect();
            let road = |p: Point| {
                let lines = near.iter().flat_map(|r| r.line.windows(2));
                lines
                    .map(|w| nearest(p, w[0], w[1]).1)
                    .fold(f64::MAX, f64::min)
            };
            // A part stands where its building does.
            let base = match outline.parent {
                Some(parent) => match tile.outlines.iter().position(|o| o.id == parent) {
                    Some(index) => Some(self.building(key, index, ground)?.base),
                    None => None,
                },
                None => None,
            };
            let site = Site {
                feature: &outline.feature,
                rings: &rings,
                whole: whole.is_some(),
                // Parts look alike.
                seed: outline.parent.unwrap_or(outline.id),
                wide,
                tall,
            };
            Building::plan(&site, base, &mut |cell| ground.floor(cell), &road).map(Arc::new)
        })
    }

    /// The places where a bridge, and all that it is joined to, comes down to the ground.
    fn ends(&self, key: Key, index: usize, ground: &mut Ground<'_>) -> Result<Ends, Closing> {
        if let Some(known) = lock(&self.bridges).get(&(key, index)) {
            return Ok(known.clone());
        }
        let mut seen = HashSet::from([(key, index)]);
        let mut todo = VecDeque::from([(key, index)]);
        let mut ends: Vec<Point> = Vec::new();
        while let Some((key, index)) = todo.pop_front() {
            if seen.len() > TANGLE {
                break;
            }
            let tile = self.tile(key)?;
            let road = &tile.roads[index];
            let (Some(first), Some(last)) = (road.line.first(), road.line.last()) else {
                continue;
            };
            for (end, cut) in [(*first, road.cut[0]), (*last, road.cut[1])] {
                let there = self.key(end);
                let next = self.tile(there)?;
                let mut joined = false;
                for (i, other) in next.roads.iter().enumerate() {
                    if !other.bridge || other.way != road.way || (there, i) == (key, index) {
                        continue;
                    }
                    let joins = if cut {
                        // The same road goes on in the next tile.
                        other.id == road.id
                            && other
                                .line
                                .windows(2)
                                .any(|w| nearest(end, w[0], w[1]).1 < 1.5)
                    } else {
                        let ends = [
                            (other.line.first(), other.cut[0]),
                            (other.line.last(), other.cut[1]),
                        ];
                        ends.iter().any(|(p, cut)| {
                            !cut && p.is_some_and(|p| (p[0] - end[0]).hypot(p[1] - end[1]) < 1.5)
                        })
                    };
                    if joins {
                        joined = true;
                        if seen.insert((there, i)) {
                            todo.push_back((there, i));
                        }
                    }
                }
                let new = |p: &Point| (p[0] - end[0]).hypot(p[1] - end[1]) > 1.5;
                if !joined && !cut && ends.iter().all(new) {
                    ends.push(end);
                }
            }
        }
        let known: Ends = if seen.len() > TANGLE || ends.is_empty() {
            None
        } else {
            // In one order, whichever piece this started from.
            ends.sort_by(|a, b| a[0].total_cmp(&b[0]).then(a[1].total_cmp(&b[1])));
            let mut heights = Vec::with_capacity(ends.len());
            for end in ends {
                heights.push((end, f64::from(ground.floor(cell_of(end))?)));
            }
            Some(Arc::new(Span { ends: heights }))
        };
        let mut bridges = lock(&self.bridges);
        if bridges.len() > 20_000 {
            bridges.clear();
        }
        bridges.extend(seen.into_iter().map(|piece| (piece, known.clone())));
        Ok(known)
    }

    /// Which part of a tile a point is in. Parts are about as big as what matters around them.
    fn part(&self, key: Key, p: Point) -> Part {
        let count = self.parts();
        let part = [0, 1].map(|i| {
            let share = p[i] / self.side() + AROUND / 2.0 - f64::from(key[i]);
            ((share * f64::from(count)) as i32).clamp(0, count - 1)
        });
        (key, part)
    }
    fn parts(&self) -> i32 {
        ((self.side() * self.scale.metres / 600.0) as i32).clamp(1, 4)
    }

    /// The heights of a tile's roads in one part of it.
    fn heights(&self, part: Part, ground: &mut Ground<'_>) -> Result<Arc<Heights>, Closing> {
        self.heights.get(&part, || {
            let ((key, sub), count) = (part, f64::from(self.parts()));
            let side = self.side();
            let from = [0, 1]
                .map(|i| (f64::from(key[i]) - AROUND / 2.0 + f64::from(sub[i]) / count) * side);
            let to = from.map(|v| v + side / count);
            let [wide, tall] = self.size(self.place(from));
            let margin = MARGIN * wide.max(tall);
            let area = [from[0], from[1], to[0], to[1]];
            let low = self.key(from.map(|v| v - margin));
            let high = self.key(to.map(|v| v + margin));
            let mut tiles = Vec::new();
            for tx in low[0]..=high[0] {
                for tz in low[1]..=high[1] {
                    tiles.push(([tx, tz], self.tile([tx, tz])?));
                }
            }
            let near: Vec<(Key, usize, &Road)> = tiles
                .iter()
                .flat_map(|(key, tile)| tile.roads.iter().enumerate().map(|(i, r)| (*key, i, r)))
                .filter(|(.., road)| meets(road.bounds, area, margin))
                .collect();
            let lines: Vec<heights::Line<'_>> = near
                .iter()
                .map(|(.., road)| heights::Line {
                    points: &road.line,
                    level: road.level,
                    half: road.half,
                    walk: road.way == Way::Walk,
                    slope: match road.way {
                        Way::Rail => 0.07,
                        Way::Walk => 0.25,
                        Way::Road if road.rank > 7 => 0.1,
                        Way::Road => 0.15,
                    },
                    id: road.id,
                })
                .collect();
            let all = heights::profiles(&lines, (CLEAR * tall).max(3.0), tall, &mut |line, p| {
                let (key, index, road) = near[line];
                let (land, wet) = ground.at(cell_of(p))?;
                let straight = if road.bridge {
                    self.ends(key, index, ground)?.map(|span| span.straight(p))
                } else {
                    None
                };
                Ok(heights::Site {
                    ground: f64::from(land),
                    wet,
                    straight,
                })
            })?;
            let own = near.iter().zip(all).filter(|((at, ..), _)| *at == key);
            Ok(Arc::new(
                own.filter_map(|((_, i, _), profile)| Some((*i, profile?)))
                    .collect(),
            ))
        })
    }

    /// How high a road lies at the place of a hit.
    fn level(
        &self,
        heights: &Heights,
        index: usize,
        hit: &Hit<'_>,
        ground: &mut Ground<'_>,
    ) -> Result<i32, Closing> {
        let profile = heights
            .get(&index)
            .map(|profile| profile.at(hit.from_start));
        if let Some(height) = profile.filter(|_| hit.road.bridge) {
            return Ok(height.round() as i32);
        }
        let floor = ground.floor(cell_of(hit.at))?;
        Ok(profile.map_or(floor, |height| floor.max(height.round() as i32)))
    }

    /// Whether a tree at a place would stand in a building or on a road, or too near to one.
    pub fn busy(&self, cell: Cell) -> Result<bool, Closing> {
        let p = cell.map(|v| f64::from(v) + 0.5);
        let here = [p[0], p[1], p[0], p[1]];
        let tile = self.tile(self.key(p))?;
        let near = |rings: &Rings| {
            let around = [
                [0, 0],
                [4, 0],
                [-4, 0],
                [0, 4],
                [0, -4],
                [3, 3],
                [-3, 3],
                [3, -3],
                [-3, -3],
            ];
            around
                .iter()
                .any(|[dx, dz]| covers(rings, [cell[0] + dx, cell[1] + dz]))
        };
        let built = self.buildings
            && tile
                .outlines
                .iter()
                .any(|o| meets(o.bounds, here, 4.0) && near(&o.rings));
        let on_road = |road: &Road| Hit::on(road, p).is_some_and(|hit| hit.far <= road.half + 2.9);
        let bare = tile.grounds.iter().any(|area| {
            let near = |rings: &Rings| {
                if area.paving.is_some() {
                    near(rings)
                } else {
                    covers(rings, cell)
                }
            };
            meets(area.bounds, here, 4.0) && near(&area.rings)
        });
        Ok(built || bare || self.roads && tile.roads.iter().any(on_road))
    }

    /// Change a chunk's ground where something is built, and return the blocks to put on it, in
    /// order.
    pub fn build(
        &self,
        chunk: &mut Chunk,
        earth: &dyn Earth,
    ) -> Result<Vec<([i32; 3], Piece)>, Closing> {
        let scale = self.scale;
        let mut ground = Ground {
            earth,
            scale: &scale,
            known: HashMap::new(),
        };
        let mut out = Vec::new();
        let corner = [chunk.x * 16, chunk.z * 16];
        let [x0, z0] = corner.map(f64::from);
        let (low, high) = (self.key([x0, z0]), self.key([x0 + 15.5, z0 + 15.5]));
        // What each column already has: a building or a road.
        let mut taken = [false; 256];
        for tx in low[0]..=high[0] {
            for tz in low[1]..=high[1] {
                let key = [tx, tz];
                let tile = self.tile(key)?;
                let mine = |cell: &Cell| self.key(cell.map(|v| f64::from(v) + 0.5)) == key;
                let cells: Vec<Cell> = (0..256)
                    .map(|i| [corner[0] + i % 16, corner[1] + i / 16])
                    .filter(mine)
                    .collect();
                if self.buildings {
                    self.add_buildings(
                        key,
                        &tile,
                        &cells,
                        chunk,
                        &mut ground,
                        &mut taken,
                        &mut out,
                    )?;
                }
                if self.roads {
                    self.add_roads(key, &tile, &cells, chunk, &mut ground, &mut taken, &mut out)?;
                    pave(&tile, &cells, chunk, &mut taken, &mut out);
                }
            }
        }
        Ok(out)
    }

    #[allow(clippy::too_many_arguments)]
    fn add_buildings(
        &self,
        key: Key,
        tile: &Tile,
        cells: &[Cell],
        chunk: &mut Chunk,
        ground: &mut Ground<'_>,
        taken: &mut [bool; 256],
        out: &mut Vec<([i32; 3], Piece)>,
    ) -> Result<(), Closing> {
        let [x, z] = [chunk.x * 16, chunk.z * 16].map(f64::from);
        let here = [x, z, x + 16.0, z + 16.0];
        for (index, outline) in tile.outlines.iter().enumerate() {
            if !meets(outline.bounds, here, 0.0)
                || outline.parent.is_none() && tile.split.contains(&outline.id)
            {
                continue;
            }
            let rings = &outline.rings;
            let mut building = None;
            for &cell in cells.iter().filter(|cell| covers(rings, **cell)) {
                let building = match &building {
                    Some(building) => building,
                    None => building.insert(self.building(key, index, ground)?),
                };
                let beside = SIDES.map(|[dx, dz]| covers(rings, [cell[0] + dx, cell[1] + dz]));
                let column = chunk.column_mut(cell[0], cell[1]);
                if building.grounded() {
                    // Dig the hill away, or stand in the water.
                    column.ground = column.ground.min(building.base);
                    column.water = None;
                    column.cave_roof = column.cave_roof.min(column.ground - 8);
                }
                let at = column.ground;
                building.column(cell, beside, at, &mut |y, piece| {
                    out.push(([cell[0], y, cell[1]], piece));
                });
                taken[((cell[1] & 15) * 16 + (cell[0] & 15)) as usize] = true;
            }
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn add_roads(
        &self,
        key: Key,
        tile: &Tile,
        cells: &[Cell],
        chunk: &mut Chunk,
        ground: &mut Ground<'_>,
        taken: &mut [bool; 256],
        out: &mut Vec<([i32; 3], Piece)>,
    ) -> Result<(), Closing> {
        let [x, z] = [chunk.x * 16, chunk.z * 16].map(f64::from);
        let here = [x, z, x + 16.0, z + 16.0];
        let near: Vec<(usize, &Road)> = tile
            .roads
            .iter()
            .enumerate()
            .filter(|(_, r)| meets(r.bounds, here, r.half + 6.0))
            .collect();
        if near.is_empty() {
            return Ok(());
        }
        let slot = |cell: &Cell| ((cell[1] & 15) * 16 + (cell[0] & 15)) as usize;
        let lamps = self.lamps(&near, here);
        let mut parts: HashMap<Part, Arc<Heights>> = HashMap::new();
        // The tops of all roads at a column.
        let mut tops: HashMap<Cell, Vec<i32>> = HashMap::new();
        for &cell in cells {
            let p = cell.map(|v| f64::from(v) + 0.5);
            let town = chunk.column(cell[0], cell[1]).spot.cover == cover::BUILT;
            // The road here, and else a pavement.
            let mut best: Option<(usize, Hit<'_>)> = None;
            let mut paved: Option<(usize, Hit<'_>)> = None;
            let mut decks: Vec<(usize, Hit<'_>)> = Vec::new();
            let mut crossing = 0;
            for &(index, road) in &near {
                let Some(hit) = Hit::on(road, p) else {
                    continue;
                };
                if road.bridge {
                    let edge = if road.half >= 2.0 && !hit.past {
                        1.0
                    } else {
                        0.0
                    };
                    if hit.far <= road.half + edge {
                        decks.push((index, hit));
                    }
                    continue;
                }
                let pavement = road.street.is_some_and(|always| always || town);
                let before = |old: &Option<(usize, Hit<'_>)>| {
                    old.as_ref()
                        .is_none_or(|(_, old)| (road.rank, -hit.far) > (old.road.rank, -old.far))
                };
                if hit.far <= road.half {
                    crossing += i32::from(road.way == Way::Road);
                    if before(&best) {
                        best = Some((index, hit));
                    }
                } else if pavement && !hit.past && hit.far <= road.half + 2.0 && before(&paved) {
                    paved = Some((index, hit));
                }
            }
            if best.is_none() && paved.is_none() && decks.is_empty() {
                continue;
            }
            let part = self.part(key, p);
            let heights = if let Some(known) = parts.get(&part) {
                known.clone()
            } else {
                let new = self.heights(part, ground)?;
                parts.insert(part, new.clone());
                new
            };

            // Bridges that are too near to each other's height are one: the middle of one beats
            // the edge of another.
            decks.sort_by(|(_, a), (_, b)| {
                let inner = |hit: &Hit<'_>| (hit.far <= hit.road.half, hit.road.rank, -hit.far);
                inner(b).partial_cmp(&inner(a)).unwrap_or(Ordering::Equal)
            });
            let mut above: Vec<(i32, Hit<'_>)> = Vec::new();
            for (index, hit) in decks {
                let deck = self.level(&heights, index, &hit, ground)?;
                if above.iter().all(|(other, _)| (deck - other).abs() > 3) {
                    above.push((deck, hit));
                }
            }

            let busy = &mut taken[slot(&cell)];
            let on_road = best.is_some();
            let mut surface = None;
            if let Some((index, hit)) = best.or(paved).filter(|_| !*busy) {
                let level = self.level(&heights, index, &hit, ground)?;
                let meets = |(deck, _): &(i32, Hit<'_>)| (deck - level).abs() <= 3;
                if on_road {
                    above.retain(|deck| !meets(deck));
                }
                if !above.iter().any(meets) {
                    surface = Some((level, hit));
                }
            }
            if let Some((level, hit)) = surface {
                *busy = true;
                let piece = if on_road {
                    hit.piece(crossing > 1)
                } else {
                    SmoothStone
                };
                let raised = level - chunk.column(cell[0], cell[1]).ground > 2;
                let wall = raised && hit.far > hit.road.half - 1.5;
                foundation(
                    chunk,
                    cell,
                    level,
                    if wall { LightGrayConcrete } else { Gravel },
                    out,
                );
                out.push(([cell[0], level, cell[1]], piece));
                tops.entry(cell).or_default().push(level);
                if !on_road && above.is_empty() && lamps.contains(&cell) {
                    let [_, tall] = self.size(self.place(p));
                    let top = ((5.0 * tall).round() as i32).max(3);
                    for up in 1..top {
                        out.push(([cell[0], level + up, cell[1]], Post));
                    }
                    out.push(([cell[0], level + top, cell[1]], Lamp));
                }
            }
            above.sort_by_key(|(deck, _)| *deck);
            for (deck, hit) in above {
                let lowest = !*busy;
                let column = chunk.column(cell[0], cell[1]);
                let below = column.water.unwrap_or(column.ground);
                let railing = hit.far > hit.road.half;
                if lowest && column.water.is_none() && deck <= below + 3 {
                    // Where it comes down it is a road like any other.
                    foundation(chunk, cell, deck, LightGrayConcrete, out);
                } else {
                    out.push(([cell[0], deck - 1, cell[1]], LightGrayConcrete));
                    let along = hit.along.floor() as i32;
                    if lowest
                        && hit.far <= (hit.road.half * 0.4).max(0.8)
                        && along.rem_euclid(28) < 2
                    {
                        for y in (column.ground + 1).max(deck - 200)..deck - 1 {
                            out.push(([cell[0], y, cell[1]], LightGrayConcrete));
                        }
                    }
                }
                *busy = true;
                if railing {
                    if deck > below + 1 {
                        out.push(([cell[0], deck + 1, cell[1]], SmoothStone));
                    }
                    out.push(([cell[0], deck, cell[1]], SmoothStone));
                } else {
                    out.push(([cell[0], deck, cell[1]], hit.piece(false)));
                    tops.entry(cell).or_default().push(deck);
                }
            }
        }
        self.add_rails(key, &near, here, &parts, &tops, ground, out)
    }

    /// Where street lamps stand: every 28 blocks, on one side and then on the other.
    fn lamps(&self, near: &[(usize, &Road)], here: [f64; 4]) -> HashSet<Cell> {
        let mut lamps = HashSet::new();
        if self.scale.metres > COARSEST_LAMPS {
            return lamps;
        }
        for (_, road) in near.iter().filter(|(_, r)| r.street.is_some() && !r.bridge) {
            for pair in road.line.windows(2) {
                let (a, b) = (pair[0], pair[1]);
                let long = length(pair);
                if long < 0.5 || !meets(bounds(pair), here, road.half + 6.0) {
                    continue;
                }
                let axis = usize::from((b[0] - a[0]).abs() < (b[1] - a[1]).abs());
                let (from, to) = (a[axis].min(b[axis]), a[axis].max(b[axis]));
                // Only near this chunk, however long the road is.
                let from = from.max(here[axis] - 30.0);
                let to = to.min(here[axis + 2] + 30.0);
                let normal = [-(b[1] - a[1]) / long, (b[0] - a[0]) / long];
                let mut n = (from / 28.0).ceil();
                while n * 28.0 < to {
                    let t = (n * 28.0 - a[axis]) / (b[axis] - a[axis]);
                    let off = (road.half + 1.2) * if n % 2.0 == 0.0 { 1.0 } else { -1.0 };
                    let at = [0, 1].map(|i| a[i] + (b[i] - a[i]) * t + normal[i] * off);
                    lamps.insert(cell_of(at));
                    n += 1.0;
                }
            }
        }
        lamps
    }

    /// Rails along the middle of each track, on whatever is there at its height: gravel, a
    /// bridge, or a street at a level crossing.
    #[allow(clippy::too_many_arguments)]
    fn add_rails(
        &self,
        key: Key,
        near: &[(usize, &Road)],
        here: [f64; 4],
        parts: &HashMap<Part, Arc<Heights>>,
        tops: &HashMap<Cell, Vec<i32>>,
        ground: &mut Ground<'_>,
        out: &mut Vec<([i32; 3], Piece)>,
    ) -> Result<(), Closing> {
        let mut laid = HashSet::new();
        for &(index, road) in near
            .iter()
            .filter(|(_, r)| r.way == Way::Rail && r.half >= 1.0)
        {
            let mut track = HashSet::new();
            for pair in road.line.windows(2) {
                if meets(bounds(pair), here, 3.0) {
                    walk(pair[0], pair[1], here, &mut track);
                }
            }
            for (cell, tops) in tops.iter().filter(|(cell, _)| track.contains(*cell)) {
                let p = cell.map(|v| f64::from(v) + 0.5);
                let Some(heights) = parts.get(&self.part(key, p)) else {
                    continue;
                };
                let mut level = |cell: Cell| -> Result<Option<i32>, Closing> {
                    let Some(hit) = Hit::on(road, cell.map(|v| f64::from(v) + 0.5)) else {
                        return Ok(None);
                    };
                    self.level(heights, index, &hit, ground).map(Some)
                };
                let Some(height) = level(*cell)? else {
                    continue;
                };
                let near = tops.iter().filter(|top| (*top - height).abs() <= 1);
                let Some(&top) = near.min_by_key(|top| (*top - height).abs()) else {
                    continue;
                };
                let beside = |side: usize| [cell[0] + SIDES[side][0], cell[1] + SIDES[side][1]];
                let on = |side: usize| track.contains(&beside(side));
                let mut shape = match [on(0), on(1), on(2), on(3)] {
                    [true, true, ..] => RailX,
                    [_, _, true, true] => RailZ,
                    [true, _, true, _] => RailSouthEast,
                    [_, true, true, _] => RailSouthWest,
                    [_, true, _, true] => RailNorthWest,
                    [true, _, _, true] => RailNorthEast,
                    [false, false, ..] => RailZ,
                    _ => RailX,
                };
                let sides: &[(usize, Piece)] = match shape {
                    RailX => &[(0, RailUpEast), (1, RailUpWest)],
                    RailZ => &[(2, RailUpSouth), (3, RailUpNorth)],
                    _ => &[],
                };
                for (side, up) in sides {
                    if on(*side) && level(beside(*side))? == Some(height + 1) {
                        shape = *up;
                    }
                }
                let at = [cell[0], top + 1, cell[1]];
                if laid.insert(at) {
                    out.push((at, shape));
                }
            }
        }
        Ok(())
    }
}

/// Pave car parks and the like, where nothing else is.
fn pave(
    tile: &Tile,
    cells: &[Cell],
    chunk: &mut Chunk,
    taken: &mut [bool; 256],
    out: &mut Vec<([i32; 3], Piece)>,
) {
    let [x, z] = [chunk.x * 16, chunk.z * 16].map(f64::from);
    let here = [x, z, x + 16.0, z + 16.0];
    let near: Vec<(&Area, Piece)> = tile
        .grounds
        .iter()
        .filter(|area| meets(area.bounds, here, 1.0))
        .filter_map(|area| Some((area, area.paving?)))
        .collect();
    if near.is_empty() {
        return;
    }
    for &cell in cells {
        let slot = ((cell[1] & 15) * 16 + (cell[0] & 15)) as usize;
        let column = chunk.column(cell[0], cell[1]);
        if taken[slot] || column.water.is_some() {
            continue;
        }
        if let Some((_, piece)) = near.iter().find(|(area, _)| covers(&area.rings, cell)) {
            out.push(([cell[0], column.ground, cell[1]], *piece));
            taken[slot] = true;
        }
    }
}

/// Bring the land to a height to build on: cut away what is above, and fill up what is missing.
fn foundation(
    chunk: &mut Chunk,
    [x, z]: Cell,
    level: i32,
    fill: Piece,
    out: &mut Vec<([i32; 3], Piece)>,
) {
    let column = chunk.column_mut(x, z);
    if column.water.is_none_or(|water| water >= level - 1) {
        column.water = None;
        let bed = column.ground.min(level);
        for y in bed.max(level - 40) + 1..level {
            out.push(([x, y, z], fill));
        }
        column.ground = bed;
        column.cave_roof = column.cave_roof.min(bed - 8);
    }
}

/// The cells a straight line goes through near a chunk, each sharing a side with the next.
fn walk(a: Point, b: Point, here: [f64; 4], cells: &mut HashSet<Cell>) {
    let step = |i: usize| if b[i] >= a[i] { 1 } else { -1 };
    let long = [0, 1].map(|i| (b[i] - a[i]).abs());
    let mut at = cell_of(a);
    let end = cell_of(b);
    let mut next = [0, 1].map(|i| {
        let edge = f64::from(at[i]) + if step(i) > 0 { 1.0 } else { 0.0 };
        (edge - a[i]).abs() / long[i].max(1e-12)
    });
    let count = (end[0] - at[0]).unsigned_abs() + (end[1] - at[1]).unsigned_abs();
    for _ in 0..=count {
        let [x, z] = at.map(f64::from);
        if meets([x, z, x, z], here, 3.0) {
            cells.insert(at);
        }
        let i = usize::from(next[0] > next[1]);
        at[i] += step(i);
        next[i] += 1.0 / long[i].max(1e-12);
    }
}

/// How a column lies to a road.
struct Hit<'a> {
    road: &'a Road,
    /// The nearest point of the road's middle, how far it is, and where along the road.
    at: Point,
    far: f64,
    along: f64,
    /// How far along the line it is from its start.
    from_start: f64,
    /// Past the end of the road, not beside it.
    past: bool,
}
impl<'a> Hit<'a> {
    /// None when it is nowhere near.
    fn on(road: &'a Road, p: Point) -> Option<Self> {
        let reach = road.half + 3.0;
        if !meets(road.bounds, [p[0], p[1], p[0], p[1]], reach) {
            return None;
        }
        let mut best: Option<Self> = None;
        let mut before = 0.0;
        for pair in road.line.windows(2) {
            let (at, far) = nearest(p, pair[0], pair[1]);
            if far < reach && best.as_ref().is_none_or(|old| far < old.far) {
                best = Some(Self {
                    road,
                    at,
                    far,
                    along: dominant(pair[0], pair[1], at),
                    from_start: before + length(&[pair[0], at]),
                    past: Some(&at) == road.line.first() || Some(&at) == road.line.last(),
                });
            }
            before += length(pair);
        }
        best
    }
    fn piece(&self, crossing: bool) -> Piece {
        let along = self.along.floor() as i32;
        if self.road.stripes {
            return if along.rem_euclid(2) == 0 {
                WhiteConcrete
            } else {
                GrayConcrete
            };
        }
        match self.road.paint {
            Some(paint) if self.far <= 0.5 && !crossing && along.rem_euclid(6) < 3 => paint,
            _ => self.road.surface,
        }
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use crate::{
        overture::Layered,
        settings::{Key as Set, Settings},
        terrain::plan,
    };
    use serde_json::json;

    /// A town on flat land with a river, in the corner of four map tiles: `edge` moves it over
    /// their edges, so the same town is cut up in different ways.
    pub struct Mapped {
        /// Shapes in blocks from the middle of the town.
        pub areas: Vec<(&'static str, Vec<Point>, Vec<(&'static str, Value)>)>,
        pub lines: Vec<(Vec<Point>, Vec<(&'static str, Value)>)>,
        pub middle: Point,
        /// Areas and points of the base map: the layer, the class and where.
        pub grounds: Vec<(&'static str, &'static str, Vec<Point>)>,
    }
    const METRES: f64 = 1.0;

    /// Cut a shape to a tile and its strip, as map makers do.
    fn clip(mut ring: Vec<Point>, closed: bool) -> Vec<Vec<Point>> {
        const AT: f64 = 64.0;
        if closed {
            for (axis, sign) in [(0, 1.0), (0, -1.0), (1, 1.0), (1, -1.0)] {
                let limit = if sign > 0.0 { SIDE + AT } else { AT };
                let deep = |p: &Point| limit - sign * p[axis];
                let mut out = Vec::new();
                for i in 0..ring.len() {
                    let (a, b) = (ring[i], ring[(i + 1) % ring.len()]);
                    let (da, db) = (deep(&a), deep(&b));
                    if da >= 0.0 {
                        out.push(a);
                    }
                    if (da >= 0.0) != (db >= 0.0) {
                        let t = da / (da - db);
                        out.push([0, 1].map(|k| (a[k] + (b[k] - a[k]) * t).round()));
                    }
                }
                ring = out;
            }
            return if ring.len() > 2 {
                vec![ring]
            } else {
                Vec::new()
            };
        }
        let mut lines: Vec<Vec<Point>> = Vec::new();
        for pair in ring.windows(2) {
            let (a, b) = (pair[0], pair[1]);
            let (mut from, mut to) = (0.0f64, 1.0f64);
            for axis in 0..2 {
                let d = b[axis] - a[axis];
                let (low, high) = (-AT - a[axis], SIDE + AT - a[axis]);
                if d.abs() < 1e-9 {
                    if low > 0.0 || high < 0.0 {
                        to = -1.0;
                    }
                } else {
                    let (s, e) = (low / d, high / d);
                    from = from.max(s.min(e));
                    to = to.min(s.max(e));
                }
            }
            if from >= to {
                continue;
            }
            let at = |t: f64| [0, 1].map(|k| (a[k] + (b[k] - a[k]) * t).round());
            let (start, end) = (at(from), at(to));
            match lines.last_mut() {
                Some(line) if line.last() == Some(&start) => line.push(end),
                _ => lines.push(vec![start, end]),
            }
        }
        lines
    }

    impl Source for Mapped {
        fn features(&self, theme: Theme, x: u32, y: u32) -> Result<Layered, Closing> {
            let around = f64::from(1u32 << theme.zoom());
            let side = CIRCUMFERENCE / METRES / around;
            let corner = [x, y].map(|t| (f64::from(t) - around / 2.0) * side);
            // On the grid that all tiles share, as in the real ones.
            let unit = |p: &Point| {
                [0, 1].map(|i| {
                    let all = ((self.middle[i] + p[i]) / side * SIDE).round();
                    all - (corner[i] / side * SIDE).round()
                })
            };
            let mut all = Vec::new();
            match theme {
                Theme::Buildings => {
                    for (layer, ring, tags) in &self.areas {
                        let rings = clip(ring.iter().map(unit).collect(), true);
                        if !rings.is_empty() {
                            all.push(((*layer).to_owned(), Feature::new(Shape::Area(rings), tags)));
                        }
                    }
                }
                Theme::Base => {
                    for (layer, class, points) in &self.grounds {
                        let points: Vec<Point> = points.iter().map(unit).collect();
                        let shape = if points.len() == 1 {
                            let near = |v: &f64| (-64.0..SIDE + 64.0).contains(v);
                            points[0].iter().all(near).then_some(Shape::Points(points))
                        } else {
                            let rings = clip(points, true);
                            (!rings.is_empty()).then_some(Shape::Area(rings))
                        };
                        let tags = [("class", Value::from(*class))];
                        all.extend(shape.map(|s| ((*layer).to_owned(), Feature::new(s, &tags))));
                    }
                }
                Theme::Transportation => {
                    for (line, tags) in &self.lines {
                        let lines = clip(line.iter().map(unit).collect(), false);
                        if !lines.is_empty() {
                            all.push((
                                "segment".to_owned(),
                                Feature::new(Shape::Lines(lines), tags),
                            ));
                        }
                        for (i, end) in [line.first(), line.last()].into_iter().enumerate() {
                            let point = unit(end.unwrap());
                            if point.iter().all(|v| (-64.0..SIDE + 64.0).contains(v)) {
                                let id = format!("{}/{i}", tags[0].1.as_str().unwrap());
                                let tags = [("id", Value::from(id))];
                                let point = Feature::new(Shape::Points(vec![point]), &tags);
                                all.push(("connector".to_owned(), point));
                            }
                        }
                    }
                }
            }
            // Only what the real maps are read for.
            let read = all
                .into_iter()
                .map(|(l, f): (String, Feature)| (l, f.keep(theme.tags())));
            Ok(Arc::new(read.collect()))
        }
    }

    /// Gentle land 40 m up, with a river 60 blocks wide running south.
    pub struct Valley(pub Point);
    impl Valley {
        fn river(&self, place: Place) -> bool {
            let [x, _] = place.block(METRES);
            (150.0..210.0).contains(&(x - self.0[0]))
        }
    }
    impl Earth for Valley {
        fn land(&self, place: Place) -> Result<f64, Closing> {
            let [x, z] = place.block(METRES).map(|v| v / 90.0);
            let [sx, sz] = self.0.map(|v| v / 90.0);
            if self.river(place) {
                return Ok(30.0);
            }
            Ok(38.0 + 5.0 * crate::noise::perlin(7, [x - sx, 0.5, z - sz]))
        }
        fn sea_floor(&self, _: Place) -> Result<Option<f64>, Closing> {
            Ok(None)
        }
        fn cover(&self, place: Place) -> Result<Option<u8>, Closing> {
            Ok(Some(if self.river(place) { 80 } else { 50 }))
        }
    }

    fn turned(x: f64, z: f64, w: f64, h: f64, turn: f64) -> Vec<Point> {
        let (sin, cos) = turn.sin_cos();
        [[0.0, 0.0], [w, 0.0], [w, h], [0.0, h]]
            .iter()
            .map(|[a, b]| [x + a * cos - b * sin, z + a * sin + b * cos])
            .collect()
    }

    pub fn town(middle: Point) -> Mapped {
        let mut areas = Vec::new();
        let mut lines = Vec::new();
        let ids = [
            "a", "b", "c", "d", "e", "f", "g", "h", "i", "j", "k", "l", "m", "n", "o", "p",
        ];
        for (i, id) in ids.into_iter().enumerate() {
            let (column, row) = ((i % 8) as f64, (i / 8) as f64);
            let ring = turned(
                -120.0 + column * 26.0,
                -34.0 + row * 48.0,
                11.0 + (i % 3) as f64 * 3.0,
                9.0,
                (i % 4) as f64 * 0.07,
            );
            areas.push((
                "building",
                ring,
                vec![("id", id.into()), ("class", "house".into())],
            ));
        }
        let mut add = |id: &'static str, ring: Vec<Point>, tags: &[(&'static str, Value)]| {
            let mut all = vec![("id", Value::from(id))];
            all.extend(tags.iter().cloned());
            areas.push(("building", ring, all));
        };
        add(
            "tower",
            turned(20.0, 50.0, 34.0, 28.0, 0.4),
            &[("subtype", "commercial".into()), ("height", 95.0.into())],
        );
        add(
            "mall",
            turned(-130.0, 60.0, 120.0, 40.0, 0.0),
            &[("class", "retail".into())],
        );
        add(
            "castle",
            turned(60.0, 90.0, 30.0, 30.0, 0.0),
            &[("height", 40.0.into()), ("has_parts", true.into())],
        );
        for (id, ring, height, least) in [
            ("keep", turned(60.0, 90.0, 30.0, 30.0, 0.0), 12.0, 0.0),
            ("spire", turned(70.0, 100.0, 10.0, 10.0, 0.0), 40.0, 12.0),
        ] {
            areas.push((
                "building_part",
                ring,
                vec![
                    ("id", id.into()),
                    ("building_id", "castle".into()),
                    ("height", height.into()),
                    ("min_height", least.into()),
                ],
            ));
        }
        let mut add = |id: &'static str, line: &[Point], class: &str, flags: Value| {
            let connectors = json!([
                {"connector_id": format!("{id}/0"), "at": 0.0},
                {"connector_id": format!("{id}/1"), "at": 1.0}
            ]);
            let rail = class == "standard_gauge";
            lines.push((
                line.to_vec(),
                vec![
                    ("id", Value::from(id)),
                    ("subtype", if rail { "rail" } else { "road" }.into()),
                    ("class", class.into()),
                    ("connectors", connectors.to_string().into()),
                    (
                        if rail { "rail_flags" } else { "road_flags" },
                        flags.to_string().into(),
                    ),
                ],
            ));
        };
        let all = json!([{"values": ["is_bridge"], "between": null}]);
        let some = json!([{"values": ["is_bridge"], "between": [0.25, 0.75]}]);
        add(
            "main",
            &[[-150.0, 0.0], [120.0, 4.0]],
            "secondary",
            Value::Null,
        );
        // The bridge comes in two pieces that meet over the water.
        add(
            "bridge 1",
            &[[120.0, 4.0], [180.0, 6.0]],
            "secondary",
            all.clone(),
        );
        add("bridge 2", &[[180.0, 6.0], [240.0, 4.0]], "secondary", all);
        add(
            "side",
            &[[-10.0, -60.0], [-14.0, 0.0], [-8.0, 160.0]],
            "residential",
            Value::Null,
        );
        add("over", &[[60.0, -80.0], [66.0, 80.0]], "primary", some);
        add(
            "path",
            &[[-60.0, -50.0], [-40.0, 50.0]],
            "footway",
            Value::Null,
        );
        add(
            "track",
            &[[-150.0, 45.0], [130.0, 38.0]],
            "standard_gauge",
            Value::Null,
        );
        Mapped {
            areas,
            lines,
            middle,
            grounds: vec![
                (
                    "infrastructure",
                    "parking",
                    turned(20.0, -60.0, 34.0, 40.0, 0.0),
                ),
                ("land_use", "pitch", turned(-150.0, -140.0, 60.0, 50.0, 0.2)),
                ("land", "tree", vec![[-75.0, 32.0]]),
            ],
        }
    }

    pub type Blocks = HashMap<[i32; 3], Piece>;
    /// Build a square of chunks around the middle: what was built, and the top of the land.
    pub fn build(middle: Point, reach: i32) -> (Blocks, Land) {
        build_map(town(middle), reach)
    }
    pub type Land = HashMap<Cell, (i32, Option<i32>)>;
    pub fn build_map(map: Mapped, reach: i32) -> (Blocks, Land) {
        let middle = map.middle;
        let mut settings = Settings::preset("earth_1");
        settings.set(Set::WorldScale, METRES);
        let scale = Scale::new(&settings);
        let town = Town::new(Box::new(map), scale, true, true);
        let earth = Valley(middle);
        let [mx, mz] = cell_of(middle);
        let mut blocks = Blocks::new();
        let mut land = HashMap::new();
        // From both ends inwards, as chunks come in no order.
        let mut order: Vec<i32> = (-reach..reach).collect();
        order.sort_by_key(|v| (-v.abs(), *v));
        for &cx in &order {
            for &cz in &order {
                let (cx, cz) = ((mx >> 4) + cx, (mz >> 4) + cz);
                let mut chunk = plan(&earth, &scale, cx, cz).unwrap();
                let works = town.build(&mut chunk, &earth).unwrap();
                for x in cx * 16..cx * 16 + 16 {
                    for z in cz * 16..cz * 16 + 16 {
                        let column = chunk.column(x, z);
                        land.insert([x - mx, z - mz], (column.ground, column.water));
                    }
                }
                for ([x, y, z], piece) in works {
                    assert_eq!([x >> 4, z >> 4], [cx, cz]);
                    blocks.insert([x - mx, y, z - mz], piece);
                }
            }
        }
        (blocks, land)
    }
    /// In the middle of a tile, and on a corner of four.
    pub fn middles() -> [Point; 2] {
        let side = CIRCUMFERENCE / METRES / AROUND;
        let on_edge = [-2731.0, 227.0].map(|t: f64| (t * side / 16.0).round() * 16.0);
        // Lamps, rooms and windows are spaced by the world's own coordinates: a distance that
        // all their spacings divide.
        [on_edge.map(|v| v + 8.0 * 5040.0), on_edge]
    }

    #[test]
    fn a_town_is_the_same_wherever_the_map_is_cut() {
        let [whole, cut] = middles();
        let (a, land_a) = build(whole, 17);
        let (b, land_b) = build(cut, 17);
        assert!(a.len() > 50_000, "{}", a.len());
        // Mapped points lie on a grid about half a block wide, which falls differently here, so
        // single blocks differ. Anything more would be a seam.
        // What stands around in rooms and on roofs is up to chance.
        let loose = [
            Bookshelf,
            Loom,
            CraftingTable,
            Cauldron,
            GrayCarpet,
            RedCarpet,
            LightGrayConcrete,
        ];
        let other = |from: &Blocks, to: &Blocks| {
            from.iter()
                .filter(|(_, piece)| !loose.contains(piece))
                .filter(|([x, y, z], _)| {
                    !(-1..=1).any(|dx| {
                        (-1..=1)
                            .any(|dz| (-1..=1).any(|dy| to.contains_key(&[x + dx, y + dy, z + dz])))
                    })
                })
                .count()
        };
        let (more, less) = (other(&a, &b), other(&b, &a));
        assert!(more + less < a.len() / 200, "{more} {less} of {}", a.len());
        let steps = land_a
            .iter()
            .filter(|(cell, (ground, _))| (ground - land_b[*cell].0).abs() > 2)
            .count();
        assert!(steps < land_a.len() / 200, "{steps} of {}", land_a.len());
    }

    #[test]
    fn the_bridge_crosses_the_river_and_can_be_walked() {
        for middle in middles() {
            let (blocks, land) = build(middle, 17);
            let road = |x: i32| {
                let z = if x < 180 { 5 } else { 4 };
                (60..140).rev().find(|y| {
                    matches!(
                        blocks.get(&[x, *y, z]),
                        Some(GrayConcrete | YellowConcrete | WhiteConcrete)
                    )
                })
            };
            let mut last = road(90).unwrap();
            for x in 91..230 {
                let here = road(x).unwrap_or_else(|| panic!("no road at {x}"));
                assert!((here - last).abs() <= 1, "a step of {} at {x}", here - last);
                last = here;
                if (155..205).contains(&x) {
                    let water = land[&[x, 5]].1.unwrap();
                    assert!(here > water + 3, "{here} over {water} at {x}");
                }
            }
            // The road under the overpass is free: main crosses it at 63.
            let over = (100..140)
                .rev()
                .find(|y| blocks.contains_key(&[63, *y, 2]))
                .unwrap();
            let under = land[&[63, 2]].0;
            assert!(over - under >= 5, "{over} over {under}");
            assert!((under + 1..=under + 3).all(|y| !blocks.contains_key(&[63, y, 2])));
        }
    }

    /// A highway with a street over it, a flyover over both, a slip road up to the street, and a
    /// railway that crosses a road and then the highway.
    pub fn interchange(middle: Point) -> Mapped {
        let mut lines = Vec::new();
        let mut add = |id: &'static str, line: &[Point], class: &str, flags: Value, level: i32| {
            let rail = class == "standard_gauge";
            let connectors = json!([
                {"connector_id": format!("{id}/0"), "at": 0.0},
                {"connector_id": format!("{id}/1"), "at": 1.0}
            ]);
            let text = |v: Value| Value::from(v.to_string());
            lines.push((
                line.to_vec(),
                vec![
                    ("id", Value::from(id)),
                    ("subtype", if rail { "rail" } else { "road" }.into()),
                    ("class", class.into()),
                    ("connectors", text(connectors)),
                    (if rail { "rail_flags" } else { "road_flags" }, text(flags)),
                    (
                        "level_rules",
                        text(json!([{"value": level, "between": null}])),
                    ),
                ],
            ));
        };
        let on = |from: f64, to: f64| json!([{"values": ["is_bridge"], "between": [from, to]}]);
        let (none, all) = (Value::Null, on(0.0, 1.0));
        add(
            "a",
            &[[-240.0, 0.0], [130.0, 0.0]],
            "motorway",
            none.clone(),
            0,
        );
        add(
            "b",
            &[[-240.0, 14.0], [130.0, 14.0]],
            "motorway",
            none.clone(),
            0,
        );
        // Only the 40 blocks over the highway are a bridge.
        add(
            "s1",
            &[[-60.0, -230.0], [-60.0, -13.0]],
            "secondary",
            none.clone(),
            0,
        );
        add(
            "s2",
            &[[-60.0, -13.0], [-60.0, 27.0]],
            "secondary",
            all.clone(),
            1,
        );
        add(
            "s3",
            &[[-60.0, 27.0], [-60.0, 230.0]],
            "secondary",
            none.clone(),
            0,
        );
        add(
            "fly",
            &[[-180.0, -200.0], [60.0, 200.0]],
            "primary",
            on(0.1, 0.9),
            2,
        );
        add(
            "slip",
            &[[-230.0, 24.0], [-150.0, 34.0], [-60.0, 90.0]],
            "primary",
            none.clone(),
            0,
        );
        add(
            "rail",
            &[[80.0, -230.0], [84.0, 230.0]],
            "standard_gauge",
            on(0.44, 0.58),
            1,
        );
        add(
            "lane",
            &[[20.0, -200.0], [130.0, -200.0]],
            "residential",
            none,
            0,
        );
        Mapped {
            areas: Vec::new(),
            lines,
            middle,
            grounds: Vec::new(),
        }
    }

    #[test]
    fn roads_cross_over_each_other_with_room_to_drive() {
        for middle in middles() {
            let (blocks, land) = build_map(interchange(middle), 16);
            let road = |piece: &Piece| {
                matches!(
                    piece,
                    GrayConcrete | YellowConcrete | WhiteConcrete | Gravel
                )
            };
            let tops = |x: i32, z: i32| -> Vec<i32> {
                let open = |y: i32| !blocks.contains_key(&[x, y + 1, z]);
                let is = |y: &i32| blocks.get(&[x, *y, z]).is_some_and(road) && open(*y);
                (0..220).filter(is).collect()
            };
            // Follow each line in steps of a block: no gaps, no steps, and head room.
            let follow = |name: &str, line: &[Point], start: i32| {
                let mut at = start;
                let mut seen = Vec::new();
                for pair in line.windows(2) {
                    let long = length(pair).ceil();
                    for n in 0..=long as i32 {
                        let t = f64::from(n) / long;
                        let p = [0, 1].map(|i| pair[0][i] + (pair[1][i] - pair[0][i]) * t);
                        let [x, z] = cell_of(p);
                        let all = tops(x, z);
                        let next = all.iter().copied().min_by_key(|y| (y - at).abs());
                        let next = next.unwrap_or_else(|| panic!("{name}: no road at {x} {z}"));
                        assert!((next - at).abs() <= 1, "{name}: {at} to {all:?} at {x} {z}");
                        at = next;
                        let free = (2..5).all(|up| !blocks.contains_key(&[x, at + up, z]));
                        assert!(free, "{name}: something over {x} {at} {z}");
                        seen.push(at - land[&[x, z]].0);
                    }
                }
                seen
            };
            let low = |x, z| tops(x, z)[0];
            let level = follow("highway", &[[-230.0, 2.0], [120.0, 2.0]], low(-230, 2));
            assert!(
                level.iter().all(|up| *up < 3),
                "the highway stays down: {level:?}"
            );
            follow(
                "other side",
                &[[-230.0, 16.0], [120.0, 16.0]],
                low(-230, 16),
            );
            let street = follow("street", &[[-58.0, -220.0], [-58.0, 220.0]], low(-58, -220));
            assert!(street.iter().any(|up| *up >= 6));
            follow(
                "flyover",
                &[[-178.0, -200.0], [62.0, 200.0]],
                low(-178, -200),
            );
            follow(
                "slip",
                &[[-220.0, 26.0], [-150.0, 35.0], [-64.0, 88.0]],
                low(-220, 26),
            );

            // Rails without a gap, over the highway too.
            let rail = |p: &Piece| (RailZ as usize..=RailUpNorth as usize).contains(&(*p as usize));
            for z in -225..225 {
                let found =
                    (78..88).any(|x| (0..220).any(|y| blocks.get(&[x, y, z]).is_some_and(rail)));
                assert!(found, "no rail at {z}");
            }
            for ([x, y, z], _) in blocks.iter().filter(|(_, piece)| rail(piece)) {
                let on = blocks.get(&[*x, y - 1, *z]);
                assert!(on.is_some_and(road), "a rail on {on:?} at {x} {y} {z}");
            }
        }
    }

    #[test]
    fn parts_stand_on_their_building_and_replace_it() {
        let (blocks, _) = build(middles()[1], 17);
        let column = |x, z| {
            let mut ys: Vec<i32> = blocks
                .keys()
                .filter(|p| p[0] == x && p[2] == z)
                .map(|p| p[1])
                .collect();
            ys.sort_unstable();
            ys
        };
        let (keep, spire) = (column(63, 93), column(75, 105));
        let height = |ys: &Vec<i32>| ys[ys.len() - 1] - ys[0];
        assert!((10..=16).contains(&height(&keep)), "{keep:?}");
        assert!((38..=44).contains(&height(&spire)), "{spire:?}");
    }

    #[test]
    fn flags_hold_for_their_part_of_a_cut_line() {
        let line = [[0.0, 0.0], [100.0, 0.0]];
        let connectors = json!([
            {"connector_id": "p", "at": 0.5}, {"connector_id": "q", "at": 0.7},
            {"connector_id": "far away", "at": 1.0}
        ]);
        let places = HashMap::from([("p", [20.0, 0.0]), ("q", [60.0, 0.5])]);
        let share = shares(&line, true, &connectors, &places).unwrap();
        assert!((share[0] - 0.4).abs() < 1e-9 && (share[1] - 0.005).abs() < 1e-9);
        let all = pieces(
            &line,
            [true, true],
            Some(share),
            &[[0.6, 0.8]],
            &[[0.85, 1.0]],
        );
        let found: Vec<_> = all
            .iter()
            .map(|(line, cut, bridge, _)| (line[0][0].round(), line[1][0].round(), *cut, *bridge))
            .collect();
        assert_eq!(
            found,
            [
                (0.0, 40.0, [true, false], false),
                (40.0, 80.0, [false, false], true),
                (80.0, 90.0, [false, false], false),
            ]
        );
        assert!(pieces(&line, [false; 2], None, &[], &[[0.0, 1.0]]).is_empty());
    }
}
