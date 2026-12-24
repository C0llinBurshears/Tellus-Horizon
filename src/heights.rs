//! How high roads and railways lie where they cross without meeting. The map says which one is
//! above; the land rarely has the ramps. So a bridge rises over what it crosses, stays level
//! between two crossings, comes down to its ends, and where it can't come down soon enough the
//! roads it joins rise to meet it.
//!
//! Worked out for a part of a map tile at a time, from everything some way around it.
use crate::{house::nearest, net::Closing, tiles::Point};
use std::{
    cmp::Ordering,
    collections::{BinaryHeap, HashMap},
};

/// Blocks between the points whose heights are worked out.
const STEP: f64 = 4.0;
/// Closer than this, two lines meet.
const TOUCH: f64 = 1.6;
/// How often a deck is pulled straight.
const SWEEPS: usize = 250;

/// A road or railway, or a piece of one.
pub struct Line<'a> {
    pub points: &'a [Point],
    /// 0 on the ground; bridges from 1 up.
    pub level: i32,
    pub half: f64,
    pub walk: bool,
    /// How steep it may be made.
    pub slope: f64,
    /// Whether two lines are pieces of one road.
    pub id: u64,
}

/// What the land is like at a point: its height, whether that is water, and for bridges the
/// height straight between the bridge's ends and how far the nearest is.
pub struct Site {
    pub ground: f64,
    pub wet: bool,
    pub straight: Option<(f64, f64)>,
}

/// The heights along a line, at even distances.
#[derive(Clone, Debug, PartialEq)]
pub struct Profile {
    step: f64,
    heights: Vec<f64>,
}
impl Profile {
    /// For a road on the ground, only what it must rise to: lowest where that is nothing.
    pub fn at(&self, along: f64) -> f64 {
        let s = (along / self.step).clamp(0.0, (self.heights.len() - 1) as f64);
        let i = (s as usize).min(self.heights.len().saturating_sub(2));
        let (a, b) = (
            self.heights[i],
            self.heights[(i + 1).min(self.heights.len() - 1)],
        );
        if a == f64::MIN || b == f64::MIN {
            return a.max(b).min(if s.fract() < 0.5 { a } else { b });
        }
        a + (b - a) * (s - i as f64)
    }
}

/// A place in the heap: the highest first.
struct Todo(f64, f64, usize);
impl PartialEq for Todo {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other) == Ordering::Equal
    }
}
impl Eq for Todo {}
impl PartialOrd for Todo {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}
impl Ord for Todo {
    fn cmp(&self, other: &Self) -> Ordering {
        self.0.total_cmp(&other.0).then(other.2.cmp(&self.2))
    }
}

/// One line over another.
struct Crossing {
    upper: usize,
    lower: usize,
    /// The nodes of the upper line that are over the lower one.
    over: [usize; 2],
    under: usize,
}

fn bounds(line: &[Point]) -> [f64; 4] {
    crate::house::bounds(line)
}
fn between(a: Point, b: Point) -> f64 {
    (a[0] - b[0]).hypot(a[1] - b[1])
}

/// Where a line comes nearest to a point: how far along and how far off.
fn along(line: &[Point], p: Point) -> (f64, f64) {
    let (mut before, mut best) = (0.0, (0.0, f64::MAX));
    for pair in line.windows(2) {
        let (on, far) = nearest(p, pair[0], pair[1]);
        if far < best.1 {
            best = (before + between(pair[0], on), far);
        }
        before += between(pair[0], pair[1]);
    }
    best
}

/// Where two lines cross: how far along each, and the sine of the angle.
fn crossings(a: &[Point], b: &[Point]) -> Vec<(f64, f64, f64)> {
    let mut found = Vec::new();
    let mut before_a = 0.0;
    for p in a.windows(2) {
        let d = [p[1][0] - p[0][0], p[1][1] - p[0][1]];
        let long = d[0].hypot(d[1]);
        let box_a = bounds(p);
        let mut before_b = 0.0;
        for q in b.windows(2) {
            let e = [q[1][0] - q[0][0], q[1][1] - q[0][1]];
            let other = e[0].hypot(e[1]);
            let box_b = bounds(q);
            let apart = (0..2).any(|i| box_a[i] > box_b[i + 2] || box_b[i] > box_a[i + 2]);
            let turn = d[0] * e[1] - d[1] * e[0];
            if !apart && turn.abs() > 1e-9 {
                let w = [q[0][0] - p[0][0], q[0][1] - p[0][1]];
                let t = (w[0] * e[1] - w[1] * e[0]) / turn;
                let u = (w[0] * d[1] - w[1] * d[0]) / turn;
                if (0.0..=1.0).contains(&t) && (0.0..=1.0).contains(&u) {
                    let sine = (turn / (long * other)).abs();
                    found.push((before_a + t * long, before_b + u * other, sine));
                }
            }
            before_b += other;
        }
        before_a += long;
    }
    found
}

