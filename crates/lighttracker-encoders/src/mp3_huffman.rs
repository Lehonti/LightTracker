use alloc::boxed::Box;
use alloc::vec;
use alloc::vec::Vec;

use crate::bit_writer::BitWriter;
use crate::mp3_tables::{
    GRANULE_LINES, LINBITS, MAX_QUANTIZED, PAIR_TABLE_IDS, PairTable, pair_tables, quad_tables,
};

// Escape family indices in PAIR_TABLE_IDS (tables 16..23 and 24..31).
const FAMILY_16: usize = 13;
const FAMILY_24: usize = 14;
const CANDIDATES: usize = PAIR_TABLE_IDS.len();
// Sentinel for uncodable band; safe to sum across 22 bands.
const INVALID: i64 = 1 << 20;
const BANDS: usize = 22;
// Four 13-bit lane sums per u64 (max band sum 96 * 19 = 1824 < 2^13).
const PACKED_GROUPS: usize = 4;
const LANE_BITS: usize = 13;
const LANE_MASK: u64 = (1 << LANE_BITS) - 1;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct GranuleCode {
    pub values: [i32; GRANULE_LINES],
    pub global_gain: i64,
    // Pairs in big_values [0, 2 * big_values); count1 fills [2 * big_values, zero_start).
    pub big_values: usize,
    pub zero_start: usize,
    pub table_select: [u32; 3],
    // Band boundaries at region0 + 1 and region0 + region1 + 2.
    pub region0_count: usize,
    pub region1_count: usize,
    // 0 = table A, 1 = table B.
    pub count1_table: u32,
    pub part23_length: i64,
}

impl Default for GranuleCode {
    fn default() -> Self {
        Self {
            values: [0; GRANULE_LINES],
            global_gain: 0,
            big_values: 0,
            zero_start: 0,
            table_select: [0; 3],
            region0_count: 0,
            region1_count: 0,
            count1_table: 0,
            part23_length: 0,
        }
    }
}

fn magnitude(value: i32) -> usize {
    usize::try_from(value.unsigned_abs()).unwrap_or(usize::MAX)
}

fn whole(value: usize) -> i64 {
    i64::try_from(value).unwrap_or(i64::MAX)
}

#[derive(Debug)]
struct Derived {
    first_candidate: [usize; 16],
    packed: Box<[u64]>,
    // Indexed by (table_number << 8) | (x << 4) | y; 16..23 share 16, 24..31 share 24.
    flat_sizes: [usize; 32],
    flat_codes: Box<[u32]>,
    flat_lengths: Box<[u32]>,
    escape_16: Box<[u32]>,
    escape_24: Box<[u32]>,
    quads: [(Vec<u32>, Vec<u8>); 2],
}

fn escape_tables(first: u32) -> Box<[u32]> {
    (0..=MAX_QUANTIZED)
        .map(|largest| {
            let mut table = first;
            while 15
                + (1_usize
                    << LINBITS
                        .get(usize::try_from(table).unwrap_or(0))
                        .copied()
                        .unwrap_or(0))
                - 1
                < largest
            {
                table += 1;
            }
            table
        })
        .collect()
}

