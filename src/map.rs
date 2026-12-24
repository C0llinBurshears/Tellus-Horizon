//! The map of the world on the screens: squares that stay where they are on the Earth, drawn by
//! threads of their own and kept as textures. Moving and zooming only moves and stretches what
//! is there, and what is missing shows the coarser squares under it until it is ready.
use crate::{
    geo::Place,
    net::{self, lock},
    view::{self, Window},
};
use mod_api::{ClientHost, DrawContext, Identifier};
use std::{
    collections::{HashMap, HashSet},
    sync::{
        Arc, Condvar, Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};

/// Pixels along a square.
const SIDE: u32 = 256;
/// The finest squares; closer than that they are only stretched.
const FINEST: u8 = 15;
/// How close the map goes.
const CLOSEST: f64 = 17.0;
/// The coarsest squares are always kept, so there is always something to show.
const BASE: u8 = 2;
/// Up to here a square first shows only its climates, which need no download.
const QUICK: u8 = 6;
/// Textures kept at most.
const KEPT: usize = 180;
const WORKERS: usize = 3;
/// Textures handed over in one frame.
const PER_FRAME: usize = 4;
const FADE: Duration = Duration::from_millis(180);

type Rect = [f32; 4];
/// Zoom, column and row, as web maps count them.
type Square = (u8, u32, u32);

fn name((z, x, y): Square) -> String {
    format!("tellus:map/{z}/{x}/{y}")
}
/// The square as a picture of its own.
fn window((z, x, y): Square) -> Window {
    let across = f64::from(1u32 << z);
    Window {
        center: Place {
            u: (f64::from(x) + 0.5) / across,
            v: (f64::from(y) + 0.5) / across,
        },
        zoom: f64::from(z),
    }
}

/// What a worker is to do: a square, and whether only quickly.
type Job = (Square, bool);

#[derive(Default)]
struct Queue {
    /// The most wanted first.
    todo: Vec<Job>,
    busy: HashSet<Job>,
    made: Vec<(Job, Vec<u8>)>,
}
#[derive(Default)]
struct Shared {
    queue: Mutex<Queue>,
    changed: Condvar,
    stop: AtomicBool,
}

fn work(shared: &Shared) {
    loop {
        let job = {
            let mut queue = lock(&shared.queue);
            loop {
                if shared.stop.load(Ordering::Acquire) {
                    return;
                }
                let next = queue.todo.iter().find(|job| !queue.busy.contains(*job));
                if let Some(job) = next.copied() {
                    queue.busy.insert(job);
                    break job;
                }
                queue = shared
                    .changed
                    .wait(queue)
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
            }
        };
        let (square, quick) = job;
        let picture = if quick {
            Some(view::climates(window(square), [SIDE; 2]))
        } else {
            let stale =
                || shared.stop.load(Ordering::Acquire) || !lock(&shared.queue).todo.contains(&job);
            view::relief(window(square), [SIDE; 2], &AtomicUsize::new(0), &stale)
        };
        let mut queue = lock(&shared.queue);
        queue.busy.remove(&job);
        if let Some(picture) = picture {
            queue.todo.retain(|other| *other != job);
            queue.made.push((job, picture.rgba));
        } else if net::closing() {
            return;
        }
    }
}

struct Texture {
    /// Only the climates so far.
    quick: bool,
    since: Instant,
    used: u64,
}

/// The map, where it looks, and how it is moving.
pub struct Map {
    shared: Arc<Shared>,
    textures: HashMap<Square, Texture>,
    window: Window,
    /// The zoom it is on its way to, and the point of the screen that stays where it is.
    zoom: f64,
    hold: [f32; 2],
    frame: Rect,
    /// Screen pixels in a pixel of the interface.
    gui: f64,
    last: Instant,
    frames: u64,
    ready: usize,
}

impl Map {
    pub fn new(center: Place) -> Self {
        let shared = Arc::new(Shared::default());
        for _ in 0..WORKERS {
            let theirs = shared.clone();
            std::thread::spawn(move || work(&theirs));
        }
        Self {
            shared,
            textures: HashMap::new(),
            window: Window { center, zoom: 1.0 },
            zoom: 1.0,
            hold: [0.0; 2],
            frame: [0.0; 4],
            gui: 2.0,
            last: Instant::now(),
            frames: 0,
            ready: 100,
        }
    }
    /// Look at a place, from at least as close as `zoom`.
    pub fn look_at(&mut self, center: Place, zoom: f64) {
        self.zoom = self.zoom.max(zoom);
        self.window = Window {
            center,
            zoom: self.zoom,
        };
        self.stay();
    }
    /// How much of what the screen shows is there in full, in percent.
    pub fn progress(&self) -> usize {
        self.ready
    }

    /// Keep the map's top and bottom off the screen: there is nothing beyond.
    fn stay(&mut self) {
        let [_, _, w, h] = self.frame;
        if w <= 0.0 {
            return;
        }
        let widest = (f64::from(h) / 256.0).log2();
        self.zoom = self.zoom.clamp(widest, CLOSEST);
        self.window.zoom = self.window.zoom.clamp(widest, CLOSEST);
        let half = (f64::from(h) / 2.0 * self.window.pixel()).min(0.5);
        let center = &mut self.window.center;
        center.v = center.v.clamp(half, 1.0 - half);
        center.u = center.u.rem_euclid(1.0);
    }
    /// Pixels from the middle of the map to a point of the screen.
    fn off_center(&self, at: [f32; 2]) -> [f64; 2] {
        let [x, y, w, h] = self.frame;
        [at[0] - x - w / 2.0, at[1] - y - h / 2.0].map(f64::from)
    }
    /// The place under a point of the screen.
    pub fn under(&self, at: [f32; 2]) -> Place {
        self.window.place(self.off_center(at))
    }
    /// Everywhere on the screen that a place is: from far away the world is there twice.
    pub fn spots(&self, place: Place) -> Vec<[f32; 2]> {
        let [x, y, w, h] = self.frame;
        let pixel = self.window.pixel();
        let south = (place.v - self.window.center.v) / pixel;
        let inside = [x + 4.0, y + 4.0, w - 8.0, h - 8.0];
        (-3..=3)
            .map(|round| {
                let east = (place.u - self.window.center.u + f64::from(round)) / pixel;
                [
                    (f64::from(x + w / 2.0) + east).round() as f32,
                    (f64::from(y + h / 2.0) + south).round() as f32,
                ]
            })
            .filter(|at| {
                at[0] >= inside[0]
                    && at[0] < inside[0] + inside[2]
                    && at[1] >= inside[1]
                    && at[1] < inside[1] + inside[3]
            })
            .collect()
    }
    /// Move the map so that a place is under a point of the screen.
    pub fn drag(&mut self, place: Place, at: [f32; 2]) {
        let by = self.off_center(at);
        let pixel = self.window.pixel();
        self.window.center = Place {
            u: place.u - by[0] * pixel,
            v: place.v - by[1] * pixel,
        };
        self.zoom = self.window.zoom;
        self.stay();
    }
    /// Zoom in or out around a point of the screen, over the next few frames.
    pub fn zoom(&mut self, at: [f32; 2], by: f64) {
        // Some mice report many steps at once.
        self.zoom += by.clamp(-3.0, 3.0) * 0.5;
        self.hold = at;
        self.stay();
    }
    /// Go on with a zoom for the time since the last frame.
    fn step(&mut self, seconds: f64) {
        let left = self.zoom - self.window.zoom;
        if left == 0.0 {
            return;
        }
        let place = self.under(self.hold);
        self.window.zoom += if left.abs() < 0.002 {
            left
        } else {
            left * (1.0 - (-14.0 * seconds).exp())
        };
        let by = self.off_center(self.hold);
        let pixel = self.window.pixel();
        self.window.center = Place {
            u: place.u - by[0] * pixel,
            v: place.v - by[1] * pixel,
        };
        self.stay();
    }

    /// The zoom of the squares whose pixels are nearest to the screen's.
    fn level(&self) -> u8 {
        let zoom = self.window.zoom + self.gui.min(2.0).log2();
        zoom.round().clamp(0.0, f64::from(FINEST)) as u8
    }
    /// The squares on the screen at a zoom, each with where it is drawn.
    fn squares(&self, z: u8) -> Vec<(Square, Rect)> {
        let [x, y, w, h] = self.frame.map(f64::from);
        let across = f64::from(1u32 << z);
        let side = 1.0 / across / self.window.pixel();
        let left = x + w / 2.0 - self.window.center.u / self.window.pixel();
        let top = y + h / 2.0 - self.window.center.v / self.window.pixel();
        // Neighbours share their edge exactly, on a pixel of the screen.
        let edge = |from: f64, n: i64| ((from + n as f64 * side) * self.gui).round() / self.gui;
        let columns = ((x - left) / side).floor() as i64..=((x + w - left) / side).floor() as i64;
        let last = (1i64 << z) - 1;
        let rows = ((y - top) / side).floor().max(0.0) as i64
            ..=(((y + h - top) / side).floor() as i64).min(last);
        let mut all = Vec::new();
        for row in rows {
            for column in columns.clone() {
                let (x0, y0) = (edge(left, column), edge(top, row));
                let (x1, y1) = (edge(left, column + 1), edge(top, row + 1));
                let square = (z, column.rem_euclid(last + 1) as u32, row as u32);
                all.push((square, [x0, y0, x1 - x0, y1 - y0].map(|v| v as f32)));
            }
        }
        all
    }

    /// Once a frame: move, ask for what is missing, and take over what is ready.
    pub fn frame(&mut self, host: &mut dyn ClientHost, frame: Rect) {
        self.frame = frame;
        self.gui = f64::from(host.gui_scale().unwrap_or(2).max(1));
        self.stay();
        let now = Instant::now();
        let passed = now.duration_since(self.last).as_secs_f64().min(0.1);
        self.last = now;
        self.frames += 1;
        self.step(passed);

        let level = self.level();
        let middle = [
            f64::from(frame[0] + frame[2] / 2.0),
            f64::from(frame[1] + frame[3] / 2.0),
        ];
        let mut shown = self.squares(level);
        shown.sort_by(|a, b| {
            let far = |r: &Rect| {
                (f64::from(r[0] + r[2] / 2.0) - middle[0])
                    .hypot(f64::from(r[1] + r[3] / 2.0) - middle[1])
            };
            far(&a.1).total_cmp(&far(&b.1))
        });
        let mut wanted: Vec<Square> = Vec::new();
        for (square, _) in shown {
            if !wanted.contains(&square) {
                wanted.push(square);
            }
        }
        let full = |s: &Square| self.textures.get(s).is_some_and(|t| !t.quick);
        self.ready = wanted.iter().filter(|s| full(s)).count() * 100 / wanted.len().max(1);

        let base = (0..=BASE)
            .flat_map(|z| (0..1u32 << z).flat_map(move |y| (0..1u32 << z).map(move |x| (z, x, y))));
        let quick = base
            .chain(wanted.iter().copied().filter(|s| s.0 <= QUICK))
            .filter(|s| !self.textures.contains_key(s))
            .map(|s| (s, true));
        let slow = wanted.iter().filter(|s| !full(s)).map(|s| (*s, false));
        let todo: Vec<Job> = quick.chain(slow).collect();
        let made: Vec<(Job, Vec<u8>)> = {
            let mut queue = lock(&self.shared.queue);
            let count = queue.made.len().min(PER_FRAME);
            let made: Vec<_> = queue.made.drain(..count).collect();
            // What waits to be handed over needn't be made again.
            let waiting: Vec<Job> = queue.made.iter().map(|(job, _)| *job).collect();
            let taken = |job: &Job| waiting.contains(job) || made.iter().any(|(j, _)| j == job);
            let todo: Vec<Job> = todo.into_iter().filter(|job| !taken(job)).collect();
            if queue.todo != todo {
                queue.todo = todo;
                self.shared.changed.notify_all();
            }
            made
        };
        for ((square, quick), rgba) in made {
            self.keep(host, square, quick, &rgba);
        }
        self.forget(host);
    }
    fn keep(&mut self, host: &mut dyn ClientHost, square: Square, quick: bool, rgba: &[u8]) {
        let Ok(id) = Identifier::parse(&name(square)) else {
            return;
        };
        let old = self.textures.get(&square);
        if old.is_some_and(|old| quick && !old.quick) {
            return;
        }
        let since = old.map_or_else(Instant::now, |old| old.since);
        let sent = if old.is_some() {
            host.update_dynamic_texture(&id, SIDE, SIDE, rgba)
        } else {
            host.create_dynamic_texture(&id, SIDE, SIDE, rgba)
        };
        if sent.is_ok() {
            let used = self.frames;
            let texture = Texture { quick, since, used };
            self.textures.insert(square, texture);
        }
    }
    /// Free the textures that were on the screen longest ago.
    fn forget(&mut self, host: &mut dyn ClientHost) {
        while self.textures.len() > KEPT {
            let old = self
                .textures
                .iter()
                .filter(|((z, ..), t)| *z > BASE && t.used + 2 < self.frames)
                .min_by_key(|(_, t)| t.used)
                .map(|(square, _)| *square);
            let Some(square) = old else { return };
            self.textures.remove(&square);
            if let Ok(id) = Identifier::parse(&name(square)) {
                let _ = host.free_dynamic_texture(&id);
            }
        }
    }
    /// Free everything: the map closes.
    pub fn close(mut self, host: &mut dyn ClientHost) {
        for (square, _) in self.textures.drain() {
            if let Ok(id) = Identifier::parse(&name(square)) {
                let _ = host.free_dynamic_texture(&id);
            }
        }
    }

    /// Draw the squares, within the clip that is set.
    pub fn draw(&mut self, draw: &mut dyn DrawContext) {
        let whole = SIDE as f32;
        for (square @ (z, x, y), to) in self.squares(self.level()) {
            let strength = self.textures.get(&square).map_or(0.0, |texture| {
                (texture.since.elapsed().as_secs_f32() / FADE.as_secs_f32()).min(1.0)
            });
            if strength < 1.0 {
                // The finest coarser square, and over it the finer ones left from before.
                for up in 1..=z {
                    let over = (z - up, x >> up, y >> up);
                    if let Some(texture) = self.textures.get_mut(&over) {
                        texture.used = self.frames;
                        let part = whole / (1u32 << up) as f32;
                        let within = |v: u32| (v & ((1 << up) - 1)) as f32 * part;
                        let from = [within(x), within(y), part, part];
                        draw.sprite(&name(over), from, to, None);
                        break;
                    }
                }
                for (dx, dy) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                    let under = (z + 1, x * 2 + dx, y * 2 + dy);
                    if let Some(texture) = self.textures.get_mut(&under) {
                        texture.used = self.frames;
                        let (w, h) = (to[2] / 2.0, to[3] / 2.0);
                        let part = [to[0] + dx as f32 * w, to[1] + dy as f32 * h, w, h];
                        draw.sprite(&name(under), [0.0, 0.0, whole, whole], part, None);
                    }
                }
            }
            if let Some(texture) = self.textures.get_mut(&square) {
                texture.used = self.frames;
                let tint =
                    (strength < 1.0).then_some(((strength * 255.0) as u32) << 24 | 0x00ff_ffff);
                draw.sprite(&name(square), [0.0, 0.0, whole, whole], to, tint);
            }
        }
    }
}
impl Drop for Map {
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::Release);
        self.shared.changed.notify_all();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn map() -> Map {
        let mut map = Map::new(Place::from_lat_lon(32.78, -96.8));
        map.frame = [10.0, 30.0, 940.0, 440.0];
        map.stay();
        map
    }
    fn apart(a: Place, b: Place, map: &Map) -> f64 {
        let east = (a.u - b.u + 0.5).rem_euclid(1.0) - 0.5;
        east.hypot(a.v - b.v) / map.window.pixel()
    }

    #[test]
    fn zooming_keeps_the_place_under_the_pointer() {
        let mut map = map();
        let at = [700.0, 200.0];
        // In and out in bursts, frame by frame, in the middle of the world.
        for by in [1.0, 1.0, 5.0, 1.0, -2.0, 3.0, 40.0, -1.0, 2.0, 1.0] {
            map.zoom(at, by);
            for _ in 0..5 {
                let before = map.under(at);
                let zoom = map.window.zoom;
                map.step(0.016);
                assert!((map.window.zoom - zoom).abs() < 1.0, "no jumps");
                let moved = apart(before, map.under(at), &map);
                assert!(moved < 0.01, "{moved}");
            }
        }
        assert!(map.window.zoom > 5.0);
        for _ in 0..200 {
            map.step(0.016);
        }
        assert_eq!(map.window.zoom, map.zoom, "and it comes to rest");
    }

    #[test]
    fn squares_cover_the_map_without_gaps_or_overlaps() {
        let mut map = map();
        for step in 0..60 {
            map.window.zoom = 0.8 + f64::from(step) * 0.27;
            map.zoom = map.window.zoom;
            map.stay();
            let squares = map.squares(map.level());
            assert!(squares.len() < KEPT / 2, "{}", squares.len());
            let area: f32 = squares.iter().map(|(_, r)| r[2] * r[3]).sum();
            let ends = squares
                .iter()
                .fold([f32::MAX, f32::MAX, 0.0, 0.0], |e, (_, r)| {
                    [
                        e[0].min(r[0]),
                        e[1].min(r[1]),
                        e[2].max(r[0] + r[2]),
                        e[3].max(r[1] + r[3]),
                    ]
                });
            let whole = (ends[2] - ends[0]) * (ends[3] - ends[1]);
            assert!((area - whole).abs() < whole * 0.0001, "{area} {whole}");
            let [x, y, w, h] = map.frame;
            assert!(ends[0] <= x && ends[1] <= y + 0.5);
            assert!(ends[2] >= x + w && ends[3] >= y + h - 0.5, "{ends:?}");
        }
    }

    #[test]
    fn a_dragged_place_stays_under_the_pointer_and_the_poles_out_of_sight() {
        let mut map = map();
        map.look_at(Place::from_lat_lon(10.0, 179.0), 4.0);
        let held = map.under([500.0, 250.0]);
        // Over the date line.
        map.drag(held, [120.0, 300.0]);
        assert!(apart(held, map.under([120.0, 300.0]), &map) < 0.01);
        map.drag(held, [120.0, 90_000.0]);
        assert!(map.under([500.0, 30.0]).v < 1e-6);
        map.zoom([500.0, 250.0], -900.0);
        for _ in 0..900 {
            map.zoom([500.0, 250.0], -1.0);
            map.step(0.016);
        }
        assert!(map.under([500.0, 30.0]).v < 1e-6 && map.under([500.0, 469.9]).v > 0.99);
    }
}
