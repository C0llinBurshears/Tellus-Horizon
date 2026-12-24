//! One building: what its footprint and tags make of it, and the blocks of each of its columns.
use crate::{
    noise::{chance, hash},
    pieces::{DOORS, LADDERS, Piece, SIDES, STAIRS, coloured},
    tiles::{Feature, Point},
};
use Piece::*;

pub type Cell = [i32; 2];
pub type Rings = Vec<Vec<Point>>;

/// Whether a point is inside an odd number of rings.
pub fn inside(rings: &[Vec<Point>], [x, y]: Point) -> bool {
    let mut odd = false;
    for ring in rings {
        let mut from = ring.last().copied().unwrap_or_default();
        for &to in ring {
            if (from[1] > y) != (to[1] > y)
                && x < from[0] + (y - from[1]) / (to[1] - from[1]) * (to[0] - from[0])
            {
                odd = !odd;
            }
            from = to;
        }
    }
    odd
}
pub fn covers(rings: &[Vec<Point>], [x, z]: Cell) -> bool {
    inside(rings, [f64::from(x) + 0.5, f64::from(z) + 0.5])
}
/// The nearest point to `p` between two others, and how far it is.
pub fn nearest(p: Point, a: Point, b: Point) -> (Point, f64) {
    let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
    let long = dx * dx + dy * dy;
    let t = if long > 0.0 {
        (((p[0] - a[0]) * dx + (p[1] - a[1]) * dy) / long).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let at = [a[0] + t * dx, a[1] + t * dy];
    (at, (p[0] - at[0]).hypot(p[1] - at[1]))
}
fn edges(rings: &[Vec<Point>]) -> impl Iterator<Item = (Point, Point)> + '_ {
    rings.iter().flat_map(|ring| {
        let before = ring.iter().cycle().skip(ring.len().saturating_sub(1));
        before.copied().zip(ring.iter().copied())
    })
}
pub fn bounds<'a>(points: impl IntoIterator<Item = &'a Point>) -> [f64; 4] {
    points.into_iter().fold(
        [f64::MAX, f64::MAX, f64::MIN, f64::MIN],
        |[x0, y0, x1, y1], [x, y]| [x0.min(*x), y0.min(*y), x1.max(*x), y1.max(*y)],
    )
}

/// The box around a footprint that lies along its longest wall.
#[derive(Clone, Copy, Debug)]
struct Frame {
    middle: Point,
    /// The direction of the long side.
    along: Point,
    /// Half of the long and of the short side.
    half: [f64; 2],
}
impl Frame {
    fn around(rings: &[Vec<Point>]) -> Self {
        let long = edges(rings)
            .map(|(a, b)| [b[0] - a[0], b[1] - a[1]])
            .max_by(|a, b| a[0].hypot(a[1]).total_cmp(&b[0].hypot(b[1])))
            .unwrap_or([1.0, 0.0]);
        let size = long[0].hypot(long[1]).max(1e-9);
        let u = [long[0] / size, long[1] / size];
        let turned: Vec<Point> = rings
            .iter()
            .flatten()
            .map(|p| [p[0] * u[0] + p[1] * u[1], p[1] * u[0] - p[0] * u[1]])
            .collect();
        let [a0, c0, a1, c1] = bounds(&turned);
        let (a, c) = (f64::midpoint(a0, a1), f64::midpoint(c0, c1));
        let half = [(a1 - a0) / 2.0, (c1 - c0) / 2.0];
        let middle = [a * u[0] - c * u[1], a * u[1] + c * u[0]];
        if half[0] >= half[1] {
            Self {
                middle,
                along: u,
                half,
            }
        } else {
            Self {
                middle,
                along: [-u[1], u[0]],
                half: [half[1], half[0]],
            }
        }
    }
    /// How far from the middle a point is, along and across.
    fn place(&self, p: Point) -> [f64; 2] {
        let (x, y) = (p[0] - self.middle[0], p[1] - self.middle[1]);
        let u = self.along;
        [(x * u[0] + y * u[1]).abs(), (y * u[0] - x * u[1]).abs()]
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Roof {
    Flat,
    /// Two slopes, with gables at the ends.
    Gabled,
    /// A slope from every wall.
    Hipped,
    Dome,
}
#[derive(Clone, Copy, Debug, PartialEq)]
enum Windows {
    None,
    House,
    /// Long rows.
    Office,
    /// All glass between the floors.
    Tower,
    /// High and far between.
    Shed,
}
#[derive(Clone, Copy, Debug)]
struct Look {
    wall: Piece,
    trim: Piece,
    glass: Piece,
    floor: Piece,
    roof: Piece,
    windows: Windows,
    pitched: Roof,
    /// Metres, for a building nobody measured.
    height: f64,
    /// Rooms with walls between them, and things in them.
    rooms: bool,
}

/// How to get from floor to floor.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Climb {
    None,
    /// Two flights side by side, from a corner in a direction; the other flight is on the left
    /// of it.
    Stairs(Cell, usize),
    /// A ladder on the wall in a direction.
    Ladder(Cell, usize),
}

#[derive(Clone, Debug)]
pub struct Door {
    pub at: Cell,
    /// The way out.
    pub out: usize,
}

pub struct Building {
    pub base: i32,
    /// Where it starts: above the base for a part that hangs in the air.
    bottom: i32,
    storey: i32,
    storeys: i32,
    look: Look,
    /// Only posts and a roof.
    open: bool,
    roof: Roof,
    /// How high the roof rises over the walls.
    rise: f64,
    frame: Frame,
    rings: Rings,
    doors: Vec<Door>,
    climb: Climb,
    seed: u64,
}

/// What a building is made from, before it stands anywhere.
pub struct Site<'a> {
    pub feature: &'a Feature,
    pub rings: &'a Rings,
    /// The footprint is not cut off anywhere.
    pub whole: bool,
    pub seed: u64,
    /// Blocks in a metre, along the ground and upwards.
    pub wide: f64,
    pub tall: f64,
}

