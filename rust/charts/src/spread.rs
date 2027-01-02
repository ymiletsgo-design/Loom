use std::ops::Range;

use crate::data::Series;

pub(crate) const BLOCK: usize = 64;
const LANES: usize = 8;
const SHORT: usize = 24;

type Lanes = [f64; LANES];

#[derive(Clone, Copy, Debug)]
pub(crate) struct Spread {
    pub low: f64,
    pub high: f64,
}

impl Spread {
    pub const EMPTY: Self = Self { low: f64::INFINITY, high: f64::NEG_INFINITY };

    pub fn gain(&self) -> f64 {
        self.high - self.low
    }

    pub fn of(values: &[f64]) -> Self {
        let (chunks, rest) = values.as_chunks::<LANES>();
        let Some(last) = values.last_chunk() else {
            return rest.iter().fold(Self::EMPTY, |spread, value| spread.with(Self { low: *value, high: *value }));
        };
        let (low, high) = lanes(chunks, last);
        Self { low: reduce(low, lower), high: reduce(high, higher) }
    }

    pub fn signed(values: &[f64]) -> Self {
        let mut spread = Self::of(values);
        if spread.low == 0.0 || spread.high == 0.0 {
            let zero = values.iter().copied().find(|value| *value == 0.0).unwrap_or(0.0);
            if spread.low == 0.0 {
                spread.low = zero;
            }
            if spread.high == 0.0 {
                spread.high = zero;
            }
        }
        spread
    }

    pub fn add(&mut self, other: Self) {
        *self = self.with(other);
    }

    fn with(self, other: Self) -> Self {
        Self { low: lower(self.low, other.low), high: higher(self.high, other.high) }
    }
}

fn lower(a: f64, b: f64) -> f64 {
    if b < a { b } else { a }
}

fn higher(a: f64, b: f64) -> f64 {
    if b > a { b } else { a }
}

#[inline(always)]
fn reduce(mut lanes: Lanes, pick: impl Fn(f64, f64) -> f64) -> f64 {
    for half in [4, 2, 1] {
        for lane in 0..half {
            lanes[lane] = pick(lanes[lane], lanes[lane + half]);
        }
    }
    lanes[0]
}

#[inline(always)]
fn lanes(chunks: &[Lanes], last: &Lanes) -> (Lanes, Lanes) {
    let (mut low, mut high) = ([0.0; LANES], [0.0; LANES]);
    for lane in 0..LANES {
        low[lane] = lower(f64::INFINITY, last[lane]);
    }
    for lane in 0..LANES {
        high[lane] = higher(f64::NEG_INFINITY, last[lane]);
    }
    for chunk in chunks {
        for lane in 0..LANES {
            low[lane] = lower(low[lane], chunk[lane]);
        }
        for lane in 0..LANES {
            high[lane] = higher(high[lane], chunk[lane]);
        }
    }
    (low, high)
}

#[inline]
pub(crate) fn gain_of_finite_products(a: &[f64], b: &[f64]) -> f64 {
    let product = |a: &Lanes, b: &Lanes| -> Lanes { std::array::from_fn(|lane| a[lane] * b[lane]) };
    let ((a_chunks, _), (b_chunks, _)) = (a.as_chunks::<LANES>(), b.as_chunks::<LANES>());
    let (Some(a_last), Some(b_last)) = (a.last_chunk(), b.last_chunk()) else {
        return a
            .iter()
            .zip(b)
            .fold(Spread::EMPTY, |spread, (a, b)| spread.with(Spread { low: a * b, high: a * b }))
            .gain();
    };
    let last = product(a_last, b_last);
    let (mut low, mut high) = (last, last);
    for (a, b) in a_chunks.iter().zip(b_chunks) {
        let row = product(a, b);
        for lane in 0..LANES {
            low[lane] = lower(low[lane], row[lane]);
        }
        for lane in 0..LANES {
            high[lane] = higher(high[lane], row[lane]);
        }
    }
    reduce(high, higher) - reduce(low, lower)
}

pub(crate) fn position(values: &[f64], target: f64) -> usize {
    let (chunks, rest) = values.as_chunks::<LANES>();
    for (index, chunk) in chunks.iter().enumerate() {
        if chunk.iter().fold(false, |found, value| found | (*value == target)) {
            return index * LANES + chunk.iter().position(|value| *value == target).unwrap_or(0);
        }
    }
    let start = values.len() - rest.len();
    start + rest.iter().position(|value| *value == target).unwrap_or(0)
}

#[derive(Clone, Copy)]
struct Found {
    spread: Spread,
    low_at: usize,
    high_at: usize,
}

impl Found {
    #[inline(always)]
    fn add(&mut self, other: Self) {
        let Spread { low, high } = other.spread;
        let is_lower = (low < self.spread.low) | ((low == self.spread.low) & (other.low_at < self.low_at));
        let is_higher = (high > self.spread.high) | ((high == self.spread.high) & (other.high_at < self.high_at));
        self.spread.low = if is_lower { low } else { self.spread.low };
        self.low_at = if is_lower { other.low_at } else { self.low_at };
        self.spread.high = if is_higher { high } else { self.spread.high };
        self.high_at = if is_higher { other.high_at } else { self.high_at };
    }
}

