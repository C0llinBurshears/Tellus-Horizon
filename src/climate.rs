//! The Köppen-Geiger climate map Tellus ships, at its full 1/120 degree, and the table that
//! turns land cover and climate into a Minecraft biome.
use crate::{biome_table::BIOMES, geo::Place, koppen_data, koppen_data_2, net::Lru};
use miniz_oxide::inflate::decompress_to_vec_with_limit;
use std::{
    convert::Infallible,
    sync::{Arc, OnceLock},
};

const WIDTH: i64 = 43200;
const HEIGHT: i64 = 21600;
const BLOCK: i64 = 240;
const ACROSS: i64 = WIDTH / BLOCK;

/// The map's classes 1 to 30, in Beck et al.'s order.
pub const CODES: [&str; 30] = [
    "Af", "Am", "Aw", "BWh", "BWk", "BSh", "BSk", "Csa", "Csb", "Csc", "Cwa", "Cwb", "Cwc", "Cfa",
    "Cfb", "Cfc", "Dsa", "Dsb", "Dsc", "Dsd", "Dwa", "Dwb", "Dwc", "Dwd", "Dfa", "Dfb", "Dfc",
    "Dfd", "ET", "EF",
];
pub const TUNDRA: u8 = 29;
pub const ICE_CAP: u8 = 30;

/// The code of a class, or `NONE` over the sea.
pub fn code(class: u8) -> &'static str {
    match class {
        1..=30 => CODES[class as usize - 1],
        _ => "NONE",
    }
}

fn base85(texts: &[&str], len: usize) -> Vec<u8> {
    const ALPHABET: &[u8; 85] =
        b"0123456789abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ.-:+=^!/*?&<>()[]{}@%$#";
    let mut digit = [0u32; 256];
    for (value, &letter) in ALPHABET.iter().enumerate() {
        digit[letter as usize] = value as u32;
    }
    let mut out = Vec::with_capacity(texts.iter().map(|text| text.len() / 5 * 4).sum());
    for five in texts
        .iter()
        .flat_map(|text| text.as_bytes().chunks_exact(5))
    {
        let word = five.iter().fold(0u32, |v, &b| {
            v.wrapping_mul(85).wrapping_add(digit[b as usize])
        });
        out.extend(word.to_be_bytes());
    }
    out.truncate(len);
    out
}

/// The climate class at a pixel of the map; 0 is sea.
fn pixel(x: i64, y: i64) -> u8 {
    static MAP: OnceLock<(Vec<u32>, Vec<u8>)> = OnceLock::new();
    static BLOCKS: OnceLock<Lru<u32, Arc<[u8]>>> = OnceLock::new();
    let (index, blob) = MAP.get_or_init(|| {
        let packed = base85(&[koppen_data::INDEX], usize::MAX);
        let index = decompress_to_vec_with_limit(&packed, 1 << 20)
            .unwrap_or_else(|e| e.output)
            .chunks_exact(4)
            .map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
            .collect();
        let blob = base85(
            &[koppen_data::BLOB, koppen_data_2::BLOB],
            koppen_data::BLOB_LEN,
        );
        (index, blob)
    });
    let (x, y) = (x.rem_euclid(WIDTH), y.clamp(0, HEIGHT - 1));
    let entry = index[(y / BLOCK * ACROSS + x / BLOCK) as usize];
    let Some(at) = entry.checked_sub(256) else {
        return entry as u8;
    };
    let block = BLOCKS.get_or_init(|| Lru::new(64)).get(&at, || {
        let size = (BLOCK * BLOCK) as usize;
        let mut pixels =
            decompress_to_vec_with_limit(&blob[at as usize..], size).unwrap_or_else(|e| e.output);
        pixels.resize(size, 0);
        for i in BLOCK as usize..size {
            pixels[i] ^= pixels[i - BLOCK as usize];
        }
        Ok::<_, Infallible>(pixels.into())
    });
    let Ok(block) = block;
    block[(y % BLOCK * BLOCK + x % BLOCK) as usize]
}

fn at(place: Place) -> (i64, i64) {
    (
        (place.u * WIDTH as f64) as i64,
        ((90.0 - place.lat()) / 180.0 * HEIGHT as f64) as i64,
    )
}

/// The climate class exactly here, 0 over the sea.
pub fn class(place: Place) -> u8 {
    let (x, y) = at(place);
    pixel(x, y)
}