fn pick(seed: u64, from: &[Piece]) -> Piece {
    from[(seed % from.len().max(1) as u64) as usize]
}

/// Walls, windows and roof from what a building is used for.
fn look(feature: &Feature, area: f64, seed: u64) -> Look {
    let class = feature.text("class").unwrap_or_default();
    let subtype = feature.text("subtype").unwrap_or_default();
    let home = Look {
        wall: pick(
            seed,
            &[
                Bricks,
                WhiteTerracotta,
                Quartz,
                Sandstone,
                WhiteConcrete,
                LightGrayTerracotta,
                Bricks,
                YellowTerracotta,
            ],
        ),
        trim: pick(
            seed >> 8,
            &[SprucePlanks, DarkOakPlanks, OakPlanks, SmoothStone],
        ),
        glass: Glass,
        floor: pick(seed >> 16, &[OakPlanks, SprucePlanks, BirchPlanks]),
        roof: pick(
            seed >> 24,
            &[
                DeepslateTiles,
                Terracotta,
                NetherBricks,
                BrownTerracotta,
                Bricks,
            ],
        ),
        windows: Windows::House,
        pitched: Roof::Gabled,
        height: 7.5,
        rooms: true,
    };
    let office = Look {
        wall: pick(
            seed,
            &[
                LightGrayConcrete,
                WhiteConcrete,
                Andesite,
                StoneBricks,
                Bricks,
                Sandstone,
            ],
        ),
        trim: pick(seed >> 8, &[SmoothStone, Quartz, GrayConcrete]),
        glass: pick(seed >> 16, &[LightGrayGlass, GrayGlass, BlueGlass]),
        floor: Andesite,
        roof: SmoothStone,
        windows: Windows::Office,
        pitched: Roof::Flat,
        height: 11.0,
        rooms: true,
    };
    let shed = Look {
        wall: pick(
            seed,
            &[LightGrayConcrete, Iron, GrayConcrete, WhiteConcrete],
        ),
        trim: GrayConcrete,
        floor: SmoothStone,
        roof: LightGrayConcrete,
        windows: Windows::Shed,
        height: 8.0,
        rooms: false,
        ..office
    };
    let barn = Look {
        wall: pick(seed, &[SprucePlanks, OakPlanks, DarkOakPlanks]),
        trim: SprucePlanks,
        windows: Windows::Shed,
        height: 3.2,
        rooms: false,
        ..home
    };
    let church = Look {
        wall: pick(seed, &[StoneBricks, Sandstone, Bricks, Quartz]),
        trim: StoneBricks,
        glass: BlueGlass,
        floor: Andesite,
        height: 14.0,
        rooms: false,
        ..home
    };
    match class {
        "apartments" | "dormitory" | "terrace" if area > 250.0 => Look {
            pitched: Roof::Flat,
            roof: SmoothStone,
            height: 13.0,
            ..home
        },
        "hotel" => Look {
            height: 20.0,
            ..office
        },
        "greenhouse" | "glasshouse" => Look {
            wall: Glass,
            trim: WhiteConcrete,
            floor: CoarseDirt,
            roof: Glass,
            height: 4.0,
            ..barn
        },
        "storage_tank" | "silo" | "digester" | "slurry_tank" => Look {
            wall: pick(seed, &[WhiteConcrete, Iron]),
            trim: LightGrayConcrete,
            windows: Windows::None,
            pitched: Roof::Dome,
            height: 11.0,
            ..shed
        },
        "mosque" => Look {
            pitched: Roof::Dome,
            ..church
        },
        "garage" | "garages" | "shed" | "hut" | "kiosk" | "toilets" | "carport" | "roof"
        | "shelter" | "barn" | "stable" | "cowshed" | "sty" | "farm_auxiliary" | "cabin"
        | "outbuilding" | "guardhouse" | "beach_hut" | "boathouse" | "houseboat"
        | "static_caravan" => Look {
            height: if area > 120.0 { 6.0 } else { 3.2 },
            ..barn
        },
        "church" | "cathedral" | "chapel" | "temple" | "synagogue" | "monastery" | "shrine" => {
            church
        }
        "warehouse" | "industrial" | "factory" | "manufacture" | "hangar" | "supermarket"
        | "sports_hall" | "sports_centre" | "stadium" | "grandstand" => shed,
        "retail" | "parking" => Look {
            height: 6.0,
            ..office
        },
        _ => match subtype {
            "residential" => home,
            "agricultural" | "outbuilding" => barn,
            "industrial" => shed,
            "religious" => church,
            "commercial" | "civic" | "education" | "medical" | "entertainment"
            | "transportation" | "military" | "service" => office,
            // Nobody said what it is. Most small ones are houses, and most tiny ones sheds.
            _ if area < 35.0 => barn,
            _ if area < 420.0 => home,
            _ if area < 2500.0 => office,
            _ => shed,
        },
    }
}