#[inline(always)]
fn lanes_and_gaps(chunks: &[Lanes], last: &Lanes) -> (Lanes, Lanes, bool) {
    let (mut low, mut high) = ([0.0; LANES], [0.0; LANES]);
    let mut gaps = [false; LANES];
    for lane in 0..LANES {
        low[lane] = lower(f64::INFINITY, last[lane]);
        high[lane] = higher(f64::NEG_INFINITY, last[lane]);
        gaps[lane] = last[lane].is_nan();
    }
    for chunk in chunks {
        for lane in 0..LANES {
            let value = chunk[lane];
            low[lane] = lower(low[lane], value);
            high[lane] = higher(high[lane], value);
            gaps[lane] |= value.is_nan();
        }
    }
    (low, high, gaps.into_iter().fold(false, |found, gap| found | gap))
}

fn place(chunks: &[Lanes], last: &Lanes, start: usize, lanes: &Lanes, value: f64) -> usize {
    let holders = (0..LANES).fold(0u32, |holders, lane| holders | u32::from(lanes[lane] == value) << lane);
    if holders == 0 {
        return start + LANES;
    }
    if holders.is_power_of_two() {
        let lane = holders.trailing_zeros() as usize;
        for (row, chunk) in chunks.iter().enumerate() {
            if chunk[lane] == value {
                return row * LANES + lane;
            }
        }
        return if last[lane] == value { start + lane } else { start + LANES + lane };
    }
    for (row, chunk) in chunks.iter().enumerate() {
        let mut mask = holders;
        while mask != 0 {
            let lane = mask.trailing_zeros() as usize;
            if chunk[lane] == value {
                return row * LANES + lane;
            }
            mask &= mask - 1;
        }
    }
    let mut mask = holders;
    while mask != 0 {
        let lane = mask.trailing_zeros() as usize;
        if last[lane] == value {
            return start + lane;
        }
        mask &= mask - 1;
    }
    start + LANES
}

fn scan_short(values: &[f64], start: usize) -> Found {
    let mut found = Found { spread: Spread::EMPTY, low_at: start, high_at: start };
    for (index, &value) in (start..).zip(values) {
        if value < found.spread.low {
            (found.spread.low, found.low_at) = (value, index);
        }
        if value > found.spread.high {
            (found.spread.high, found.high_at) = (value, index);
        }
    }
    found
}

fn scan_found(chunks: &[Lanes], last: &Lanes, len: usize, start: usize, low: Lanes, high: Lanes) -> Found {
    let spread = Spread { low: reduce(low, lower), high: reduce(high, higher) };
    let tail = len - LANES;
    let locate = |lanes: &Lanes, value: f64| start + place(chunks, last, tail, lanes, value);
    Found { spread, low_at: locate(&low, spread.low), high_at: locate(&high, spread.high) }
}

