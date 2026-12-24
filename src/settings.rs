//! A world's settings: what Customize shows, and how a world keeps them.
//!
//! They live in the world's own `world_gen_settings.dat`, as a `tellus` compound beside the
//! generator's type. Names and explanations are the original's.
use crate::terrain::Scale;
use mod_api::{Compound, Tag};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Page {
    World,
    Ecological,
    Geological,
    Structure,
    RealTime,
    Compatibility,
    Cache,
    Sources,
}
impl Page {
    pub const ALL: [(Self, &'static str); 8] = [
        (Self::World, "World Settings"),
        (Self::Ecological, "Ecological Settings"),
        (Self::Geological, "Geological Settings"),
        (Self::Structure, "Structure Settings"),
        (Self::RealTime, "Real-Time Settings"),
        (Self::Compatibility, "Compatibility Settings"),
        (Self::Cache, "Cache"),
        (Self::Sources, "Data Sources"),
    ];
}

/// "Automatic", the far left of a slider that has it. No setting reaches this value.
pub const AUTO: f64 = -1e9;

pub enum Kind {
    Toggle,
    /// Evenly spaced from the first number to the second.
    Range([f64; 3], fn(f64) -> String),
    List(&'static [f64], fn(f64) -> String),
    /// Shown, but not to be changed here: what it is stuck at, and why.
    Locked(&'static str, &'static str),
}

pub struct Setting {
    /// The name it is saved under; empty for one that can't be changed.
    pub key: &'static str,
    pub name: &'static str,
    pub about: &'static str,
    pub page: Page,
    pub kind: Kind,
    pub default: f64,
    /// Whether the far left is Automatic.
    pub auto: bool,
}

/// The settings that do something, in the order [`SETTINGS`] lists them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(usize)]
pub enum Key {
    WorldScale,
    LandHeight,
    SeaHeight,
    HeightOffset,
    MaxAltitude,
    MinAltitude,
    UndergroundDepth,
    AutoHeight,
    ThinShell,
    RandomBiomes,
    RandomDensity,
    Caves,
    CavesSurface,
    CaveCarvers,
    LargeCaves,
    LavaPools,
    LiveTime,
    LiveWeather,
    Roads,
    Buildings,
    TreeDensity,
    Plants,
    Ores,
    StonePatches,
    FitPeaks,
}
pub const COUNT: usize = 25;

fn ratio(v: f64) -> String {
    format!("1:{v:.0}")
}
fn times(v: f64) -> String {
    format!("{v:.1}x")
}
fn blocks(v: f64) -> String {
    format!("{v:.0} blocks")
}
fn y(v: f64) -> String {
    format!("Y {v:.0}")
}
fn percent(v: f64) -> String {
    format!("{v:.0}%")
}

const fn setting(
    key: Key,
    saved: &'static str,
    page: Page,
    name: &'static str,
    kind: Kind,
    default: f64,
    about: &'static str,
) -> (Key, Setting) {
    let auto = default == AUTO;
    let setting = Setting {
        key: saved,
        name,
        about,
        page,
        kind,
        default,
        auto,
    };
    (key, setting)
}
const fn locked(
    page: Page,
    name: &'static str,
    stuck: &'static str,
    about: &'static str,
    why: &'static str,
) -> Setting {
    Setting {
        key: "",
        name,
        about,
        page,
        kind: Kind::Locked(stuck, why),
        default: 0.0,
        auto: false,
    }
}

use Kind::{List, Range, Toggle};
const SCALES: &[f64] = &[
    1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 8.0, 10.0, 12.0, 15.0, 20.0, 25.0, 30.0, 35.0, 40.0, 50.0, 60.0,
    75.0, 100.0, 125.0, 150.0, 200.0, 250.0, 300.0, 400.0, 500.0, 600.0, 750.0, 1000.0,
];
pub static SETTINGS: [(Key, Setting); COUNT] = [
    setting(
        Key::WorldScale,
        "world_scale",
        Page::World,
        "World Scale",
        List(SCALES, ratio),
        30.0,
        "The number of real-world meters represented by one in-game block",
    ),
    setting(
        Key::LandHeight,
        "terrestrial_height_scale",
        Page::World,
        "Terrestrial Height Scale",
        Range([0.1, 5.0, 0.1], times),
        1.0,
        "Additional elevation multiplier above sea level, applied after Mercator latitude correction when Automatic Height Scaling is enabled",
    ),
    setting(
        Key::SeaHeight,
        "oceanic_height_scale",
        Page::World,
        "Oceanic Height Scale",
        Range([0.1, 5.0, 0.1], times),
        1.0,
        "Additional elevation multiplier below sea level, applied after Mercator latitude correction when Automatic Height Scaling is enabled",
    ),
    setting(
        Key::HeightOffset,
        "height_offset",
        Page::World,
        "Height Offset",
        Range([-256.0, 768.0, 1.0], blocks),
        64.0,
        "Vertical offset applied to terrain heights",
    ),
    setting(
        Key::MaxAltitude,
        "max_altitude",
        Page::World,
        "Max Altitude",
        Range([128.0, 2032.0, 16.0], y),
        AUTO,
        "Upper world limit in blocks; set to Automatic at far left. Land above it is cut flat.",
    ),
    setting(
        Key::MinAltitude,
        "min_altitude",
        Page::World,
        "Min Altitude",
        Range([-2032.0, -64.0, 16.0], y),
        AUTO,
        "Lower world limit in blocks; set to Automatic at far left. Sea floors below it are cut flat.",
    ),
    setting(
        Key::UndergroundDepth,
        "underground_depth",
        Page::World,
        "Underground Depth",
        Range([16.0, 512.0, 16.0], blocks),
        AUTO,
        "How far the terrain shell and its caves and ores extend below the local surface. Automatic: down to Y -64, like Minecraft's own worlds.",
    ),
    setting(
        Key::AutoHeight,
        "automatic_height_scaling",
        Page::World,
        "Automatic Height Scaling",
        Toggle,
        1.0,
        "Scales elevation by the local Mercator stretch so mountains and slopes keep their real proportions at every latitude. When disabled, height uses one scale everywhere, so terrain looks flatter toward the poles.",
    ),
    setting(
        Key::ThinShell,
        "thin_shell_terrain",
        Page::World,
        "Thin Shell Terrain",
        Toggle,
        0.0,
        "Generates only the visible terrain surface with bedrock support below each column",
    ),
    setting(
        Key::RandomBiomes,
        "random_biomes",
        Page::Ecological,
        "Random Biomes",
        Toggle,
        0.0,
        "Mixes deterministic random land and ocean biome patches into the Earth biome map",
    ),
    setting(
        Key::RandomDensity,
        "random_biome_density",
        Page::Ecological,
        "Random Biome Density",
        Range([5.0, 100.0, 5.0], percent),
        25.0,
        "How often random biome patches override the climate-based biome",
    ),
    setting(
        Key::Caves,
        "cave_generation",
        Page::Geological,
        "Cave Generation",
        Toggle,
        0.0,
        "Generates underground caves",
    ),
    setting(
        Key::CavesSurface,
        "caves_reach_surface",
        Page::Geological,
        "Caves Reach Surface",
        Toggle,
        1.0,
        "Allows cave openings to break through the terrain surface",
    ),
    setting(
        Key::CaveCarvers,
        "cave_carvers",
        Page::Geological,
        "Cave Carvers",
        Toggle,
        1.0,
        "Generates standard cave tunnels",
    ),
    setting(
        Key::LargeCaves,
        "large_caves",
        Page::Geological,
        "Large Caves",
        Toggle,
        1.0,
        "Generates large cave systems",
    ),
    setting(
        Key::LavaPools,
        "lava_pools",
        Page::Geological,
        "Lava Pools",
        Toggle,
        0.0,
        "Generates underground lava pools. They need Underground Depth on Automatic.",
    ),
    setting(
        Key::LiveTime,
        "realtime_time",
        Page::RealTime,
        "Live Time",
        Toggle,
        0.0,
        "Syncs in-game time to the real-world time at your location",
    ),
    setting(
        Key::LiveWeather,
        "realtime_weather",
        Page::RealTime,
        "Real-Time Weather",
        Toggle,
        0.0,
        "Uses full real-world weather",
    ),
    setting(
        Key::Roads,
        "enable_roads",
        Page::Structure,
        "Enable Roads",
        Toggle,
        1.0,
        "Generates real streets, paths, bridges and railways, with street lamps in town. Only at a World Scale of 1:15 or finer.",
    ),
    setting(
        Key::Buildings,
        "enable_buildings",
        Page::Structure,
        "Enable Buildings",
        Toggle,
        1.0,
        "Generates real buildings with their mapped outlines and heights. Only at a World Scale of 1:15 or finer.",
    ),
    setting(
        Key::TreeDensity,
        "trees_density",
        Page::Ecological,
        "Tree Density",
        Range([0.0, 200.0, 10.0], percent),
        100.0,
        "How close trees stand. They only grow where the satellite map shows tree cover.",
    ),
    setting(
        Key::Plants,
        "ground_plants",
        Page::Ecological,
        "Grass and Flowers",
        Toggle,
        1.0,
        "Grass, ferns and a few flowers on grassland and in forests, and bushes on shrubland",
    ),
    setting(
        Key::Ores,
        "ore_distribution",
        Page::Geological,
        "Ore Distribution",
        Toggle,
        1.0,
        "Generates mineable ores without decorative granite, diorite, andesite, or tuff patches",
    ),
    setting(
        Key::StonePatches,
        "geological_stone_patches",
        Page::Geological,
        "Geological Stone Patches",
        Toggle,
        0.0,
        "Generates buried granite, diorite, andesite, and tuff patches independently from mineable ores",
    ),
    setting(
        Key::FitPeaks,
        "fit_tall_mountains",
        Page::World,
        "Fit Tall Mountains",
        Toggle,
        1.0,
        "Where mountains are taller than the world, brings the whole range down to fit and keeps its shape. Off cuts them flat at the top.",
    ),
];

const PORT: &str = "Not in the Horizon version of Tellus yet.";
const STRUCTURES: &str = "Horizon would place structures at the height of its own terrain instead of the Earth's, so they stay off.";
const NO_MOD: &str = "Horizon doesn't have this mod.";
/// What the original offers and this version can't change.
pub static LOCKED: [Setting; 33] = [
    locked(
        Page::World,
        "Increase Height",
        "OFF",
        "Uses the expanded range Y=-640..10447.",
        "Horizon's worlds end at Y 2031.",
    ),
    locked(
        Page::Ecological,
        "Custom Trees",
        "OFF",
        "Uses Tellus data-driven tree shapes and real-world canopy heights.",
        PORT,
    ),
    locked(
        Page::Ecological,
        "Huge Red Mushrooms",
        "OFF",
        "Allows huge red mushrooms to generate in new terrain.",
        PORT,
    ),
    locked(
        Page::Ecological,
        "Aquatic Vegetation",
        "OFF",
        "Kelp and seagrass in water.",
        PORT,
    ),
    locked(
        Page::Geological,
        "Canyon Carvers",
        "OFF",
        "Generates canyon and ravine carvers.",
        PORT,
    ),
    locked(
        Page::Geological,
        "Aquifers",
        "OFF",
        "Enables underground water systems.",
        PORT,
    ),
    locked(
        Page::Geological,
        "Dripstone Caves",
        "OFF",
        "Generates dripstone caves.",
        PORT,
    ),
    locked(
        Page::Geological,
        "Deep Dark",
        "OFF",
        "Generates deep dark biomes and features.",
        PORT,
    ),
    locked(
        Page::Geological,
        "Amethyst Geodes",
        "OFF",
        "Generates amethyst geodes underground.",
        PORT,
    ),
    structure("Add Strongholds"),
    structure("Add Villages"),
    structure("Add Mineshafts"),
    structure("Add Ocean Monuments"),
    structure("Add Woodland Mansions"),
    structure("Add Desert Temples"),
    structure("Add Jungle Temples"),
    structure("Add Pillager Outposts"),
    structure("Add Ruined Portals"),
    structure("Add Shipwrecks"),
    structure("Add Ocean Ruins"),
    structure("Add Buried Treasure"),
    structure("Add Igloos"),
    structure("Add Witch Huts"),
    structure("Add Ancient Cities"),
    structure("Add Trial Chambers"),
    structure("Add Trail Ruins"),
    structure("Add Abandoned Camps"),
    locked(
        Page::RealTime,
        "Historical Snow Coverage",
        "OFF",
        "Applies snow based on recent snowfall and temperature history.",
        PORT,
    ),
    locked(
        Page::RealTime,
        "Lake Freezing",
        "OFF",
        "Lakes freeze and thaw with the real-world temperature.",
        PORT,
    ),
    locked(
        Page::Compatibility,
        "Distant Horizons Render Mode",
        "OFF",
        "Choose full chunks or fast LODs.",
        NO_MOD,
    ),
    locked(
        Page::Compatibility,
        "LOD City Lights Distance",
        "OFF",
        "How far away Distant Horizons lights up towns at night.",
        NO_MOD,
    ),
    locked(
        Page::Compatibility,
        "Tellus-managed terrain downloads",
        "OFF",
        "Downloads the Distant Horizons area ahead of time.",
        NO_MOD,
    ),
    locked(
        Page::Compatibility,
        "Voxy Chunk Pregen",
        "OFF",
        "Generates full chunks around players so Voxy can render them.",
        NO_MOD,
    ),
];
const fn structure(name: &'static str) -> Setting {
    locked(
        Page::Structure,
        name,
        "OFF",
        "A Minecraft structure.",
        STRUCTURES,
    )
}

impl Setting {
    /// How many places a slider's handle has.
    pub fn stops(&self) -> usize {
        usize::from(self.auto)
            + match self.kind {
                Kind::Range([low, high, step], _) => ((high - low) / step).round() as usize + 1,
                Kind::List(values, _) => values.len(),
                Kind::Toggle => 2,
                Kind::Locked(..) => 1,
            }
    }
    pub fn at(&self, stop: usize) -> f64 {
        if self.auto && stop == 0 {
            return AUTO;
        }
        let stop = stop.min(self.stops() - 1) - usize::from(self.auto);
        match self.kind {
            Kind::Range([low, _, step], _) => ((low + stop as f64 * step) * 10.0).round() / 10.0,
            Kind::List(values, _) => values[stop],
            Kind::Toggle => stop as f64,
            Kind::Locked(..) => 0.0,
        }
    }
    /// The stop nearest to a value, which may come from a file and be anything.
    pub fn stop(&self, value: f64) -> usize {
        if self.auto && value == AUTO {
            return 0;
        }
        (usize::from(self.auto)..self.stops())
            .min_by(|a, b| {
                (self.at(*a) - value)
                    .abs()
                    .total_cmp(&(self.at(*b) - value).abs())
            })
            .unwrap_or(0)
    }
    pub fn label(&self, value: f64) -> String {
        let shown = match self.kind {
            _ if self.auto && value == AUTO => "Automatic".to_owned(),
            Kind::Range(_, show) | Kind::List(_, show) => show(value),
            Kind::Toggle if value != 0.0 => "ON".to_owned(),
            Kind::Toggle => "OFF".to_owned(),
            Kind::Locked(stuck, _) => stuck.to_owned(),
        };
        format!("{}: {shown}", self.name)
    }
}

/// The world types, by the name of their generator, and how many metres a block of each is.
pub const PRESETS: [(&str, f64); 4] = [
    ("earth", 30.0),
    ("earth_100", 100.0),
    ("earth_10", 10.0),
    ("earth_1", 1.0),
];

/// The original's default spawn: the summit of Everest.
pub const SPAWN: [f64; 2] = [27.9881, 86.925];

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Settings {
    values: [f64; COUNT],
    /// Latitude and longitude.
    pub spawn: [f64; 2],
}

impl Settings {
    /// What a world type starts with.
    pub fn preset(name: &str) -> Self {
        let mut values = std::array::from_fn(|i| SETTINGS[i].1.default);
        if let Some((_, metres)) = PRESETS.iter().find(|(id, _)| *id == name) {
            values[Key::WorldScale as usize] = *metres;
        }
        Self {
            values,
            spawn: SPAWN,
        }
    }
    pub fn get(&self, key: Key) -> f64 {
        self.values[key as usize]
    }
    pub fn on(&self, key: Key) -> bool {
        self.get(key) != 0.0
    }
    /// The nearest value the setting can have.
    pub fn set(&mut self, key: Key, value: f64) {
        let setting = &SETTINGS[key as usize].1;
        self.values[key as usize] = setting.at(setting.stop(value));
    }