fn material(feature: &Feature, key: &str) -> Option<Piece> {
    Some(match feature.text(key)? {
        "brick" => Bricks,
        "cement_block" | "concrete" => LightGrayConcrete,
        "clay" => MudBricks,
        "glass" => BlueGlass,
        "metal" => Iron,
        "plaster" => WhiteConcrete,
        "stone" => StoneBricks,
        "timber_framing" | "wood" => SprucePlanks,
        "copper" => Copper,
        "grass" => GrassBlock,
        "gravel" => Andesite,
        "roof_tiles" => Terracotta,
        "slate" | "eternit" => DeepslateTiles,
        "solar_panels" => BlueConcrete,
        "tar_paper" => GrayConcrete,
        "thatch" => HayBlock,
        _ => return None,
    })
}

impl Building {
    /// `base` is the floor's height for a part of another building. `ground` is the height of
    /// the land or water at a place, and `road` how far a place is from the nearest road.
    pub fn plan<E>(
        site: &Site<'_>,
        base: Option<i32>,
        ground: &mut dyn FnMut(Cell) -> Result<i32, E>,
        road: &dyn Fn(Point) -> f64,
    ) -> Result<Self, E> {
        let Site {
            feature,
            rings,
            whole,
            seed,
            ..
        } = *site;
        let frame = Frame::around(rings);
        let [long, short] = frame.half.map(|h| 2.0 * h / site.wide);
        let mut look = look(feature, long * short, seed);
        let metres = |key: &str| feature.number(key).filter(|v| (0.0..2000.0).contains(v));
        let floors = metres("num_floors").filter(|n| *n >= 1.0);
        let least = metres("min_height")
            .or_else(|| metres("min_floor").map(|n| n * 3.2))
            .unwrap_or(0.0);
        let measured = metres("height").or_else(|| floors.map(|n| n * 3.2 + 0.5));
        let height = measured.unwrap_or(look.height).max(least + 0.5);

        // Nothing that tall is a single hall.
        if height > 26.0 && look.windows == Windows::Shed {
            (look.windows, look.rooms, look.floor) = (Windows::Office, true, Andesite);
        }
        // Glass from floor to floor, where it is tall.
        if height > 45.0 && look.windows == Windows::Office {
            look.windows = Windows::Tower;
            look.wall = pick(
                seed,
                &[LightGrayConcrete, WhiteConcrete, GrayConcrete, Quartz],
            );
        } else if height > 30.0 && look.windows == Windows::House {
            look.windows = Windows::Office;
        }
        let wall = feature.text("facade_color").and_then(coloured);
        if let Some(wall) = wall.or_else(|| material(feature, "facade_material")) {
            look.wall = wall;
        }
        let roof = feature.text("roof_color").and_then(coloured);
        if let Some(roof) = roof.or_else(|| material(feature, "roof_material")) {
            look.roof = roof;
        }

        let tidy = whole && short * site.wide < 60.0;
        let mapped = match feature.text("roof_shape") {
            Some("gabled" | "gambrel" | "saltbox" | "half_hipped" | "round") => Some(Roof::Gabled),
            Some("hipped" | "pyramidal" | "mansard") => Some(Roof::Hipped),
            Some("dome" | "onion" | "spherical") => Some(Roof::Dome),
            Some(_) => Some(Roof::Flat),
            None => None,
        };
        let rough = area(rings) < 0.8 * 4.0 * frame.half[0] * frame.half[1];
        let guess = match look.pitched {
            _ if height > 16.0 && look.pitched != Roof::Dome => Roof::Flat,
            _ if short > 22.0 => Roof::Flat,
            Roof::Gabled if rough => Roof::Hipped,
            other => other,
        };
        let mut shape = mapped.unwrap_or(guess);
        if !tidy || frame.half[1] < 1.5 {
            shape = Roof::Flat;
        }
        let span = height - least;
        let rise = match shape {
            Roof::Flat => 0.0,
            _ => metres("roof_height")
                .unwrap_or(match shape {
                    Roof::Dome => short / 2.0,
                    _ => short * 0.36,
                })
                .min(span * 0.6)
                .max(0.5),
        };
        let blocks = |m: f64| m * site.tall;
        let storey = (blocks(3.3).round() as i32).max(4);
        let walls = blocks(span - rise);
        let storeys = match look.rooms {
            true => ((walls / f64::from(storey)).round() as i32).max(1),
            false => 1,
        };
        // A hall has one floor as high as its walls.
        let storey = match (look.rooms, storeys) {
            (false, _) => (walls.round() as i32).max(3),
            // Low houses at small scales.
            (true, 1) => (walls.round() as i32).clamp(2, storey),
            _ => storey,
        };

        let whole_base = base;
        let mut doors = Vec::new();
        let base = match base {
            Some(base) => base,
            None => {
                let (base, found) = if whole {
                    place_doors(rings, ground, road)?
                } else {
                    (None, Vec::new())
                };
                doors = found;
                match base {
                    Some(base) => base,
                    None => level_ground(rings, ground)?,
                }
            }
        };
        let open = matches!(feature.text("class"), Some("roof" | "carport" | "shelter"));
        let stacked = storeys > 1 && whole && whole_base.is_none();
        let mut building = Self {
            base,
            bottom: base + blocks(least).round() as i32,
            storey,
            storeys,
            look,
            open,
            roof: shape,
            rise: blocks(rise),
            frame,
            // Only these need the outline after this.
            rings: if shape == Roof::Flat {
                Vec::new()
            } else {
                rings.clone()
            },
            doors,
            climb: Climb::None,
            seed,
        };
        if stacked {
            building.climb = building.find_climb(rings);
        }
        Ok(building)
    }

