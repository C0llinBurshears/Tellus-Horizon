//! Places a player wants to find again: kept with the world, shown on the map and in the world.
//! The commands run on the server's side of the game and the screens on the player's; both are in
//! one process where the world is the player's own, and share the list here.
use crate::{
    generator::{self, World},
    geo::Place,
    net::lock,
};
use mod_api::{ClientHost, DrawContext};
use std::{
    fmt::Write as _,
    fs,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

/// How long a name can be.
pub const LONGEST: usize = 40;
const COLOURS: [u32; 8] = [
    0xffff_5555,
    0xffff_aa00,
    0xffff_ff55,
    0xff55_ff55,
    0xff55_ffff,
    0xff66_99ff,
    0xffff_77ff,
    0xffff_ffff,
];
/// Closer to the middle of the screen than this, a marker is being looked at.
const AIMED: f32 = 26.0;

#[derive(Clone, Debug, PartialEq)]
pub struct Waypoint {
    pub name: String,
    pub place: Place,
    /// Where a player's feet would be. None until it is worked out.
    pub y: Option<i32>,
    colour: usize,
}
impl Waypoint {
    pub fn colour(&self) -> u32 {
        COLOURS[self.colour % COLOURS.len()]
    }
}

#[derive(Default)]
struct List {
    /// None while no world of this mod is open.
    file: Option<PathBuf>,
    shown: bool,
    all: Vec<Waypoint>,
}
static LIST: Mutex<List> = Mutex::new(List {
    file: None,
    shown: true,
    all: Vec::new(),
});

fn same(a: &str, b: &str) -> bool {
    a.to_lowercase() == b.to_lowercase()
}
/// A name on one line, without what would colour or break the text.
fn tidy(name: &str) -> String {
    let plain: String = name
        .chars()
        .filter(|c| !c.is_control() && *c != '§')
        .take(LONGEST)
        .collect();
    plain.trim().to_owned()
}

impl List {
    fn read(text: &str) -> (bool, Vec<Waypoint>) {
        let mut shown = true;
        let mut all = Vec::new();
        for line in text.lines() {
            if line == "hidden" {
                shown = false;
            }
            let mut parts = line.splitn(5, ' ');
            let mut next = || parts.next();
            let (Some(lat), Some(lon), Some(y), Some(colour), Some(name)) =
                (next(), next(), next(), next(), next())
            else {
                continue;
            };
            let (Ok(lat), Ok(lon), Ok(colour)) =
                (lat.parse::<f64>(), lon.parse::<f64>(), colour.parse())
            else {
                continue;
            };
            let name = tidy(name);
            if lat.is_finite() && lon.is_finite() && !name.is_empty() {
                all.push(Waypoint {
                    name,
                    place: Place::from_lat_lon(lat, lon),
                    y: y.parse().ok(),
                    colour,
                });
            }
        }
        (shown, all)
    }
    fn write(&self) -> String {
        let mut text = String::from("# Tellus waypoints: latitude longitude height colour name\n");
        if !self.shown {
            text.push_str("hidden\n");
        }
        for w in &self.all {
            let y = w.y.map_or("-".into(), |y| y.to_string());
            let (lat, lon) = (w.place.lat(), w.place.lon());
            let _ = writeln!(text, "{lat:.7} {lon:.7} {y} {} {}", w.colour, w.name);
        }
        text
    }
    /// Whether it is on the disk now. Written beside the old file first, so that a crash can't
    /// lose both.
    fn save(&self) -> bool {
        let Some(file) = &self.file else { return false };
        let new = file.with_extension("new");
        fs::write(&new, self.write()).is_ok() && fs::rename(&new, file).is_ok()
    }
}

/// A world opens: read its waypoints.
pub fn open(world: &Path) {
    let file = world.join("data").join("tellus-waypoints.txt");
    let (shown, all) = List::read(&fs::read_to_string(&file).unwrap_or_default());
    *lock(&LIST) = List {
        file: Some(file),
        shown,
        all,
    };
}
pub fn close() {
    *lock(&LIST) = List::default();
}

pub fn all() -> Vec<Waypoint> {
    lock(&LIST).all.clone()
}
pub fn find(name: &str) -> Option<Waypoint> {
    let list = lock(&LIST);
    list.all
        .iter()
        .find(|w| same(&w.name, name.trim()))
        .cloned()
}
/// Keep a place, in place of one with the same name. The name it got, or what is wrong.
pub fn add(name: &str, place: Place, y: Option<i32>) -> Result<String, &'static str> {
    let name = tidy(name);
    if name.is_empty() {
        return Err("A waypoint needs a name");
    }
    let saved = {
        let mut list = lock(&LIST);
        if list.file.is_none() {
            return Err("Waypoints only work in your own Tellus world");
        }
        let old = list.all.iter().position(|w| same(&w.name, &name));
        let colour = old.map_or(list.all.len(), |i| list.all[i].colour);
        let new = Waypoint {
            name: name.clone(),
            place,
            y,
            colour,
        };
        match old {
            Some(i) => list.all[i] = new,
            None => list.all.push(new),
        }
        list.save()
    };
    if y.is_none()
        && let Some(world) = generator::world()
    {
        measure(world, name.clone(), place);
    }
    if saved {
        Ok(name)
    } else {
        Err("The waypoint is there, but couldn't be saved to the disk")
    }
}
/// Find out how high the land is at a new waypoint, which may need a download.
fn measure(world: Arc<World>, name: String, place: Place) {
    std::thread::spawn(move || {
        let Ok(report) = generator::report(&world, place) else {
            return;
        };
        let mut list = lock(&LIST);
        let mine = |w: &&mut Waypoint| w.name == name && w.place == place;
        if let Some(waypoint) = list.all.iter_mut().find(mine) {
            waypoint.y = Some(report.y);
            list.save();
        }
    });
}
pub fn remove(name: &str) -> Option<String> {
    let mut list = lock(&LIST);
    let at = list.all.iter().position(|w| same(&w.name, name.trim()))?;
    let gone = list.all.remove(at);
    list.save();
    Some(gone.name)
}
/// Show the markers in the world, or hide them.
pub fn show(on: bool) {
    let mut list = lock(&LIST);
    list.shown = on;
    list.save();
}
/// A name for a place that has none.
pub fn next_name() -> String {
    let list = lock(&LIST);
    (1..)
        .map(|n| format!("Waypoint {n}"))
        .find(|name| !list.all.iter().any(|w| same(&w.name, name)))
        .unwrap_or_default()
}

