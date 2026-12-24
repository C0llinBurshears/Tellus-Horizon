//! Overture Maps' buildings and roads, in the tiles that Overture puts out with every release.
//!
//! Overture keeps only its last releases and promises nothing about the tiles, so the newest is
//! looked up, and if they are gone or of a new kind the world goes on without them.
use crate::{
    net::{self, Closing, Lru, Reply, lock},
    tiles::{self, Directory, Feature, Found, HEADER, Header},
};
use std::sync::{Arc, Mutex, OnceLock};

const BUCKET: &str = "https://overturemaps-extras-us-west-2.s3.us-west-2.amazonaws.com";
pub const ZOOM: u8 = 14;
/// The start of a file: its header and its first directory, by the format's own rule.
const START: u64 = 16_384;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Theme {
    Buildings,
    Transportation,
    /// What lies on the ground: car parks, runways, sports pitches, single trees.
    Base,
}
impl Theme {
    fn name(self) -> &'static str {
        match self {
            Self::Buildings => "buildings",
            Self::Transportation => "transportation",
            Self::Base => "base",
        }
    }
    /// The finest tiles there are; coarser ones are bigger.
    pub fn zoom(self) -> u8 {
        if self == Self::Base { ZOOM - 1 } else { ZOOM }
    }
    fn layers(self) -> &'static [&'static str] {
        match self {
            Self::Buildings => &["building", "building_part"],
            Self::Transportation => &["segment", "connector"],
            Self::Base => &["infrastructure", "land_use", "land"],
        }
    }
    pub fn tags(self) -> &'static [&'static str] {
        match self {
            Self::Buildings => &[
                "id",
                "building_id",
                "subtype",
                "class",
                "height",
                "num_floors",
                "min_height",
                "min_floor",
                "has_parts",
                "is_underground",
                "level",
                "roof_shape",
                "roof_height",
                "roof_color",
                "roof_material",
                "facade_color",
                "facade_material",
            ],
            Self::Transportation => &[
                "id",
                "subtype",
                "class",
                "subclass",
                "connectors",
                "road_flags",
                "rail_flags",
                "road_surface",
                "width_rules",
                "level_rules",
                "access_restrictions",
            ],
            Self::Base => &["class", "level"],
        }
    }
}

pub type Layered = Arc<Vec<(String, Feature)>>;

/// Where the features of a tile come from; the tests have a town of their own.
pub trait Source: Send + Sync {
    /// Empty where nothing is mapped.
    fn features(&self, theme: Theme, x: u32, y: u32) -> Result<Layered, Closing>;
}

pub struct Overture {
    /// The newest release, once it is known.
    release: Mutex<Option<Arc<str>>>,
    files: Lru<(Arc<str>, Theme), (Header, Arc<Directory>)>,
    leaves: Lru<(Arc<str>, Theme, u64), Arc<Directory>>,
    tiles: Lru<(Theme, u32, u32), Layered>,
}

/// Why there is no tile: try again, or never mind.
enum Trouble {
    Passing(String),
    Lasting(String),
}
impl From<String> for Trouble {
    fn from(why: String) -> Self {
        Self::Passing(why)
    }
}

static GONE: Mutex<Option<String>> = Mutex::new(None);
/// What is wrong with the map of towns, if it can't be used at all.
pub fn gone() -> Option<String> {
    lock(&GONE).clone()
}

/// The newest of a bucket's `tiles/2026-12-16.0/` folders.
fn newest(listing: &str) -> Option<&str> {
    let folders = listing.split("<Prefix>tiles/").skip(1);
    folders
        .filter_map(|rest| rest.split_once("/</Prefix>"))
        .map(|(name, _)| name)
        .filter(|name| {
            let date = |c: char| c.is_ascii_digit() || matches!(c, '-' | '.');
            !name.is_empty() && name.chars().all(date)
        })
        .max()
}

