//! One chunk of the Earth, worked out without knowing anything of the game.
use crate::{
    climate::{self, cover},
    earth::Earth,
    geo::Place,
    net::Closing,
    noise::{chance, hash, perlin},
    settings::{AUTO, Key, Settings},
};

/// How a world turns the Earth into blocks, worked out from its settings.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Scale {
    /// How many metres one block is.
    pub metres: f64,
    /// How much taller than true to scale land and sea floors are.
    pub land: f64,
    pub deep: f64,
    /// Whether heights grow with Mercator's stretch.
    pub stretch: bool,
    pub min_y: i32,
    pub height: i32,
    /// The block of water at the top of the sea. Land at 0 m is one higher.
    pub sea: i32,
    /// How deep the ground goes under its surface; None goes down as far as vanilla's does.
    pub depth: Option<i32>,
    pub thin: bool,
    /// Caves at all, tunnels, caverns, ways out of them, and lava in them.
    pub caves: bool,
    pub tunnels: bool,
    pub caverns: bool,
    pub mouths: bool,
    pub lava: bool,
    /// How much of the world is patches of random biomes, 0 to 1.
    pub random: f64,
    pub ores: bool,
    pub patches: bool,
    /// How close trees stand; 1 is as in a real forest.
    pub trees: f64,
    pub plants: bool,
    /// Whether mountains that are too tall are made to fit.
    pub fit: bool,
}

/// Horizon's levels lie between these.
const LOWEST: i32 = -2032;
const HIGHEST: i32 = 2032;
/// The tallest a level gets by itself. The setting can go further.
const TALLEST: i32 = 2544;

impl Scale {
    pub fn new(settings: &Settings) -> Self {
        let get = |key| settings.get(key);
        let on = |key| settings.on(key);
        let auto = |key| Some(get(key)).filter(|v| *v != AUTO).map(|v| v as i32);
        let (metres, land, deep) = (
            get(Key::WorldScale),
            get(Key::LandHeight),
            get(Key::SeaHeight),
        );
        let stretch = on(Key::AutoHeight);
        let sea = get(Key::HeightOffset) as i32 - 2;
        // The tallest place on a Mercator map is Denali; the Mariana Trench is the deepest.
        let (peak, trench) = if stretch {
            (13_700.0, 11_150.0)
        } else {
            (8_849.0, 10_920.0)
        };
        let up = |v: f64| (v / 16.0).ceil() as i32 * 16;
        let down = |v: f64| (v / 16.0).floor() as i32 * 16;
        let top = auto(Key::MaxAltitude)
            .unwrap_or_else(|| up(f64::from(sea) + peak * land / metres + 26.0).max(sea + 128))
            .clamp(up(f64::from(sea) + 64.0), HIGHEST);
        let below = settings.get(Key::UndergroundDepth).max(48.0);
        let bottom = auto(Key::MinAltitude)
            .unwrap_or_else(|| {
                down(f64::from(sea) - trench * deep / metres - below)
                    .min(-64)
                    .max(top - TALLEST)
            })
            .clamp(LOWEST, down(f64::from(sea) - 64.0));
        Self {
            metres,
            land,
            deep,
            stretch,
            min_y: bottom,
            height: top - bottom,
            sea,
            depth: auto(Key::UndergroundDepth),
            thin: on(Key::ThinShell),
            caves: on(Key::Caves) && !on(Key::ThinShell),
            tunnels: on(Key::CaveCarvers),
            caverns: on(Key::LargeCaves),
            mouths: on(Key::CavesSurface),
            lava: on(Key::LavaPools),
            random: if on(Key::RandomBiomes) {
                get(Key::RandomDensity) / 100.0
            } else {
                0.0
            },
            ores: on(Key::Ores),
            patches: on(Key::StonePatches),
            trees: get(Key::TreeDensity) / 100.0,
            plants: on(Key::Plants),
            fit: on(Key::FitPeaks),
        }
    }
    /// The lowest and highest the ground can be.
    fn limits(&self) -> (i32, i32) {
        (self.min_y + 6, self.min_y + self.height - 24)
    }
    /// The height in metres that still fits under the top of the world here.
    fn tallest(&self, place: Place) -> f64 {
        let stretch = if self.stretch { place.stretch() } else { 1.0 };
        // Room for a tree or a house on the summit.
        let blocks = f64::from(self.limits().1 - self.sea - 24);
        blocks * self.metres / (self.land * stretch).max(1e-9)
    }
    /// Bring land around here, which lies between two heights, under the top of the world. First
    /// all of it sinks as far as the lowest land allows, and only what is still too tall is
    /// squeezed.
    fn squeeze(&self, metres: f64, [low, high]: [f64; 2], tallest: f64) -> f64 {
        let excess = high - tallest;
        if excess <= 0.0 {
            return metres;
        }
        let floor = low - excess.min((low - 60.0).max(0.0));
        let part = (tallest - floor) / (high - low).max(1.0);
        let fitted = floor + (metres - low) * part.clamp(0.0, 1.0);
        // Land stays land.
        fitted.max(metres.min(2.0))
    }
    /// The highest solid block of land, or of a sea's floor.
    pub fn level(&self, metres: f64, place: Place, sea: bool) -> i32 {
        let (low, high) = self.limits();
        let stretch = if self.stretch { place.stretch() } else { 1.0 };
        if sea {
            let depth = (-metres * self.deep * stretch / self.metres).round();
            return (self.sea - depth.max(1.0) as i32).clamp(low, self.sea - 1);
        }
        let by = if metres > 0.0 { self.land } else { self.deep };
        (self.sea + 1 + (metres * by * stretch / self.metres).round() as i32).clamp(low, high)
    }
}