fn scan(values: &[f64], start: usize) -> Found {
    let (chunks, _) = values.as_chunks::<LANES>();
    let Some(last) = values.last_chunk().filter(|_| values.len() >= SHORT) else {
        return scan_short(values, start);
    };
    let (low, high) = lanes(chunks, last);
    scan_found(chunks, last, values.len(), start, low, high)
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct Block {
    pub spread: Spread,
    pub has_gaps: bool,
    low_at: u8,
    high_at: u8,
}

impl Block {
    pub fn new(block: &[f64]) -> Self {
        let (chunks, _) = block.as_chunks::<LANES>();
        let (Found { spread, low_at, high_at }, has_gaps) = match block.last_chunk().filter(|_| block.len() >= SHORT) {
            Some(last) => {
                let (low, high, has_gaps) = lanes_and_gaps(chunks, last);
                (scan_found(chunks, last, block.len(), 0, low, high), has_gaps)
            }
            None => {
                let mut has_gaps = false;
                let mut found = Found { spread: Spread::EMPTY, low_at: 0, high_at: 0 };
                for (index, &value) in block.iter().enumerate() {
                    has_gaps |= value.is_nan();
                    if value < found.spread.low {
                        (found.spread.low, found.low_at) = (value, index);
                    }
                    if value > found.spread.high {
                        (found.spread.high, found.high_at) = (value, index);
                    }
                }
                (found, has_gaps)
            }
        };
        let value = |bound: f64, place: usize| if bound == 0.0 { block[place] } else { bound };
        let spread = Spread { low: value(spread.low, low_at), high: value(spread.high, high_at) };
        Self { spread, has_gaps, low_at: low_at as u8, high_at: high_at as u8 }
    }
}

#[inline]
pub(crate) fn extrema(series: Option<&Series>, values: &[f64], range: Range<usize>) -> (usize, usize) {
    let run = &values[range.clone()];
    if run.len() >= SHORT && !run[0].is_nan() {
        if let Some(series) = series {
            return extrema_of_blocks(series, range);
        }
        let found = scan(run, range.start);
        return (found.low_at, found.high_at);
    }
    let (mut low, mut high) = (f64::INFINITY, f64::NEG_INFINITY);
    let (mut low_at, mut high_at) = (0, 0);
    for (index, &value) in run.iter().enumerate() {
        if value < low {
            (low, low_at) = (value, index);
        }
        if value > high {
            (high, high_at) = (value, index);
        }
    }
    (range.start + low_at, range.start + high_at)
}

fn extrema_of_blocks(series: &Series, range: Range<usize>) -> (usize, usize) {
    let values = series.values();
    let Range { start, end } = range;
    let mut found = Found { spread: Spread::EMPTY, low_at: start, high_at: start };
    if end - start < 2 * BLOCK {
        found.add(scan(&values[start..end], start));
        return (found.low_at, found.high_at);
    }
    let whole = |block: usize| {
        let Block { spread, low_at, high_at, .. } = series.block(block);
        let start = block * BLOCK;
        Found { spread, low_at: start + usize::from(low_at), high_at: start + usize::from(high_at) }
    };
    let (first, last) = (start.div_ceil(BLOCK), end / BLOCK);
    for block in first..last {
        found.add(whole(block));
    }
    for part in [start..first * BLOCK, last * BLOCK..end] {
        if part.is_empty() {
            continue;
        }
        let block = whole(part.start / BLOCK);
        let is_open = block.spread.low <= found.spread.low && !part.contains(&block.low_at)
            || block.spread.high >= found.spread.high && !part.contains(&block.high_at);
        found.add(if is_open { scan(&values[part.clone()], part.start) } else { block });
    }
    (found.low_at, found.high_at)
}

#[cfg(test)]
mod tests {
    use super::{Block, scan};

    fn reference_block(block: &[f64]) -> (u64, u64, bool, u8, u8) {
        let mut has_gaps = false;
        let mut low = f64::INFINITY;
        let mut high = f64::NEG_INFINITY;
        let mut low_at = 0usize;
        let mut high_at = 0usize;
        for (index, &value) in block.iter().enumerate() {
            has_gaps |= value.is_nan();
            if value < low {
                (low, low_at) = (value, index);
            }
            if value > high {
                (high, high_at) = (value, index);
            }
        }
        let low = if low == 0.0 { block[low_at] } else { low };
        let high = if high == 0.0 { block[high_at] } else { high };
        (low.to_bits(), high.to_bits(), has_gaps, low_at as u8, high_at as u8)
    }

    #[test]
    fn block_and_scan_match_reference_across_lengths_ties_and_overlap() {
        let mut seed = 0x9e37_79b9_7f4a_7c15u64;
        let mut next = || {
            seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
            seed
        };
        for len in 0..=160 {
            let mut cases: Vec<Vec<f64>> = vec![
                vec![0.0; len],
                vec![-0.0; len],
                (0..len).map(|i| i as f64).collect(),
                (0..len).map(|i| (len - i) as f64).collect(),
                (0..len).map(|_| (next() % 5) as f64).collect(),
                (0..len)
                    .map(|_| match next() % 13 {
                        0 => f64::NAN,
                        1 => -0.0,
                        2 => 0.0,
                        3 => f64::INFINITY,
                        4 => f64::NEG_INFINITY,
                        _ => ((next() % 9) as i64 - 4) as f64,
                    })
                    .collect(),
            ];
            if len > 0 {
                let mut only_nan = vec![f64::NAN; len];
                let expected = Block::new(&only_nan);
                assert!(expected.has_gaps);
                assert_eq!(expected.spread.low, f64::INFINITY);
                assert_eq!(expected.spread.high, f64::NEG_INFINITY);
                only_nan[0] = -0.0;
                cases.push(only_nan);
                for spot in [0, len / 2, len.saturating_sub(9), len.saturating_sub(8), len - 1] {
                    let mut unique = vec![1.0; len];
                    unique[spot] = -5.0;
                    cases.push(unique);
                    let mut unique_hi = vec![1.0; len];
                    unique_hi[spot] = 5.0;
                    cases.push(unique_hi);
                }
            }
            for values in &cases {
                let block = Block::new(values);
                let actual = (
                    block.spread.low.to_bits(),
                    block.spread.high.to_bits(),
                    block.has_gaps,
                    block.low_at,
                    block.high_at,
                );
                assert_eq!(actual, reference_block(values), "len={len}");
                let scanned = scan(values, 7);
                assert_eq!(scanned.spread.low, block.spread.low, "scan low len={len}");
                assert_eq!(scanned.spread.high, block.spread.high, "scan high len={len}");
                assert_eq!((scanned.low_at, scanned.high_at), (7 + block.low_at as usize, 7 + block.high_at as usize), "scan idx len={len}");
            }
        }
    }
}
