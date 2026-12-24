//! What grows: trees where the satellites saw trees, and grass, flowers and bushes on the ground
//! that has them. The same place always grows the same, whichever chunk asks.
use crate::{
    climate::{self, cover},
    earth::Earth,
    net::Closing,
    noise::{chance, hash},
    pieces::Piece,
    terrain::{self, Block, Chunk, Kind},
    town::Town,
};
use Piece::*;
use std::collections::HashSet;

/// Trees stand on a loose grid this wide, one in a square.
const SPACING: i32 = 6;
/// No branch reaches further from the trunk.
const REACH: i32 = 4;

#[derive(Clone, Copy, Debug, PartialEq)]
enum Crown {
    Round,
    Cone,
    Flat,
    /// High up on a bare trunk.
    High,
}
#[derive(Clone, Copy, Debug)]
struct Species {
    log: Piece,
    leaves: Piece,
    crown: Crown,
    /// The least height and how much more there can be.
    height: [u64; 2],
}

fn species(cover: u8, climate: u8, roll: u64) -> Species {
    let oak = Species {
        log: OakLog,
        leaves: OakLeaves,
        crown: Crown::Round,
        height: [6, 5],
    };
    let birch = Species {
        log: BirchLog,
        leaves: BirchLeaves,
        height: [7, 5],
        ..oak
    };
    let spruce = Species {
        log: SpruceLog,
        leaves: SpruceLeaves,
        crown: Crown::Cone,
        height: [8, 8],
    };
    let jungle = Species {
        log: JungleLog,
        leaves: JungleLeaves,
        crown: Crown::High,
        height: [11, 10],
    };
    let acacia = Species {
        log: AcaciaLog,
        leaves: AcaciaLeaves,
        crown: Crown::Flat,
        height: [5, 3],
    };
    if cover == 95 {
        return Species {
            log: MangroveLog,
            leaves: MangroveLeaves,
            height: [5, 4],
            ..oak
        };
    }
    let code = climate::code(climate);
    // How many in ten are of each kind.
    let part = roll % 10;
    match code.as_bytes() {
        [b'A', b'w' | b's', ..] => {
            if part < 6 {
                acacia
            } else {
                jungle
            }
        }
        [b'A', ..] => jungle,
        [b'B', _, b'h'] => acacia,
        [b'B', ..] => {
            if part < 6 {
                spruce
            } else {
                oak
            }
        }
        [b'C', _, b'a'] => oak,
        [b'C', _, b'b'] => match part {
            0..5 => oak,
            5..8 => birch,
            _ => spruce,
        },
        [b'D', _, b'a' | b'b'] => match part {
            0..4 => oak,
            4..6 => birch,
            _ => spruce,
        },
        [b'D', ..] => {
            if part < 2 {
                birch
            } else {
                spruce
            }
        }
        [b'E', ..] => Species {
            height: [4, 4],
            ..spruce
        },
        [b'C', ..] => spruce,
        _ => oak,
    }
}

impl Species {
    /// The blocks of a tree, from the one on the ground at 0, 0, 0. Later ones don't replace
    /// earlier ones.
    fn shape(&self, seed: u64, put: &mut impl FnMut([i32; 3], Piece)) {
        let height = (self.height[0] + seed % self.height[1]) as i32;
        for y in 0..height {
            put([0, y, 0], self.log);
        }
        let mut disc = |y: i32, radius: f64| {
            let r = radius.ceil() as i32;
            for dx in -r..=r {
                for dz in -r..=r {
                    let far = f64::from(dx).hypot(f64::from(dz));
                    // Ragged at the rim.
                    let rim = 0.45 * chance(seed, dx, y, dz);
                    if far <= radius + 0.2 - rim {
                        put([dx, y, dz], self.leaves);
                    }
                }
            }
        };
        match self.crown {
            Crown::Round | Crown::High => {
                let wide = if height > 8 { 3.7 } else { 2.9 };
                let deep = if self.crown == Crown::High {
                    5
                } else {
                    6.min(height - 3)
                };
                for down in -1..deep {
                    let part = (f64::from(down) + 1.0) / f64::from(deep + 1);
                    let bulge = (1.0 - (2.0 * part - 0.9).powi(2)).max(0.15).sqrt();
                    disc(height - down - 1, wide * bulge);
                }
            }
            Crown::Cone => {
                disc(height, 0.6);
                let long = height - 2;
                for down in 0..long {
                    // Wider towards the ground, in tiers.
                    let wide = 0.9 + 2.3 * f64::from(down) / f64::from(long);
                    disc(
                        height - 1 - down,
                        if down % 2 == 0 { wide } else { wide - 0.8 },
                    );
                }
            }
            Crown::Flat => {
                disc(height, 2.2);
                disc(height - 1, 3.4);
            }
        }
    }
}