/// The blocks the terrain is made of.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(usize)]
pub enum Block {
    Air,
    Water,
    Lava,
    Bedrock,
    Stone,
    Deepslate,
    Dirt,
    CoarseDirt,
    Grass,
    Podzol,
    Mud,
    Sand,
    Sandstone,
    RedSand,
    Terracotta,
    Gravel,
    Clay,
    Snow,
    PackedIce,
    Granite,
    Diorite,
    Andesite,
    Tuff,
    CoalOre,
    DeepCoalOre,
    IronOre,
    DeepIronOre,
    CopperOre,
    DeepCopperOre,
    GoldOre,
    DeepGoldOre,
    RedstoneOre,
    DeepRedstoneOre,
    LapisOre,
    DeepLapisOre,
    DiamondOre,
    DeepDiamondOre,
}
pub const BLOCKS: [&str; 37] = [
    "minecraft:air",
    "minecraft:water",
    "minecraft:lava",
    "minecraft:bedrock",
    "minecraft:stone",
    "minecraft:deepslate",
    "minecraft:dirt",
    "minecraft:coarse_dirt",
    "minecraft:grass_block",
    "minecraft:podzol",
    "minecraft:mud",
    "minecraft:sand",
    "minecraft:sandstone",
    "minecraft:red_sand",
    "minecraft:terracotta",
    "minecraft:gravel",
    "minecraft:clay",
    "minecraft:snow_block",
    "minecraft:packed_ice",
    "minecraft:granite",
    "minecraft:diorite",
    "minecraft:andesite",
    "minecraft:tuff",
    "minecraft:coal_ore",
    "minecraft:deepslate_coal_ore",
    "minecraft:iron_ore",
    "minecraft:deepslate_iron_ore",
    "minecraft:copper_ore",
    "minecraft:deepslate_copper_ore",
    "minecraft:gold_ore",
    "minecraft:deepslate_gold_ore",
    "minecraft:redstone_ore",
    "minecraft:deepslate_redstone_ore",
    "minecraft:lapis_ore",
    "minecraft:deepslate_lapis_ore",
    "minecraft:diamond_ore",
    "minecraft:deepslate_diamond_ore",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Land,
    /// A lake or a river.
    Fresh,
    Sea,
}

/// What the maps say about one column of blocks.
#[derive(Clone, Copy, Debug)]
pub struct Spot {
    pub place: Place,
    pub kind: Kind,
    pub cover: u8,
    pub climate: u8,
    pub biome: u16,
}

/// Land cover, climate and biome. It needs no heights, so asking for biomes far away (as
/// `/locate` does) downloads little.
pub fn spot(earth: &dyn Earth, scale: &Scale, x: i32, z: i32) -> Result<Spot, Closing> {
    let mut spot = mapped(earth, scale, x, z)?;
    if scale.random > 0.0 && spot.kind != Kind::Fresh {
        let [px, pz] = [x, z].map(|v| f64::from(v) / 90.0);
        let bend = |salt, v: i32| {
            (f64::from(v) + 70.0 * perlin(salt, [px, 0.5, pz])).div_euclid(260.0) as i32
        };
        let (cx, cz) = (bend(81, x), bend(82, z));
        if chance(83, cx, 0, cz) < scale.random {
            spot.biome = climate::random_biome(hash(84, cx, 0, cz), spot.kind == Kind::Sea);
        }
    }
    Ok(spot)
}
fn mapped(earth: &dyn Earth, scale: &Scale, x: i32, z: i32) -> Result<Spot, Closing> {
    let place = Place::from_block(f64::from(x) + 0.5, f64::from(z) + 0.5, scale.metres);
    let sea = |cover| Spot {
        place,
        kind: Kind::Sea,
        cover,
        climate: 0,
        biome: climate::sea_biome(place.lat()),
    };
    let mapped = earth.cover(place)?;
    let cover = match mapped {
        Some(0) => return Ok(sea(0)),
        // The 1 km climate map is blank at sea; near the shore WorldCover's water is the sea.
        Some(cover::WATER) if climate::class(place) == 0 => return Ok(sea(cover::WATER)),
        Some(cover) => cover,
        None => match climate::class(place) {
            0 => return Ok(sea(0)),
            climate::ICE_CAP => cover::ICE,
            climate::TUNDRA => cover::MOSS,
            _ => cover::GRASS,
        },
    };
    let climate = climate::class_near(place);
    let fresh = cover == cover::WATER;
    Ok(Spot {
        place,
        kind: if fresh { Kind::Fresh } else { Kind::Land },
        cover,
        climate,
        biome: if fresh {
            climate::river_biome(climate)
        } else {
            climate::land_biome(cover, climate)
        },
    })
}

