//! `/tellus`, and the live clock and weather, on the server thread. Anything that may download
//! runs on a thread of its own and is picked up by a later tick.
use crate::{
    climate::{self, cover},
    generator::{self, Report, World},
    geo::Place,
    live::{self, Weather},
    menu,
    net::{self, lock},
    overture,
    settings::Key,
    waypoints,
};
use mod_api::{
    Command, CommandArgumentValue as Value, CommandInvocation, CommandSource, Flow, LevelRef,
    PermissionLevel, PlayerRef, ServerHost, Text,
    text::{TextClick, TextHover, TextStyle},
};
use std::{
    fs,
    path::PathBuf,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

const GAMEMASTER: u8 = 2;
const TIME: &str = "enable_realtime_time";
const WEATHER: &str = "enable_realtime_weather";
const WEATHER_AGE: Duration = Duration::from_secs(15 * 60);
const SECOND: u64 = 20;

pub fn usages() -> [Command; 12] {
    [
        Command::new("tellus where"),
        Command::new("tellus map"),
        Command::new("tellus waypoint list"),
        Command::new("tellus waypoint add <name:text>"),
        Command::new("tellus waypoint remove <name:text>"),
        Command::new("tellus waypoint show <on:boolean>"),
        Command::op("tellus waypoint go <name:text>", GAMEMASTER),
        Command::new("tellus weather"),
        Command::op(
            "tellus goto <latitude:number> <longitude:number>",
            GAMEMASTER,
        ),
        Command::op("tellus find <place:text>", GAMEMASTER),
        Command::op(
            "tellus config weather enable_realtime_time <on:boolean>",
            GAMEMASTER,
        ),
        Command::op(
            "tellus config weather enable_realtime_weather <on:boolean>",
            GAMEMASTER,
        ),
    ]
}

/// What a thread found out, for the player who asked.
enum Answer {
    Say(String),
    /// A place, with its numbers to copy.
    Here(String, Place),
    Go(Box<Report>, String),
}
type Job = Arc<Mutex<Option<Answer>>>;

/// The live weather, and where and when it was asked for.
struct Sky {
    place: Place,
    asked: Instant,
    answer: Arc<Mutex<Option<Weather>>>,
}

#[derive(Default)]
struct State {
    ticks: u64,
    jobs: Vec<(PlayerRef, String, Job)>,
    time: bool,
    weather: bool,
    sky: Option<Sky>,
}

#[derive(Default)]
pub struct Server(Mutex<State>);

/// Where a world keeps what the commands changed since it was made.
fn settings_file(host: &dyn ServerHost) -> Option<PathBuf> {
    Some(host.world_dir()?.join("data").join("tellus.txt"))
}

/// The Tellus level a player is in, its world, and where on Earth they stand.
fn standing(host: &dyn ServerHost, player: PlayerRef) -> Option<(LevelRef, Arc<World>, Place)> {
    let level = player.level(host)?;
    let generator = level.generator_type(host)?.to_string();
    let world = generator::world().filter(|_| generator.starts_with("tellus:"))?;
    let [x, _, z] = player.entity().position(host)?;
    let place = Place::from_block(x, z, world.scale.metres);
    Some((level, world, place))
}

fn coordinates(place: Place) -> String {
    let (lat, lon) = (place.lat(), place.lon());
    format!(
        "{:.4}° {}, {:.4}° {}",
        lat.abs(),
        if lat < 0.0 { 'S' } else { 'N' },
        lon.abs(),
        if lon < 0.0 { 'W' } else { 'E' }
    )
}

/// A place's numbers as `/tellus goto` and online maps take them, which a click copies.
fn copyable(place: Place) -> Text {
    let numbers = format!("{:.6} {:.6}", place.lat(), place.lon());
    let mut style = TextStyle::default();
    style.color = Some("green".into());
    style.click = Some(TextClick::CopyToClipboard(numbers.clone()));
    style.hover = Some(TextHover::Text(Box::new(Text::translate(
        "chat.copy.click",
        Vec::new(),
    ))));
    style.insertion = Some(numbers);
    Text::literal("[Copy location]").with_style(style)
}

fn describe(report: &Report) -> String {
    let climate = match climate::code(report.climate) {
        "NONE" => String::new(),
        code => format!(", climate {code}"),
    };
    format!(
        "{}: {:.0} m, {}{climate} ({})",
        coordinates(report.place),
        report.metres,
        cover::name(report.cover),
        report.biome.trim_start_matches("minecraft:"),
    )
}

fn fail(host: &mut dyn ServerHost, line: &str) -> Flow {
    let _ = host.commands().failure(Text::literal(line));
    Flow::Cancel
}
fn say(host: &mut dyn ServerHost, line: String) -> Flow {
    let _ = host.commands().feedback(Text::literal(line));
    Flow::Cancel
}

/// The waypoints, each with a click to go there.
fn list(host: &mut dyn ServerHost) -> Flow {
    let all = waypoints::all();
    if all.is_empty() {
        return say(
            host,
            "No waypoints yet. Add one with /tellus waypoint add <name>, or on /tellus map".into(),
        );
    }
    for waypoint in all {
        let mut style = TextStyle::default();
        style.color = Some(format!("#{:06x}", waypoint.colour() & 0x00ff_ffff));
        let go = format!("/tellus waypoint go {}", waypoint.name);
        style.hover = Some(TextHover::Text(Box::new(Text::literal(go.as_str()))));
        style.click = Some(TextClick::SuggestCommand(go));
        let name = Text::literal(waypoint.name.as_str()).with_style(style);
        let line = Text::literal("").append(name);
        let _ = host
            .commands()
            .feedback(line.append(Text::literal(format!("  {}", coordinates(waypoint.place)))));
    }
    Flow::Cancel
}

impl Server {
    /// A world opens: forget the last one.
    pub fn reset(&self) {
        *lock(&self.0) = State::default();
    }
    /// The world's folder is known: its own settings, then what the commands changed since.
    pub fn open(&self, host: &dyn ServerHost) {
        let Some(world) = host.world_dir().and_then(|dir| generator::open(&dir)) else {
            return;
        };
        let text = settings_file(host).and_then(|file| fs::read_to_string(file).ok());
        let changed = |name: &str| {
            let line = text.as_ref()?.lines().find_map(|line| {
                line.trim()
                    .strip_prefix(name)
                    .and_then(|rest| rest.strip_prefix('='))
            })?;
            line.parse::<bool>().ok()
        };
        if let Some(dir) = host.world_dir() {
            waypoints::open(&dir);
        }
        let mut state = lock(&self.0);
        state.time = changed(TIME).unwrap_or(world.settings.on(Key::LiveTime));
        state.weather = changed(WEATHER).unwrap_or(world.settings.on(Key::LiveWeather));
    }

    /// Work something out on a thread; the answer reaches the player on a later tick.
    fn ask(&self, player: PlayerRef, level: &str, work: impl FnOnce() -> Answer + Send + 'static) {
        let job = Job::default();
        lock(&self.0)
            .jobs
            .push((player, level.to_owned(), job.clone()));
        std::thread::spawn(move || {
            let answer = work();
            *lock(&job) = Some(answer);
        });
    }

    pub fn run(
        &self,
        host: &mut dyn ServerHost,
        source: &CommandSource,
        command: &CommandInvocation,
    ) -> Flow {
        let words: Vec<&str> = command.literals.iter().map(String::as_str).collect();
        if words.first() != Some(&"tellus") {
            return Flow::Continue;
        }
        if let ["tellus", "config", "weather", name] = words[..] {
            let Some(&Value::Boolean(on)) = command.argument("on") else {
                return Flow::Continue;
            };
            let text = {
                let mut state = lock(&self.0);
                match name {
                    TIME => state.time = on,
                    _ => (state.weather, state.sky) = (on, None),
                }
                format!("{TIME}={}\n{WEATHER}={}\n", state.time, state.weather)
            };
            let kept = settings_file(host).is_some_and(|file| fs::write(file, text).is_ok());
            let note = if kept {
                ""
            } else {
                " (until the game closes: the setting couldn't be saved)"
            };
            return say(host, format!("{name} is now {on}{note}"));
        }
        let CommandSource::Player { player, permission } = source else {
            return fail(host, "Only a player can use this command");
        };
        let player = *player;
        let Some((level, world, here)) = standing(host, player) else {
            return fail(host, "This isn't a Tellus world");
        };
        if words[1..] == ["map"] {
            menu::ask(menu::Ask {
                player,
                metres: world.scale.metres,
                may_go: *permission >= PermissionLevel::Gamemasters,
                at: Instant::now(),
            });
            return Flow::Cancel;
        }
        if let ["waypoint", what] = words[1..] {
            let name = match command.argument("name") {
                Some(Value::String(name)) => name.as_str(),
                _ => "",
            };
            let unknown = format!("There is no waypoint called {name}");
            match what {
                "list" => return list(host),
                "show" => {
                    let on = command.argument("on") != Some(&Value::Boolean(false));
                    waypoints::show(on);
                    let how = if on { "shown" } else { "hidden" };
                    return say(host, format!("Waypoints are {how} in the world"));
                }
                "add" => {
                    let y = player
                        .entity()
                        .position(host)
                        .map(|[_, y, _]| y.floor() as i32);
                    return match waypoints::add(name, here, y) {
                        Ok(name) => say(host, format!("Saved waypoint {name}")),
                        Err(why) => fail(host, why),
                    };
                }
                "remove" => {
                    return match waypoints::remove(name) {
                        Some(name) => say(host, format!("Removed waypoint {name}")),
                        None => fail(host, &unknown),
                    };
                }
                _ if waypoints::find(name).is_none() => return fail(host, &unknown),
                // Going there needs the map, like any other place.
                _ => {}
            }
        }
        if lock(&self.0).jobs.iter().any(|(who, ..)| *who == player) {
            return fail(host, "Still working on your last request");
        }
        let Some(level) = level.dimension().id(host).map(|id| id.to_string()) else {
            return Flow::Continue;
        };
        let closed = || Answer::Say("The world is closing".into());
        match (
            &words[1..],
            command.argument("latitude"),
            command.argument("longitude"),
            command.argument("place"),
        ) {
            (["where"], ..) => {
                self.ask(player, &level, move || {
                    generator::report(&world, here)
                        .map_or_else(|_| closed(), |r| Answer::Here(describe(&r), here))
                });
            }
            (["weather"], ..) => {
                self.ask(player, &level, move || {
                    let solar = (live::ticks_of_day(live::unix_time(), here.lon()) * 60 / 1000
                        + 360)
                        % 1440;
                    Answer::Say(match live::weather(here.lat(), here.lon()) {
                        Ok(now) => format!(
                            "{}: {:.1} °C, {}, {:02}:{:02} by the sun",
                            coordinates(here),
                            now.celsius,
                            match (now.thunder, now.rain) {
                                (true, _) => "thunderstorm",
                                (_, true) if now.celsius < 1.0 => "snow",
                                (_, true) => "rain",
                                _ => "dry",
                            },
                            solar / 60,
                            solar % 60,
                        ),
                        Err(why) => format!("The weather service didn't answer: {why}"),
                    })
                });
            }
            (["goto"], Some(&Value::Number(lat)), Some(&Value::Number(lon)), _) => {
                if !(-85.0..=85.0).contains(&lat) || !(-180.0..=180.0).contains(&lon) {
                    return fail(
                        host,
                        "Latitude goes from -85 to 85 and longitude from -180 to 180",
                    );
                }
                say(host, "Preparing the destination…".into());
                self.ask(player, &level, move || {
                    let place = Place::from_lat_lon(lat, lon);
                    generator::report(&world, place)
                        .map_or_else(|_| closed(), |r| Answer::Go(Box::new(r), String::new()))
                });
            }
            (["waypoint", "go"], ..) => {
                let Some(Value::String(name)) = command.argument("name") else {
                    return Flow::Continue;
                };
                let Some(waypoint) = waypoints::find(name) else {
                    return Flow::Cancel;
                };
                say(host, format!("Going to {}…", waypoint.name));
                self.ask(player, &level, move || {
                    let name = format!("{}: ", waypoint.name);
                    generator::report(&world, waypoint.place).map_or_else(
                        |_| closed(),
                        |mut r| {
                            // On the roof or the bridge where it was saved.
                            r.y = waypoint.y.unwrap_or(r.y).max(r.y);
                            Answer::Go(Box::new(r), name)
                        },
                    )
                });
            }
            (["find"], _, _, Some(Value::String(name))) => {
                let name = name.clone();
                say(host, format!("Looking for {name}…"));
                self.ask(player, &level, move || match live::find(&name) {
                    Ok(Some((full, lat, lon))) => {
                        generator::report(&world, Place::from_lat_lon(lat, lon)).map_or_else(
                            |_| closed(),
                            |r| {
                                Answer::Go(
                                    Box::new(r),
                                    format!("{full} (© OpenStreetMap contributors). "),
                                )
                            },
                        )
                    }
                    Ok(None) => Answer::Say(format!("Found no place called {name}")),
                    Err(why) => Answer::Say(format!("The search service didn't answer: {why}")),
                });
            }
            _ => return Flow::Continue,
        }
        Flow::Cancel
    }

    pub fn tick(&self, host: &mut dyn ServerHost) {
        // Taken out of the lock before any call into the game, which may call back into the mod.
        let (ticks, done, time, weather) = {
            let mut state = lock(&self.0);
            state.ticks += 1;
            let mut done = Vec::new();
            state.jobs.retain(|(player, level, job)| {
                let answer = lock(job).take();
                let waiting = answer.is_none();
                done.extend(answer.map(|answer| (*player, level.clone(), answer)));
                waiting
            });
            (state.ticks, done, state.time, state.weather)
        };
        for (player, level, answer) in done {
            let line = match answer {
                Answer::Say(line) => line,
                Answer::Here(line, place) => {
                    let _ = player.tell(host, Text::literal(line + " ").append(copyable(place)));
                    continue;
                }
                Answer::Go(report, name) => {
                    let Some((_, world, _)) = standing(host, player) else {
                        // They left the world meanwhile.
                        continue;
                    };
                    let [x, z] = report
                        .place
                        .block(world.scale.metres)
                        .map(|v| v.floor() + 0.5);
                    let to = [x, f64::from(report.y), z];
                    if player.entity().teleport_to_level(host, &level, to, None) {
                        name + &describe(&report)
                    } else {
                        "The game refused the teleport".into()
                    }
                }
            };
            let _ = player.tell(host, Text::literal(line));
        }
        if !ticks.is_multiple_of(SECOND) {
            return;
        }
        if let Some(player) = menu::unanswered() {
            let line = "The map only opens in your own world, not on someone else's";
            let _ = player.tell(host, Text::literal(line));
        }
        let players = host.players().server_players();
        if let Some(what) = net::trouble(Duration::from_secs(4)) {
            for player in &players {
                let line = format!("Tellus is waiting for map data. {what}");
                let _ = player.action_bar(host, Text::literal(line));
            }
        } else if let Some(why) = overture::gone() {
            for player in &players {
                let line = format!("New chunks have no buildings and roads. {why}");
                let _ = player.action_bar(host, Text::literal(line));
            }
        }
        // One world has one sky: it follows the first player in it.
        let first = players.iter().find_map(|player| standing(host, *player));
        let Some((level, _, here)) = first else {
            return;
        };
        if time && let Some(clock) = level.clock_time(host) {
            let now = live::nearest_clock(clock, live::ticks_of_day(live::unix_time(), here.lon()));
            // The world's own clock runs 72 times too fast, so it is put back every second.
            level.set_clock_time(host, now);
        }
        if weather && let Some(sky) = self.sky(here) {
            let hold = 60 * SECOND as i32;
            let clear = if sky.rain { 0 } else { hold };
            level.set_weather(host, clear, hold, sky.rain, sky.thunder);
        }
    }

    /// The weather here, asked for again every quarter of an hour or half a degree.
    fn sky(&self, here: Place) -> Option<Weather> {
        let mut state = lock(&self.0);
        let fresh = state.sky.as_ref().is_some_and(|sky| {
            sky.asked.elapsed() < WEATHER_AGE
                && (sky.place.lat() - here.lat()).abs() < 0.5
                && (sky.place.lon() - here.lon()).abs() < 0.5
        });
        if !fresh {
            let answer = Arc::new(Mutex::new(None));
            state.sky = Some(Sky {
                place: here,
                asked: Instant::now(),
                answer: answer.clone(),
            });
            std::thread::spawn(move || {
                // No answer leaves the weather alone until the next time.
                if let Ok(now) = live::weather(here.lat(), here.lon()) {
                    *lock(&answer) = Some(now);
                }
            });
        }
        state.sky.as_ref().and_then(|sky| *lock(&sky.answer))
    }
}
