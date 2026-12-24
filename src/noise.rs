//! Repeatable randomness: the same seed and place always give the same answer, on any thread.

pub fn hash(seed: u64, x: i32, y: i32, z: i32) -> u64 {
    let mut h = seed ^ 0x9e37_79b9_7f4a_7c15;
    for v in [x, y, z] {
        h = (h ^ u64::from(v as u32)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        h ^= h >> 29;
    }
    h = h.wrapping_mul(0x94d0_49bb_1331_11eb);
    h ^ h >> 32
}
/// 0 up to 1.
pub fn chance(seed: u64, x: i32, y: i32, z: i32) -> f64 {
    (hash(seed, x, y, z) >> 11) as f64 / (1u64 << 53) as f64
}

fn slope(seed: u64, corner: [i32; 3], d: [f64; 3]) -> f64 {
    let [x, y, z] = d;
    // Perlin's twelve directions.
    match hash(seed, corner[0], corner[1], corner[2]) % 12 {
        0 => x + y,
        1 => x - y,
        2 => -x + y,
        3 => -x - y,
        4 => x + z,
        5 => x - z,
        6 => -x + z,
        7 => -x - z,
        8 => y + z,
        9 => y - z,
        10 => -y + z,
        _ => -y - z,
    }
}

/// Perlin noise, about -1 to 1.
pub fn perlin(seed: u64, p: [f64; 3]) -> f64 {
    let base = p.map(|v| v.floor() as i32);
    let d = [0, 1, 2].map(|i| p[i] - p[i].floor());
    let s = d.map(|t| t * t * t * (t * (t * 6.0 - 15.0) + 10.0));
    let mut sum = 0.0;
    for corner in 0..8 {
        let o = [corner & 1, corner >> 1 & 1, corner >> 2];
        let weight: f64 = (0..3)
            .map(|i| if o[i] == 1 { s[i] } else { 1.0 - s[i] })
            .product();
        let at = [0, 1, 2].map(|i| base[i].wrapping_add(o[i]));
        sum += weight * slope(seed, at, [0, 1, 2].map(|i| d[i] - f64::from(o[i])));
    }
    sum
}