/// One column of blocks, ready to be filled.
#[derive(Clone, Copy, Debug)]
pub struct Column {
    pub spot: Spot,
    /// The highest solid block.
    pub ground: i32,
    /// The highest block of water, above the ground.
    pub water: Option<i32>,
    /// The biggest step to a column beside it.
    pub steep: i32,
    /// The sea is within two blocks.
    pub shore: bool,
    /// Caves stay below this, so they never drain a lake or the sea.
    pub cave_roof: i32,
    /// Bedrock.
    pub floor: i32,
}

/// Blocks looked at around the chunk. Water needs them: its level, depth and banks follow from
/// the columns around it, and both chunks at a border must agree.
const MARGIN: i32 = 5;
const N: i32 = 16 + 2 * MARGIN;
const MAX_DEPTH: i32 = 4;

pub struct Chunk {
    pub x: i32,
    pub z: i32,
    /// 16 rows of 16, z then x.
    pub columns: Vec<Column>,
    pub scale: Scale,
}

impl Chunk {
    pub fn column_mut(&mut self, x: i32, z: i32) -> &mut Column {
        &mut self.columns[((z & 15) * 16 + (x & 15)) as usize]
    }
    pub fn column(&self, x: i32, z: i32) -> &Column {
        &self.columns[((z & 15) * 16 + (x & 15)) as usize]
    }
}

struct Grid<T>(Vec<T>);
impl<T: Copy> Grid<T> {
    fn new(mut f: impl FnMut(i32, i32) -> T) -> Self {
        Self((0..N * N).map(|i| f(i % N, i / N)).collect())
    }
    fn at(&self, x: i32, z: i32) -> T {
        self.0[(z.clamp(0, N - 1) * N + x.clamp(0, N - 1)) as usize]
    }
    /// The cells at most `r` away, the cell itself included.
    fn around(&self, x: i32, z: i32, r: i32) -> impl Iterator<Item = T> {
        (-r..=r).flat_map(move |dz| (-r..=r).map(move |dx| self.at(x + dx, z + dz)))
    }
}

/// How many metres above the sea a spot is. Water that turns out to be a bay becomes sea.
pub fn height(earth: &dyn Earth, scale: &Scale, spot: &mut Spot) -> Result<f64, Closing> {
    if spot.kind != Kind::Sea {
        let height = earth.land(spot.place)?;
        // Bays and estuaries the 1 km climate map calls land.
        if spot.kind != Kind::Fresh || height.abs() >= 1.0 {
            // Nothing on Earth is taller than this, summits' snow and all.
            let tallest = scale.tallest(spot.place);
            if scale.fit && tallest < 9_400.0 {
                let around = earth.around(spot.place)?;
                return Ok(scale.squeeze(height, around, tallest));
            }
            return Ok(height);
        }
        spot.kind = Kind::Sea;
    }
    // Uncharted sea is shallow. A chart that shows land here is wrong about the coast.
    Ok(earth.sea_floor(spot.place)?.unwrap_or(-2.0 * scale.metres))
}