impl Derived {
    fn new() -> Self {
        let tables = pair_tables();
        let mut lengths = vec![INVALID; CANDIDATES * 256].into_boxed_slice();
        let mut largest_coded = [0_usize; CANDIDATES];
        for (candidate, table) in tables.iter().enumerate() {
            if let Some(top) = largest_coded.get_mut(candidate) {
                *top = table.size - 1;
            }
            for x in 0..table.size {
                for y in 0..table.size {
                    if let (Some(slot), Some(&length)) = (
                        lengths.get_mut(candidate * 256 + x * 16 + y),
                        table.lengths.get(x * table.size + y),
                    ) {
                        *slot = i64::from(length);
                    }
                }
            }
        }
        let first_candidate = core::array::from_fn(|largest| {
            largest_coded
                .iter()
                .position(|&top| top >= largest)
                .unwrap_or(FAMILY_16)
        });
        let valid = |candidate: usize, key: usize| -> u64 {
            let length = lengths
                .get(candidate * 256 + key)
                .copied()
                .unwrap_or(INVALID);
            if candidate < CANDIDATES && length < INVALID {
                u64::try_from(length).unwrap_or(0)
            } else {
                0
            }
        };
        let packed = (0..256 * PACKED_GROUPS)
            .map(|slot| {
                let (key, group) = (slot / PACKED_GROUPS, slot % PACKED_GROUPS);
                (0..4).fold(0_u64, |word, lane| {
                    word | (valid(4 * group + lane, key) << (LANE_BITS * lane))
                })
            })
            .collect();
        let mut flat_sizes = [0_usize; 32];
        let mut flat_codes = vec![0_u32; 32 * 256].into_boxed_slice();
        let mut flat_lengths = vec![0_u32; 32 * 256].into_boxed_slice();
        for number in 0..32_u32 {
            let own = PAIR_TABLE_IDS.iter().position(|&id| id == number);
            let shared = match number {
                24.. => PAIR_TABLE_IDS.iter().position(|&id| id == 24),
                16.. => PAIR_TABLE_IDS.iter().position(|&id| id == 16),
                _ => None,
            };
            let Some(table): Option<&PairTable> =
                own.or(shared).and_then(|index| tables.get(index))
            else {
                continue;
            };
            let base = usize::try_from(number).unwrap_or(0) << 8;
            if let Some(size) = flat_sizes.get_mut(base >> 8) {
                *size = table.size;
            }
            for x in 0..table.size {
                for y in 0..table.size {
                    let slot = base | (x << 4) | y;
                    if let (Some(code), Some(length)) =
                        (flat_codes.get_mut(slot), flat_lengths.get_mut(slot))
                    {
                        *code = table.codes.get(x * table.size + y).copied().unwrap_or(0);
                        *length =
                            u32::from(table.lengths.get(x * table.size + y).copied().unwrap_or(0));
                    }
                }
            }
        }
        Self {
            first_candidate,
            packed,
            flat_sizes,
            flat_codes,
            flat_lengths,
            escape_16: escape_tables(16),
            escape_24: escape_tables(24),
            quads: quad_tables(),
        }
    }
}

#[derive(Debug)]
pub(crate) struct HuffmanCoder {
    derived: Derived,
    sfb: [usize; BANDS + 1],
    band_largest: [usize; BANDS],
    prefix_largest: [usize; BANDS + 1],
    suffix_largest: [usize; BANDS + 1],
    // Escaped values (>= 15) over bands [0, b).
    escapes: [i64; BANDS + 1],
    // Prefix sums over bands [0, b) at candidate * (BANDS + 1) + b.
    costs: [i64; CANDIDATES * (BANDS + 1)],
    // Memoized tail cost (-1 = uncomputed for this granule).
    tail_cost: [i64; BANDS + 1],
    tail_table: [u32; BANDS + 1],
    big_signs: i64,
    table: u32,
}

impl HuffmanCoder {
    #[must_use]
    pub fn new(sfb_long: [usize; BANDS + 1]) -> Self {
        Self {
            derived: Derived::new(),
            sfb: sfb_long,
            band_largest: [0; BANDS],
            prefix_largest: [0; BANDS + 1],
            suffix_largest: [0; BANDS + 1],
            escapes: [0; BANDS + 1],
            costs: [0; CANDIDATES * (BANDS + 1)],
            tail_cost: [-1; BANDS + 1],
            tail_table: [0; BANDS + 1],
            big_signs: 0,
            table: 0,
        }
    }

    fn sfb_at(&self, index: usize) -> usize {
        self.sfb.get(index).copied().unwrap_or(GRANULE_LINES)
    }

    fn cost_at(&self, candidate: usize, band: usize) -> i64 {
        self.costs
            .get(candidate * (BANDS + 1) + band)
            .copied()
            .unwrap_or(0)
    }