    /// Where the walls end and the roof begins.
    fn top(&self) -> i32 {
        self.bottom + self.storeys * self.storey
    }
    /// Whether it stands on the ground.
    pub fn grounded(&self) -> bool {
        self.bottom - self.base < 2
    }

    fn find_climb(&self, rings: &Rings) -> Climb {
        let [x0, z0, x1, z1] = bounds(rings.iter().flatten());
        let [mx, mz] = self.frame.middle.map(|v| v.floor() as i32);
        // Near the middle, in a building of any size.
        let span = |low: f64, high: f64, middle: i32| {
            (low.floor() as i32).max(middle - 24)..=(high.ceil() as i32).min(middle + 24)
        };
        let clear = |cell: Cell| {
            let in_reach = |[dx, dz]: Cell| covers(rings, [cell[0] + dx, cell[1] + dz]);
            in_reach([0, 0]) && SIDES.iter().all(|side| in_reach(*side))
        };
        let far = |[x, z]: Cell| (x - mx).pow(2) + (z - mz).pow(2);
        let mut cells: Vec<Cell> = span(x0, x1, mx)
            .flat_map(|x| span(z0, z1, mz).map(move |z| [x, z]))
            .filter(|cell| clear(*cell))
            .collect();
        cells.sort_by_key(|cell| (far(*cell), *cell));
        let free: std::collections::HashSet<Cell> = cells.iter().copied().collect();
        let near_door = |[x, z]: Cell| {
            let near = |d: &Door| (d.at[0] - x).abs() + (d.at[1] - z).abs() < 4;
            self.doors.iter().any(near)
        };
        let length = self.storey + 2;
        for &cell in &cells {
            for (way, [dx, dz]) in SIDES.into_iter().enumerate() {
                let at = |along: i32, left: i32| {
                    [
                        cell[0] + dx * along + dz * left,
                        cell[1] + dz * along - dx * left,
                    ]
                };
                let mut all = (0..length).flat_map(|a| [at(a, 0), at(a, 1)]);
                if all.all(|c| free.contains(&c) && !near_door(c)) {
                    return Climb::Stairs(cell, way);
                }
            }
        }
        let ladder = cells.iter().find_map(|cell| {
            let wall = SIDES.iter().position(|[dx, dz]| {
                let beside = [cell[0] + dx, cell[1] + dz];
                covers(rings, beside) && !free.contains(&beside)
            })?;
            (!near_door(*cell)).then_some(Climb::Ladder(*cell, wall))
        });
        ladder.unwrap_or(Climb::None)
    }