struct Net<'a> {
    lines: &'a [Line<'a>],
    /// Each line's first node, and how far apart they are.
    first: Vec<(usize, f64)>,
    owner: Vec<u32>,
    links: HashMap<usize, Vec<(usize, f64)>>,
    /// What each node must at least be, and for bridges what it is.
    need: Vec<f64>,
    height: Vec<f64>,
}
impl Net<'_> {
    fn count(&self, line: usize) -> usize {
        self.first.get(line + 1).map_or(self.owner.len(), |f| f.0) - self.first[line].0
    }
    fn node(&self, line: usize, along: f64) -> usize {
        let (first, step) = self.first[line];
        first + ((along / step).round() as usize).min(self.count(line) - 1)
    }
    fn bridge(&self, node: usize) -> bool {
        self.lines[self.owner[node] as usize].level > 0
    }
    fn link(&mut self, a: usize, b: usize, far: f64) {
        for (from, to) in [(a, b), (b, a)] {
            let all = self.links.entry(from).or_default();
            if !all.iter().any(|(node, _)| *node == to) {
                all.push((to, far));
            }
        }
    }
    /// The nodes beside a node on its own line.
    fn beside(&self, node: usize) -> [Option<usize>; 2] {
        let line = self.owner[node];
        [
            node.checked_sub(1).filter(|n| self.owner[*n] == line),
            Some(node + 1).filter(|n| self.owner.get(*n) == Some(&line)),
        ]
    }
    /// Raise what is joined to these nodes, so that nothing is too steep.
    fn slope_down(&mut self, from: Vec<Todo>) {
        let mut heap: BinaryHeap<Todo> = from.into();
        while let Some(Todo(height, least, node)) = heap.pop() {
            if height < self.need[node] {
                continue;
            }
            self.need[node] = height;
            let owner = self.owner[node] as usize;
            let step = self.first[owner].1;
            let mut next = Vec::new();
            next.extend(self.beside(node).into_iter().flatten().map(|n| (n, step)));
            next.extend(self.links.get(&node).into_iter().flatten().copied());
            for (to, far) in next {
                let slope = self.lines[self.owner[to] as usize].slope;
                let lower = height - far.max(0.01) * slope;
                if lower > least && lower > self.need[to] {
                    self.need[to] = lower;
                    heap.push(Todo(lower, least, to));
                }
            }
        }
    }
}