    pub fn choose(&mut self, code: &mut GranuleCode) -> i64 {
        let value = |line: usize| code.values.get(line).copied().unwrap_or(0);
        let mut zero_start = GRANULE_LINES;
        while zero_start > 0 && value(zero_start - 1) == 0 && value(zero_start - 2) == 0 {
            zero_start -= 2;
        }
        let mut big_end = zero_start;
        while big_end >= 4 && (1..=4).all(|back| magnitude(value(big_end - back)) <= 1) {
            big_end -= 4;
        }
        code.zero_start = zero_start;
        code.big_values = big_end >> 1;

        let mut quad_bits_a = 0;
        let mut signs = 0;
        for at in (big_end..zero_start).step_by(4) {
            let [v, w, x, y] = [0, 1, 2, 3].map(|i| magnitude(value(at + i)));
            let index = (v << 3) | (w << 2) | (x << 1) | y;
            quad_bits_a += self.derived.quads[0]
                .1
                .get(index)
                .map_or(INVALID, |&length| i64::from(length));
            signs += whole(v + w + x + y);
        }
        let quad_bits_b = whole(zero_start - big_end); // table B spends 4 bits on every quadruple
        code.count1_table = u32::from(quad_bits_b < quad_bits_a);
        let quad_bits = quad_bits_b.min(quad_bits_a) + signs;

        if big_end == 0 {
            code.table_select = [0; 3];
            code.region0_count = 0;
            code.region1_count = 0;
            code.part23_length = quad_bits;
            return quad_bits;
        }
        let bands = self.measure_bands(&code.values, big_end);
        let signs = self.big_signs;

        // Side-info limits: region0 = [0, a) with a <= 16; region1 = [a, b) with b - a <= 8.
        self.tail_cost.fill(-1);
        let mut best = i64::MAX;
        for a in 1..=16 {
            let region_a = a.min(bands);
            let cost0 = self.region_cost(
                0,
                region_a,
                self.prefix_largest.get(region_a).copied().unwrap_or(0),
            );
            let table0 = self.table;
            if cost0 < best {
                let mut largest1 = 0;
                for b in a + 1..=(a + 8).min(BANDS) {
                    let region_b = b.min(bands);
                    if region_b > region_a {
                        largest1 =
                            largest1.max(self.band_largest.get(region_b - 1).copied().unwrap_or(0));
                    }
                    let cost2 = self.tail(region_b, bands);
                    if cost0 + cost2 < best {
                        let cost1 = self.region_cost(region_a, region_b, largest1);
                        let total = cost0 + cost1 + cost2;
                        if total < best {
                            best = total;
                            code.region0_count = a - 1;
                            code.region1_count = b - a - 1;
                            code.table_select = [
                                table0,
                                self.table,
                                self.tail_table.get(region_b).copied().unwrap_or(0),
                            ];
                        }
                    }
                    if region_b == bands {
                        break;
                    }
                }
            }
            if region_a == bands {
                break;
            }
        }
        code.part23_length = best + signs + quad_bits;
        code.part23_length
    }

    pub fn write(&self, writer: &mut BitWriter, code: &GranuleCode) {
        let value = |line: usize| code.values.get(line).copied().unwrap_or(0);
        let region1 = self.sfb_at(code.region0_count + 1);
        let region2 = self.sfb_at(code.region0_count + code.region1_count + 2);
        let big_end = code.big_values * 2;
        for at in (0..big_end).step_by(2) {
            let region = if at < region1 {
                0
            } else if at < region2 {
                1
            } else {
                2
            };
            let table = code.table_select.get(region).copied().unwrap_or(0);
            self.write_pair(writer, table, value(at), value(at + 1));
        }
        let [table_a, table_b] = &self.derived.quads;
        let (codes, lengths) = if code.count1_table == 0 {
            table_a
        } else {
            table_b
        };
        for at in (big_end..code.zero_start).step_by(4) {
            let quad = [0, 1, 2, 3].map(|i| value(at + i));
            let [v, w, x, y] = quad.map(magnitude);
            let index = (v << 3) | (w << 2) | (x << 1) | y;
            writer.put(
                codes.get(index).copied().unwrap_or(0),
                lengths.get(index).map_or(0, |&length| u32::from(length)),
            );
            for sample in quad {
                if sample != 0 {
                    writer.put(u32::from(sample < 0), 1);
                }
            }
        }
    }