/// Work out the chunk at chunk coordinates `cx`, `cz`.
pub fn plan(earth: &dyn Earth, scale: &Scale, cx: i32, cz: i32) -> Result<Chunk, Closing> {
    let (low, _) = scale.limits();
    let sea = scale.sea;
    let mut spots = Vec::with_capacity((N * N) as usize);
    let mut levels = Vec::with_capacity((N * N) as usize);
    for i in 0..N * N {
        let (x, z) = (cx * 16 - MARGIN + i % N, cz * 16 - MARGIN + i / N);
        let mut spot = spot(earth, scale, x, z)?;
        let height = height(earth, scale, &mut spot)?;
        levels.push(scale.level(height, spot.place, spot.kind == Kind::Sea));
        spots.push(spot);
    }
    let kind = Grid(spots.iter().map(|s| s.kind).collect());
    let near_sea = Grid::new(|x, z| kind.around(x, z, 2).any(|k| k == Kind::Sea));
    // The ground as if there were no lakes, and for the sea its surface.
    let level = Grid::new(|x, z| {
        if kind.at(x, z) == Kind::Sea {
            return sea;
        }
        // Land below sea level is fine, except where the sea would pour into it.
        let bank = if near_sea.at(x, z) { sea } else { i32::MIN };
        levels[(z * N + x) as usize].max(bank)
    });
    // Fresh water stands no higher than anything beside it, so its banks always hold it.
    let ground = Grid::new(|x, z| match kind.at(x, z) {
        Kind::Land => (level.at(x, z), None),
        Kind::Sea => (levels[(z * N + x) as usize], Some(sea)),
        Kind::Fresh => {
            let surface = level.around(x, z, 1).fold(i32::MAX, i32::min);
            let shore = (1..MAX_DEPTH)
                .find(|&r| kind.around(x, z, r).any(|k| k == Kind::Land))
                .unwrap_or(MAX_DEPTH);
            ((surface - shore).max(low - 1), Some(surface))
        }
    });
    let columns = (0..256)
        .map(|i| {
            let (x, z) = (MARGIN + i % 16, MARGIN + i / 16);
            let (top, water) = ground.at(x, z);
            let steep = [(1, 0), (-1, 0), (0, 1), (0, -1)]
                .iter()
                .map(|(dx, dz)| (level.at(x + dx, z + dz) - level.at(x, z)).abs())
                .fold(0, i32::max);
            let wet = ground.around(x, z, 4).filter(|(_, water)| water.is_some());
            let bed = wet.map(|(bed, _)| bed).min();
            Column {
                spot: spots[(z * N + x) as usize],
                ground: top,
                water,
                steep,
                shore: near_sea.at(x, z),
                cave_roof: bed.map_or(i32::MAX, |bed| bed - 8).min(top),
                // By itself as deep as vanilla's world everywhere, so vanilla's ores are where they
                // always are, and thick enough under the deep sea.
                floor: match scale.depth {
                    // A cliff must not show the void behind it.
                    _ if scale.thin => top - steep - 5,
                    Some(depth) => top - depth,
                    None => (-64).min(top - 48),
                }
                .max(scale.min_y),
            }
        })
        .collect();
    Ok(Chunk {
        x: cx,
        z: cz,
        columns,
        scale: *scale,
    })
}

/// How far caves stay from the surface, where they don't break through it.
const CRUST: i32 = 7;
/// Caves are worked out on a grid of this step and blended between.
const STEP: i32 = 4;

/// The tunnels and caverns of one chunk.
struct Caves {
    low: i32,
    layers: i32,
    /// Two noises whose shared zeros are tunnels, and one whose peaks are caverns.
    grid: Vec<[f32; 3]>,
    tunnels: bool,
    caverns: bool,
}

impl Caves {
    fn new(chunk: &Chunk, seed: u64) -> Self {
        let edge = |f: fn(i32, i32) -> i32, v: fn(&Column) -> i32| {
            chunk.columns.iter().map(v).reduce(f).unwrap_or(0)
        };
        let low = edge(i32::min, |c| c.floor).div_euclid(STEP) * STEP;
        let layers = (edge(i32::max, |c| c.ground) - low) / STEP + 2;
        let mut grid = Vec::with_capacity((layers * 25) as usize);
        for y in 0..layers {
            for i in 0..25 {
                let at = |wide: f64, tall: f64| {
                    [
                        f64::from(chunk.x * 16 + i % 5 * STEP) / wide,
                        f64::from(low + y * STEP) / tall,
                        f64::from(chunk.z * 16 + i / 5 * STEP) / wide,
                    ]
                };
                grid.push([
                    perlin(seed ^ 1, at(56.0, 34.0)) as f32,
                    perlin(seed ^ 2, at(56.0, 34.0)) as f32,
                    perlin(seed ^ 3, at(74.0, 38.0)) as f32,
                ]);
            }
        }
        Self {
            low,
            layers,
            grid,
            tunnels: chunk.scale.tunnels,
            caverns: chunk.scale.caverns,
        }
    }
    fn hollow(&self, x: i32, y: i32, z: i32) -> bool {
        let (gx, gy, gz) = (x / STEP, (y - self.low) / STEP, z / STEP);
        if y < self.low || gy + 1 >= self.layers {
            return false;
        }
        let part = |v: i32| (v % STEP) as f32 / STEP as f32;
        let (tx, ty, tz) = (part(x), part(y - self.low), part(z));
        let mut noise = [0.0; 3];
        for (dy, wy) in [(0, 1.0 - ty), (1, ty)] {
            for (dz, wz) in [(0, 1.0 - tz), (1, tz)] {
                for (dx, wx) in [(0, 1.0 - tx), (1, tx)] {
                    let node = self.grid[((gy + dy) * 25 + (gz + dz) * 5 + gx + dx) as usize];
                    for (sum, v) in noise.iter_mut().zip(node) {
                        *sum += wx * wy * wz * v;
                    }
                }
            }
        }
        let [a, b, cavern] = noise;
        self.tunnels && a * a + b * b < 0.0045 || self.caverns && cavern > 0.52
    }
}