/// The climate of a piece of land, looking up to 6 km around for coasts and islands finer than
/// the 1 km map. 0 when there is none.
pub fn class_near(place: Place) -> u8 {
    let (x, y) = at(place);
    for r in 0..=6 {
        for d in -r..=r {
            for (dx, dy) in [(d, -r), (d, r), (-r, d), (r, d)] {
                let class = pixel(x + dx, y + dy);
                if class != 0 {
                    return class;
                }
            }
        }
    }
    0
}

/// ESA WorldCover's classes.
pub mod cover {
    pub const TREES: u8 = 10;
    pub const GRASS: u8 = 30;
    pub const BUILT: u8 = 50;
    pub const BARE: u8 = 60;
    pub const ICE: u8 = 70;
    pub const WATER: u8 = 80;
    pub const MOSS: u8 = 100;

    pub fn name(class: u8) -> &'static str {
        match class {
            TREES => "tree cover",
            20 => "shrubland",
            GRASS => "grassland",
            40 => "cropland",
            50 => "built-up",
            BARE => "bare or sparse vegetation",
            ICE => "snow and ice",
            WATER => "water",
            90 => "herbaceous wetland",
            95 => "mangroves",
            MOSS => "moss and lichen",
            _ => "open sea",
        }
    }
}

const WATER_BIOMES: [&str; 7] = [
    "minecraft:warm_ocean",
    "minecraft:lukewarm_ocean",
    "minecraft:ocean",
    "minecraft:cold_ocean",
    "minecraft:frozen_ocean",
    "minecraft:river",
    "minecraft:frozen_river",
];

/// Every biome the mod places, and for each cover and climate which of them.
struct Biomes {
    ids: Vec<&'static str>,
    land: [[u16; 31]; 11],
}

fn biomes() -> &'static Biomes {
    static TABLE: OnceLock<Biomes> = OnceLock::new();
    TABLE.get_or_init(|| {
        let mut ids: Vec<&'static str> = WATER_BIOMES.to_vec();
        let mut number = |name: &str| {
            let find = |ids: &[&str]| {
                ids.iter()
                    .position(|id| id.strip_prefix("minecraft:") == Some(name))
            };
            find(&ids).unwrap_or_else(|| {
                // Lives as long as the game, once: the table is built a single time.
                ids.push(String::leak(format!("minecraft:{name}")));
                ids.len() - 1
            }) as u16
        };
        let mut land = [[number("plains"); 31]; 11];
        for &(cover, climate, biome) in BIOMES {
            let class = CODES
                .iter()
                .position(|c| *c == climate)
                .map_or(0, |i| i + 1);
            land[cover_row(cover)][class] = number(biome);
        }
        Biomes { ids, land }
    })
}

fn cover_row(cover: u8) -> usize {
    match cover {
        95 => 10,
        100 => 0,
        other => usize::from(other / 10).min(9),
    }
}

