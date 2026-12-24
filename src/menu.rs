//! The Customize screen, laid out as the original's: categories on the left, the terrain around
//! the spawn on the right. The game draws the background, Done and Cancel; the rest is here.
//! `/tellus map` shows its map over the world, on a screen of the mod's own.
use crate::{
    geo::Place,
    live,
    map::Map as WorldMap,
    net::{self, lock},
    settings::{Key, Kind, LOCKED, PRESETS, Page, SETTINGS, Settings},
    view::{Camera, Painter, Want},
    waypoints::{self, Waypoint},
};
use mod_api::client::widgets::{Outcome, TextField, WidgetId, Widgets};
use mod_api::{
    ClientHost, Compound, DrawContext, Flow, Identifier, PlayerRef, PresetEditor, SoundPlay, Tag,
    Text,
};
use std::{
    fs,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

pub const SCREEN: &str = "tellus:customize";
/// The screen the game shows a preset's editor on.
const EDITOR: &str = "world_preset_editor";
/// The screen a mod opens itself, and this mod's name for it.
const OWN: &str = "mod";
const MOD: &str = "tellus";
const PICTURE: &str = "tellus:customize_view";
const WHITE: u32 = 0xffff_ffff;
const GREY: u32 = 0xffa0_a0a0;
/// The bottom of the screen, where Done and Cancel are.
const FOOT: f32 = 33.0;
/// A row of the lists and the button in it.
const ROW: f32 = 20.0;
const BUTTON: f32 = 16.0;

type Rect = [f32; 4];

/// What `/tellus map` asked for. The command runs on the server's side of the game, and the map
/// opens on the player's.
pub struct Ask {
    pub player: PlayerRef,
    /// Metres in a block of the world.
    pub metres: f64,
    pub may_go: bool,
    pub at: Instant,
}
static ASKED: Mutex<Option<Ask>> = Mutex::new(None);

pub fn ask(ask: Ask) {
    *lock(&ASKED) = Some(ask);
}
/// Whose map hasn't opened: they aren't playing in this window.
pub fn unanswered() -> Option<PlayerRef> {
    let late = |ask: &mut Ask| ask.at.elapsed() > Duration::from_secs(3);
    lock(&ASKED).take_if(late).map(|ask| ask.player)
}

/// The map over the world: the player, and what they clicked.
struct Travel {
    metres: f64,
    may_go: bool,
    /// Where they are, and which way they look in degrees.
    here: Option<(Place, f32)>,
    /// Close the map, and go to the marked place or not.
    leave: Option<bool>,
    /// The name of the waypoint that is selected.
    chosen: Option<String>,
    /// Whether the search field is for a new waypoint's name just now.
    naming: bool,
    /// What the last search found.
    found: String,
}

pub fn editors() -> impl Iterator<Item = PresetEditor> {
    PRESETS.iter().map(|(name, _)| PresetEditor {
        preset: format!("tellus:{name}"),
        screen: SCREEN.into(),
    })
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum View {
    Main,
    Page(Page),
    Map,
}

/// What a control does when it is clicked.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Act {
    Open(View),
    Slide(Key),
    Flip(Key),
    Fullscreen,
    Defaults(Page),
    Delete(usize),
    Link(&'static str),
    Search,
    Go,
    Home,
    Close,
    /// Name a new waypoint, keep it, or delete the one that is selected.
    Mark,
    Keep,
    Unmark,
    Nothing,
}

struct Control {
    rect: Rect,
    label: String,
    act: Act,
    about: Vec<&'static str>,
    /// A line of text and not a button.
    plain: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Drag {
    Slider(Key),
    Camera([f32; 2]),
    /// Where the pointer went down, the place that was there, and whether it has moved: a click
    /// puts the pin there.
    Map([f32; 2], Place, bool),
}

/// The kinds of maps kept on disk, and their folders.
const CACHES: [(&str, &str); 4] = [
    ("Mapterhorn terrain", "mapterhorn"),
    ("OpenWaters bathymetry", "openwaters"),
    ("ESA WorldCover land cover", "worldcover"),
    ("Overture buildings and roads", "overture"),
];
type Sizes = Arc<Mutex<Option<[u64; 4]>>>;
type Found = Arc<Mutex<Option<Result<Option<(String, f64, f64)>, String>>>>;

/// The data the mod builds the Earth from: a title, what it says, and where it is from.
const SOURCES: [(&str, &str, &str); 7] = [
    (
        "Mapterhorn terrain DEM",
        "Mapterhorn global terrain tiles, with zoom selected from world scale and cached locally for reuse.",
        "https://mapterhorn.com",
    ),
    (
        "OpenWaters bathymetry",
        "OpenWaters ocean bathymetry tiles.",
        "https://openwaters.io",
    ),
    (
        "ESA WorldCover 2021 land cover",
        "© ESA WorldCover project 2021. Contains modified Copernicus Sentinel data (2021) processed by the ESA WorldCover consortium. License: CC BY 4.0",
        "https://esa-worldcover.org",
    ),
    (
        "Köppen-Geiger climate (1 km)",
        "Beck, H.E., Zimmermann, N.E., McVicar, T.R., et al. (2018), Scientific Data. License: CC BY 4.0",
        "https://doi.org/10.1038/sdata.2018.214",
    ),
    (
        "Overture Maps buildings and roads",
        "© Overture Maps Foundation, © OpenStreetMap contributors and others. License: ODbL",
        "https://docs.overturemaps.org/attribution/",
    ),
    (
        "Open-Meteo weather",
        "Weather data by Open-Meteo.com. License: CC BY 4.0",
        "https://open-meteo.com",
    ),
    (
        "OpenStreetMap search",
        "Place names by Nominatim, © OpenStreetMap contributors. License: ODbL",
        "https://www.openstreetmap.org/copyright",
    ),
];

struct Editor {
    settings: Settings,
    /// The settings when this view was opened, for its Cancel.
    before: Settings,
    view: View,
    fullscreen: bool,
    scroll: f32,
    drag: Option<Drag>,
    /// The slider the arrow keys move.
    slider: Option<Key>,
    size: [f32; 2],
    painter: Painter,
    /// The size of the picture the game has, once it has one.
    picture: Option<[u32; 2]>,
    camera: Camera,
    /// The map, while it is shown.
    map: Option<WorldMap>,
    pin: Place,
    /// Whether there is a pin: not before the first click on the map over the world.
    pinned: bool,
    travel: Option<Travel>,
    fields: Widgets,
    search: WidgetId,
    found: Option<Found>,
    note: String,
    sizes: Sizes,
    /// A cache whose button was clicked once.
    sure: Option<usize>,
}

fn within([x, y, w, h]: Rect, at: [f32; 2]) -> bool {
    at[0] >= x && at[0] < x + w && at[1] >= y && at[1] < y + h
}
fn coordinates(place: Place) -> String {
    format!("{:.4}, {:.4}", place.lat(), place.lon())
}
fn megabytes(bytes: u64) -> String {
    match bytes {
        0 => "empty".into(),
        b if b < 100 << 20 => format!("{:.1} MB", b as f64 / f64::from(1 << 20)),
        b if b < 1 << 30 => format!("{} MB", b >> 20),
        b => format!("{:.1} GB", b as f64 / f64::from(1 << 30)),
    }
}
/// Break a text into lines no wider than `width`.
fn wrap(text: &str, width: f32, wide: &dyn Fn(&str) -> f32) -> Vec<String> {
    let mut lines: Vec<String> = Vec::new();
    for word in text.split_whitespace() {
        match lines.last_mut() {
            Some(line) if wide(&format!("{line} {word}")) <= width => {
                line.push(' ');
                line.push_str(word);
            }
            _ => lines.push(word.to_owned()),
        }
    }
    lines
}

fn cache_folder(index: usize) -> Option<PathBuf> {
    let (_, folder) = CACHES.get(index)?;
    Some(net::data_dir().join("cache").join(folder))
}
fn folder_size(folder: &Path) -> u64 {
    let Ok(entries) = fs::read_dir(folder) else {
        return 0;
    };
    entries
        .flatten()
        .map(|entry| match entry.metadata() {
            // Only real folders are entered, never links out of the cache.
            Ok(meta) if meta.is_dir() => folder_size(&entry.path()),
            Ok(meta) => meta.len(),
            Err(_) => 0,
        })
        .sum()
}

fn overworld(dimensions: &mut Compound) -> Option<&mut Compound> {
    match dimensions.get_mut(&"minecraft:overworld".into())? {
        Tag::Compound(stem) => Some(stem),
        _ => None,
    }
}

impl Editor {
    fn new(settings: Settings) -> Self {
        let mut fields = Widgets::new();
        let search = fields.add_text_field(TextField::new([0.0; 4], 100));
        let [lat, lon] = settings.spawn;
        let pin = Place::from_lat_lon(lat, lon);
        Self {
            settings,
            before: settings,
            view: View::Main,
            fullscreen: false,
            scroll: 0.0,
            drag: None,
            slider: None,
            size: [0.0; 2],
            painter: Painter::new(),
            picture: None,
            camera: Camera::default(),
            map: None,
            pin,
            pinned: true,
            travel: None,
            fields,
            search,
            found: None,
            note: String::new(),
            sizes: Sizes::default(),
            sure: None,
        }
    }

    /// The map over the world, around the player.
    fn travel(metres: f64, may_go: bool) -> Self {
        let new = Self::new(Settings::preset("earth"));
        Self {
            view: View::Map,
            map: Some(WorldMap::new(new.pin)),
            pinned: false,
            travel: Some(Travel {
                metres,
                may_go,
                here: None,
                leave: None,
                chosen: None,
                naming: false,
                found: String::new(),
            }),
            ..new
        }
    }
    /// Follow the player.
    fn look(&mut self, host: &dyn ClientHost) {
        let Some(travel) = &mut self.travel else {
            return;
        };
        let at = host.local_player().and_then(|p| p.entity().position(host));
        let at = at.or_else(|| host.camera().map(|camera| camera.position));
        let Some([x, _, z]) = at else { return };
        let place = Place::from_block(x, z, travel.metres);
        let yaw = host.local_rotation().map_or(0.0, |[yaw, _]| yaw);
        if travel.here.replace((place, yaw)).is_none()
            && let Some(map) = &mut self.map
        {
            map.look_at(place, 2.0);
        }
    }

    fn open(&mut self, view: View) {
        self.before = self.settings;
        (self.view, self.scroll, self.slider) = (view, 0.0, None);
        (self.sure, self.note) = (None, String::new());
        self.drag = None;
        match view {
            View::Map => {
                let [lat, lon] = self.settings.spawn;
                self.pin = Place::from_lat_lon(lat, lon);
                self.map = Some(WorldMap::new(self.pin));
            }
            View::Page(Page::Cache) => self.measure(None),
            _ => {}
        }
    }
    /// Leave a page, the map or the full screen. False on the main page, which the game closes.
    fn back(&mut self, keep: bool) -> bool {
        if self.fullscreen {
            self.fullscreen = false;
            return true;
        }
        if self.view == View::Main {
            return false;
        }
        if !keep {
            self.settings = self.before;
        } else if self.view == View::Map {
            self.settings.spawn = [self.pin.lat(), self.pin.lon()];
        }
        self.open(View::Main);
        true
    }

    /// Delete a cache, or all of them, or none, and then see how big they are.
    fn measure(&mut self, delete: Option<usize>) {
        let sizes = Sizes::default();
        self.sizes = sizes.clone();
        std::thread::spawn(move || {
            for index in 0..CACHES.len() {
                if let Some(folder) = cache_folder(index)
                    && delete.is_some_and(|which| which == index || which == CACHES.len())
                {
                    let _ = fs::remove_dir_all(folder);
                }
            }
            let all = std::array::from_fn(|i| cache_folder(i).map_or(0, |f| folder_size(&f)));
            *lock(&sizes) = Some(all);
        });
    }

    /// The left column.
    fn list(&self) -> Rect {
        let [w, h] = self.size;
        let left = (w * 0.046).floor();
        let top = if self.view == View::Main {
            ((h - FOOT - 9.0 * ROW) / 2.0).clamp(6.0, 44.0)
        } else {
            30.0
        };
        [left, top.floor(), (w * 0.407).floor(), h - FOOT - top - 4.0]
    }
    /// The picture on the right, or everywhere.
    fn frame(&self) -> Rect {
        let [w, h] = self.size;
        if self.fullscreen {
            return [0.0, 0.0, w, h - FOOT];
        }
        if self.view == View::Map {
            return [10.0, 30.0, w - 20.0, h - FOOT - 34.0];
        }
        let left = (w * 0.521).floor();
        [left, 30.0, (w * 0.98).floor() - left, h - FOOT - 36.0]
    }

    fn control(rect: Rect, label: impl Into<String>, act: Act) -> Control {
        Control {
            rect,
            label: label.into(),
            act,
            about: Vec::new(),
            plain: false,
        }
    }
    /// Everything there is to click, and the lines of text among it. Lists are not cut to their
    /// column here: `visible` does that.
    fn controls(&self, wide: &dyn Fn(&str) -> f32) -> Vec<Control> {
        let mut all = Vec::new();
        let [fx, fy, fw, _] = self.frame();
        if self.view != View::Map {
            let mut full = Self::control(
                [fx + fw - 25.0, fy + 7.0, 18.0, 18.0],
                "[ ]",
                Act::Fullscreen,
            );
            full.about = vec!["Drag to turn the view, scroll to zoom"];
            all.push(full);
        }
        if self.fullscreen {
            return all;
        }
        let [x, top, width, height] = self.list();
        let mut y = top - self.scroll;
        let mut row = |label: String, act: Act| {
            let control = Self::control([x, y, width, BUTTON], label, act);
            y += ROW;
            control
        };
        match self.view {
            View::Main => {
                let step = (height / 9.0).min(ROW);
                let names = Page::ALL
                    .iter()
                    .map(|(page, name)| (*name, View::Page(*page)))
                    .chain([("Set Spawnpoint", View::Map)]);
                for (i, (name, view)) in names.enumerate() {
                    let rect = [x, top + i as f32 * step, width, BUTTON.min(step - 1.0)];
                    all.push(Self::control(rect, name, Act::Open(view)));
                }
            }
            View::Page(Page::Cache) => {
                let sizes = *lock(&self.sizes);
                let ask = |i: usize, name: String| match self.sure {
                    Some(sure) if sure == i => format!("Click again to delete: {name}"),
                    _ => name,
                };
                for (i, (name, _)) in CACHES.iter().enumerate() {
                    let size = sizes.map_or("…".into(), |s| megabytes(s[i]));
                    let mut c = row(ask(i, format!("{name}: {size}")), Act::Delete(i));
                    c.about = vec!["Delete cache. It is downloaded again where it's needed."];
                    all.push(c);
                }
                let total = sizes.map_or("…".into(), |s| megabytes(s.iter().sum()));
                let name = ask(CACHES.len(), format!("Delete all cache: {total}"));
                let mut c = row(name, Act::Delete(CACHES.len()));
                c.about = vec!["Delete all cache. It is downloaded again where it's needed."];
                all.push(c);
            }
            View::Page(Page::Sources) => {
                for (title, text, link) in SOURCES {
                    let mut c = row(title.into(), Act::Link(link));
                    c.about = vec![link];
                    all.push(c);
                    for line in wrap(text, width, wide) {
                        let mut line = row(line, Act::Nothing);
                        line.plain = true;
                        all.push(line);
                    }
                }
                // Text needs less room than buttons.
                let mut y = top - self.scroll;
                for control in &mut all[1..] {
                    control.rect[1] = y;
                    y += if control.plain { 10.0 } else { ROW };
                    if control.plain {
                        control.rect[3] = 10.0;
                    }
                }
                let mut gap = 0.0;
                let mut text = false;
                for control in &mut all[1..] {
                    if text && !control.plain {
                        gap += 6.0;
                    }
                    text = control.plain;
                    control.rect[1] += gap;
                }
            }
            View::Page(page) => {
                for (key, setting) in SETTINGS.iter().filter(|(_, s)| s.page == page) {
                    let act = match setting.kind {
                        Kind::Toggle => Act::Flip(*key),
                        _ => Act::Slide(*key),
                    };
                    let mut c = row(setting.label(self.settings.get(*key)), act);
                    c.about = vec![setting.about];
                    all.push(c);
                }
                for setting in LOCKED.iter().filter(|s| s.page == page) {
                    let mut c = row(setting.label(0.0), Act::Nothing);
                    c.about = vec![setting.about];
                    if let Kind::Locked(_, why) = setting.kind {
                        c.about.push(why);
                    }
                    all.push(c);
                }
                if SETTINGS.iter().any(|(_, s)| s.page == page) {
                    all.push(row("Restore Defaults".into(), Act::Defaults(page)));
                }
            }
            View::Map => {
                let [w, _] = self.size;
                let naming = self.travel.as_ref().is_some_and(|t| t.naming);
                let (label, act) = if naming {
                    ("Save", Act::Keep)
                } else {
                    ("Search", Act::Search)
                };
                all.push(Self::control([w - 70.0, 7.0, 60.0, 18.0], label, act));
                if let Some(travel) = &self.travel {
                    let mut go = Self::control([0.0; 4], "Go Here", Act::Go);
                    if !travel.may_go {
                        go.act = Act::Nothing;
                        go.about = vec!["Travelling needs cheats, like /tellus goto"];
                    } else if !self.pinned {
                        go.act = Act::Nothing;
                        go.about = vec!["Click a place on the map first"];
                    }
                    let home = Self::control([0.0; 4], "My Location", Act::Home);
                    let close = Self::control([0.0; 4], "Close", Act::Close);
                    let mark = if travel.chosen.is_some() {
                        let sure = self.sure.is_some();
                        let label = if sure { "Sure?" } else { "Delete" };
                        let mut mark = Self::control([0.0; 4], label, Act::Unmark);
                        mark.about = vec!["Delete this waypoint"];
                        mark
                    } else {
                        let mut mark = Self::control([0.0; 4], "+ Waypoint", Act::Mark);
                        mark.about = vec![if self.pinned {
                            "Save the selected place as a waypoint"
                        } else {
                            "Save where you are as a waypoint"
                        }];
                        mark
                    };
                    for (i, mut control) in [go, mark, home, close].into_iter().enumerate() {
                        let left = w / 2.0 - 155.0 + 78.0 * i as f32;
                        control.rect = [left, self.size[1] - 28.0, 76.0, 20.0];
                        all.push(control);
                    }
                }
            }
        }
        all
    }
    fn in_list(&self, control: &Control) -> bool {
        matches!(self.view, View::Page(_)) && control.act != Act::Fullscreen
    }
    /// How far the list can scroll.
    fn slack(&self, wide: &dyn Fn(&str) -> f32) -> f32 {
        let [_, top, _, height] = self.list();
        let controls = self.controls(wide);
        let ends = controls.iter().filter(|c| self.in_list(c));
        let end = ends.map(|c| c.rect[1] + c.rect[3]).fold(0.0, f32::max);
        (end + self.scroll - top - height).max(0.0)
    }
    fn hit(&self, at: [f32; 2], wide: &dyn Fn(&str) -> f32) -> Option<Control> {
        let list = self.list();
        self.controls(wide)
            .into_iter()
            .find(|c| within(c.rect, at) && (!self.in_list(c) || within(list, at)))
    }

    /// Ask for the picture of the terrain.
    fn want(&self, detail: f32) {
        let [_, _, w, h] = self.frame();
        self.painter.want(Want {
            settings: self.settings,
            camera: self.camera,
            size: [w, h].map(|v| (v * detail).round().max(1.0) as u32),
        });
    }

    fn draw(&mut self, draw: &mut dyn DrawContext, host: &dyn ClientHost, mouse: [f32; 2]) {
        self.size = draw.size();
        let [w, h] = self.size;
        if self.travel.is_some() {
            draw.fill([0.0, 0.0, w, h], 0xc010_1014);
        }
        let slack = self.slack(&|text| draw.text_width(text));
        self.scroll = self.scroll.clamp(0.0, slack);
        self.draw_picture(draw);
        let title = match self.view {
            _ if self.fullscreen => "",
            View::Page(page) => Page::ALL
                .iter()
                .find(|(p, _)| *p == page)
                .map_or("", |(_, name)| name),
            _ => "",
        };
        let [x, top, width, height] = self.list();
        let middle = x + width / 2.0;
        draw.text(
            title,
            [(middle - draw.text_width(title) / 2.0).floor(), 14.0],
            WHITE,
            true,
        );
        let controls = self.controls(&|text| draw.text_width(text));
        let clip = [x - 1.0, top, width + 8.0, height];
        let over_list = within([x, top, width, height], mouse);
        let mut about: &[&str] = &[];
        for control in &controls {
            let listed = self.in_list(control);
            let clipped = listed && draw.push_clip(clip).is_ok();
            let hovered = within(control.rect, mouse) && (!listed || over_list);
            self.draw_control(draw, control, hovered);
            if clipped {
                let _ = draw.pop_clip();
            }
            if hovered && self.drag.is_none() {
                about = &control.about;
            }
        }
        if slack > 0.0 && matches!(self.view, View::Page(_)) && !self.fullscreen {
            let long = height * height / (height + slack);
            let at = top + (height - long) * self.scroll / slack;
            draw.fill([x + width + 3.0, top, 3.0, height], 0x8000_0000);
            draw.fill([x + width + 3.0, at, 3.0, long], GREY);
        }
        if self.view == View::Map && !self.fullscreen {
            if let Some(field) = self.fields.text_field_mut(self.search) {
                field.rect = [10.0, 7.0, w - 84.0, 18.0];
            }
            let _ = self.fields.draw(draw, host, mouse);
        }
        if !about.is_empty() {
            let mut lines = Vec::new();
            for (i, text) in about.iter().enumerate() {
                let colour = if i == 0 { "" } else { "§e" };
                lines.extend(
                    wrap(text, 200.0, &|t| draw.text_width(t))
                        .iter()
                        .map(|line| Text::literal(format!("{colour}{line}"))),
                );
            }
            let _ = draw.gui_tooltip(&lines, mouse);
        }
    }

    fn draw_control(&self, draw: &mut dyn DrawContext, control: &Control, hovered: bool) {
        let [x, y, width, height] = control.rect;
        if control.plain {
            draw.text(&control.label, [x, y], GREY, true);
            return;
        }
        let label = Text::literal(control.label.as_str());
        let Act::Slide(key) = control.act else {
            let _ = draw.widget_button(control.rect, &label, control.act != Act::Nothing, hovered);
            return;
        };
        let setting = &SETTINGS[key as usize].1;
        let _ = draw.widget_button(control.rect, &Text::literal(""), false, false);
        let part =
            setting.stop(self.settings.get(key)) as f32 / (setting.stops() - 1).max(1) as f32;
        let handle = [(x + (width - 8.0) * part).round(), y, 8.0, height];
        let lit = hovered || self.drag == Some(Drag::Slider(key));
        let _ = draw.widget_button(handle, &Text::literal(""), true, lit);
        let left = x + (width - draw.text_width(&control.label)) / 2.0;
        draw.text(
            &control.label,
            [left.floor(), y + (height - 8.0) / 2.0],
            WHITE,
            true,
        );
    }

    fn draw_picture(&mut self, draw: &mut dyn DrawContext) {
        let frame = self.frame();
        let [x, y, w, h] = frame;
        draw.fill(frame, 0x9000_0000);
        if self.view == View::Map {
            if let Some(map) = &mut self.map
                && draw.push_clip(frame).is_ok()
            {
                map.draw(draw);
                let _ = draw.pop_clip();
            }
        } else if let Some([pw, ph]) = self.picture {
            let whole = [0.0, 0.0, pw as f32, ph as f32];
            if !draw.sprite(PICTURE, whole, frame, None) {
                draw.text("No preview", [x + 6.0, y + 6.0], GREY, true);
            }
        }
        let mut lines = Vec::new();
        if self.view == View::Map {
            if self.travel.is_some() {
                self.draw_waypoints(draw);
            }
            if let Some((place, yaw)) = self.travel.as_ref().and_then(|t| t.here) {
                self.draw_player(draw, place, yaw);
                lines.push(format!("You are at {}", coordinates(place)));
            }
            if self.pinned {
                self.draw_pin(draw);
                let what = match &self.travel {
                    Some(travel) => travel.chosen.as_deref().unwrap_or("Selected"),
                    None => "Spawnpoint",
                };
                lines.push(format!("{what}: {}", coordinates(self.pin)));
            } else {
                lines.push("Click where you want to go".into());
            }
        }
        if self.travel.as_ref().is_some_and(|t| t.naming) {
            lines.push("Type a name for the waypoint at the top, then Save".into());
        } else if !self.note.is_empty() {
            lines.push(self.note.clone());
        }
        let done = match &self.map {
            Some(map) if self.view == View::Map => map.progress(),
            _ => self.painter.progress(),
        };
        if done < 100 {
            lines.push(match net::trouble(Duration::from_secs(4)) {
                Some(what) => format!("Waiting for map data. {what}"),
                None => format!("Downloading data… {done}%"),
            });
        }
        if draw.push_clip(frame).is_ok() {
            let lines: Vec<_> = lines
                .iter()
                .flat_map(|line| wrap(line, w - 12.0, &|t| draw.text_width(t)))
                .collect();
            for (i, line) in lines.iter().rev().enumerate() {
                let at = [x + 6.0, y + h - 13.0 - 10.0 * i as f32];
                draw.text(line, at, WHITE, true);
            }
            let _ = draw.pop_clip();
        }
    }
    fn draw_waypoints(&self, draw: &mut dyn DrawContext) {
        if draw.push_clip(self.frame()).is_err() {
            return;
        }
        for waypoint in waypoints::all() {
            for at @ [x, y] in self.on_map(waypoint.place) {
                waypoints::diamond(draw, at, waypoint.colour());
                draw.text(&waypoint.name, [x + 7.0, y - 4.0], WHITE, true);
            }
        }
        let _ = draw.pop_clip();
    }
    /// The waypoint under a point of the screen.
    fn waypoint_at(&self, [x, y]: [f32; 2]) -> Option<Waypoint> {
        let far = |w: &Waypoint| {
            let spots = self.on_map(w.place).into_iter();
            spots
                .map(|p| (p[0] - x).hypot(p[1] - y))
                .fold(f32::MAX, f32::min)
        };
        let near = waypoints::all().into_iter().map(|w| (far(&w), w));
        near.filter(|(far, _)| *far < 8.0)
            .min_by(|a, b| a.0.total_cmp(&b.0))
            .map(|(_, w)| w)
    }
    /// Ask for a new waypoint's name, or stop asking.
    fn name_it(&mut self, host: &dyn ClientHost, naming: bool) {
        let Some(travel) = &mut self.travel else {
            return;
        };
        travel.naming = naming;
        let name = match (naming, travel.found.is_empty()) {
            (false, _) => String::new(),
            (true, false) if self.pinned => travel.found.clone(),
            (true, _) => waypoints::next_name(),
        };
        if let Some(field) = self.fields.text_field_mut(self.search) {
            field.set_value(&name);
        }
        self.fields.set_focus(host, naming.then_some(self.search));
    }
    /// Keep the place that is selected, or else where the player is.
    fn keep(&mut self, host: &dyn ClientHost) {
        let name = self.fields.text_field(self.search).map(TextField::value);
        let name = name.unwrap_or_default().to_owned();
        let Some(travel) = &self.travel else { return };
        let (place, y) = if self.pinned {
            (self.pin, None)
        } else if let Some((place, _)) = travel.here {
            let at = host.local_player().and_then(|p| p.entity().position(host));
            (place, at.map(|[_, y, _]| y.floor() as i32))
        } else {
            return;
        };
        match waypoints::add(&name, place, y) {
            Ok(name) => {
                self.note = format!("Saved waypoint {name}");
                self.name_it(host, false);
                (self.pin, self.pinned) = (place, true);
                if let Some(travel) = &mut self.travel {
                    travel.chosen = Some(name);
                }
            }
            Err(why) => self.note = why.into(),
        }
    }
    fn on_map(&self, place: Place) -> Vec<[f32; 2]> {
        self.map.as_ref().map_or(Vec::new(), |m| m.spots(place))
    }
    fn draw_pin(&self, draw: &mut dyn DrawContext) {
        for [px, py] in self.on_map(self.pin) {
            draw.fill([px - 4.0, py - 1.0, 9.0, 3.0], 0xff00_0000);
            draw.fill([px - 1.0, py - 4.0, 3.0, 9.0], 0xff00_0000);
            draw.fill([px - 3.0, py, 7.0, 1.0], 0xffff_4040);
            draw.fill([px, py - 3.0, 1.0, 7.0], 0xffff_4040);
        }
    }
    /// A blue dot, with a tail of dots the way they look.
    fn draw_player(&self, draw: &mut dyn DrawContext, place: Place, yaw: f32) {
        let (sin, cos) = yaw.to_radians().sin_cos();
        for [px, py] in self.on_map(place) {
            for far in [5.0, 7.0, 9.0] {
                let at = [(px - sin * far).round(), (py + cos * far).round()];
                draw.fill([at[0] - 1.0, at[1] - 1.0, 3.0, 3.0], WHITE);
            }
            draw.fill([px - 4.0, py - 3.0, 9.0, 7.0], WHITE);
            draw.fill([px - 3.0, py - 4.0, 7.0, 9.0], WHITE);
            draw.fill([px - 3.0, py - 3.0, 7.0, 7.0], 0xff20_78ff);
        }
    }

    fn slide(&mut self, key: Key, x: f32) {
        let [left, _, width, _] = self.list();
        let setting = &SETTINGS[key as usize].1;
        let part = ((x - left - 4.0) / (width - 8.0)).clamp(0.0, 1.0);
        let stop = (part * (setting.stops() - 1) as f32).round() as usize;
        self.settings.set(key, setting.at(stop));
    }
    /// Move a slider by one place.
    fn nudge(&mut self, key: Key, up: bool) {
        let setting = &SETTINGS[key as usize].1;
        let stop = setting.stop(self.settings.get(key));
        let stop = if up { stop + 1 } else { stop.saturating_sub(1) };
        self.settings.set(key, setting.at(stop));
    }
    fn look_up(&mut self) {
        let name = self.fields.text_field(self.search).map(TextField::value);
        let Some(name) = name.map(str::trim).filter(|name| !name.is_empty()) else {
            return;
        };
        let (name, found) = (name.to_owned(), Found::default());
        self.note = format!("Looking for {name}…");
        self.found = Some(found.clone());
        std::thread::spawn(move || {
            let answer = live::find(&name);
            *lock(&found) = Some(answer);
        });
    }

    fn act(&mut self, act: Act, host: &dyn ClientHost, x: f32) {
        if !matches!(act, Act::Delete(_) | Act::Unmark) {
            self.sure = None;
        }
        match act {
            Act::Open(view) => self.open(view),
            Act::Slide(key) => {
                (self.drag, self.slider) = (Some(Drag::Slider(key)), Some(key));
                self.slide(key, x);
            }
            Act::Flip(key) => {
                let value = if self.settings.on(key) { 0.0 } else { 1.0 };
                self.settings.set(key, value);
            }
            Act::Fullscreen => self.fullscreen = !self.fullscreen,
            Act::Defaults(page) => {
                for (key, setting) in SETTINGS.iter().filter(|(_, s)| s.page == page) {
                    self.settings.set(*key, setting.default);
                }
            }
            Act::Delete(which) if self.sure == Some(which) => {
                self.sure = None;
                self.measure(Some(which));
            }
            Act::Delete(which) => self.sure = Some(which),
            Act::Link(url) => {
                host.open_url(url);
            }
            Act::Search => self.look_up(),
            Act::Mark => self.name_it(host, true),
            Act::Keep => self.keep(host),
            Act::Unmark if self.sure.is_none() => self.sure = Some(0),
            Act::Unmark => {
                self.sure = None;
                let chosen = self.travel.as_mut().and_then(|t| t.chosen.take());
                if let Some(name) = chosen.and_then(|name| waypoints::remove(&name)) {
                    self.note = format!("Deleted waypoint {name}");
                    self.pinned = false;
                }
            }
            Act::Go | Act::Close => {
                if let Some(travel) = &mut self.travel {
                    travel.leave = Some(act == Act::Go);
                }
            }
            Act::Home => {
                if let Some((place, _)) = self.travel.as_ref().and_then(|t| t.here) {
                    if let Some(map) = &mut self.map {
                        map.look_at(place, 5.0);
                    }
                }
            }
            Act::Nothing => {}
        }
    }
}

/// The game's own two buttons.
fn foot(size: [f32; 2]) -> [Rect; 2] {
    let ([w, h], width) = (size, 150.0);
    [
        [w / 2.0 - 155.0, h - 28.0, width, 20.0],
        [w / 2.0 + 5.0, h - 28.0, width, 20.0],
    ]
}

/// Whether the mod's own screen is open, or else Customize.
fn shown(host: &dyn ClientHost) -> Option<bool> {
    if host.mod_screen() == Some(MOD) {
        return Some(true);
    }
    (host.preset_editor()?.screen == SCREEN).then_some(false)
}

/// Whether the map over the world is open.
pub fn map_is_open(host: &dyn ClientHost) -> bool {
    shown(host) == Some(true)
}

fn click(host: &dyn ClientHost) {
    host.play_local_sound(&SoundPlay::ui("minecraft:ui.button.click"), 0);
}

#[derive(Default)]
pub struct Menu {
    editor: Mutex<Option<Editor>>,
    /// How wide the texts of the Data Sources are drawn. The input hooks have nothing to measure
    /// with, and where the lines break decides where the links are.
    widths: Mutex<Vec<(String, f32)>>,
}

impl Menu {
    /// Run `f` on the open editor, and hand the game any setting it changed.
    fn with<T>(&self, host: &dyn ClientHost, f: impl FnOnce(&mut Editor) -> T) -> Option<T> {
        let own = shown(host)?;
        let mut slot = lock(&self.editor);
        let editor = slot.as_mut().filter(|e| e.travel.is_some() == own)?;
        let before = editor.settings;
        let result = f(editor);
        if editor.settings != before {
            let mut dimensions = host.preset_editor_dimensions()?;
            let written = overworld(&mut dimensions).is_some_and(|s| editor.settings.write(s));
            if !written || !host.set_preset_editor_dimensions(dimensions) {
                editor.settings = before;
                editor.note = "Horizon refused this setting".into();
            }
        }
        Some(result)
    }
    /// The widths of texts, as last drawn.
    fn width(&self, text: &str) -> f32 {
        let known = lock(&self.widths);
        known
            .iter()
            .find(|(t, _)| t == text)
            .map_or(text.chars().count() as f32 * 6.0, |(_, w)| *w)
    }

    /// Once a frame: open and close with the game's screen, and hand over the newest picture.
    pub fn frame(&self, host: &mut dyn ClientHost) {
        self.open_map(host);
        let shown = shown(host);
        let mut slot = lock(&self.editor);
        let id = Identifier::parse(PICTURE).ok();
        if slot.as_ref().map(|e| e.travel.is_some()) != shown {
            if let Some(editor) = slot.take() {
                // Its downloads may be waiting for a service that doesn't answer. A world that
                // is being played goes on with its own.
                if editor.travel.is_none() {
                    net::set_closing(true);
                }
                if let Some(map) = editor.map {
                    map.close(host);
                }
                if let (Some(id), Some(_)) = (&id, editor.picture) {
                    let _ = host.free_dynamic_texture(id);
                }
            }
        }
        // Its own map is made when it opens.
        if shown != Some(false) && slot.is_none() {
            return;
        }
        if slot.is_none() {
            // The last world's end stopped all downloads.
            net::set_closing(false);
            let dimensions = host.preset_editor_dimensions();
            let settings = dimensions
                .and_then(|mut d| overworld(&mut d).and_then(|stem| Settings::read(stem)));
            *slot = Some(Editor::new(
                settings.unwrap_or_else(|| Settings::preset("earth")),
            ));
        }
        let Some(editor) = slot.as_mut() else { return };
        editor.look(&*host);
        if let Some(go) = editor.travel.as_mut().and_then(|t| t.leave.take()) {
            let pin = editor.pin;
            let chosen = editor.travel.as_mut().and_then(|t| t.chosen.take());
            drop(slot);
            host.mod_screen_close(MOD);
            if go {
                let line = match chosen {
                    Some(name) => format!("/tellus waypoint go {name}"),
                    None => format!("/tellus goto {:.6} {:.6}", pin.lat(), pin.lon()),
                };
                if let Err(why) = host.send_chat(&line) {
                    let _ = host.chat_line(Text::literal(why));
                }
            }
            return;
        }
        if editor.view != View::Map
            && let Some(map) = editor.map.take()
        {
            map.close(host);
        }
        let frame = editor.frame();
        if let Some(map) = &mut editor.map {
            if editor.size[0] > 0.0 {
                map.frame(host, frame);
            }
        } else if editor.size[0] > 0.0 {
            // Sharp enough to look like blocks, small enough to turn smoothly.
            let gui = host.gui_scale().unwrap_or(2).clamp(1, 3) as f32;
            editor.want(gui.min(1400.0 / editor.frame()[2].max(1.0)));
        }
        if let (Some(id), Some(picture)) = (id, editor.painter.take()) {
            let size @ [w, h] = [picture.width, picture.height];
            let sent = match editor.picture {
                Some(_) => host.update_dynamic_texture(&id, w, h, &picture.rgba),
                None => host.create_dynamic_texture(&id, w, h, &picture.rgba),
            };
            if sent.is_ok() {
                editor.picture = Some(size);
            }
        }
        let answer = editor.found.as_ref().and_then(|found| lock(found).take());
        if let Some(answer) = answer {
            editor.found = None;
            match answer {
                Ok(Some((name, lat, lon))) => {
                    editor.pin = Place::from_lat_lon(lat, lon);
                    editor.pinned = true;
                    if let Some(map) = &mut editor.map {
                        map.look_at(editor.pin, 9.0);
                    }
                    if let Some(travel) = &mut editor.travel {
                        // The place itself, without its county and country.
                        travel.found = name.split(',').next().unwrap_or_default().to_owned();
                        travel.chosen = None;
                    }
                    editor.note = format!("{name} (© OpenStreetMap contributors)");
                }
                Ok(None) => editor.note = "Found no such place".into(),
                Err(why) => editor.note = format!("The search service didn't answer: {why}"),
            }
        }
    }

    /// Open the map that `/tellus map` asked for, once the chat is gone.
    fn open_map(&self, host: &mut dyn ClientHost) {
        let mine = |ask: &mut Ask| Some(ask.player.uuid()) == host.local_player().map(|p| p.uuid());
        let Some(ask) = lock(&ASKED).take_if(mine) else {
            return;
        };
        if host.mod_screen_open(MOD) {
            let mut slot = lock(&self.editor);
            if slot.as_ref().is_none_or(|e| e.travel.is_none()) {
                *slot = Some(Editor::travel(ask.metres, ask.may_go));
            }
        } else if lock(&ASKED).is_none() {
            self::ask(ask);
        }
    }

    pub fn draw(
        &self,
        host: &dyn ClientHost,
        screen: &str,
        mouse: [f32; 2],
        draw: &mut dyn DrawContext,
    ) {
        if screen != EDITOR && screen != OWN {
            return;
        }
        self.with(host, |editor| {
            editor.draw(draw, host, mouse);
            if editor.view == View::Page(Page::Sources) {
                let mut known = lock(&self.widths);
                if known.is_empty() {
                    let words = SOURCES.iter().flat_map(|(_, text, _)| {
                        let words: Vec<_> = text.split_whitespace().collect();
                        (0..words.len())
                            .flat_map(|a| (a + 1..=words.len()).map(move |b| (a, b)))
                            .map(|(a, b)| words[a..b].join(" "))
                            .collect::<Vec<_>>()
                    });
                    *known = words.map(|t| (t.clone(), draw.text_width(&t))).collect();
                }
            }
        });
    }

    pub fn pressed(
        &self,
        host: &dyn ClientHost,
        at: [f32; 2],
        button: i32,
        modifiers: u32,
    ) -> Flow {
        let took = self.with(host, |editor| {
            if button != 0 {
                return false;
            }
            let foot = foot(editor.size)
                .into_iter()
                .filter(|_| editor.travel.is_none());
            for (rect, keep) in foot.zip([true, false]) {
                if within(rect, at) {
                    let left = editor.back(keep);
                    if left {
                        click(host);
                    }
                    return left;
                }
            }
            if editor.view == View::Map && !editor.fullscreen {
                let outcome = editor.fields.mouse_pressed(host, at, button, modifiers);
                if outcome.handled() {
                    return true;
                }
            }
            if let Some(control) = editor.hit(at, &|t| self.width(t)) {
                if control.act != Act::Nothing {
                    click(host);
                    editor.act(control.act, host, at[0]);
                }
                return true;
            }
            if within(editor.frame(), at) {
                editor.drag = Some(match &editor.map {
                    Some(map) if editor.view == View::Map => Drag::Map(at, map.under(at), false),
                    _ => Drag::Camera(at),
                });
                return true;
            }
            false
        });
        cancel(took)
    }
    pub fn dragged(&self, host: &dyn ClientHost, at: [f32; 2], button: i32) -> Flow {
        let took = self.with(host, |editor| {
            match editor.drag {
                Some(Drag::Slider(key)) => editor.slide(key, at[0]),
                Some(Drag::Camera(from)) => {
                    let camera = &mut editor.camera;
                    camera.yaw -= (at[0] - from[0]) * 0.012;
                    camera.pitch = (camera.pitch + (at[1] - from[1]) * 0.01).clamp(0.12, 1.5);
                    editor.drag = Some(Drag::Camera(at));
                }
                Some(Drag::Map(from, place, moved)) => {
                    // A hand is never quite still while it clicks.
                    let far = (at[0] - from[0]).hypot(at[1] - from[1]);
                    if (moved || far > 3.0)
                        && let Some(map) = &mut editor.map
                    {
                        map.drag(place, at);
                        editor.drag = Some(Drag::Map(from, place, true));
                    }
                }
                None => return editor.fields.mouse_dragged(host, at, button).handled(),
            }
            true
        });
        cancel(took)
    }
    pub fn released(&self, host: &dyn ClientHost, button: i32) -> Flow {
        let took = self.with(host, |editor| {
            if let Some(Drag::Map(_, place, false)) = editor.drag {
                editor.pin = Place::from_lat_lon(place.lat().clamp(-85.0, 85.0), place.lon());
                editor.pinned = true;
                editor.note.clear();
                editor.sure = None;
                let from = editor.drag.and_then(|drag| match drag {
                    Drag::Map(from, ..) => Some(from),
                    _ => None,
                });
                let chosen = from
                    .filter(|_| editor.travel.is_some())
                    .and_then(|from| editor.waypoint_at(from));
                if let Some(waypoint) = &chosen {
                    editor.pin = waypoint.place;
                }
                if let Some(travel) = &mut editor.travel {
                    travel.chosen = chosen.map(|w| w.name);
                    travel.found.clear();
                }
            }
            editor.drag.take().is_some() || editor.fields.mouse_released(button).handled()
        });
        cancel(took)
    }
    pub fn scrolled(&self, host: &dyn ClientHost, at: [f32; 2], by: f64) -> Flow {
        let took = self.with(host, |editor| {
            if within(editor.frame(), at) {
                if let Some(map) = &mut editor.map {
                    map.zoom(at, by);
                } else {
                    let zoom = editor.camera.zoom * (by as f32 * 0.15).exp();
                    editor.camera.zoom = zoom.clamp(0.7, 6.0);
                }
            } else {
                // Drawing brings it back when this is too far.
                editor.scroll = (editor.scroll - by as f32 * ROW).max(0.0);
            }
            true
        });
        cancel(took)
    }
    pub fn key(&self, host: &dyn ClientHost, key: &str, modifiers: u32) -> Flow {
        let took = self.with(host, |editor| {
            let naming = editor.travel.as_ref().is_some_and(|t| t.naming);
            if key == "key.keyboard.escape" && naming {
                editor.name_it(host, false);
                return true;
            }
            if key == "key.keyboard.escape" {
                // The game closes the mod's own screen itself.
                return editor.travel.is_none() && editor.back(true);
            }
            if editor.view == View::Map && !editor.fullscreen {
                let typing = editor.fields.focused().is_some();
                if typing && matches!(key, "key.keyboard.enter" | "key.keyboard.keypad.enter") {
                    if naming {
                        editor.keep(host);
                    } else {
                        editor.look_up();
                    }
                    return true;
                }
                return typing
                    && !matches!(
                        editor.fields.key_pressed(host, key, modifiers),
                        Outcome::Ignored
                    );
            }
            let up = match key {
                "key.keyboard.left" => false,
                "key.keyboard.right" => true,
                _ => return false,
            };
            let Some(slider) = editor.slider else {
                return false;
            };
            editor.nudge(slider, up);
            true
        });
        cancel(took)
    }
    pub fn typed(&self, host: &dyn ClientHost, c: char) -> Flow {
        let took = self.with(host, |editor| {
            editor.view == View::Map && editor.fields.char_typed(host, c).handled()
        });
        cancel(took)
    }
}

fn cancel(took: Option<bool>) -> Flow {
    if took == Some(true) {
        Flow::Cancel
    } else {
        Flow::Continue
    }
}