/// The surface: the top block, what lies under it and how deep that goes.
pub fn surface(column: &Column, sea: i32, x: i32, z: i32) -> (Block, Block, i32) {
    use Block::*;
    let spot = &column.spot;
    let roll = chance(77, x, 0, z);
    let patch = perlin(78, [f64::from(x) / 11.0, 0.5, f64::from(z) / 11.0]);
    if let Some(water) = column.water {
        let depth = water - column.ground;
        return match spot.kind {
            Kind::Sea if depth > 24 => (Gravel, Gravel, 3),
            Kind::Sea if patch > 0.4 => (Gravel, Gravel, 3),
            Kind::Sea => (Sand, Sand, 3),
            _ if patch > 0.45 => (Clay, Clay, 2),
            _ if patch < -0.25 => (Gravel, Gravel, 2),
            _ if depth >= 3 => (Dirt, Dirt, 2),
            _ => (Sand, Sand, 2),
        };
    }
    let desert = matches!(climate::code(spot.climate), "BWh" | "BWk");
    let biome = climate::biome_ids()[usize::from(spot.biome)];
    if spot.cover == cover::ICE {
        // Glaciers cling even to cliffs, but not to walls.
        return if column.steep > 5 {
            (Stone, Stone, 0)
        } else {
            (Snow, PackedIce, 6)
        };
    }
    if column.steep >= 4 && !biome.ends_with("badlands") {
        return if desert {
            (Sandstone, Sandstone, 4)
        } else {
            (Stone, Stone, 0)
        };
    }
    let cold = matches!(spot.climate, climate::TUNDRA | climate::ICE_CAP);
    if column.shore && column.ground <= sea + 2 && spot.cover != 95 && column.steep <= 1 {
        return if cold {
            (Gravel, Gravel, 3)
        } else {
            (Sand, Sand, 3)
        };
    }
    match biome.trim_start_matches("minecraft:") {
        "desert" => (Sand, Sandstone, 6),
        "badlands" if patch > -0.2 => (RedSand, Terracotta, 12),
        "badlands" => (Terracotta, Terracotta, 12),
        "wooded_badlands" if patch > 0.0 => (CoarseDirt, Terracotta, 12),
        "wooded_badlands" => (Grass, Terracotta, 12),
        "stony_peaks" | "frozen_peaks" => (Stone, Stone, 0),
        "windswept_gravelly_hills" if patch > 0.05 => (Gravel, Gravel, 3),
        "windswept_gravelly_hills" => (Stone, Stone, 0),
        "mangrove_swamp" => (Mud, Mud, 4),
        "old_growth_pine_taiga" | "old_growth_spruce_taiga" if patch > 0.1 => (Podzol, Dirt, 3),
        "windswept_savanna" | "savanna" if patch > 0.42 => (CoarseDirt, Dirt, 3),
        // Bare ground in a climate Tellus gives a green biome: thin soil.
        _ if spot.cover == cover::BARE && roll < 0.35 => (CoarseDirt, Dirt, 2),
        _ => (Grass, Dirt, 3),
    }
}

/// Hand every block of the chunk that isn't air to `put`, bottom up in each column.
pub fn fill(chunk: &Chunk, seed: i64, mut put: impl FnMut([i32; 3], Block)) {
    let seed = seed as u64;
    let scale = &chunk.scale;
    let caves = scale.caves.then(|| Caves::new(chunk, seed));
    for (i, column) in chunk.columns.iter().enumerate() {
        let (dx, dz) = (i as i32 % 16, i as i32 / 16);
        let (x, z) = (chunk.x * 16 + dx, chunk.z * 16 + dz);
        let (top, under, depth) = surface(column, scale.sea, x, z);
        let ground = column.ground;
        // Here and there a tunnel reaches daylight, always on dry land away from water.
        let mouth = scale.mouths
            && column.cave_roof == ground
            && perlin(seed ^ 4, [f64::from(x) / 90.0, 0.5, f64::from(z) / 90.0]) > 0.3;
        let roof = if mouth {
            ground
        } else {
            column.cave_roof.min(ground - CRUST)
        };
        // The world's edge below: next to a deeper column this one's side shows nothing.
        let cellar = column.floor + 6;
        for y in column.floor..=ground {
            let bedrock = y - column.floor;
            let mut block =
                if bedrock == 0 || bedrock < 5 && (hash(seed, x, y, z) % 5) as i32 >= bedrock {
                    Block::Bedrock
                } else if y == ground {
                    top
                } else if y >= ground - depth {
                    under
                } else if y < 0 || y < 8 && chance(seed, x, y, z) * 8.0 > f64::from(y) {
                    Block::Deepslate
                } else {
                    Block::Stone
                };
            if y > cellar && y <= roof && caves.as_ref().is_some_and(|c| c.hollow(dx, y, dz)) {
                // Lava lakes only where the floor is level, or they'd pour out sideways.
                block = if scale.lava && y < -54 && column.floor == -64 {
                    Block::Lava
                } else {
                    Block::Air
                };
            }
            if block != Block::Air {
                put([x, y, z], block);
            }
        }
        for y in ground + 1..=column.water.unwrap_or(ground) {
            put([x, y, z], Block::Water);
        }
    }
    lodes(chunk, seed, caves.as_ref(), &mut put);
}