    /// How high the roof is over the walls here.
    fn slope(&self, [x, z]: Cell) -> i32 {
        let p = [f64::from(x) + 0.5, f64::from(z) + 0.5];
        let width = self.frame.half[1].max(1.0);
        let part = match self.roof {
            Roof::Flat => return 0,
            Roof::Gabled => (width - self.frame.place(p)[1]) / width,
            Roof::Hipped | Roof::Dome => {
                let wall = edges(&self.rings).map(|(a, b)| nearest(p, a, b).1);
                wall.fold(f64::MAX, f64::min) / width
            }
        }
        .clamp(0.0, 1.0);
        let part = match self.roof {
            Roof::Dome => (1.0 - (1.0 - part).powi(2)).sqrt(),
            _ => part,
        };
        (part * self.rise).round() as i32
    }

    /// The blocks of the column at `cell`. `beside` says whether the building also covers the
    /// column on each side. `ground` is the highest block of land there, and the water on it.
    pub fn column(
        &self,
        cell: Cell,
        beside: [bool; 4],
        ground: i32,
        put: &mut impl FnMut(i32, Piece),
    ) {
        let [x, z] = cell;
        let wall = beside.contains(&false);
        let look = &self.look;
        let top = self.top();
        if self.grounded() {
            for y in ground + 1..self.base {
                put(y, if wall { StoneBricks } else { Cobblestone });
            }
        }
        let corner = !(beside[0] && beside[1]) && !(beside[2] && beside[3]);
        if self.open {
            for y in self.base + 1..top {
                if corner {
                    put(y, look.trim);
                }
            }
        } else {
            for y in self.bottom..=top {
                let (floor, up) = (
                    (y - self.bottom) / self.storey,
                    (y - self.bottom) % self.storey,
                );
                let piece = if wall {
                    self.wall(cell, beside, corner, floor, up)
                } else {
                    self.room(cell, floor, up)
                };
                if piece != Air {
                    put(y, piece);
                }
            }
        }
        match self.roof {
            Roof::Flat => {
                put(top, look.roof);
                if wall && !self.open && top - self.base > 8 {
                    put(top + 1, look.trim);
                } else if look.windows != Windows::House && top - self.base > 8 {
                    // Machines on the roof.
                    let block = [x.div_euclid(3), z.div_euclid(3)];
                    if chance(self.seed ^ 5, block[0], 0, block[1]) < 0.02 {
                        put(top + 1, LightGrayConcrete);
                    }
                }
            }
            _ => {
                let rise = self.slope(cell);
                let beside = SIDES.map(|[dx, dz]| self.slope([x + dx, z + dz]));
                let lowest = beside.into_iter().min().unwrap_or(rise);
                for y in top..top + rise {
                    // The gables, and under a slope enough to leave no gap to the next column.
                    if wall {
                        put(y, look.wall);
                    } else if y > top + lowest {
                        put(y, look.roof);
                    }
                }
                put(top + rise, look.roof);
            }
        }
    }

    fn wall(&self, [x, z]: Cell, beside: [bool; 4], corner: bool, floor: i32, up: i32) -> Piece {
        let look = &self.look;
        let door = self.doors.iter().find(|door| door.at == [x, z]);
        if let Some(door) = door.filter(|_| floor == 0 && self.grounded()) {
            // It opens inwards, so it faces against the way out.
            match up {
                1 | 2 => return DOORS[door.out ^ 1][up as usize - 1],
                3 => return look.trim,
                _ => {}
            }
        }
        if up == 0 {
            return look.trim;
        }
        if corner
            || matches!(self.climb, Climb::Ladder([lx, lz], side)
            if [lx + SIDES[side][0], lz + SIDES[side][1]] == [x, z])
        {
            return look.wall;
        }
        // Along the wall.
        let along = if beside[0] && beside[1] { x } else { z } + (self.seed >> 40) as i32 % 8;
        let glass = match look.windows {
            Windows::None => false,
            Windows::House => {
                let high = (self.storey - 2).max(2);
                (2..=high).contains(&up) && matches!(along.rem_euclid(5), 1 | 2)
            }
            Windows::Office => (2..self.storey).contains(&up) && along.rem_euclid(5) != 0,
            Windows::Tower => along.rem_euclid(6) != 0,
            Windows::Shed => {
                up >= (self.storey - 2).max(2) && up < self.storey && along.rem_euclid(7) < 2
            }
        };
        if glass { look.glass } else { look.wall }
    }