    fn write_pair(&self, writer: &mut BitWriter, number: u32, x: i32, y: i32) {
        let number = usize::try_from(number).unwrap_or(0);
        let size = self.derived.flat_sizes.get(number).copied().unwrap_or(0);
        if size == 0 {
            return;
        }
        let linbits = LINBITS.get(number).copied().unwrap_or(0);
        let (ax, ay) = (magnitude(x), magnitude(y));
        let cx = if linbits > 0 && ax > 15 { 15 } else { ax };
        let cy = if linbits > 0 && ay > 15 { 15 } else { ay };
        let slot = (number << 8) | (cx << 4) | cy;
        writer.put(
            self.derived.flat_codes.get(slot).copied().unwrap_or(0),
            self.derived.flat_lengths.get(slot).copied().unwrap_or(0),
        );
        let escape = |magnitude: usize| u32::try_from(magnitude - 15).unwrap_or(0);
        if linbits > 0 && ax >= 15 {
            writer.put(escape(ax), linbits);
        }
        if ax != 0 {
            writer.put(u32::from(x < 0), 1);
        }
        if linbits > 0 && ay >= 15 {
            writer.put(escape(ay), linbits);
        }
        if ay != 0 {
            writer.put(u32::from(y < 0), 1);
        }
    }

    fn measure_bands(&mut self, values: &[i32; GRANULE_LINES], big_end: usize) -> usize {
        let mut signs = 0;
        let mut bands = 0;
        while self.sfb_at(bands) < big_end {
            bands += 1;
        }
        for candidate in 0..CANDIDATES {
            if let Some(cost) = self.costs.get_mut(candidate * (BANDS + 1)) {
                *cost = 0;
            }
        }
        for band in 0..bands {
            let from = self.sfb_at(band) >> 1;
            let to = self.sfb_at(band + 1).min(big_end) >> 1;
            let mut largest = 0;
            let mut escaped = 0;
            let mut groups = [0_u64; PACKED_GROUPS];
            for pair in from..to {
                let x = magnitude(values.get(2 * pair).copied().unwrap_or(0));
                let y = magnitude(values.get(2 * pair + 1).copied().unwrap_or(0));
                largest = largest.max(x).max(y);
                escaped += i64::from(x >= 15) + i64::from(y >= 15);
                signs += i64::from(x != 0) + i64::from(y != 0);
                let row = (x.min(15) * 16 + y.min(15)) * PACKED_GROUPS;
                for (group, sum) in groups.iter_mut().enumerate() {
                    *sum += self.derived.packed.get(row + group).copied().unwrap_or(0);
                }
            }
            if let Some(slot) = self.band_largest.get_mut(band) {
                *slot = largest;
            }
            let escapes_before = self.escapes.get(band).copied().unwrap_or(0);
            if let Some(slot) = self.escapes.get_mut(band + 1) {
                *slot = escapes_before + escaped;
            }
            let largest_before = self.prefix_largest.get(band).copied().unwrap_or(0);
            if let Some(slot) = self.prefix_largest.get_mut(band + 1) {
                *slot = largest.max(largest_before);
            }
            let first = if largest <= 15 {
                self.derived
                    .first_candidate
                    .get(largest)
                    .copied()
                    .unwrap_or(FAMILY_16)
            } else {
                FAMILY_16
            };
            for candidate in 0..CANDIDATES {
                let word = groups.get(candidate / 4).copied().unwrap_or(0);
                let band_sum = i64::try_from((word >> (LANE_BITS * (candidate % 4))) & LANE_MASK)
                    .unwrap_or(INVALID);
                let at = candidate * (BANDS + 1) + band;
                let before = self.costs.get(at).copied().unwrap_or(0);
                if let Some(cost) = self.costs.get_mut(at + 1) {
                    *cost = before
                        + if candidate >= first {
                            band_sum
                        } else {
                            INVALID
                        };
                }
            }
        }
        if let Some(slot) = self.suffix_largest.get_mut(bands) {
            *slot = 0;
        }
        for band in (0..bands).rev() {
            let after = self.suffix_largest.get(band + 1).copied().unwrap_or(0);
            let own = self.band_largest.get(band).copied().unwrap_or(0);
            if let Some(slot) = self.suffix_largest.get_mut(band) {
                *slot = own.max(after);
            }
        }
        self.big_signs = signs;
        bands
    }