    /// The settings of a world whose overworld is `stem`; None if it isn't a Tellus world.
    pub fn read(stem: &Compound) -> Option<Self> {
        let generator = field(stem, "generator")?;
        let Some(Tag::String(id)) = generator.get("type") else {
            return None;
        };
        let id = id.to_string_lossy();
        let name = id.strip_prefix("tellus:")?;
        let mut settings = Self::preset(name);
        if let Some(saved) = generator.get("tellus") {
            for (key, setting) in &SETTINGS {
                if let Some(value) = saved.get(setting.key).and_then(number) {
                    settings.set(*key, value);
                }
            }
            let at = |name: &str| saved.get(name).and_then(number);
            if let (Some(lat), Some(lon)) = (at("spawn_latitude"), at("spawn_longitude")) {
                settings.spawn = [lat.clamp(-85.0, 85.0), lon.clamp(-180.0, 180.0)];
            }
        }
        Some(settings)
    }

    /// Put the settings into an overworld, with the world heights they need. False when it isn't
    /// built like the mod's own world types.
    pub fn write(&self, stem: &mut Compound) -> bool {
        let scale = Scale::new(self);
        let long = |v: i32| Tag::Long(v.into());
        let Some(kind) = field_mut(stem, "type") else {
            return false;
        };
        for (key, value) in [
            ("min_y", scale.min_y),
            ("height", scale.height),
            ("logical_height", scale.height),
        ] {
            put(kind, key, long(value));
        }
        let Some(generator) = field_mut(stem, "generator") else {
            return false;
        };
        let saved = SETTINGS
            .iter()
            .map(|(key, setting)| (setting.key, self.get(*key)))
            .chain([
                ("spawn_latitude", self.spawn[0]),
                ("spawn_longitude", self.spawn[1]),
            ])
            .map(|(key, value)| (key, Tag::Double(value.to_bits())));
        put(generator, "tellus", Tag::compound(saved));
        let Some(noise) = generator.get_mut("settings") else {
            return false;
        };
        put(noise, "sea_level", long(scale.sea + 1));
        let Some(shape) = noise.get_mut("noise") else {
            return false;
        };
        put(shape, "min_y", long(scale.min_y));
        put(shape, "height", long(scale.height));
        true
    }
}

fn field<'a>(compound: &'a Compound, name: &str) -> Option<&'a Tag> {
    compound
        .iter()
        .find(|(k, _)| k.to_string_lossy() == name)
        .map(|(_, v)| v)
}
fn field_mut<'a>(compound: &'a mut Compound, name: &str) -> Option<&'a mut Tag> {
    compound.get_mut(&name.into())
}
fn put(tag: &mut Tag, name: &str, value: Tag) {
    if let Tag::Compound(compound) = tag {
        compound.insert(name.into(), value);
    }
}
fn number(tag: &Tag) -> Option<f64> {
    let value = match tag {
        Tag::Byte(v) => f64::from(*v),
        Tag::Short(v) => f64::from(*v),
        Tag::Int(v) => f64::from(*v),
        Tag::Long(v) => *v as f64,
        Tag::Float(v) => f64::from(f32::from_bits(*v)),
        Tag::Double(v) => f64::from_bits(*v),
        _ => return None,
    };
    value.is_finite().then_some(value)
}