    /// Inside the walls.
    fn room(&self, cell: Cell, floor: i32, up: i32) -> Piece {
        let [x, z] = cell;
        let look = &self.look;
        // The way up comes before the floors, which it goes through.
        let mut near_stairs = false;
        match self.climb {
            Climb::None => {}
            Climb::Ladder(at, side) => {
                near_stairs = (at[0] - x).abs() + (at[1] - z).abs() < 3;
                if at == cell
                    && (floor > 0 || up > 0)
                    && floor * self.storey + up <= (self.storeys - 1) * self.storey
                {
                    return LADDERS[side ^ 1];
                }
            }
            Climb::Stairs(at, way) => {
                let [dx, dz] = SIDES[way];
                let (rx, rz) = (x - at[0], z - at[1]);
                let (along, left) = (rx * dx + rz * dz, rx * dz - rz * dx);
                let length = self.storey + 2;
                near_stairs = (-2..length + 2).contains(&along) && (-2..4).contains(&left);
                if (0..2).contains(&left) && (1..=self.storey).contains(&along) {
                    // Flights go up on one side and back on the other.
                    let step = |from: i32| {
                        if from % 2 == 0 {
                            along
                        } else {
                            self.storey + 1 - along
                        }
                    };
                    let face = |from: i32| STAIRS[if from % 2 == 0 { way } else { way ^ 1 }];
                    // The flight that ends at this floor, and the one that starts from it.
                    if up == 0 && floor > 0 && floor < self.storeys && (floor - 1) % 2 == left {
                        let last = step(floor - 1) == self.storey;
                        return if last { face(floor - 1) } else { Air };
                    }
                    if up > 0 && floor + 1 < self.storeys && floor % 2 == left {
                        return if step(floor) == up { face(floor) } else { Air };
                    }
                }
            }
        }
        if up == 0 {
            return look.floor;
        }
        if floor >= self.storeys {
            return Air;
        }
        let near_door = floor == 0
            && self
                .doors
                .iter()
                .any(|d| (d.at[0] - x).abs() + (d.at[1] - z).abs() < 4);
        // Rooms are nine blocks wide, lit in the middle.
        let shift = [(self.seed >> 32) as i32 & 7, (self.seed >> 36) as i32 & 7];
        let (rx, rz) = ((x + shift[0]).rem_euclid(9), (z + shift[1]).rem_euclid(9));
        let small = self.frame.half[1] < 7.0;
        let lamp = if small {
            rx % 4 == 1 && rz % 4 == 1
        } else {
            rx == 4 && rz == 4
        };
        if up == self.storey - 1 && lamp && up >= 2 {
            return CeilingLamp;
        }
        if !look.rooms || near_door || near_stairs {
            return Air;
        }
        if !small && (rx == 0 || rz == 0) {
            let doorway = up <= 2 && (rx == 4 || rz == 4);
            return if doorway { Air } else { WhiteTerracotta };
        }
        if up == 1 {
            return match hash(self.seed ^ 11, x, floor, z) % 100 {
                0..4 => Bookshelf,
                4..6 => Loom,
                6..8 => CraftingTable,
                8 => Cauldron,
                9..13 => GrayCarpet,
                13..17 => RedCarpet,
                _ => Air,
            };
        }
        Air
    }
}

/// The size of a shape, holes left out, if its rings turn the way the format says.
fn area(rings: &[Vec<Point>]) -> f64 {
    let twice: f64 = edges(rings).map(|(a, b)| a[0] * b[1] - b[0] * a[1]).sum();
    twice.abs() / 2.0
}

/// A floor height for a building without a door: the middle of the heights around it.
fn level_ground<E>(
    rings: &Rings,
    ground: &mut dyn FnMut(Cell) -> Result<i32, E>,
) -> Result<i32, E> {
    let corners: Vec<Point> = rings.iter().flatten().copied().collect();
    let few = corners.len().div_ceil(12).max(1);
    let mut heights = Vec::new();
    for corner in corners.iter().step_by(few) {
        heights.push(ground(corner.map(|v| v.floor() as i32))?);
    }
    heights.sort_unstable();
    Ok(heights.get(heights.len() / 2).copied().unwrap_or(0))
}

