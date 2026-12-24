//! Downloads for the world generation threads, with a cache on disk.
//!
//! Horizon's own `http_get` answers on a later tick, which a generation thread can't wait for
//! (the tick may itself be waiting for that chunk), so the mod brings its own client. TLS is
//! the system's: the launcher refuses a second copy of the C library the game's own uses.
use std::{
    any::Any,
    cell::RefCell,
    collections::HashMap,
    fs,
    hash::Hash,
    path::PathBuf,
    sync::{
        Arc, Mutex, MutexGuard, OnceLock,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

/// The world is closing: nothing should wait for the network any more.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Closing;

static CLOSING: AtomicBool = AtomicBool::new(false);
static TROUBLE: Mutex<Option<(Instant, String)>> = Mutex::new(None);
const MAX_BODY: u64 = 32 << 20;

/// A lock that a panic elsewhere doesn't take away.
pub fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

pub fn set_closing(closing: bool) {
    CLOSING.store(closing, Ordering::Release);
    *lock(&TROUBLE) = None;
}
pub fn closing() -> bool {
    CLOSING.load(Ordering::Acquire)
}
/// What the world has been waiting for, once it has waited `after`.
pub fn trouble(after: Duration) -> Option<String> {
    lock(&TROUBLE)
        .as_ref()
        .filter(|(since, _)| since.elapsed() >= after)
        .map(|(_, what)| what.clone())
}

/// `%LOCALAPPDATA%\tellus-horizon`, or the platform's cache folder. Shared by every world.
pub fn data_dir() -> PathBuf {
    let var = |name| {
        std::env::var_os(name)
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
    };
    var("TELLUS_DIR").unwrap_or_else(|| {
        var("LOCALAPPDATA")
            .or_else(|| var("XDG_CACHE_HOME"))
            .or_else(|| var("HOME").map(|home| home.join(".cache")))
            .unwrap_or_else(std::env::temp_dir)
            .join("tellus-horizon")
    })
}

fn agent() -> &'static ureq::Agent {
    static AGENT: OnceLock<ureq::Agent> = OnceLock::new();
    AGENT.get_or_init(|| {
        use ureq::tls::{Certificate, PemItem, RootCerts, TlsConfig, TlsProvider, parse_pem};
        // SSL_CERT_FILE, as OpenSSL reads it, for networks with a certificate of their own.
        let own: Vec<Certificate<'static>> = std::env::var_os("SSL_CERT_FILE")
            .and_then(|path| fs::read(path).ok())
            .map(|pem| {
                parse_pem(&pem)
                    .filter_map(|item| match item {
                        Ok(PemItem::Certificate(cert)) => Some(cert.to_owned()),
                        _ => None,
                    })
                    .collect()
            })
            .unwrap_or_default();
        let roots = if own.is_empty() {
            RootCerts::PlatformVerifier
        } else {
            RootCerts::new_with_certs(&own)
        };
        let tls = TlsConfig::builder()
            .provider(TlsProvider::NativeTls)
            .root_certs(roots)
            .build();
        ureq::Agent::config_builder()
            .tls_config(tls)
            .user_agent("tellus-horizon/0.1 (Minecraft world generation)")
            .timeout_connect(Some(Duration::from_secs(10)))
            .timeout_global(Some(Duration::from_secs(45)))
            .http_status_as_error(false)
            .build()
            .into()
    })
}

#[derive(Debug, PartialEq, Eq)]
pub enum Reply {
    Found(Vec<u8>),
    /// The server says there is nothing there (404).
    Missing,
    /// The server refuses (403), which a storage bucket also answers for a missing file.
    Forbidden,
}

/// One request, not retried. `range` is a first byte and a length.
pub fn get(url: &str, range: Option<(u64, u64)>) -> Result<Reply, String> {
    let mut request = agent().get(url);
    if let Some((from, len)) = range {
        request = request.header("Range", format!("bytes={from}-{}", from + len - 1));
    }
    let mut response = request.call().map_err(|e| e.to_string())?;
    match (response.status().as_u16(), range) {
        // A whole file in answer to a range would be read as if it began at that byte.
        (206, Some(_)) | (200, None) => response
            .body_mut()
            .with_config()
            .limit(MAX_BODY)
            .read_to_vec()
            .map(Reply::Found)
            .map_err(|e| e.to_string()),
        (404 | 410, _) | (204, None) => Ok(Reply::Missing),
        // Past the end of the file.
        (416, Some(_)) => Ok(Reply::Found(Vec::new())),
        (403, _) => Ok(Reply::Forbidden),
        (status, _) => Err(format!("HTTP status {status}")),
    }
}

/// Run `attempt` until it works or the world closes. Terrain is generated once and then saved,
/// so a chunk waits for its data rather than being built from a guess.
pub fn persist<T>(
    what: &str,
    mut attempt: impl FnMut() -> Result<T, String>,
) -> Result<T, Closing> {
    let mut wait = Duration::from_millis(500);
    let mut failed = false;
    loop {
        if closing() {
            return Err(Closing);
        }
        match attempt() {
            Ok(value) => {
                if failed {
                    *lock(&TROUBLE) = None;
                }
                return Ok(value);
            }
            Err(why) => {
                failed = true;
                let line = format!("{what}: {why}");
                let mut trouble = lock(&TROUBLE);
                let since = trouble
                    .as_ref()
                    .map_or_else(Instant::now, |(since, _)| *since);
                *trouble = Some((since, line));
            }
        }
        let until = Instant::now() + wait;
        while Instant::now() < until && !closing() {
            std::thread::sleep(Duration::from_millis(50));
        }
        wait = (wait * 2).min(Duration::from_secs(20));
    }
}

/// The file `path` of the disk cache, or what `fetch` brings. `None` is a remembered absence,
/// kept as an empty file.
pub fn cached(
    path: &str,
    fetch: impl FnOnce() -> Result<Option<Vec<u8>>, String>,
) -> Result<Option<Vec<u8>>, String> {
    static SERIAL: AtomicU64 = AtomicU64::new(0);
    let file = data_dir().join("cache").join(path);
    if let Ok(bytes) = fs::read(&file) {
        return Ok((!bytes.is_empty()).then_some(bytes));
    }
    let bytes = fetch()?;
    // Written aside and renamed, so a crash never leaves half a tile. A full disk only costs
    // another download.
    let part = file.with_extension(format!(
        "{}-{}.part",
        std::process::id(),
        SERIAL.fetch_add(1, Ordering::Relaxed)
    ));
    let stored = file
        .parent()
        .map_or(Ok(()), fs::create_dir_all)
        .and_then(|()| fs::write(&part, bytes.as_deref().unwrap_or_default()))
        .and_then(|()| fs::rename(&part, &file));
    if stored.is_err() {
        let _ = fs::remove_file(&part);
    }
    Ok(bytes)
}

/// Drop a cached file that didn't decode, so the next attempt downloads it again.
pub fn forget(path: &str) {
    let _ = fs::remove_file(data_dir().join("cache").join(path));
}

type Cell<V> = Arc<Mutex<Option<V>>>;
/// Each entry with when it was last used, by the cache's own clock.
type Entries<K, V> = HashMap<K, (u64, Cell<V>)>;

/// How many entries of all caches a thread keeps at hand. They are shared, not copied, so this
/// costs memory only for what the caches have dropped meanwhile.
const AT_HAND: usize = 12;
/// After so many uses at hand, the cache hears that an entry is still wanted.
const STILL_USED: u32 = 512;

struct Handy {
    cache: u64,
    uses: u32,
    /// The key and the value.
    entry: Box<dyn Any>,
}
thread_local! {
    /// What this thread used last, newest first. The caches are asked thousands of times for a
    /// chunk, nearly always for the same few entries, and threads would queue for their lock.
    static HANDY: RefCell<Vec<Handy>> = const { RefCell::new(Vec::new()) };
}
fn handy<K: Eq + 'static, V: Clone + 'static>(cache: u64, key: &K) -> Option<V> {
    HANDY.with_borrow_mut(|all| {
        let (at, value) = all.iter().enumerate().find_map(|(i, handy)| {
            let entry = (handy.cache == cache).then(|| handy.entry.downcast_ref::<(K, V)>())??;
            (entry.0 == *key).then(|| (i, entry.1.clone()))
        })?;
        all[at].uses += 1;
        if all[at].uses > STILL_USED {
            all.remove(at);
            return None;
        }
        if at > 0 {
            all.swap(at, at - 1);
        }
        Some(value)
    })
}
fn keep_handy<K: 'static, V: 'static>(cache: u64, key: K, value: V) {
    // What falls out is dropped after the borrow: it may be big.
    let _old = HANDY.with_borrow_mut(|all| {
        let old = (all.len() >= AT_HAND).then(|| all.pop());
        all.insert(
            0,
            Handy {
                cache,
                uses: 0,
                entry: Box::new((key, value)),
            },
        );
        old
    });
}

/// A small least-recently-used cache. Threads that want the same missing entry wait for the
/// first one to load it; other entries stay available meanwhile.
pub struct Lru<K, V> {
    /// Which cache this is, for the threads' own memory.
    id: u64,
    entries: Mutex<(u64, Entries<K, V>)>,
    capacity: usize,
}

impl<K: Hash + Eq + Clone + 'static, V: Clone + 'static> Lru<K, V> {
    pub fn new(capacity: usize) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        Self {
            id: NEXT.fetch_add(1, Ordering::Relaxed),
            entries: Mutex::new((0, HashMap::new())),
            capacity,
        }
    }
    pub fn get<E>(&self, key: &K, load: impl FnOnce() -> Result<V, E>) -> Result<V, E> {
        if let Some(value) = handy(self.id, key) {
            return Ok(value);
        }
        let value = self.shared(key, load)?;
        keep_handy(self.id, key.clone(), value.clone());
        Ok(value)
    }
    fn shared<E>(&self, key: &K, load: impl FnOnce() -> Result<V, E>) -> Result<V, E> {
        let cell = {
            let mut guard = lock(&self.entries);
            let (clock, map) = &mut *guard;
            *clock += 1;
            if !map.contains_key(key) && map.len() >= self.capacity {
                // An entry still loading is only dropped from the index; its loader keeps it.
                let oldest = map
                    .iter()
                    .min_by_key(|(_, (used, _))| *used)
                    .map(|(k, _)| k.clone());
                if let Some(oldest) = oldest {
                    map.remove(&oldest);
                }
            }
            let entry = map.entry(key.clone()).or_default();
            entry.0 = *clock;
            entry.1.clone()
        };
        let mut value = lock(&cell);
        if let Some(value) = &*value {
            return Ok(value.clone());
        }
        let loaded = load()?;
        *value = Some(loaded.clone());
        Ok(loaded)
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use std::io::{BufRead, BufReader, Write};

    /// A web server on this computer that answers with `serve(path, range)`.
    pub fn server(
        serve: impl Fn(&str, Option<(usize, usize)>) -> (u16, Vec<u8>) + Send + 'static,
    ) -> String {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = format!("http://{}", listener.local_addr().unwrap());
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let (mut first, mut range) = (String::new(), None);
                reader.read_line(&mut first).unwrap();
                loop {
                    let mut line = String::new();
                    if reader.read_line(&mut line).unwrap() <= 2 {
                        break;
                    }
                    let line = line.to_ascii_lowercase();
                    if let Some(r) = line.trim().strip_prefix("range: bytes=") {
                        let (a, b) = r.split_once('-').unwrap();
                        range = Some((a.parse().unwrap(), b.parse().unwrap()));
                    }
                }
                let (status, body) = serve(first.split(' ').nth(1).unwrap(), range);
                let mut stream = stream;
                let head = format!(
                    "HTTP/1.1 {status} x\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = stream.write_all(head.as_bytes());
                let _ = stream.write_all(&body);
            }
        });
        address
    }

    #[test]
    fn statuses_mean_what_the_callers_think() {
        let base = server(|path, range| match path {
            "/whole" => (200, b"abc".to_vec()),
            "/part" => (206, b"abcdef"[range.unwrap().0..=range.unwrap().1].to_vec()),
            "/ignores-range" => (200, b"abcdef".to_vec()),
            "/secret" => (403, vec![]),
            "/broken" => (500, vec![]),
            _ => (404, vec![]),
        });
        let get = |path: &str, range| get(&format!("{base}{path}"), range);
        assert_eq!(get("/whole", None), Ok(Reply::Found(b"abc".to_vec())));
        assert_eq!(
            get("/part", Some((2, 3))),
            Ok(Reply::Found(b"cde".to_vec()))
        );
        assert!(get("/ignores-range", Some((2, 3))).is_err());
        assert_eq!(get("/secret", None), Ok(Reply::Forbidden));
        assert_eq!(get("/nothing", None), Ok(Reply::Missing));
        assert!(get("/broken", None).is_err());
    }

    #[test]
    fn a_failing_download_is_tried_again() {
        let mut attempts = 0;
        let got = persist("test", || {
            attempts += 1;
            if attempts < 3 {
                Err("no".into())
            } else {
                Ok(attempts)
            }
        });
        assert_eq!(got, Ok(3));
    }

    #[test]
    fn the_cache_loads_once_and_drops_the_oldest() {
        let cache = Lru::new(2);
        let mut loads = 0;
        let mut load = |k: u32| {
            cache
                .get(&k, || {
                    loads += 1;
                    Ok::<_, ()>(k * 10)
                })
                .unwrap()
        };
        assert_eq!(
            [load(1), load(1), load(2), load(1), load(3)],
            [10, 10, 20, 10, 30]
        );
        assert_eq!(load(1), 10);
        assert_eq!(loads, 3, "1 was used last, so 3 pushed 2 out");
        assert!(cache.get(&9, || Err::<u32, _>("no")).is_err());
        assert_eq!(
            cache.get(&9, || Ok::<_, &str>(5)),
            Ok(5),
            "a failure isn't remembered"
        );
    }

    /// Run by hand where the internet is reachable: proves the TLS stack really works.
    #[test]
    #[ignore = "needs the internet"]
    fn https_works() {
        let Reply::Found(body) = get("https://index.crates.io/config.json", None).unwrap() else {
            panic!("no body")
        };
        assert!(
            String::from_utf8(body)
                .unwrap()
                .contains("static.crates.io")
        );
    }
}