/// An ore: how many lodes of how many blocks a chunk has between two heights, and the blocks in
/// stone and in deepslate.
type Lode = (u64, u64, [i32; 2], Block, Block);
const ORES: [Lode; 8] = [
    (14, 14, [0, 320], Block::CoalOre, Block::DeepCoalOre),
    (12, 7, [-60, 120], Block::IronOre, Block::DeepIronOre),
    (8, 8, [120, 400], Block::IronOre, Block::DeepIronOre),
    (8, 9, [-16, 112], Block::CopperOre, Block::DeepCopperOre),
    (4, 7, [-64, 32], Block::GoldOre, Block::DeepGoldOre),
    (6, 7, [-64, 15], Block::RedstoneOre, Block::DeepRedstoneOre),
    (3, 6, [-64, 64], Block::LapisOre, Block::DeepLapisOre),
    (4, 5, [-64, 12], Block::DiamondOre, Block::DeepDiamondOre),
];
const PATCHES: [Lode; 4] = [
    (4, 60, [0, 200], Block::Granite, Block::Granite),
    (4, 60, [0, 200], Block::Diorite, Block::Diorite),
    (4, 60, [0, 200], Block::Andesite, Block::Andesite),
    (3, 60, [-64, 0], Block::Tuff, Block::Tuff),
];

