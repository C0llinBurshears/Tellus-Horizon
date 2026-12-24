//! The Earth as Horizon's worldgen asks for it.
use crate::{
    climate,
    earth::{Earth, RealEarth},
    geo::Place,
    nature,
    net::{self, Closing, lock},
    overture::Overture,
    pieces::PIECES,
    settings::{Key, PRESETS, Settings},
    terrain::{self, BLOCKS, Scale},
    town::{COARSEST, Town},
};
use mod_api::{
    BiomeSource, BlockKey, ChunkAccess, ChunkGenerator, ChunkPos, Compound, PresetSpawnCenter,
    Registrar, VanillaStages,
};
use std::{
    cell::RefCell,
    path::Path,
    sync::{
        Arc, Condvar, Mutex,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};

/// The Earth of the world that is open.
pub struct World {
    pub settings: Settings,
    pub scale: Scale,
    pub earth: RealEarth,
    /// Buildings and roads, where the scale has room for them.
    town: Option<Town>,
    /// Tells this world from the ones before it.
    serial: u64,
}

static OPEN: (Mutex<Option<Arc<World>>>, Condvar) = (Mutex::new(None), Condvar::new());
static SERIAL: AtomicU64 = AtomicU64::new(0);

/// A world is about to open, and nothing of it is known yet.
pub fn forget() {
    *lock(&OPEN.0) = None;
}
/// The folder of the world is known: read its settings. Later calls change nothing.
pub fn open(dir: &Path) -> Option<Arc<World>> {
    let mut slot = lock(&OPEN.0);
    if slot.is_none() {
        *slot = Some(enter(crate::settings::of_world(dir)?));
        OPEN.1.notify_all();
    }
    slot.clone()
}
/// Every world after the first counts one up, so nothing kept from another is used.
fn enter(settings: Settings) -> Arc<World> {
    let scale = Scale::new(&settings);
    let [roads, buildings] = [Key::Roads, Key::Buildings].map(|key| settings.on(key));
    let town = ((roads || buildings) && scale.metres <= COARSEST)
        .then(|| Town::new(Box::new(Overture::shared()), scale, roads, buildings));
    Arc::new(World {
        town,
        settings,
        scale,
        earth: RealEarth::new(scale.metres),
        serial: SERIAL.fetch_add(1, Ordering::AcqRel) + 1,
    })
}
/// As if a world of a preset were open.
#[cfg(test)]
#[allow(dead_code)]
pub fn enter_for_test() {
    *lock(&OPEN.0) = Some(enter(Settings::preset("earth_1")));
}
pub fn world() -> Option<Arc<World>> {
    lock(&OPEN.0).clone()
}

/// The open world, for a generator that must have one. The game asks its generators for nothing
/// before it has told the mod the world's folder; should it ever, they wait a little for it and
/// then go by the world type.
fn world_for(preset: &str) -> Arc<World> {
    let waited = OPEN
        .1
        .wait_timeout_while(lock(&OPEN.0), Duration::from_secs(15), |world| {
            world.is_none() && !net::closing()
        });
    let mut slot = match waited {
        Ok((slot, _)) => slot,
        Err(poisoned) => poisoned.into_inner().0,
    };
    slot.get_or_insert_with(|| enter(Settings::preset(preset)))
        .clone()
}

struct Terrain {
    preset: &'static str,
    blocks: [BlockKey; BLOCKS.len()],
    pieces: Vec<BlockKey>,
}

impl ChunkGenerator for Terrain {
    fn build_terrain(&self, chunk: &mut dyn ChunkAccess) {
        let pos = chunk.pos();
        let world = world_for(self.preset);
        let built = terrain::plan(&world.earth, &world.scale, pos.x, pos.z).and_then(|mut plan| {
            let town = world.town.as_ref();
            let works = town.map(|town| town.build(&mut plan, &world.earth));
            let mut works = works.transpose()?.unwrap_or_default();
            nature::grow(&plan, &world.earth, town, &mut works)?;
            Ok((plan, works))
        });
        let Ok((plan, works)) = built else {
            // The world is closing while this chunk waits for a download.
            return;
        };
        let states = self.blocks.map(|block| chunk.state(block));
        terrain::fill(&plan, chunk.seed(), |at, block| {
            chunk.set_block(at, states[block as usize]);
        });
        if works.is_empty() {
            return;
        }
        // Most chunks need only a few of them.
        let mut states = [None; PIECES.len()];
        for (at, piece) in works {
            let piece = piece as usize;
            let state = *states[piece].get_or_insert_with(|| match PIECES[piece].1 {
                [] => chunk.state(self.pieces[piece]),
                properties => chunk.state_with(self.pieces[piece], properties),
            });
            chunk.set_block(at, state);
        }
    }
    /// None of the game's own: it would scatter trees, lakes of lava and snow by biome, and not
    /// where they are in the real world. What grows is `nature`'s.
    fn vanilla_stages(&self) -> VanillaStages {
        VanillaStages::default()
    }
    fn vanilla_mobs_at(&self, _: &str, _: i64, _: ChunkPos) -> bool {
        true
    }
}

struct Biomes(&'static str);

impl BiomeSource for Biomes {
    fn possible_biomes(&self) -> Vec<String> {
        climate::biome_ids()
            .iter()
            .map(|id| (*id).to_owned())
            .collect()
    }
    fn noise_biome(&self, [qx, _, qz]: [i32; 3], _: i64) -> u16 {
        type Key = (u64, i32, i32);
        // A chunk asks for each of its 16 columns once per 4 blocks of height.
        thread_local!(static LAST: RefCell<([Option<Key>; 16], [u16; 16])> =
            const { RefCell::new(([None; 16], [0; 16])) });
        let slot = ((qz & 3) * 4 + (qx & 3)) as usize;
        let serial = SERIAL.load(Ordering::Acquire);
        let key = Some((serial, qx, qz));
        LAST.with_borrow_mut(|(keys, values)| {
            if keys[slot] != key {
                let world = world_for(self.0);
                let spot = terrain::spot(&world.earth, &world.scale, qx * 4 + 2, qz * 4 + 2);
                let Ok(mut spot) = spot else {
                    // Closing: any answer will do, and it isn't remembered.
                    return 0;
                };
                let mut biome = spot.biome;
                // Only the land gets high enough to freeze, and only at fine scales.
                if spot.kind == terrain::Kind::Land && world.scale.metres < 40.0 {
                    let Ok(metres) = terrain::height(&world.earth, &world.scale, &mut spot) else {
                        return 0;
                    };
                    let y = world.scale.level(metres, spot.place, false);
                    biome = climate::unfrozen(biome, spot.climate, y - world.scale.sea);
                }
                (keys[slot], values[slot]) = (Some((world.serial, qx, qz)), biome);
            }
            values[slot]
        })
    }
}

struct Spawn(&'static str);

impl PresetSpawnCenter for Spawn {
    fn center(&self, _: i64, overworld: &Compound) -> Option<[i32; 2]> {
        let settings = Settings::read(overworld).unwrap_or_else(|| Settings::preset(self.0));
        let [lat, lon] = settings.spawn;
        let at = Place::from_lat_lon(lat, lon).block(Scale::new(&settings).metres);
        Some(at.map(|v| v.floor() as i32))
    }
}

pub fn register(r: &mut dyn Registrar) {
    for (preset, _) in PRESETS {
        let blocks = BLOCKS.map(|id| r.block_key(id));
        let pieces = PIECES.iter().map(|(id, _)| r.block_key(id)).collect();
        let terrain = Terrain {
            preset,
            blocks,
            pieces,
        };
        r.register_chunk_generator(preset, terrain);
        r.register_biome_source(preset, Biomes(preset));
        r.register_preset_spawn_center(preset, Spawn(preset));
    }
}

/// What is at a place, for the commands. Runs on a thread of its own: it may download.
pub struct Report {
    pub place: Place,
    /// The first free block above the ground or water.
    pub y: i32,
    pub metres: f64,
    pub cover: u8,
    pub climate: u8,
    pub biome: &'static str,
}

pub fn report(world: &World, place: Place) -> Result<Report, Closing> {
    let World { scale, earth, .. } = world;
    let [x, z] = place.block(scale.metres).map(|v| v.floor() as i32);
    let chunk = terrain::plan(earth, scale, x >> 4, z >> 4)?;
    let column = chunk.column(x, z);
    let metres = match column.spot.kind {
        terrain::Kind::Sea => earth.sea_floor(place)?.unwrap_or(0.0),
        _ => earth.land(place)?,
    };
    if net::closing() {
        return Err(Closing);
    }
    Ok(Report {
        place,
        y: column.water.unwrap_or(column.ground) + 1,
        metres,
        cover: column.spot.cover,
        climate: column.spot.climate,
        biome: climate::biome_ids()[usize::from(column.spot.biome)],
    })
}