/// The profile of every line that isn't simply on the ground. `site` is asked about points of a
/// line, `clear` is the room a bridge has over a road, in blocks, and `metre` a metre upwards.
pub fn profiles(
    lines: &[Line<'_>],
    clear: f64,
    metre: f64,
    site: &mut dyn FnMut(usize, Point) -> Result<Site, Closing>,
) -> Result<Vec<Option<Profile>>, Closing> {
    if lines.iter().all(|line| line.level == 0) {
        return Ok(vec![None; lines.len()]);
    }
    let mut net = Net {
        lines,
        first: Vec::new(),
        owner: Vec::new(),
        links: HashMap::new(),
        need: Vec::new(),
        height: Vec::new(),
    };
    let mut points: Vec<Point> = Vec::new();
    let mut longs = Vec::new();
    for (i, line) in lines.iter().enumerate() {
        let long: f64 = line.points.windows(2).map(|w| between(w[0], w[1])).sum();
        let count = (long / STEP).ceil().max(1.0);
        let step = (long / count).max(1e-6);
        net.first.push((points.len(), step));
        longs.push(long);
        let (mut before, mut pairs) = (0.0, line.points.windows(2).peekable());
        for n in 0..=count as usize {
            let s = n as f64 * step;
            while let Some(pair) = pairs.peek() {
                let long = between(pair[0], pair[1]);
                if before + long >= s || pairs.len() == 1 {
                    break;
                }
                before += long;
                pairs.next();
            }
            let Some(pair) = pairs.peek() else { continue };
            let t = ((s - before) / between(pair[0], pair[1]).max(1e-9)).clamp(0.0, 1.0);
            points.push([0, 1].map(|k| pair[0][k] + (pair[1][k] - pair[0][k]) * t));
            net.owner.push(i as u32);
        }
    }
    net.need = vec![f64::MIN; points.len()];

    // Where lines meet, and where they cross.
    let mut over: Vec<Crossing> = Vec::new();
    let boxes: Vec<[f64; 4]> = lines.iter().map(|line| bounds(line.points)).collect();
    let mut order: Vec<usize> = (0..lines.len()).collect();
    order.sort_by(|a, b| boxes[*a][0].total_cmp(&boxes[*b][0]));
    for (n, &a) in order.iter().enumerate() {
        for &b in &order[n + 1..] {
            if boxes[b][0] > boxes[a][2] + TOUCH {
                break;
            }
            if boxes[b][1] > boxes[a][3] + TOUCH || boxes[a][1] > boxes[b][3] + TOUCH {
                continue;
            }
            let mut met: Vec<(f64, f64)> = Vec::new();
            for (one, two) in [(a, b), (b, a)] {
                let ends = [lines[one].points.first(), lines[one].points.last()];
                for (end, s) in ends.into_iter().flatten().zip([0.0, longs[one]]) {
                    let (t, far) = along(lines[two].points, *end);
                    if far < TOUCH {
                        met.push(if one == a { (s, t) } else { (t, s) });
                        let (from, to) = (net.node(one, s), net.node(two, t));
                        net.link(from, to, far);
                    }
                }
            }
            if lines[a].id == lines[b].id {
                continue;
            }
            for (s, t, sine) in crossings(lines[a].points, lines[b].points) {
                let (upper, lower, s, t) = match lines[a].level.cmp(&lines[b].level) {
                    Ordering::Greater => (a, b, s, t),
                    Ordering::Less => (b, a, t, s),
                    Ordering::Equal => {
                        let (from, to) = (net.node(a, s), net.node(b, t));
                        net.link(from, to, 0.0);
                        continue;
                    }
                };
                // Paths cross a street just before its bridge; a bridge's own end is a junction.
                let near = if lines[lower].walk && !lines[upper].walk {
                    12.0 * metre
                } else {
                    2.0 * TOUCH
                };
                let mine = |m: &(f64, f64)| if upper == a { m.0 } else { m.1 };
                if met.iter().any(|m| (mine(m) - s).abs() < 2.0 * TOUCH)
                    || s.min(longs[upper] - s) < near
                {
                    let (from, to) = (net.node(upper, s), net.node(lower, t));
                    net.link(from, to, 0.0);
                    continue;
                }
                let reach = (lines[lower].half + lines[upper].half + 2.0) / sine.max(0.3);
                over.push(Crossing {
                    upper,
                    lower,
                    over: [
                        net.node(upper, (s - reach).max(0.0)),
                        net.node(upper, s + reach),
                    ],
                    under: net.node(lower, t),
                });
            }
        }
    }

    // Bridges at least follow the land, and are straight over valleys.
    let bridges: Vec<usize> = (0..points.len()).filter(|n| net.bridge(*n)).collect();
    let mut todo = Vec::new();
    for &node in &bridges {
        let line = net.owner[node] as usize;
        let here = site(line, points[node])?;
        let (straight, far) = here.straight.unwrap_or((f64::MIN, f64::MAX));
        if here.wet {
            let room = if lines[line].walk { 0.45 } else { 0.9 } * clear;
            let least = here.ground + (1.0 + 0.12 * far).min(room);
            todo.push(Todo(least, here.ground, node));
            net.need[node] = straight;
        } else {
            net.need[node] = straight.max(here.ground);
        }
    }
    net.slope_down(todo);
    net.height.clone_from(&net.need);

    // The land under the roads that bridges come down to or cross.
    let mut land: HashMap<usize, f64> = HashMap::new();
    let mut fixed: HashMap<usize, Vec<usize>> = HashMap::new();
    for &node in &bridges {
        for (to, _) in net.links.get(&node).into_iter().flatten() {
            if !net.bridge(*to) {
                fixed.entry(node).or_default().push(*to);
            }
        }
    }
    let unders = over.iter().map(|c| c.under).filter(|n| !net.bridge(*n));
    for node in fixed.values().flatten().copied().chain(unders) {
        if let std::collections::hash_map::Entry::Vacant(entry) = land.entry(node) {
            let here = site(net.owner[node] as usize, points[node])?;
            entry.insert(here.ground + f64::from(u8::from(here.wet)));
        }
    }

    // From the lowest bridges up; twice, as ramps may have raised what others cross.
    let top = lines.iter().map(|line| line.level).max().unwrap_or(0);
    for _ in 0..2 {
        for level in 1..=top {
            let mut todo = Vec::new();
            for c in over.iter().filter(|c| lines[c.upper].level == level) {
                let base = land
                    .get(&c.under)
                    .map_or(net.height[c.under], |land| land.max(net.need[c.under]));
                let room = if lines[c.lower].walk { 0.65 } else { 1.0 } * clear;
                let least = base - 12.0 * metre;
                todo.extend((c.over[0]..=c.over[1]).map(|n| Todo(base + room, least, n)));
            }
            net.slope_down(todo);
            pull_straight(&mut net, &bridges, &fixed, &land);
        }
    }

    Ok((0..lines.len())
        .map(|line| {
            let (first, step) = net.first[line];
            let nodes = first..first + net.count(line);
            let heights = if lines[line].level > 0 {
                &net.height[nodes]
            } else {
                &net.need[nodes]
            };
            (lines[line].level > 0 || heights.iter().any(|h| *h > f64::MIN)).then(|| Profile {
                step,
                heights: heights.to_vec(),
            })
        })
        .collect())
}

/// Pull the decks taut over what they must clear, down to the roads they end at.
fn pull_straight(
    net: &mut Net<'_>,
    bridges: &[usize],
    fixed: &HashMap<usize, Vec<usize>>,
    land: &HashMap<usize, f64>,
) {
    // For each node its neighbours with their weights; none for one that is held.
    let around: Vec<(usize, Vec<(usize, f64)>)> = bridges
        .iter()
        .map(|&node| {
            if fixed.contains_key(&node) {
                return (node, Vec::new());
            }
            let step = net.first[net.owner[node] as usize].1;
            let own = net.beside(node).into_iter().flatten().map(|n| (n, step));
            let links = net.links.get(&node).into_iter().flatten().copied();
            let near = own.chain(links).map(|(n, far)| (n, 1.0 / far.max(0.5)));
            (node, near.collect())
        })
        .collect();
    for &node in bridges {
        net.height[node] = net.height[node].max(net.need[node]);
        if let Some(roads) = fixed.get(&node) {
            let road = roads.iter().map(|n| land[n].max(net.need[*n]));
            net.height[node] = road.fold(net.need[node], f64::max);
        }
    }
    let settle = |net: &mut Net<'_>, (node, near): &(usize, Vec<(usize, f64)>)| {
        let weight: f64 = near.iter().map(|(_, w)| w).sum();
        if weight > 0.0 {
            let mean = near.iter().map(|(n, w)| net.height[*n] * w).sum::<f64>() / weight;
            let old = net.height[*node];
            net.height[*node] = (old + 1.8 * (mean - old)).max(net.need[*node]);
        }
    };
    for _ in 0..SWEEPS {
        around.iter().for_each(|one| settle(net, one));
        around.iter().rev().for_each(|one| settle(net, one));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(points: &[Point], level: i32, id: u64) -> Line<'_> {
        Line {
            points,
            level,
            half: 5.0,
            walk: false,
            slope: 0.1,
            id,
        }
    }

    #[test]
    fn a_short_bridge_on_flat_land_gets_ramps_and_room() {
        let under = [[0.0, -300.0], [0.0, 300.0]];
        let (west, deck, east) = (
            [[-300.0, 0.0], [-20.0, 0.0]],
            [[-20.0, 0.0], [20.0, 0.0]],
            [[20.0, 0.0], [300.0, 0.0]],
        );
        let lines = [
            line(&under, 0, 1),
            line(&west, 0, 2),
            line(&deck, 1, 3),
            line(&east, 0, 4),
        ];
        let all = profiles(&lines, 6.0, 1.0, &mut |_, _| {
            Ok(Site {
                ground: 64.0,
                wet: false,
                straight: Some((64.0, 0.0)),
            })
        })
        .unwrap();
        assert_eq!(all[0], None, "what is crossed stays on the ground");
        let deck = all[2].as_ref().unwrap();
        for s in 8..=32 {
            assert!(
                deck.at(f64::from(s)) > 69.9,
                "{s}: {}",
                deck.at(f64::from(s))
            );
        }
        let west = all[1].as_ref().unwrap();
        assert!((west.at(280.0) - deck.at(0.0)).abs() < 0.3);
        assert!(west.at(200.0) < 64.0, "and the ramp ends");
    }
}