/// Ores and patches of other stone, in place of stone only.
fn lodes(chunk: &Chunk, seed: u64, caves: Option<&Caves>, put: &mut impl FnMut([i32; 3], Block)) {
    let scale = &chunk.scale;
    let patches = PATCHES.iter().filter(|_| scale.patches);
    let ores = ORES.iter().filter(|_| scale.ores);
    // Patches first: ores lie in them too.
    for (kind, (count, size, [low, high], shallow, deep)) in patches.chain(ores).enumerate() {
        for n in 0..*count {
            let roll = |salt: i32| hash(seed ^ (kind as u64) << 8 ^ n, chunk.x, salt, chunk.z);
            let y = low + (roll(0) % (high - low) as u64) as i32;
            let mut at = [3 + (roll(1) % 10) as i32, y, 3 + (roll(2) % 10) as i32];
            // A walk that stays near where it began.
            let start = at;
            let reach = if *size > 20 { 3 } else { 2 };
            for step in 0..*size as i32 * 2 {
                let turn = roll(3 + step);
                let axis = (turn % 3) as usize;
                let to = at[axis] + if turn & 8 == 0 { 1 } else { -1 };
                if (to - start[axis]).abs() <= reach {
                    at[axis] = to;
                }
                let [dx, y, dz] = at;
                let column = &chunk.columns[(dz * 16 + dx) as usize];
                if y <= column.floor + 6
                    || y >= column.ground - 12
                    || caves.is_some_and(|c| c.hollow(dx, y, dz))
                {
                    continue;
                }
                let block = if y < 4 { *deep } else { *shallow };
                put([chunk.x * 16 + dx, y, chunk.z * 16 + dz], block);
            }
        }
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use crate::settings::PRESETS;

    fn preset(name: &str) -> Scale {
        let mut settings = Settings::preset(name);
        settings.set(Key::Caves, 1.0);
        settings.set(Key::LavaPools, 1.0);
        settings.set(Key::Ores, 0.0);
        Scale::new(&settings)
    }
    const SEA: i32 = 62;
    use std::collections::HashMap;

    /// A made-up country on real coordinates in Kansas (climate Cfa): hills, lakes on slopes, a
    /// sea to the west and a hollow below sea level right beside it.
    pub struct Toy;
    const HOME: (i32, i32) = (-362_000, -149_000);

    impl Toy {
        fn local(place: Place) -> (f64, f64) {
            let [x, z] = place.block(30.0);
            (x - f64::from(HOME.0), z - f64::from(HOME.1))
        }
    }
    impl Earth for Toy {
        fn land(&self, place: Place) -> Result<f64, Closing> {
            let (x, z) = Self::local(place);
            if x < 40.0 {
                return Ok(-300.0);
            }
            Ok(900.0 * perlin(5, [x / 60.0, 0.5, z / 60.0]) + 900.0 + x * 4.0)
        }
        fn sea_floor(&self, place: Place) -> Result<Option<f64>, Closing> {
            let (x, _) = Self::local(place);
            Ok((x > -60.0).then_some(x * 30.0 + 300.0))
        }
        fn cover(&self, place: Place) -> Result<Option<u8>, Closing> {
            let (x, z) = Self::local(place);
            if x < 0.0 {
                return Ok(Some(0));
            }
            let lake = perlin(6, [x / 25.0, 0.5, z / 25.0]) > 0.25;
            Ok(Some(if lake { 80 } else { 30 }))
        }
    }

    fn build(cx: std::ops::Range<i32>, cz: std::ops::Range<i32>) -> HashMap<[i32; 3], Block> {
        let mut blocks = HashMap::new();
        for x in cx {
            for z in cz.clone() {
                let chunk = plan(&Toy, &preset("earth"), HOME.0 / 16 + x, HOME.1 / 16 + z).unwrap();
                fill(&chunk, 42, |at, block| {
                    assert_eq!([at[0] >> 4, at[2] >> 4], [chunk.x, chunk.z]);
                    assert!(
                        blocks.insert(at, block).is_none(),
                        "{at:?} is written twice"
                    );
                });
            }
        }
        blocks
    }

    #[test]
    fn water_never_has_air_beside_or_below_it_but_for_steps_in_a_river() {
        let blocks = build(-6..10, -4..4);
        let (mut sea, mut lake) = (0, 0);
        let edge = |[x, _, z]: [i32; 3]| {
            let (cx, cz) = ((x >> 4) - HOME.0 / 16, (z >> 4) - HOME.1 / 16);
            !(-6..10).contains(&cx) || !(-4..4).contains(&cz)
        };
        for (&[x, y, z], _) in blocks.iter().filter(|(_, b)| **b == Block::Water) {
            if y <= SEA {
                sea += 1
            } else {
                lake += 1
            }
            assert!(
                blocks.contains_key(&[x, y - 1, z]),
                "air under water at {x} {y} {z}"
            );
            for side in [[x + 1, y, z], [x - 1, y, z], [x, y, z + 1], [x, y, z - 1]] {
                if edge(side) || blocks.contains_key(&side) {
                    continue;
                }
                // Allowed: the next column is lower water, a step in a river.
                let step = (side[1] - 60..side[1])
                    .rev()
                    .find_map(|y| blocks.get(&[side[0], y, side[2]]));
                assert_eq!(step, Some(&Block::Water), "a leak at {side:?}");
            }
        }
        assert!(
            sea > 1000 && lake > 1000,
            "the test needs both: {sea} {lake}"
        );
    }

    #[test]
    fn a_chunk_is_the_same_whatever_was_built_before_it() {
        let (a, b) = (build(0..2, 0..1), build(1..3, 0..1));
        let shared = |m: &HashMap<[i32; 3], Block>| {
            let mut v: Vec<_> = m
                .iter()
                .filter(|(p, _)| (p[0] >> 4) - HOME.0 / 16 == 1)
                .map(|(p, b)| (*p, *b as usize))
                .collect();
            v.sort_unstable();
            v
        };
        assert_eq!(shared(&a), shared(&b));
    }

    #[test]
    fn there_are_caves_a_floor_and_a_crust() {
        let blocks = build(3..9, -3..3);
        let (mut hollow, mut solid) = (0u32, 0u32);
        for cx in 3..9 {
            for cz in -3..3 {
                let chunk =
                    plan(&Toy, &preset("earth"), HOME.0 / 16 + cx, HOME.1 / 16 + cz).unwrap();
                for x in 0..16 {
                    for z in 0..16 {
                        let column = chunk.column(x, z);
                        let at = |y| blocks.get(&[chunk.x * 16 + x, y, chunk.z * 16 + z]);
                        assert_eq!(at(column.floor), Some(&Block::Bedrock));
                        assert_eq!(at(column.floor - 1), None);
                        for y in column.floor..column.ground {
                            *if at(y).is_some() {
                                &mut solid
                            } else {
                                &mut hollow
                            } += 1;
                        }
                    }
                }
            }
        }
        let share = f64::from(hollow) / f64::from(hollow + solid);
        assert!(
            (0.02..0.2).contains(&share),
            "{share} of the ground is caves"
        );
    }

    /// A single height everywhere, to check the arithmetic of heights.
    struct Flat(f64, Option<u8>);
    impl Earth for Flat {
        fn land(&self, _: Place) -> Result<f64, Closing> {
            Ok(self.0)
        }
        fn sea_floor(&self, _: Place) -> Result<Option<f64>, Closing> {
            Ok(Some(self.0))
        }
        fn cover(&self, _: Place) -> Result<Option<u8>, Closing> {
            Ok(self.1)
        }
    }
    fn column(earth: Flat, scale: &Scale, lat: f64, lon: f64) -> Column {
        let [x, z] = Place::from_lat_lon(lat, lon)
            .block(scale.metres)
            .map(|v| v.floor() as i32);
        *plan(&earth, scale, x >> 4, z >> 4).unwrap().column(x, z)
    }

    #[test]
    fn heights_are_true_to_scale() {
        // Everest at 1:30: 8849 m / 30 / cos 27.99° + 64 is the air above the summit block.
        let summit = 8849.0 / 30.0 / 27.9881f64.to_radians().cos() + 63.0;
        let everest = column(Flat(8849.0, Some(70)), &preset("earth"), 27.9881, 86.925);
        assert_eq!(everest.ground, summit.round() as i32);
        assert_eq!(
            column(Flat(0.0, Some(30)), &preset("earth"), 51.5, -1.0).ground,
            SEA + 1
        );
        // The Challenger Deep, where there is no land cover map at all.
        let deep = column(Flat(-10_920.0, None), &preset("earth"), 11.35, 142.2);
        assert_eq!((deep.spot.kind, deep.water), (Kind::Sea, Some(SEA)));
        assert_eq!(
            deep.ground,
            SEA - (10_920.0 / 30.0 / 11.35f64.to_radians().cos()).round() as i32
        );
        // Antarctica has no land cover map either, but it is land.
        let pole = column(Flat(2800.0, None), &preset("earth"), -80.0, 90.0);
        assert_eq!((pole.spot.kind, pole.spot.cover), (Kind::Land, cover::ICE));
        // The Dead Sea's shore stays dry far below sea level.
        assert!(column(Flat(-430.0, Some(60)), &preset("earth"), 31.5, 35.4).ground < SEA);
    }

    #[test]
    fn every_scale_fits_its_dimension() {
        for (name, _) in PRESETS {
            let scale = &preset(name);
            assert_eq!((scale.min_y % 16, scale.height % 16), (0, 0));
            assert!(scale.min_y >= -2032 && scale.min_y + scale.height <= 2032);
            for (metres, cover, lat, lon) in [
                (8849.0, Some(70), 27.98, 86.92),
                (-10_920.0, None, 11.35, 142.2),
            ] {
                let c = column(Flat(metres, cover), scale, lat, lon);
                assert!(
                    c.floor >= scale.min_y && c.floor < c.ground,
                    "{scale:?} {c:?}"
                );
                assert!(c.ground < scale.min_y + scale.height);
                let wanted = metres / scale.metres * c.spot.place.stretch();
                let cut = (f64::from(c.ground - SEA) - wanted).abs() > 2.0;
                assert_eq!(cut, scale.metres == 1.0, "{scale:?} {c:?}");
            }
        }
    }

    #[test]
    fn a_new_world_is_solid_with_ores_in_its_stone() {
        let scale = Scale::new(&Settings::preset("earth"));
        let mut blocks: HashMap<[i32; 3], Block> = HashMap::new();
        let mut ores = 0;
        for cx in 3..9 {
            let chunk = plan(&Toy, &scale, HOME.0 / 16 + cx, HOME.1 / 16).unwrap();
            fill(&chunk, 5, |at, block| {
                if let Some(old) = blocks.insert(at, block) {
                    let stone = matches!(old, Block::Stone | Block::Deepslate);
                    assert!(stone || old as usize > Block::PackedIce as usize, "{old:?}");
                    ores += 1;
                }
            });
            for (i, column) in chunk.columns.iter().enumerate() {
                let (x, z) = (chunk.x * 16 + i as i32 % 16, chunk.z * 16 + i as i32 / 16);
                for y in column.floor..=column.ground {
                    assert_ne!(blocks.get(&[x, y, z]), None, "a hole");
                    assert_ne!(blocks[&[x, y, z]], Block::Lava);
                }
            }
        }
        assert!((600..6000).contains(&ores), "{ores}");
    }

    /// A valley at 1,600 m under a peak of 4,478 m, as around the Matterhorn.
    struct Alps;
    impl Earth for Alps {
        fn land(&self, place: Place) -> Result<f64, Closing> {
            let [x, z] = place.block(1.0);
            let far = (x - 852_000.0).hypot(z + 5_779_000.0);
            Ok(1_600.0 + 2_878.0 * (1.0 - far / 6_000.0).max(0.0))
        }
        fn sea_floor(&self, _: Place) -> Result<Option<f64>, Closing> {
            Ok(None)
        }
        fn cover(&self, _: Place) -> Result<Option<u8>, Closing> {
            Ok(Some(60))
        }
        fn around(&self, _: Place) -> Result<[f64; 2], Closing> {
            Ok([1_600.0, 4_700.0])
        }
    }

    #[test]
    fn a_mountain_that_is_too_tall_keeps_its_shape() {
        let scale = Scale::new(&Settings::preset("earth_1"));
        let top = |x: i32, scale: &Scale| {
            let mut spot = spot(&Alps, scale, 852_000 + x, -5_779_000).unwrap();
            let metres = height(&Alps, scale, &mut spot).unwrap();
            scale.level(metres, spot.place, false)
        };
        let (peak, half, valley) = (top(0, &scale), top(3_000, &scale), top(7_000, &scale));
        let highest = scale.limits().1;
        assert!(
            peak < highest - 20 && peak > highest - 250,
            "{peak} of {highest}"
        );
        assert!(peak - valley > 1_400, "{valley} to {peak}");
        // As steep below as above, and not flat on top.
        assert!(
            ((peak - half) - (half - valley)).abs() < 20,
            "{valley} {half} {peak}"
        );
        assert!(top(200, &scale) < peak - 30);
        // Without it, half of the mountain is one plain.
        let flat = Scale {
            fit: false,
            ..scale
        };
        assert_eq!(top(0, &flat), top(3_000, &flat));
        // Land that fits is left alone.
        assert_eq!(scale.squeeze(700.0, [300.0, 900.0], 1_300.0), 700.0);
    }
}