impl Overture {
    pub fn shared() -> &'static Self {
        static ONE: OnceLock<Overture> = OnceLock::new();
        ONE.get_or_init(|| Self {
            release: Mutex::new(None),
            files: Lru::new(4),
            leaves: Lru::new(64),
            tiles: Lru::new(24),
        })
    }

    fn release(&self) -> Result<Arc<str>, Trouble> {
        let mut known = lock(&self.release);
        if let Some(release) = &*known {
            return Ok(release.clone());
        }
        let url = format!("{BUCKET}/?list-type=2&delimiter=/&prefix=tiles/");
        let Reply::Found(listing) = net::get(&url, None)? else {
            return Err(Trouble::Lasting("Overture's list of maps is gone".into()));
        };
        let listing = String::from_utf8_lossy(&listing);
        let release: Arc<str> = newest(&listing)
            .ok_or_else(|| Trouble::Lasting("Overture lists no maps".into()))?
            .into();
        *known = Some(release.clone());
        Ok(release)
    }

    fn range(&self, release: &str, theme: Theme, at: u64, len: u64) -> Result<Vec<u8>, Trouble> {
        let url = format!("{BUCKET}/tiles/{release}/{}.pmtiles", theme.name());
        match net::get(&url, Some((at, len)))? {
            Reply::Found(bytes) => Ok(bytes),
            // The release was taken down while the game ran: look for the one after it.
            Reply::Missing | Reply::Forbidden => {
                let mut known = lock(&self.release);
                if known.as_deref() == Some(release) {
                    *known = None;
                }
                Err(Trouble::Lasting(format!(
                    "Overture's {} map is gone",
                    theme.name()
                )))
            }
        }
    }

    /// The packed bytes of a tile; empty where there is none.
    fn fetch(&self, theme: Theme, x: u32, y: u32) -> Result<Vec<u8>, Trouble> {
        let release = self.release()?;
        let file = (release.clone(), theme);
        let (header, root) = self.files.get(&file, || {
            let start = self.range(&release, theme, 0, START)?;
            let header = Header::read(&start).map_err(Trouble::Lasting)?;
            if header.zoom != theme.zoom() {
                return Err(Trouble::Lasting("Overture changed its maps".into()));
            }
            let (at, len) = header.root;
            let root = match start.get(at as usize..(at.saturating_add(len)) as usize) {
                Some(root) if at >= HEADER as u64 => root.to_vec(),
                _ => self.range(&release, theme, at, len.max(1))?,
            };
            let root = Directory::read(&root).map_err(Trouble::Lasting)?;
            Ok::<_, Trouble>((header, Arc::new(root)))
        })?;
        let id = tiles::number(theme.zoom(), x, y);
        let mut found = root.find(id);
        // The format allows a few levels of directories.
        for _ in 0..4 {
            let Found::Directory(at, len) = found else {
                break;
            };
            let leaf = (release.clone(), theme, at);
            let directory = self.leaves.get(&leaf, || {
                let bytes = self.range(&release, theme, header.leaves + at, len.max(1))?;
                let directory = Directory::read(&bytes).map_err(Trouble::Passing)?;
                Ok::<_, Trouble>(Arc::new(directory))
            })?;
            found = directory.find(id);
        }
        match found {
            Found::Tile(at, len) if len > 0 => {
                let bytes = self.range(&release, theme, header.tiles + at, len)?;
                if bytes.len() as u64 == len {
                    Ok(bytes)
                } else {
                    Err(Trouble::Passing("a town's map ended too soon".into()))
                }
            }
            _ => Ok(Vec::new()),
        }
    }
}

fn decode(theme: Theme, packed: &[u8]) -> Result<Vec<(String, Feature)>, String> {
    let raw = tiles::gunzip(packed)?;
    tiles::features(&raw, theme.layers(), theme.tags())
}

impl Source for &'static Overture {
    fn features(&self, theme: Theme, x: u32, y: u32) -> Result<Layered, Closing> {
        self.tiles.get(&(theme, x, y), || {
            let path = format!("overture/{}/{x}/{y}.mvt.gz", theme.name());
            let mut refused = 0;
            net::persist("overture", || {
                let mut lasting = None;
                let stored = net::cached(&path, || match self.fetch(theme, x, y) {
                    Ok(bytes) => Ok((!bytes.is_empty()).then_some(bytes)),
                    Err(Trouble::Passing(why)) => Err(why),
                    Err(Trouble::Lasting(why)) => {
                        lasting = Some(why.clone());
                        Err(why)
                    }
                });
                let read = stored.and_then(|bytes| match bytes {
                    Some(bytes) => decode(theme, &bytes).inspect_err(|why| {
                        net::forget(&path);
                        lasting = Some(why.clone());
                    }),
                    None => Ok(Vec::new()),
                });
                match (read, lasting) {
                    (Ok(features), _) => {
                        if theme != Theme::Base {
                            *lock(&GONE) = None;
                        }
                        Ok(Arc::new(features))
                    }
                    // Asked again a few times, with the newest release each time.
                    (Err(_), Some(why)) if refused >= 3 => {
                        // A town can do without its car parks.
                        if theme != Theme::Base {
                            *lock(&GONE) = Some(why);
                        }
                        Ok(Arc::default())
                    }
                    (Err(why), lasting) => {
                        refused += i32::from(lasting.is_some());
                        Err(why)
                    }
                }
            })
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_newest_release_is_found_in_the_listing() {
        let listing = "<ListBucketResult><Name>x</Name><Prefix>tiles/</Prefix>\
            <CommonPrefixes><Prefix>tiles/2026-12-16.0/</Prefix></CommonPrefixes>\
            <CommonPrefixes><Prefix>tiles/2026-11-18.0/</Prefix></CommonPrefixes>\
            <CommonPrefixes><Prefix>tiles/zz-test/</Prefix></CommonPrefixes></ListBucketResult>";
        assert_eq!(newest(listing), Some("2026-12-16.0"));
        assert_eq!(newest("<html>gone</html>"), None);
    }

    #[test]
    #[ignore = "needs the internet"]
    fn midtown_has_buildings_and_roads() {
        let source = Overture::shared();
        for (theme, layer) in [
            (Theme::Buildings, "building"),
            (Theme::Transportation, "segment"),
        ] {
            let all = source.features(theme, 4824, 6157).unwrap();
            assert!(all.iter().filter(|(name, _)| name == layer).count() > 500);
        }
    }
}