    fn region_cost(&mut self, from: usize, to: usize, largest: usize) -> i64 {
        if from >= to || largest == 0 {
            self.table = 0;
            return 0;
        }
        let mut best = i64::MAX;
        let mut table = 0;
        if largest <= 15 {
            let first = self
                .derived
                .first_candidate
                .get(largest)
                .copied()
                .unwrap_or(FAMILY_16);
            for candidate in first..FAMILY_16 {
                let cost = self.cost_at(candidate, to) - self.cost_at(candidate, from);
                if cost < best {
                    best = cost;
                    table = PAIR_TABLE_IDS.get(candidate).copied().unwrap_or(0);
                }
            }
        }
        let escaped = self.escapes.get(to).copied().unwrap_or(0)
            - self.escapes.get(from).copied().unwrap_or(0);
        for (family, escapes) in [
            (FAMILY_16, &self.derived.escape_16),
            (FAMILY_24, &self.derived.escape_24),
        ] {
            let number = escapes.get(largest).copied().unwrap_or(0);
            let linbits = i64::from(
                LINBITS
                    .get(usize::try_from(number).unwrap_or(0))
                    .copied()
                    .unwrap_or(0),
            );
            let cost = self.cost_at(family, to) - self.cost_at(family, from) + escaped * linbits;
            if cost < best {
                best = cost;
                table = number;
            }
        }
        self.table = table;
        best
    }