/// How much of the land around a tree is woods, 0 to 1. The map's squares are 10 m wide and it
/// sees a wood where there are a few trees between houses.
fn woods(earth: &dyn Earth, scale: &terrain::Scale, x: i32, z: i32) -> Result<f64, Closing> {
    let far = (13.0 / scale.metres).round().max(1.0) as i32;
    let mut trees = 0;
    for dx in -1..=1 {
        for dz in -1..=1 {
            let near = terrain::spot(earth, scale, x + dx * far, z + dz * far)?;
            trees += i32::from(matches!(near.cover, cover::TREES | 95));
        }
    }
    Ok(f64::from(trees) / 9.0)
}

/// Add what grows in a chunk to what is built in it.
pub fn grow(
    chunk: &Chunk,
    earth: &dyn Earth,
    town: Option<&Town>,
    out: &mut Vec<([i32; 3], Piece)>,
) -> Result<(), Closing> {
    let scale = &chunk.scale;
    let mut full: HashSet<[i32; 3]> = out.iter().map(|(at, _)| *at).collect();
    // Columns where something stands or lies on the ground.
    let built: HashSet<[i32; 2]> = full.iter().map(|[x, _, z]| [*x, *z]).collect();
    let corner = [chunk.x * 16, chunk.z * 16];
    let mut put = |[x, y, z]: [i32; 3], piece: Piece, out: &mut Vec<_>| {
        if x >> 4 != chunk.x || z >> 4 != chunk.z {
            return;
        }
        let column = chunk.column(x, z);
        if y > column.water.unwrap_or(column.ground) && full.insert([x, y, z]) {
            out.push(([x, y, z], piece));
        }
    };

    if scale.trees > 0.0 {
        let square =
            |v: i32| (v - REACH).div_euclid(SPACING)..=(v + 15 + REACH).div_euclid(SPACING);
        for gx in square(corner[0]) {
            for gz in square(corner[1]) {
                let seed = hash(91, gx, 0, gz);
                let offset = [seed >> 8 & 3, seed >> 10 & 3].map(|v| v as i32 + 1);
                let (x, z) = (gx * SPACING + offset[0], gz * SPACING + offset[1]);
                let near = |v: i32, from: i32| (from - REACH..from + 16 + REACH).contains(&v);
                if !near(x, corner[0]) || !near(z, corner[1]) {
                    continue;
                }
                // Above 100% also the squares that would stay empty fill up.
                if chance(92, gx, 0, gz) >= 0.7 * scale.trees {
                    continue;
                }
                let mut spot = terrain::spot(earth, scale, x, z)?;
                if spot.kind != Kind::Land || !matches!(spot.cover, cover::TREES | 95) {
                    continue;
                }
                // A whole wood is dense, its edge thin, and a square by itself is no wood.
                let dense = ((woods(earth, scale, x, z)? - 0.3) / 0.6).clamp(0.0, 1.0);
                if chance(94, gx, 0, gz) >= dense {
                    continue;
                }
                if let Some(town) = town
                    && town.busy([x, z])?
                {
                    continue;
                }
                let metres = terrain::height(earth, scale, &mut spot)?;
                if spot.kind != Kind::Land {
                    continue;
                }
                let ground = scale.level(metres, spot.place, false);
                let kind = species(spot.cover, spot.climate, seed >> 20);
                kind.shape(seed >> 30, &mut |[dx, dy, dz], piece| {
                    put([x + dx, ground + 1 + dy, z + dz], piece, out);
                });
            }
        }
    }

    if let Some(town) = town.filter(|_| scale.trees > 0.0) {
        let area = [
            corner[0] - REACH,
            corner[1] - REACH,
            corner[0] + 16 + REACH,
            corner[1] + 16 + REACH,
        ];
        for [x, z] in town.trees(area.map(f64::from))? {
            let mut spot = terrain::spot(earth, scale, x, z)?;
            let metres = terrain::height(earth, scale, &mut spot)?;
            if spot.kind != Kind::Land {
                continue;
            }
            let seed = hash(95, x, 0, z);
            let ground = scale.level(metres, spot.place, false);
            let kind = species(cover::TREES, spot.climate, seed);
            kind.shape(seed >> 30, &mut |[dx, dy, dz], piece| {
                put([x + dx, ground + 1 + dy, z + dz], piece, out);
            });
        }
    }

    for (i, column) in chunk.columns.iter().enumerate() {
        let (x, z) = (corner[0] + i as i32 % 16, corner[1] + i as i32 / 16);
        let biome = climate::biome_ids()[usize::from(column.spot.biome)];
        if let Some(water) = column.water {
            if matches!(biome, "minecraft:frozen_ocean" | "minecraft:frozen_river") {
                out.push(([x, water, z], Ice));
            }
            continue;
        }
        let (top, ..) = terrain::surface(column, scale.sea, x, z);
        if !scale.plants || built.contains(&[x, z]) {
            continue;
        }
        let dry = matches!(climate::code(column.spot.climate), "BWh" | "BWk" | "BSh");
        let roll = chance(93, x, 0, z);
        let plant = match (top, column.spot.cover) {
            (Block::Grass | Block::Podzol, cover::TREES) if roll < 0.07 => Fern,
            (Block::Grass | Block::Podzol, cover::TREES) if roll < 0.15 => ShortGrass,
            (Block::Grass, cover::GRASS | cover::MOSS) if roll < 0.16 => ShortGrass,
            (Block::Grass, cover::GRASS | cover::MOSS) if roll < 0.165 => Dandelion,
            (Block::Grass, cover::GRASS | cover::MOSS) if roll < 0.17 => Poppy,
            (Block::Grass | Block::CoarseDirt, 20) if roll < 0.03 && !dry => OakLeaves,
            (Block::Grass, 20) if roll < 0.13 => ShortGrass,
            (Block::Sand | Block::RedSand | Block::CoarseDirt | Block::Terracotta, 20 | 30)
                if roll < 0.03 =>
            {
                DeadBush
            }
            _ => continue,
        };
        put([x, column.ground + 1, z], plant, out);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        geo::Place,
        settings::Settings,
        terrain::{Scale, plan},
    };
    use std::collections::HashMap;

    /// Trees in the west, grass in the east, on a gentle slope in England.
    struct Edge;
    const HOME: [i32; 2] = [-111_328, -6_710_880];
    impl Earth for Edge {
        fn land(&self, place: Place) -> Result<f64, Closing> {
            Ok(60.0 + (place.block(1.0)[0] - f64::from(HOME[0])) / 9.0)
        }
        fn sea_floor(&self, _: Place) -> Result<Option<f64>, Closing> {
            Ok(None)
        }
        fn cover(&self, place: Place) -> Result<Option<u8>, Closing> {
            let west = place.block(1.0)[0] < f64::from(HOME[0]);
            Ok(Some(if west { 10 } else { 30 }))
        }
    }
    fn wood(trees: f64) -> HashMap<[i32; 3], Piece> {
        let scale = Scale::new(&Settings::preset("earth_1"));
        let scale = Scale { trees, ..scale };
        let mut all = HashMap::new();
        for cx in -5..5 {
            for cz in -3..3 {
                let chunk = plan(&Edge, &scale, (HOME[0] >> 4) + cx, (HOME[1] >> 4) + cz).unwrap();
                let mut out = Vec::new();
                grow(&chunk, &Edge, None, &mut out).unwrap();
                for ([x, y, z], piece) in out {
                    assert!(y > chunk.column(x, z).ground);
                    let new = all.insert([x - HOME[0], y, z - HOME[1]], piece).is_none();
                    assert!(new, "two things in one place");
                }
            }
        }
        all
    }

    #[test]
    fn trees_grow_only_where_the_map_has_trees() {
        let all = wood(1.0);
        let logs = [OakLog, BirchLog, SpruceLog];
        let trunks: Vec<_> = all.iter().filter(|(_, p)| logs.contains(p)).collect();
        assert!(trunks.len() > 500, "{}", trunks.len());
        assert!(trunks.iter().all(|(at, _)| at[0] < 0));
        assert!(all.iter().any(|(at, p)| at[0] > 10 && *p == ShortGrass));
        // Each piece of a trunk but the lowest stands on another: no tree is cut at an edge.
        for ([x, y, z], _) in &trunks {
            let leaf = |d: [i32; 3]| all.contains_key(&[x + d[0], y + d[1], z + d[2]]);
            let top = !all.contains_key(&[*x, y + 1, *z]);
            assert!(
                !top || [[1, 0, 0], [-1, 0, 0], [0, 0, 1], [0, 0, -1]]
                    .into_iter()
                    .any(leaf)
            );
        }
        assert!(wood(0.0).values().all(|p| !logs.contains(p)));
        let dense = wood(1.4).values().filter(|p| logs.contains(p)).count();
        assert!(dense > trunks.len() * 5 / 4);
    }

    /// Woods everywhere, as the satellite map would have it.
    struct Woods;
    impl Earth for Woods {
        fn land(&self, _: Place) -> Result<f64, Closing> {
            Ok(40.0)
        }
        fn sea_floor(&self, _: Place) -> Result<Option<f64>, Closing> {
            Ok(None)
        }
        fn cover(&self, _: Place) -> Result<Option<u8>, Closing> {
            Ok(Some(10))
        }
    }

    #[test]
    fn no_trees_on_car_parks_and_pitches() {
        use crate::town::{
            Town,
            tests::{middles, town},
        };
        let scale = Scale::new(&Settings::preset("earth_1"));
        for middle in middles() {
            let town = Town::new(Box::new(town(middle)), scale, true, true);
            let mut all = HashMap::new();
            let [mx, mz] = middle.map(|v| v as i32);
            for cx in -11..6 {
                for cz in -10..5 {
                    let mut chunk = plan(&Woods, &scale, (mx >> 4) + cx, (mz >> 4) + cz).unwrap();
                    let mut out = town.build(&mut chunk, &Woods).unwrap();
                    grow(&chunk, &Woods, Some(&town), &mut out).unwrap();
                    all.extend(
                        out.into_iter()
                            .map(|([x, y, z], p)| ([x - mx, y, z - mz], p)),
                    );
                }
            }
            let logs = |x: std::ops::Range<i32>, z: std::ops::Range<i32>| {
                let is =
                    |p: &Piece| matches!(p, JungleLog | OakLog | AcaciaLog | SpruceLog | BirchLog);
                all.iter()
                    .filter(|(at, p)| x.contains(&at[0]) && z.contains(&at[2]) && is(p))
                    .count()
            };
            assert!(logs(-170..90, -150..70) > 1000);
            assert_eq!(logs(19..55, -61..-19), 0, "the car park");
            assert_eq!(logs(-146..-105, -128..-100), 0, "the pitch");
            let paved = all.iter().filter(|(at, p)| {
                (21..53).contains(&at[0]) && (-59..-21).contains(&at[2]) && **p == GrayConcrete
            });
            assert!(paved.count() > 1000);
            assert!(logs(-77..-73, 30..34) > 3, "the tree on the map");
        }
    }
}