/// The settings kept in a world's folder.
pub fn of_world(dir: &std::path::Path) -> Option<Settings> {
    let file = dir.join("data/minecraft/world_gen_settings.dat");
    read_file(&std::fs::read(file).ok()?)
}
fn read_file(bytes: &[u8]) -> Option<Settings> {
    let unpacked;
    let bytes = if bytes.starts_with(&[0x1f, 0x8b]) {
        unpacked = crate::tiles::gunzip(bytes).ok()?;
        &unpacked
    } else {
        bytes
    };
    // A file's outermost tag has a name, which the network's form leaves out.
    let name = usize::from(u16::from_be_bytes([*bytes.get(1)?, *bytes.get(2)?]));
    let nameless: Vec<u8> = [&bytes[..1], bytes.get(3 + name..)?].concat();
    let (root, _) = Tag::from_network_bytes(&nameless, None).ok()?;
    let stem = root
        .get("data")?
        .get("dimensions")?
        .get("minecraft:overworld")?;
    match stem {
        Tag::Compound(stem) => Settings::read(stem),
        _ => None,
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;

    /// What the game makes of a preset's JSON.
    fn tag(value: &serde_json::Value) -> Tag {
        use serde_json::Value;
        match value {
            Value::Null => Tag::compound(std::iter::empty::<(&str, Tag)>()),
            Value::Bool(b) => Tag::Byte((*b).into()),
            Value::Number(n) => n
                .as_i64()
                .map_or_else(|| Tag::Double(n.as_f64().unwrap().to_bits()), Tag::Long),
            Value::String(s) => Tag::String(s.as_str().into()),
            Value::Array(items) => Tag::List(items.iter().map(tag).collect()),
            Value::Object(map) => Tag::compound(map.iter().map(|(k, v)| (k.as_str(), tag(v)))),
        }
    }
    pub fn dimensions(name: &str) -> Compound {
        let path = format!("data/tellus/worldgen/world_preset/{name}.json");
        let json: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
        let Tag::Compound(dimensions) = tag(&json["dimensions"]) else {
            panic!()
        };
        dimensions
    }
    fn overworld(name: &str) -> Compound {
        match dimensions(name).get_mut(&"minecraft:overworld".into()) {
            Some(Tag::Compound(stem)) => std::mem::take(stem),
            _ => panic!(),
        }
    }

    #[test]
    fn the_table_is_in_the_order_of_its_keys() {
        for (i, (key, setting)) in SETTINGS.iter().enumerate() {
            assert_eq!(*key as usize, i);
            assert_eq!(setting.at(setting.stop(setting.default)), setting.default);
            for stop in 0..setting.stops() {
                assert_eq!(setting.stop(setting.at(stop)), stop, "{}", setting.name);
            }
        }
    }

    #[test]
    fn a_preset_says_the_heights_its_settings_need() {
        for (name, metres) in PRESETS {
            let stem = overworld(name);
            let settings = Settings::read(&stem).unwrap();
            assert_eq!(settings.get(Key::WorldScale), metres);
            let mut written = stem.clone();
            assert!(settings.write(&mut written));
            // The file has every number the settings give, so an unedited world is the same.
            let shape = |stem: &Compound| {
                let kind = field(stem, "type").unwrap();
                let noise = field(stem, "generator").unwrap().get("settings").unwrap();
                let inner = noise.get("noise").unwrap();
                [
                    kind.get("min_y"),
                    kind.get("height"),
                    kind.get("logical_height"),
                    noise.get("sea_level"),
                    inner.get("min_y"),
                    inner.get("height"),
                ]
                .map(|t| number(t.unwrap()).unwrap())
            };
            assert_eq!(shape(&stem), shape(&written), "{name}");
        }
        assert!(Settings::read(&Compound::default()).is_none());
        assert!(!Settings::preset("earth").write(&mut Compound::default()));
    }

    #[test]
    fn a_world_file_keeps_every_setting() {
        let mut settings = Settings::preset("earth");
        settings.set(Key::WorldScale, 14.0);
        settings.set(Key::MaxAltitude, 1000.0);
        settings.set(Key::Caves, 0.0);
        settings.spawn = [51.5, -0.12];
        assert_eq!(settings.get(Key::WorldScale), 15.0);
        let mut dimensions = dimensions("earth");
        let Some(Tag::Compound(stem)) = dimensions.get_mut(&"minecraft:overworld".into()) else {
            panic!()
        };
        assert!(settings.write(stem));
        let root = Tag::compound([(
            "data",
            Tag::compound([("dimensions", Tag::Compound(dimensions))]),
        )]);
        let mut named = root.to_network_bytes().unwrap();
        named.splice(1..1, [0, 0]);
        assert_eq!(read_file(&named), Some(settings));
        let mut packed = vec![0x1f, 0x8b, 8, 0, 0, 0, 0, 0, 0, 255];
        packed.extend(miniz_oxide::deflate::compress_to_vec(&named, 6));
        packed.extend([0; 8]);
        assert_eq!(read_file(&packed), Some(settings));
        for cut in 0..packed.len() {
            let _ = read_file(&packed[..cut]);
        }
    }
}