/// The biomes the mod can place, in the order [`land_biome`] and the others number them.
pub fn biome_ids() -> &'static [&'static str] {
    &biomes().ids
}
pub fn land_biome(cover: u8, climate: u8) -> u16 {
    biomes().land[cover_row(cover)][usize::from(climate.min(30))]
}
/// The biome the game should have at a height. The game makes high places cold, up to snow in
/// Texas, since its worlds aren't as high as the real one: where the climate isn't a cold one,
/// a warmer biome takes the place of one that would freeze.
pub fn unfrozen(biome: u16, climate: u8, above_sea: i32) -> u16 {
    if !matches!(code(climate).as_bytes().first(), Some(b'A' | b'B' | b'C')) {
        return biome;
    }
    let warmth = |name: &str| match name {
        "desert" | "savanna" | "savanna_plateau" | "windswept_savanna" | "badlands"
        | "wooded_badlands" => 2.0,
        "jungle" | "bamboo_jungle" | "sparse_jungle" => 0.95,
        "plains" | "swamp" | "mangrove_swamp" => 0.8,
        "forest" | "dark_forest" => 0.7,
        "birch_forest" | "old_growth_birch_forest" => 0.6,
        "meadow" => 0.5,
        "frozen_peaks" => -0.7,
        "stony_peaks" => 1.0,
        _ => 0.2,
    };
    let name = biome_ids()[usize::from(biome)].trim_start_matches("minecraft:");
    // 0.15 is where it snows; the game's own noise takes up to 0.01 more.
    let cooled = f64::from((above_sea - 9).max(0)) / 800.0 + 0.17;
    if name == "frozen_peaks" || warmth(name) > cooled {
        return biome;
    }
    let other = if warmth("plains") > cooled {
        "plains"
    } else {
        "savanna"
    };
    let ids = biome_ids().iter();
    ids.clone()
        .position(|id| id.strip_prefix("minecraft:") == Some(other))
        .map_or(biome, |i| i as u16)
}
/// The original reads sea temperatures from NOAA; the port goes by latitude.
pub fn sea_biome(lat: f64) -> u16 {
    match lat.abs() {
        l if l < 22.0 => 0,
        l if l < 36.0 => 1,
        l if l < 50.0 => 2,
        l if l < 67.0 => 3,
        _ => 4,
    }
}
/// Any biome of the land, or of the sea.
pub fn random_biome(roll: u64, sea: bool) -> u16 {
    let ids = biome_ids();
    let fits = |id: &&str| match id.trim_start_matches("minecraft:") {
        "river" | "frozen_river" => false,
        name => name.ends_with("ocean") == sea,
    };
    let count = ids.iter().filter(|id| fits(id)).count().max(1) as u64;
    let nth = (roll % count) as usize;
    let found = ids.iter().enumerate().filter(|(_, id)| fits(id)).nth(nth);
    found.map_or(0, |(i, _)| i as u16)
}
pub fn river_biome(climate: u8) -> u16 {
    if climate == ICE_CAP { 6 } else { 5 }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn climate(lat: f64, lon: f64) -> &'static str {
        code(class_near(Place::from_lat_lon(lat, lon)))
    }

    /// Climates from the published map: textbook examples, far from any zone's edge.
    #[test]
    fn the_climate_map_unpacks_to_the_real_earth() {
        assert_eq!(climate(-3.1, -62.0), "Af", "western Amazon");
        assert_eq!(climate(25.0, 10.0), "BWh", "Sahara");
        assert_eq!(climate(51.5, -1.0), "Cfb", "southern England");
        assert_eq!(climate(72.0, -40.0), "EF", "Greenland ice sheet");
        assert_eq!(climate(-80.0, 90.0), "EF", "Antarctica");
        assert_eq!(climate(35.5, -97.5), "Cfa", "Oklahoma City");
        assert_eq!(class(Place::from_lat_lon(0.0, -30.0)), 0, "mid-Atlantic");
        assert_eq!(climate(0.0, -30.0), "NONE");
    }

    #[test]
    fn biomes_follow_tellus_table() {
        let biome = |cover, climate: &str| {
            let class = CODES.iter().position(|c| *c == climate).unwrap() as u8 + 1;
            biome_ids()[usize::from(land_biome(cover, class))]
        };
        // Rows of biome_classification_system.csv.
        assert_eq!(biome(10, "Af"), "minecraft:jungle");
        assert_eq!(biome(10, "Dfc"), "minecraft:old_growth_pine_taiga");
        assert_eq!(biome(20, "BWh"), "minecraft:desert");
        assert_eq!(biome(20, "ET"), "minecraft:meadow");
        for &(cover, climate, expected) in BIOMES {
            if climate != "NONE" {
                assert_eq!(biome(cover, climate), format!("minecraft:{expected}"));
            }
        }
        assert_eq!(
            biome_ids()[usize::from(sea_biome(-5.0))],
            "minecraft:warm_ocean"
        );
        assert_eq!(
            biome_ids()[usize::from(sea_biome(80.0))],
            "minecraft:frozen_ocean"
        );
    }

    #[test]
    fn it_does_not_snow_where_it_is_warm() {
        let biome = |cover, climate: &str, height| {
            let class = CODES.iter().position(|c| *c == climate).unwrap() as u8 + 1;
            let id = unfrozen(land_biome(cover, class), class, height);
            biome_ids()[usize::from(id)].trim_start_matches("minecraft:")
        };
        // Bare ground in a Texan city, 200 m up.
        assert_eq!(biome(60, "Cfa", 200), "plains");
        assert_eq!(biome(30, "Cfa", 200), "plains");
        assert_eq!(biome(30, "Cwb", 900), "savanna");
        // Cold places stay as they are, and glaciers everywhere.
        assert_eq!(biome(60, "Dfb", 200), "windswept_gravelly_hills");
        assert_eq!(biome(70, "Cfb", 2000), "frozen_peaks");
    }
}