/// A diamond with a dark rim, around a point.
pub fn diamond(draw: &mut dyn DrawContext, [x, y]: [f32; 2], colour: u32) {
    for (size, colour) in [(5i32, 0xff00_0000), (4, colour)] {
        for row in 1 - size..size {
            let half = (size - 1 - row.abs()) as f32;
            draw.fill([x - half, y + row as f32, half * 2.0 + 1.0, 1.0], colour);
        }
    }
}
fn distance(blocks: f64) -> String {
    match blocks {
        b if b < 1_000.0 => format!("{b:.0} m"),
        b if b < 100_000.0 => format!("{:.1} km", b / 1_000.0),
        b => format!("{:.0} km", b / 1_000.0),
    }
}

/// The markers in the world, over everything that is between. Distances are in the world's own
/// metres, a block each.
pub fn draw(host: &dyn ClientHost, draw: &mut dyn DrawContext) {
    let all = {
        let list = lock(&LIST);
        if !list.shown || list.all.is_empty() {
            return;
        }
        list.all.clone()
    };
    let (Some(world), Some(camera)) = (generator::world(), host.camera()) else {
        return;
    };
    if camera.dimension != "minecraft:overworld" {
        return;
    }
    let [w, h] = draw.size();
    let mut seen: Vec<(f64, [f32; 2], Waypoint)> = Vec::new();
    for waypoint in all {
        let [x, z] = waypoint.place.block(world.scale.metres);
        let y = waypoint
            .y
            .map_or(camera.position[1], |y| f64::from(y) + 2.5);
        let Some([px, py, _]) = host.project([x, y, z]) else {
            continue;
        };
        let at = [(px + 1.0) / 2.0 * w, (1.0 - py) / 2.0 * h].map(f32::round);
        let [cx, cy, cz] = camera.position;
        let far = (x - cx).hypot(y - cy).hypot(z - cz);
        if (6.0..w - 6.0).contains(&at[0]) && (6.0..h - 6.0).contains(&at[1]) {
            seen.push((far, at, waypoint));
        }
    }
    // The nearest last, over the others.
    seen.sort_by(|a, b| b.0.total_cmp(&a.0));
    let off = |at: [f32; 2]| (at[0] - w / 2.0).hypot(at[1] - h / 2.0);
    let aimed = seen
        .iter()
        .enumerate()
        .filter(|(_, (_, at, _))| off(*at) < AIMED)
        .min_by(|a, b| off(a.1.1).total_cmp(&off(b.1.1)))
        .map(|(i, _)| i);
    for (i, (far, at, waypoint)) in seen.iter().enumerate() {
        diamond(draw, *at, waypoint.colour());
        let mut line = |text: &str, down: f32, colour: u32| {
            let wide = draw.text_width(text);
            let left = (at[0] - wide / 2.0).round();
            draw.fill(
                [left - 2.0, at[1] + down - 1.0, wide + 3.0, 10.0],
                0x7000_0000,
            );
            draw.text(text, [left, at[1] + down], colour, true);
        };
        line(&waypoint.name, 8.0, 0xffff_ffff);
        if aimed == Some(i) {
            line(&distance(*far), 18.0, 0xffc0_c0c0);
        }
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;

    /// The list is one for all: tests that open it take turns.
    pub static TURN: Mutex<()> = Mutex::new(());

    #[test]
    fn waypoints_are_kept_with_their_world() {
        let _turn = lock(&TURN);
        let dir = std::env::temp_dir().join(format!("tellus-waypoints-{}", std::process::id()));
        fs::create_dir_all(dir.join("data")).unwrap();
        let home = Place::from_lat_lon(32.6793, -97.3793);
        assert!(add("Home", home, Some(5)).is_err(), "no world is open");
        open(&dir);
        assert_eq!(
            add("  Home §cbase\n ", home, Some(268)).unwrap(),
            "Home cbase"
        );
        assert_eq!(
            add("Mount  Everest", Place::from_lat_lon(27.9881, 86.925), None).unwrap(),
            "Mount  Everest"
        );
        assert!(add(" \n", home, None).is_err());
        assert_eq!(next_name(), "Waypoint 1");
        // The same name moves it, and it keeps its colour.
        let old = find("home CBASE").unwrap();
        add("HOME cbase", Place::from_lat_lon(1.0, 2.0), Some(-60)).unwrap();
        assert_eq!(all().len(), 2);
        assert_eq!(find("home cbase").unwrap().colour(), old.colour());
        show(false);
        let before = all();
        close();
        assert!(all().is_empty());
        open(&dir);
        let after = all();
        assert_eq!(after.len(), 2);
        for (a, b) in before.iter().zip(&after) {
            assert_eq!((&a.name, a.y, a.colour), (&b.name, b.y, b.colour));
            assert!((a.place.lat() - b.place.lat()).abs() < 1e-6);
            assert!((a.place.lon() - b.place.lon()).abs() < 1e-6);
        }
        assert!(!lock(&LIST).shown);
        assert_eq!(remove("mount  everest").as_deref(), Some("Mount  Everest"));
        assert_eq!(remove("mount everest"), None);
        close();
        let (_, broken) = List::read("x y z\n1 2 - 0 fine\nNaN 1 1 1 a\n1 2 3\n");
        assert_eq!(broken.len(), 1);
        fs::remove_dir_all(dir).unwrap();
    }
}
