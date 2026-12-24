//! Web Mercator, the projection Tellus lays the Earth out in. One block is `metres` metres at
//! the equator; x grows east and z grows south, with 0, 0 at 0° N 0° E.
use std::f64::consts::PI;

/// The Earth's circumference in Web Mercator, in metres.
pub const CIRCUMFERENCE: f64 = 40_075_016.685_578_49;
/// Web Mercator ends here; the poles are infinitely far away.
pub const MAX_LAT: f64 = 85.051_128;

/// A place as a fraction of the square Mercator map: u eastwards and v southwards, 0 to 1.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Place {
    pub u: f64,
    pub v: f64,
}

impl Place {
    pub fn from_block(x: f64, z: f64, metres: f64) -> Self {
        Self {
            // The world is round: walking off the map's east edge comes back in the west.
            u: (0.5 + x * metres / CIRCUMFERENCE).rem_euclid(1.0),
            v: (0.5 + z * metres / CIRCUMFERENCE).clamp(0.0, 1.0 - 1e-12),
        }
    }
    pub fn from_lat_lon(lat: f64, lon: f64) -> Self {
        let phi = lat.clamp(-MAX_LAT, MAX_LAT).to_radians();
        Self {
            u: (lon / 360.0 + 0.5).rem_euclid(1.0),
            v: 0.5 - (phi.tan() + 1.0 / phi.cos()).ln() / (2.0 * PI),
        }
    }
    pub fn block(self, metres: f64) -> [f64; 2] {
        [self.u, self.v].map(|t| (t - 0.5) * CIRCUMFERENCE / metres)
    }
    pub fn lat(self) -> f64 {
        (PI * (1.0 - 2.0 * self.v)).sinh().atan().to_degrees()
    }
    pub fn lon(self) -> f64 {
        self.u * 360.0 - 180.0
    }
    /// How much Mercator stretches the ground here. Heights are multiplied by it too, so slopes
    /// keep their real shape ("Automatic Height Scaling" in the original).
    pub fn stretch(self) -> f64 {
        (PI * (1.0 - 2.0 * self.v)).cosh()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_places_land_where_they_should() {
        let origin = Place::from_lat_lon(0.0, 0.0).block(30.0);
        assert!(origin[0].abs() < 1e-6 && origin[1].abs() < 1e-6);
        // Everest: 86.925° E is 86.925/360 of the way round.
        let [x, z] = Place::from_lat_lon(27.9881, 86.925).block(30.0);
        assert!((x - 86.925 / 360.0 * CIRCUMFERENCE / 30.0).abs() < 1e-6);
        assert!(z < 0.0, "north is negative z");
        // EPSG:3857 northing of 27.9881° N.
        assert!((-z * 30.0 - 3_246_000.0).abs() < 2_000.0, "{}", -z * 30.0);
    }

    #[test]
    fn blocks_and_degrees_round_trip() {
        for (lat, lon) in [(51.5, -0.12), (-33.86, 151.2), (71.0, 25.8), (-54.8, -68.3)] {
            let [x, z] = Place::from_lat_lon(lat, lon).block(10.0);
            let back = Place::from_block(x, z, 10.0);
            assert!((back.lat() - lat).abs() < 1e-9 && (back.lon() - lon).abs() < 1e-9);
            assert!((back.stretch() - 1.0 / lat.to_radians().cos()).abs() < 1e-9);
        }
    }

    #[test]
    fn the_map_wraps_east_to_west_and_stops_at_the_poles() {
        let world = CIRCUMFERENCE / 30.0;
        let there = Place::from_block(100.0, 50.0, 30.0);
        let round = Place::from_block(100.0 + world, 50.0, 30.0);
        assert!((there.u - round.u).abs() < 1e-9);
        assert!(Place::from_block(0.0, 1e9, 30.0).lat() < -85.0);
    }
}