    fn tail(&mut self, from: usize, bands: usize) -> i64 {
        let known = self.tail_cost.get(from).copied().unwrap_or(-1);
        if known >= 0 {
            return known;
        }
        let cost = self.region_cost(
            from,
            bands,
            self.suffix_largest.get(from).copied().unwrap_or(0),
        );
        if let (Some(slot), Some(table)) =
            (self.tail_cost.get_mut(from), self.tail_table.get_mut(from))
        {
            *slot = cost;
            *table = self.table;
        }
        cost
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mp3_tables::RATE_PARAMETERS;

    fn brute_pair_bits(tables: &[PairTable], number: usize, x: i32, y: i32) -> i64 {
        let ax = usize::try_from(x.unsigned_abs()).unwrap_or(usize::MAX);
        let ay = usize::try_from(y.unsigned_abs()).unwrap_or(usize::MAX);
        let table_idx = PAIR_TABLE_IDS.iter().position(|&id| {
            usize::try_from(id).ok()
                == Some(if (16..24).contains(&number) {
                    16
                } else if (24..32).contains(&number) {
                    24
                } else {
                    number
                })
        });
        let Some(table) = table_idx.and_then(|idx| tables.get(idx)) else {
            return if number == 0 && ax == 0 && ay == 0 {
                0
            } else {
                INVALID
            };
        };
        let linbits = LINBITS.get(number).copied().unwrap_or(0);
        let reach = if linbits > 0 {
            15 + ((1_usize << linbits) - 1)
        } else {
            table.size.saturating_sub(1)
        };
        if ax > reach || ay > reach {
            return INVALID;
        }
        let cx = ax.min(15);
        let cy = ay.min(15);
        let mut bits = i64::from(
            table
                .lengths
                .get(cx * table.size + cy)
                .copied()
                .unwrap_or(0),
        );
        if linbits > 0 && ax >= 15 {
            bits += i64::from(linbits);
        }
        if linbits > 0 && ay >= 15 {
            bits += i64::from(linbits);
        }
        bits + i64::from(ax > 0) + i64::from(ay > 0)
    }

    fn brute_best_region(
        tables: &[PairTable],
        values: &[i32; GRANULE_LINES],
        from: usize,
        to: usize,
    ) -> i64 {
        let mut best = INVALID;
        for number in 0..32_usize {
            if number == 4 || number == 14 {
                continue;
            }
            let mut bits = 0_i64;
            let mut at = from;
            while at < to && bits < INVALID {
                let x = values.get(at).copied().unwrap_or(0);
                let y = values.get(at + 1).copied().unwrap_or(0);
                let cost = brute_pair_bits(tables, number, x, y);
                if cost >= INVALID {
                    bits = INVALID;
                } else {
                    bits += cost;
                }
                at += 2;
            }
            best = best.min(bits);
        }
        best
    }

    fn brute_quad_bits(
        quads: &[(Vec<u32>, Vec<u8>); 2],
        values: &[i32; GRANULE_LINES],
        from: usize,
        to: usize,
        table: usize,
    ) -> i64 {
        let lengths = quads.get(table).map_or(&[][..], |(_, l)| l.as_slice());
        let mut bits = 0_i64;
        let mut at = from;
        while at < to {
            let mut idx = 0_usize;
            let mut signs = 0_i64;
            for k in 0..4 {
                let a = usize::try_from(values.get(at + k).copied().unwrap_or(0).unsigned_abs())
                    .unwrap_or(0);
                idx = idx * 2 + a;
                signs += i64::from(a > 0);
            }
            bits += i64::from(lengths.get(idx).copied().unwrap_or(0)) + signs;
            at += 4;
        }
        bits
    }

    #[test]
    fn chosen_split_and_tables_match_brute_force_optimum() {
        let sfb = RATE_PARAMETERS
            .get(1)
            .map_or(&[0; 23], |rate| &rate.sfb_long);
        let mut coder = HuffmanCoder::new(*sfb);
        let pairs = pair_tables();
        let quads = quad_tables();
        for seed in 1_u32..=30 {
            let mut state = seed.wrapping_mul(1_664_525).wrapping_add(288);
            let mut next = || -> f64 {
                state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                (f64::from(state) + 0.5) / 4_294_967_296.0
            };
            let r = next();
            let scale = 0.5 + 400.0 * r * r * r;
            let decay = 20.0 + 400.0 * next();
            let mut code = GranuleCode::default();
            for line in 0..GRANULE_LINES {
                let mag_f = libm::floor(
                    -libm::log(next())
                        * scale
                        * libm::exp(-f64::from(u32::try_from(line).unwrap_or(0)) / decay),
                );
                let mag = i32::try_from(crate::convert::whole_i64(mag_f))
                    .unwrap_or(i32::MAX)
                    .min(i32::try_from(MAX_QUANTIZED).unwrap_or(i32::MAX));
                if let Some(slot) = code.values.get_mut(line) {
                    *slot = if next() < 0.5 { -mag } else { mag };
                }
            }
            let bits = coder.choose(&mut code);
            let big_end = code.big_values * 2;
            let quad_opt = brute_quad_bits(&quads, &code.values, big_end, code.zero_start, 0).min(
                brute_quad_bits(&quads, &code.values, big_end, code.zero_start, 1),
            );
            let mut best = INVALID;
            for r0 in 0..=15_usize {
                for r1 in 0..=7_usize {
                    if r0 + r1 + 2 > 22 {
                        break;
                    }
                    let start1 = sfb
                        .get(r0 + 1)
                        .copied()
                        .unwrap_or(GRANULE_LINES)
                        .min(big_end);
                    let start2 = sfb
                        .get(r0 + r1 + 2)
                        .copied()
                        .unwrap_or(GRANULE_LINES)
                        .min(big_end);
                    let total = brute_best_region(&pairs, &code.values, 0, start1)
                        + brute_best_region(&pairs, &code.values, start1, start2)
                        + brute_best_region(&pairs, &code.values, start2, big_end);
                    best = best.min(total);
                }
            }
            assert_eq!(bits, best + quad_opt, "seed {seed}");
            assert_eq!(code.part23_length, bits);
            let mut writer = BitWriter::with_capacity(1024);
            coder.write(&mut writer, &code);
            assert_eq!(i64::try_from(writer.bit_position()).unwrap_or(-1), bits);
        }
    }
}
