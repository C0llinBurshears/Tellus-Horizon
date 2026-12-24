//! The pictures of the screens: the terrain around the spawn in 3D, worked out on a thread of its
//! own because the maps are downloaded, and the squares of the world's map.
use crate::{
    climate::{self, cover},
    earth::{Earth, RealEarth},
    geo::{CIRCUMFERENCE, Place},
    net::{self, Closing, lock},
    settings::{Key, Settings},
    terrain::{self, Kind, Scale, Spot},
};
use std::sync::{
    Arc, Condvar, Mutex,
    atomic::{AtomicBool, AtomicUsize, Ordering},
};

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Picture {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

/// Where the camera of the preview is: turned, tipped and how close.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Camera {
    pub yaw: f32,
    pub pitch: f32,
    pub zoom: f32,
}
impl Default for Camera {
    fn default() -> Self {
        Self {
            yaw: 0.6,
            pitch: 0.55,
            zoom: 1.0,
        }
    }
}

/// The part of the world a map shows. `zoom` is a web map's: each step halves the width.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Window {
    pub center: Place,
    pub zoom: f64,
}
impl Window {
    /// How much of the world's width a picture's pixel is.
    pub fn pixel(self) -> f64 {
        1.0 / (256.0 * self.zoom.exp2())
    }
    /// The place `by` pixels from the middle.
    pub fn place(self, by: [f64; 2]) -> Place {
        Place {
            u: (self.center.u + by[0] * self.pixel()).rem_euclid(1.0),
            v: (self.center.v + by[1] * self.pixel()).clamp(0.0, 1.0 - 1e-12),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Want {
    pub settings: Settings,
    pub camera: Camera,
    pub size: [u32; 2],
}

#[derive(Default)]
struct Shared {
    want: Mutex<Option<Want>>,
    changed: Condvar,
    stop: AtomicBool,
    made: Mutex<Option<Picture>>,
    /// How much of the download is done, in percent; 100 when nothing is going on.
    done: AtomicUsize,
}

/// A thread that keeps drawing what is wanted last, until this is dropped.
pub struct Painter(Arc<Shared>);

impl Painter {
    pub fn new() -> Self {
        let shared = Arc::new(Shared::default());
        shared.done.store(100, Ordering::Relaxed);
        let theirs = shared.clone();
        std::thread::spawn(move || paint(&theirs));
        Self(shared)
    }
    pub fn want(&self, want: Want) {
        let mut slot = lock(&self.0.want);
        if slot.as_ref() != Some(&want) {
            *slot = Some(want);
            self.0.changed.notify_all();
        }
    }
    /// The newest picture, once.
    pub fn take(&self) -> Option<Picture> {
        lock(&self.0.made).take()
    }
    pub fn progress(&self) -> usize {
        self.0.done.load(Ordering::Relaxed)
    }
}
impl Drop for Painter {
    fn drop(&mut self) {
        self.0.stop.store(true, Ordering::Release);
        self.0.changed.notify_all();
    }
}

fn paint(shared: &Shared) {
    let mut last = None;
    let mut ground: Option<Ground> = None;
    loop {
        let want = {
            let mut slot = lock(&shared.want);
            while (slot.is_none() || *slot == last) && !shared.stop.load(Ordering::Acquire) {
                slot = shared
                    .changed
                    .wait(slot)
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
            }
            slot.clone()
        };
        if shared.stop.load(Ordering::Acquire) {
            return;
        }
        let Some(want) = want else { continue };
        let show = |picture| *lock(&shared.made) = Some(picture);
        let Want {
            settings,
            camera,
            size,
        } = &want;
        if ground.as_ref().is_none_or(|g| !g.shows(settings)) {
            // Another place or scale: this work is for nothing once that changes again.
            let stale = || {
                let now = lock(&shared.want);
                let same = |now: &Want| Ground::same(&now.settings, settings);
                shared.stop.load(Ordering::Acquire) || !now.as_ref().is_some_and(same)
            };
            let sampled = Ground::sample(settings, &shared.done, &stale);
            shared.done.store(100, Ordering::Relaxed);
            match sampled {
                Some(sampled) => ground = Some(sampled),
                // Look at what is wanted now. `last` stays, so the same is tried again.
                None if net::closing() => return,
                None => continue,
            }
        }
        if let Some(ground) = &ground {
            show(ground.draw(*camera, *size));
        }
        last = Some(want);
    }
}

/// Work out `height` rows of `width` things each on a few threads, since most of the time goes
/// into waiting for downloads. None when it isn't wanted any more.
fn rows<T: Send + Clone + Default>(
    [width, height]: [usize; 2],
    done: &AtomicUsize,
    stale: &(impl Fn() -> bool + Sync),
    cell: impl Fn(usize, usize) -> Result<T, Closing> + Sync,
) -> Option<Vec<T>> {
    let mut all = vec![T::default(); width * height];
    let finished = AtomicUsize::new(0);
    let gave_up = AtomicBool::new(false);
    done.store(0, Ordering::Relaxed);
    let todo = Mutex::new(all.chunks_mut(width).enumerate());
    std::thread::scope(|scope| {
        for _ in 0..8 {
            scope.spawn(|| {
                loop {
                    let Some((y, row)) = lock(&todo).next() else {
                        return;
                    };
                    for (x, slot) in row.iter_mut().enumerate() {
                        match cell(x, y) {
                            Ok(value) => *slot = value,
                            Err(Closing) => return gave_up.store(true, Ordering::Relaxed),
                        }
                    }
                    if stale() {
                        return gave_up.store(true, Ordering::Relaxed);
                    }
                    let rows = finished.fetch_add(1, Ordering::Relaxed) + 1;
                    done.store((rows * 100 / height).min(99), Ordering::Relaxed);
                }
            });
        }
    });
    (!gave_up.into_inner()).then_some(all)
}

type Rgb = [f32; 3];
const SEA: Rgb = [42.0, 96.0, 168.0];
const FRESH: Rgb = [52.0, 122.0, 196.0];

fn land_colour(class: u8, climate: u8) -> Rgb {
    let dry = matches!(climate::code(climate), "BWh" | "BWk");
    match class {
        cover::ICE => [244.0, 246.0, 248.0],
        10 => [74.0, 122.0, 66.0],
        20 => [148.0, 152.0, 94.0],
        30 if dry => [198.0, 180.0, 128.0],
        30 => [138.0, 172.0, 104.0],
        40 => [186.0, 184.0, 104.0],
        50 => [150.0, 146.0, 142.0],
        60 if dry => [222.0, 198.0, 142.0],
        60 => [186.0, 176.0, 146.0],
        90 => [104.0, 146.0, 118.0],
        95 => [70.0, 124.0, 88.0],
        100 => [168.0, 176.0, 146.0],
        _ => [138.0, 172.0, 104.0],
    }
}
/// The colour of a climate, for a map seen from too far away for land cover.
fn climate_colour(class: u8) -> Rgb {
    let code = climate::code(class).as_bytes();
    match (code.first(), code.get(1)) {
        (Some(b'A'), Some(b'w')) => [128.0, 160.0, 78.0],
        (Some(b'A'), _) => [62.0, 120.0, 62.0],
        (Some(b'B'), Some(b'W')) => [222.0, 198.0, 142.0],
        (Some(b'B'), _) => [188.0, 178.0, 112.0],
        (Some(b'C'), _) => [112.0, 154.0, 86.0],
        (Some(b'D'), _) => [88.0, 128.0, 84.0],
        (Some(b'E'), Some(b'F')) => [244.0, 246.0, 248.0],
        (Some(b'E'), _) => [168.0, 176.0, 146.0],
        _ => SEA,
    }
}
fn pixel(colour: Rgb, light: f32) -> [u8; 4] {
    let [r, g, b] = colour.map(|c| (c * light).clamp(0.0, 255.0) as u8);
    [r, g, b, 255]
}

fn from_middle(at: usize, size: u32) -> f64 {
    at as f64 + 0.5 - f64::from(size) / 2.0
}

/// The map as the climate data that comes with the mod shows it: at once, and offline.
pub fn climates(window: Window, size: [u32; 2]) -> Picture {
    let [width, height] = size;
    let mut rgba = Vec::with_capacity((width * height * 4) as usize);
    for y in 0..height as usize {
        for x in 0..width as usize {
            let place = window.place([from_middle(x, width), from_middle(y, height)]);
            rgba.extend(pixel(climate_colour(climate::class(place)), 1.0));
        }
    }
    Picture {
        width,
        height,
        rgba,
    }
}

/// The map with its mountains, and up close with what covers the land.
pub fn relief(
    window: Window,
    size: [u32; 2],
    done: &AtomicUsize,
    stale: &(impl Fn() -> bool + Sync),
) -> Option<Picture> {
    let [width, height] = size;
    let metres = window.pixel() * CIRCUMFERENCE;
    let earth = RealEarth::new(metres);
    let close = metres < 400.0;
    let scale = Scale::new(&Settings::preset("earth"));
    let scale = Scale {
        metres,
        fit: false,
        ..scale
    };
    // One more column and row than the picture, to see the slope at its edges.
    let wide = width as usize + 1;
    let cells = rows([wide, height as usize + 1], done, stale, |x, y| {
        let place = window.place([from_middle(x, width), from_middle(y, height)]);
        if close {
            let [bx, bz] = place.block(metres).map(|v| v.floor() as i32);
            let mut spot = terrain::spot(&earth, &scale, bx, bz)?;
            let land = terrain::height(&earth, &scale, &mut spot)?;
            return Ok((ground_colour(&spot), land.max(0.0) as f32));
        }
        let class = climate::class(place);
        let land = if class == 0 { 0.0 } else { earth.land(place)? };
        Ok((climate_colour(class), land as f32))
    })?;
    // Slopes are gentler the more of them a pixel holds, so they are drawn steeper.
    let steep = 2.2 * (metres as f32 / 100.0).max(1.0).powf(0.35) / metres as f32;
    let mut rgba = Vec::with_capacity((width * height * 4) as usize);
    for y in 0..height as usize {
        for x in 0..width as usize {
            let (colour, here) = cells[y * wide + x];
            let (_, east) = cells[y * wide + x + 1];
            let (_, south) = cells[(y + 1) * wide + x];
            let slope = ((east - here) + (south - here)) * steep;
            rgba.extend(pixel(colour, 1.0 + slope.clamp(-0.45, 0.35)));
        }
    }
    Some(Picture {
        width,
        height,
        rgba,
    })
}

fn ground_colour(spot: &Spot) -> Rgb {
    match spot.kind {
        Kind::Sea => SEA,
        Kind::Fresh => FRESH,
        Kind::Land => land_colour(spot.cover, spot.climate),
    }
}

/// How many columns a side of the preview has.
const N: usize = 224;

/// The terrain around the spawn.
struct Ground {
    settings: Settings,
    /// The top of each column, in columns' widths, and its colour.
    columns: Vec<(f32, Rgb)>,
}

/// How many blocks wide a column of the preview is: enough of them to see some land.
fn step(metres: f64) -> i32 {
    ((24.0 / metres).ceil() as i32).clamp(1, 24)
}

impl Ground {
    /// Whether two worlds look the same from above.
    fn same(a: &Settings, b: &Settings) -> bool {
        let look = |s: &Settings| {
            let shape = Scale::new(s);
            (
                [shape.metres, shape.land, shape.deep],
                [shape.sea, shape.min_y, shape.height],
                shape.stretch,
                s.spawn,
            )
        };
        look(a) == look(b)
    }
    fn shows(&self, settings: &Settings) -> bool {
        Self::same(&self.settings, settings)
    }
    fn sample(
        settings: &Settings,
        done: &AtomicUsize,
        stale: &(impl Fn() -> bool + Sync),
    ) -> Option<Self> {
        let scale = Scale::new(settings);
        let step = step(settings.get(Key::WorldScale));
        let earth = RealEarth::new(scale.metres * f64::from(step));
        Self::sample_from(&earth, settings, done, stale)
    }
    fn sample_from(
        earth: &(dyn Earth + Sync),
        settings: &Settings,
        done: &AtomicUsize,
        stale: &(impl Fn() -> bool + Sync),
    ) -> Option<Self> {
        let scale = Scale::new(settings);
        let step = step(scale.metres);
        let [lat, lon] = settings.spawn;
        let [mx, mz] = Place::from_lat_lon(lat, lon)
            .block(scale.metres)
            .map(|v| v.floor() as i32);
        let half = N as i32 / 2;
        let columns = rows([N, N], done, stale, |x, z| {
            let (bx, bz) = (mx + (x as i32 - half) * step, mz + (z as i32 - half) * step);
            let mut spot = terrain::spot(earth, &scale, bx, bz)?;
            let metres = terrain::height(earth, &scale, &mut spot)?;
            let top = match spot.kind {
                Kind::Sea => scale.sea,
                _ => scale.level(metres, spot.place, false),
            };
            Ok(((top - scale.sea) as f32 / step as f32, ground_colour(&spot)))
        })?;
        Some(Self {
            settings: *settings,
            columns,
        })
    }

    fn top(&self, x: i32, z: i32) -> Option<f32> {
        let inside = |v: i32| (0..N as i32).contains(&v);
        (inside(x) && inside(z)).then(|| self.columns[z as usize * N + x as usize].0)
    }

    /// The columns as blocks, seen from the side.
    fn draw(&self, camera: Camera, size: [u32; 2]) -> Picture {
        let mut canvas = Canvas::new(size);
        let half = N as f32 / 2.0;
        // Looked at: the ground in the middle, but not the tip of a peak.
        let near = (-8..=8).flat_map(|z| (-8..=8).map(move |x| (x, z)));
        let tops = near.filter_map(|(x, z)| self.top(N as i32 / 2 + x * 8, N as i32 / 2 + z * 8));
        let middle = tops.sum::<f32>() / (17.0 * 17.0);
        let lowest = self.columns.iter().fold(f32::MAX, |low, c| low.min(c.0));
        let ((sy, cy), (sp, cp)) = (camera.yaw.sin_cos(), camera.pitch.sin_cos());
        let away = N as f32 * 1.05 / camera.zoom;
        let [w, h] = size.map(|v| v as f32);
        let lens = w.min(h * 1.35) * 0.95;
        let see = |[x, y, z]: [f32; 3]| -> [f32; 3] {
            let (x, y, z) = (x - half, y - middle, z - half);
            let (right, back) = (x * cy - z * sy, x * sy + z * cy);
            let (up, depth) = (y * cp - back * sp, away - back * cp - y * sp);
            let k = lens / depth.max(0.01);
            [w / 2.0 + right * k, h * 0.5 - up * k, depth]
        };
        for z in 0..N as i32 {
            for x in 0..N as i32 {
                let (top, colour) = self.columns[z as usize * N + x as usize];
                let (x0, z0) = (x as f32, z as f32);
                let (x1, z1) = (x0 + 1.0, z0 + 1.0);
                // A little unevenness tells the blocks apart.
                let grain = 0.97 + (crate::noise::hash(9, x, 0, z) % 7) as f32 * 0.01;
                let face = [[x0, top, z0], [x1, top, z0], [x1, top, z1], [x0, top, z1]];
                canvas.quad(face.map(see), pixel(colour, grain));
                // Of the four sides only two can face the camera.
                let (ex, ez) = (if sy > 0.0 { 1 } else { -1 }, if cy > 0.0 { 1 } else { -1 });
                let (sx, sz) = (if ex > 0 { x1 } else { x0 }, if ez > 0 { z1 } else { z0 });
                let below = |x, z| self.top(x, z).unwrap_or(lowest - 2.0);
                let low = below(x + ex, z);
                if low < top {
                    let side = [[sx, top, z0], [sx, top, z1], [sx, low, z1], [sx, low, z0]];
                    canvas.quad(side.map(see), pixel(colour, grain * 0.62));
                }
                let low = below(x, z + ez);
                if low < top {
                    let side = [[x0, top, sz], [x1, top, sz], [x1, low, sz], [x0, low, sz]];
                    canvas.quad(side.map(see), pixel(colour, grain * 0.78));
                }
            }
        }
        canvas.picture
    }
}

struct Canvas {
    picture: Picture,
    /// One over the distance of what is drawn at each pixel.
    near: Vec<f32>,
}
impl Canvas {
    fn new([width, height]: [u32; 2]) -> Self {
        let count = (width * height) as usize;
        Self {
            picture: Picture {
                width,
                height,
                rgba: vec![0; count * 4],
            },
            near: vec![0.0; count],
        }
    }
    fn quad(&mut self, [a, b, c, d]: [[f32; 3]; 4], colour: [u8; 4]) {
        // Behind the camera, or as good as.
        if [a, b, c, d].iter().any(|p| p[2] < 1.0) {
            return;
        }
        self.triangle([a, b, c], colour);
        self.triangle([a, c, d], colour);
    }
    fn triangle(&mut self, [a, b, c]: [[f32; 3]; 3], colour: [u8; 4]) {
        let (w, h) = (self.picture.width as i32, self.picture.height as i32);
        let area = (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0]);
        if area.abs() < 1e-6 {
            return;
        }
        let low = |i: usize| a[i].min(b[i]).min(c[i]);
        let high = |i: usize| a[i].max(b[i]).max(c[i]);
        let (x0, x1) = (
            (low(0) - 0.5).ceil().max(0.0) as i32,
            (high(0) as i32).min(w - 1),
        );
        let (y0, y1) = (
            (low(1) - 0.5).ceil().max(0.0) as i32,
            (high(1) as i32).min(h - 1),
        );
        let near = [a, b, c].map(|p| 1.0 / p[2]);
        for y in y0..=y1 {
            for x in x0..=x1 {
                let (px, py) = (x as f32 + 0.5, y as f32 + 0.5);
                let part = |p: [f32; 3], q: [f32; 3]| {
                    ((p[0] - px) * (q[1] - py) - (p[1] - py) * (q[0] - px)) / area
                };
                let (wa, wb, wc) = (part(b, c), part(c, a), part(a, b));
                if wa < 0.0 || wb < 0.0 || wc < 0.0 {
                    continue;
                }
                let at = (y * w + x) as usize;
                let depth = wa * near[0] + wb * near[1] + wc * near[2];
                if depth > self.near[at] {
                    self.near[at] = depth;
                    self.picture.rgba[at * 4..at * 4 + 4].copy_from_slice(&colour);
                }
            }
        }
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;

    /// A volcano on an island: heights without a download.
    pub struct Island;
    impl Earth for Island {
        fn land(&self, place: Place) -> Result<f64, Closing> {
            let [x, z] = place.block(30.0);
            let [mx, mz] = Place::from_lat_lon(40.0, -100.0).block(30.0);
            let far = (x - mx).hypot(z - mz);
            let rough = 300.0 * crate::noise::perlin(3, [x / 18.0, 0.5, z / 18.0]);
            Ok(1900.0 - far * 24.0 + rough)
        }
        fn sea_floor(&self, place: Place) -> Result<Option<f64>, Closing> {
            self.land(place).map(Some)
        }
        fn cover(&self, place: Place) -> Result<Option<u8>, Closing> {
            Ok(Some(match self.land(place)? {
                h if h < 0.0 => 0,
                h if h > 1500.0 => cover::ICE,
                h if h > 1000.0 => 60,
                h if h > 400.0 => 10,
                _ => 30,
            }))
        }
    }
    pub fn island(camera: Camera, size: [u32; 2]) -> Picture {
        let mut settings = Settings::preset("earth");
        settings.spawn = [40.0, -100.0];
        let done = AtomicUsize::new(0);
        let ground = Ground::sample_from(&Island, &settings, &done, &|| false).unwrap();
        ground.draw(camera, size)
    }

    #[test]
    fn the_preview_shows_the_land_from_every_side() {
        for turn in 0..8 {
            let camera = Camera {
                yaw: turn as f32 * 0.8,
                ..Camera::default()
            };
            let picture = island(camera, [220, 168]);
            let drawn: Vec<_> = picture.rgba.chunks(4).filter(|p| p[3] != 0).collect();
            let share = drawn.len() as f64 / (220.0 * 168.0);
            assert!((0.3..0.98).contains(&share), "turn {turn}: {share}");
            // The summit's snow and the sea are both there.
            assert!(drawn.iter().any(|p| p[..3].iter().all(|v| *v > 225)));
            assert!(drawn.iter().any(|p| p[2] > 150 && p[0] < 60));
        }
    }

    pub fn climate_map(window: Window, size: [u32; 2]) -> Picture {
        climates(window, size)
    }

    #[test]
    fn work_for_a_view_nobody_wants_stops() {
        let done = AtomicUsize::new(0);
        let settings = Settings::preset("earth");
        assert!(Ground::sample_from(&Island, &settings, &done, &|| true).is_none());
    }

    #[test]
    fn a_map_puts_places_where_they_are() {
        let window = Window {
            center: Place::from_lat_lon(0.0, 20.0),
            zoom: 1.0,
        };
        let picture = climates(window, [512, 512]);
        let at = |lat: f64, lon: f64| {
            let place = Place::from_lat_lon(lat, lon);
            let x = ((place.u - window.center.u) / window.pixel() + 256.0) as usize;
            let y = ((place.v - window.center.v) / window.pixel() + 256.0) as usize;
            picture.rgba[(y * 512 + x) * 4..][..3].to_vec()
        };
        let as_bytes = |c: Rgb| c.map(|v| v as u8).to_vec();
        assert_eq!(
            at(23.0, 10.0),
            as_bytes([222.0, 198.0, 142.0]),
            "the Sahara"
        );
        assert_eq!(at(0.0, 24.0), as_bytes([62.0, 120.0, 62.0]), "the Congo");
        assert_eq!(at(-30.0, -10.0), as_bytes(SEA), "the Atlantic");
    }
}