/// Doors in the walls nearest to a road, and the height of the ground at the first of them.
fn place_doors<E>(
    rings: &Rings,
    ground: &mut dyn FnMut(Cell) -> Result<i32, E>,
    road: &dyn Fn(Point) -> f64,
) -> Result<(Option<i32>, Vec<Door>), E> {
    let mut walls: Vec<(f64, f64, Point)> = edges(rings)
        .map(|(a, b)| {
            let middle = [f64::midpoint(a[0], b[0]), f64::midpoint(a[1], b[1])];
            let long = (b[0] - a[0]).hypot(b[1] - a[1]);
            (road(middle).min(500.0), long, middle)
        })
        .filter(|(_, long, _)| *long >= 3.0)
        .collect();
    walls.sort_by(|a, b| a.0.total_cmp(&b.0).then(b.1.total_cmp(&a.1)));
    let mut doors: Vec<Door> = Vec::new();
    let mut base = None;
    for (_, long, middle) in walls.into_iter().take(8) {
        if doors.len() == 3 || !doors.is_empty() && long < 14.0 {
            continue;
        }
        let [mx, mz] = middle.map(|v| v.floor() as i32);
        let mut best: Option<(f64, Door)> = None;
        for (dx, dz) in (-2..=2).flat_map(|dx| (-2..=2).map(move |dz| (dx, dz))) {
            let at = [mx + dx, mz + dz];
            for (out, [ox, oz]) in SIDES.into_iter().enumerate() {
                let has = |along: i32, side: i32| {
                    covers(
                        rings,
                        [
                            at[0] + ox * along + oz * side,
                            at[1] + oz * along + ox * side,
                        ],
                    )
                };
                let fits = has(0, 0)
                    && !has(1, 0)
                    && !has(2, 0)
                    && [(-1, 0), (-2, 0), (0, 1), (0, -1), (-1, 1), (-1, -1)]
                        .iter()
                        .all(|(along, side)| has(*along, *side));
                let far =
                    (f64::from(at[0]) + 0.5 - middle[0]).hypot(f64::from(at[1]) + 0.5 - middle[1]);
                if fits && best.as_ref().is_none_or(|(least, _)| far < *least) {
                    best = Some((far, Door { at, out }));
                }
            }
        }
        let Some((_, door)) = best else { continue };
        let [ox, oz] = SIDES[door.out];
        let step = ground([door.at[0] + ox, door.at[1] + oz])?;
        // Another door only where the ground is as high as at the first.
        if (step - *base.get_or_insert(step)).abs() <= 1 {
            doors.push(door);
        }
    }
    Ok((base, doors))
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use crate::tiles::Shape;
    use serde_json::Value;
    use std::collections::HashMap;

    type Blocks = HashMap<[i32; 3], Piece>;

    fn rectangle(w: f64, h: f64, turn: f64) -> Rings {
        let (sin, cos) = turn.sin_cos();
        let corners = [[0.0, 0.0], [w, 0.0], [w, h], [0.0, h]];
        vec![
            corners
                .iter()
                .map(|[x, y]| [x * cos - y * sin + 0.25, x * sin + y * cos + 0.25])
                .collect(),
        ]
    }
    fn build(rings: &Rings, tags: &[(&str, Value)], tall: f64) -> (Building, Blocks) {
        let feature = Feature::new(Shape::Area(Vec::new()), tags);
        let site = Site {
            feature: &feature,
            rings,
            whole: true,
            seed: 0x1234_5678_9abc_def0,
            wide: 1.0,
            tall,
        };
        let road = |p: Point| (p[1] + 9.0).abs();
        let building = Building::plan::<()>(&site, None, &mut |_| Ok(70), &road).unwrap();
        let mut blocks = Blocks::new();
        let [x0, z0, x1, z1] = bounds(rings.iter().flatten()).map(|v| v as i32);
        for x in x0 - 1..=x1 + 1 {
            for z in z0 - 1..=z1 + 1 {
                if covers(rings, [x, z]) {
                    let beside = SIDES.map(|[dx, dz]| covers(rings, [x + dx, z + dz]));
                    building.column([x, z], beside, 70, &mut |y, piece| {
                        blocks.insert([x, y, z], piece);
                    });
                }
            }
        }
        (building, blocks)
    }
    /// Everywhere a player can get to from outside the door, by walking, stairs and ladders.
    fn reach(building: &Building, blocks: &Blocks) -> std::collections::HashSet<[i32; 3]> {
        let at = |p: [i32; 3]| blocks.get(&p).copied().unwrap_or(Air);
        let door = |p: Piece| DOORS.iter().flatten().any(|d| *d == p);
        let soft = |p: Piece| {
            p == Air || door(p) || LADDERS.contains(&p) || matches!(p, GrayCarpet | RedCarpet)
        };
        let fits = |[x, y, z]: [i32; 3]| soft(at([x, y, z])) && soft(at([x, y + 1, z]));
        let start = &building.doors[0];
        let mut todo = vec![[start.at[0], building.base + 1, start.at[1]]];
        let mut seen: std::collections::HashSet<_> = todo.iter().copied().collect();
        while let Some([x, y, z]) = todo.pop() {
            let mut next = Vec::new();
            for [dx, dz] in SIDES {
                for dy in [0, 1] {
                    next.push([x + dx, y + dy, z + dz]);
                }
            }
            if LADDERS.contains(&at([x, y, z])) {
                next.push([x, y + 1, z]);
            }
            for mut p in next {
                if !fits(p) || (p[1] > y && !soft(at([x, y + 2, z]))) {
                    continue;
                }
                // Fall down to something solid.
                while soft(at([p[0], p[1] - 1, p[2]]))
                    && !LADDERS.contains(&at(p))
                    && p[1] > building.base + 1
                {
                    p[1] -= 1;
                }
                let inside = blocks.contains_key(&[p[0], building.base, p[2]]);
                if inside && seen.insert(p) {
                    todo.push(p);
                }
            }
        }
        seen
    }

    #[test]
    fn every_floor_can_be_reached_from_the_door() {
        for (w, h, turn, floors) in [
            (12.0, 9.0, 0.0, 2),
            (6.0, 6.0, 0.0, 3),
            (11.0, 8.0, 0.5, 2),
            (30.0, 18.0, 0.0, 7),
            (26.0, 24.0, 0.8, 5),
            (60.0, 14.0, 1.9, 4),
        ] {
            let rings = rectangle(w, h, turn);
            let tags = [
                ("class", Value::from("apartments")),
                ("num_floors", floors.into()),
                ("roof_shape", "flat".into()),
            ];
            let (building, blocks) = build(&rings, &tags, 1.0);
            assert!(!building.doors.is_empty(), "{w}x{h}");
            assert_eq!(building.base, 70);
            let seen = reach(&building, &blocks);
            for floor in 0..building.storeys {
                let y = building.bottom + floor * building.storey + 1;
                let count = seen.iter().filter(|p| p[1] == y).count();
                assert!(
                    count > 3,
                    "{w}x{h}: floor {floor} of {}, {:?}",
                    building.storeys,
                    building.climb
                );
            }
        }
    }

    #[test]
    fn heights_are_the_mapped_ones() {
        let rings = rectangle(40.0, 40.0, 0.2);
        let tags = [
            ("height", Value::from(200.0)),
            ("subtype", "commercial".into()),
        ];
        let (building, blocks) = build(&rings, &tags, 1.0);
        let top = blocks.keys().map(|p| p[1]).max().unwrap();
        assert!((top - 270).abs() <= 3, "{top}");
        assert_eq!(building.look.windows, Windows::Tower);
        // A part that starts in the air leaves the air under it free.
        let tags = [("height", Value::from(30.0)), ("min_height", 20.0.into())];
        let (_, blocks) = build(&rings, &tags, 1.0);
        assert_eq!(blocks.keys().map(|p| p[1]).min(), Some(90));
    }

    #[test]
    fn a_house_has_a_closed_roof_and_light() {
        for shape in ["gabled", "hipped", "dome", "flat"] {
            for turn in [0.0, 0.3, 0.8] {
                let rings = rectangle(13.0, 9.0, turn);
                let tags = [
                    ("class", Value::from("house")),
                    ("roof_shape", shape.into()),
                ];
                let (building, blocks) = build(&rings, &tags, 1.0);
                assert!(blocks.values().any(|p| *p == CeilingLamp), "{shape} {turn}");
                let height = |[x, z]: Cell| {
                    (building.top()..110)
                        .rev()
                        .find(|y| blocks.contains_key(&[x, *y, z]))
                };
                for &[x, y, z] in blocks.keys().filter(|p| p[1] == building.base) {
                    let here = height([x, z]).unwrap_or_else(|| panic!("a hole at {x} {y} {z}"));
                    // Where the next column is lower, this one reaches down to it.
                    for [dx, dz] in SIDES {
                        if let Some(there) = height([x + dx, z + dz]) {
                            for y in there + 1..here {
                                assert!(blocks.contains_key(&[x, y, z]), "{shape} {turn}");
                            }
                        }
                    }
                }
            }
        }
    }

    /// At small scales and far north a house is a few blocks, or a very tall one.
    #[test]
    fn any_size_can_be_built() {
        for size in [0.4, 1.0, 2.2, 5.0, 40.0] {
            for tall in [0.07, 0.2, 0.5, 1.0, 2.5, 6.0] {
                for class in ["house", "office", "church", "silo", "roof", "nothing known"] {
                    let rings = rectangle(size * 1.4, size, 0.4);
                    let tags = [("class", Value::from(class)), ("height", 12.0.into())];
                    let (building, blocks) = build(&rings, &tags, tall);
                    let top = blocks.keys().map(|p| p[1]).max().unwrap_or(building.base);
                    let height = f64::from(top - building.base);
                    assert!(
                        height <= 12.0 * tall * 1.2 + 8.0,
                        "{class} {size} {tall}: {height}"
                    );
                }
            }
        }
    }
}
