//! What the commands and the live clock and weather need from the internet, and their rules.
use crate::net::{self, Reply};
use serde_json::Value;
use std::time::{SystemTime, UNIX_EPOCH};

/// Percent-encode everything but unreserved characters.
fn encode(text: &str) -> String {
    text.bytes()
        .map(|b| match b {
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                char::from(b).to_string()
            }
            _ => format!("%{b:02X}"),
        })
        .collect()
}

fn json(url: &str) -> Result<Value, String> {
    match net::get(url, None)? {
        Reply::Found(body) => serde_json::from_slice(&body).map_err(|e| e.to_string()),
        Reply::Missing | Reply::Forbidden => Err("the service refused".into()),
    }
}

/// The first match for a name in OpenStreetMap: its full name, latitude and longitude.
pub fn find(name: &str) -> Result<Option<(String, f64, f64)>, String> {
    let url = format!(
        "https://nominatim.openstreetmap.org/search?format=jsonv2&limit=1&q={}",
        encode(name)
    );
    Ok(first_match(&json(&url)?))
}
fn first_match(answer: &Value) -> Option<(String, f64, f64)> {
    let hit = answer.get(0)?;
    let number = |key: &str| {
        hit[key]
            .as_str()?
            .parse::<f64>()
            .ok()
            .filter(|v| v.is_finite())
    };
    Some((
        hit["display_name"].as_str()?.to_owned(),
        number("lat")?,
        number("lon")?,
    ))
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Weather {
    pub celsius: f64,
    pub rain: bool,
    pub thunder: bool,
}

pub fn weather(lat: f64, lon: f64) -> Result<Weather, String> {
    let url = format!(
        "https://api.open-meteo.com/v1/forecast?latitude={lat:.3}&longitude={lon:.3}\
         &current=temperature_2m,weather_code"
    );
    current_weather(&json(&url)?).ok_or_else(|| "an answer without weather".into())
}
fn current_weather(answer: &Value) -> Option<Weather> {
    let now = &answer["current"];
    // WMO codes: 51 and up is something falling, 95 and up a thunderstorm.
    let code = now["weather_code"].as_u64()?;
    Some(Weather {
        celsius: now["temperature_2m"].as_f64()?,
        rain: code >= 51,
        thunder: code >= 95,
    })
}

pub fn unix_time() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0.0, |t| t.as_secs_f64())
}

/// The time of day in ticks (0 is six in the morning) by the sun at a longitude.
pub fn ticks_of_day(unix: f64, lon: f64) -> i64 {
    let hours = unix / 3600.0 + lon / 15.0;
    (((hours - 6.0) * 1000.0).floor() as i64).rem_euclid(24_000)
}

/// The world's clock moved to a time of day by the shortest way, so days are neither skipped nor
/// lived twice.
pub fn nearest_clock(clock: i64, of_day: i64) -> i64 {
    let ahead = (of_day - clock).rem_euclid(24_000);
    let moved = if ahead > 12_000 {
        clock + ahead - 24_000
    } else {
        clock + ahead
    };
    if moved < 0 { moved + 24_000 } else { moved }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn answers_are_read_as_the_services_document_them() {
        let found = json!([{"display_name": "Paris, France", "lat": "48.85", "lon": "2.35"}]);
        assert_eq!(
            first_match(&found),
            Some(("Paris, France".into(), 48.85, 2.35))
        );
        assert_eq!(first_match(&json!([])), None);
        assert_eq!(first_match(&json!({"error": "x"})), None);
        let weather = |code| {
            current_weather(&json!({"current": {"temperature_2m": -3.5, "weather_code": code}}))
        };
        let expect = |rain, thunder| {
            Some(Weather {
                celsius: -3.5,
                rain,
                thunder,
            })
        };
        assert_eq!(weather(3), expect(false, false), "overcast");
        assert_eq!(weather(45), expect(false, false), "fog");
        assert_eq!(weather(73), expect(true, false), "snow");
        assert_eq!(weather(95), expect(true, true), "thunderstorm");
        assert_eq!(current_weather(&json!({})), None);
        assert_eq!(encode("São Paulo & more"), "S%C3%A3o%20Paulo%20%26%20more");
    }

    #[test]
    fn the_sun_is_overhead_at_noon() {
        let noon = 12.0 * 3600.0;
        assert_eq!(ticks_of_day(noon, 0.0), 6000);
        assert_eq!(ticks_of_day(noon, 90.0), 12_000, "sunset six hours east");
        assert_eq!(ticks_of_day(noon, -90.0), 0, "sunrise six hours west");
        assert_eq!(ticks_of_day(0.0, 0.0), 18_000);
    }

    #[test]
    fn the_clock_takes_the_short_way() {
        assert_eq!(nearest_clock(48_100, 200), 48_200);
        assert_eq!(nearest_clock(48_100, 23_900), 47_900);
        assert_eq!(
            nearest_clock(100, 23_900),
            23_900,
            "never before the world began"
        );
    }
}
