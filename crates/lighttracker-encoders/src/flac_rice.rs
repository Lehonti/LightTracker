use crate::convert::{exact_f64, exact_f64_signed, floor_log2_index, max_nan};

const MAX_PARTITION_ORDER: u32 = 6;
const FINEST_PARTITIONS: usize = 1 << MAX_PARTITION_ORDER;
// 4-bit RICE caps at 14 (15 escapes); 5-bit RICE2 at 30.
const RICE_LIMIT: u32 = 14;
const RICE2_LIMIT: u32 = 30;
const PARAMETER_SLOTS: usize = 31;
// 6 bit-counts packed into 8-bit lanes (requires partition <= 255 residuals).
const LANE_BITS: u32 = 6;
const LANE_LIMIT: usize = 255;

const BIT_LANES: [u64; 64] = bit_lanes();

#[expect(
    clippy::indexing_slicing,
    reason = "const table construction: `index` runs over the table's own 0..64"
)]
const fn bit_lanes() -> [u64; 64] {
    let mut table = [0_u64; 64];
    let mut index = 0_usize;
    let mut value = 0_u64;
    while index < 64 {
        let mut lanes = 0_u64;
        let mut bit = 0;
        while bit < 6 {
            lanes += ((value >> bit) & 1) << (8 * bit);
            bit += 1;
        }
        table[index] = lanes;
        index += 1;
        value += 1;
    }
    table
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct RiceCoding {
    pub partition_order: u32,
    // 4 (RICE) or 5 (RICE2).
    pub parameter_bits: u32,
    pub parameters: [u32; FINEST_PARTITIONS],
    pub bits: u64,
}

impl Default for RiceCoding {
    fn default() -> Self {
        Self {
            partition_order: 0,
            parameter_bits: 4,
            parameters: [0; FINEST_PARTITIONS],
            bits: 0,
        }
    }
}

fn rice_bound_at(total: f64, count: f64, k: u32) -> f64 {
    let scale = f64::from(1_u32 << k);
    count * f64::from(k + 1) + max_nan(0.0, (total - count * (scale - 1.0)) / scale)
}

// Convex lower bound over k in 0..=30: floor(u / 2^k) >= max(0, (u - (2^k - 1)) / 2^k).
fn rice_lower_bound(total: f64, count: f64) -> f64 {
    let mut k = if total > count {
        floor_log2_index(total / count).min(RICE2_LIMIT)
    } else {
        0
    };
    let mut value = rice_bound_at(total, count, k);
    while k > 0 {
        let left = rice_bound_at(total, count, k - 1);
        if left >= value {
            break;
        }
        value = left;
        k -= 1;
    }
    while k < RICE2_LIMIT {
        let right = rice_bound_at(total, count, k + 1);
        if right >= value {
            break;
        }
        value = right;
        k += 1;
    }
    value
}

#[derive(Debug)]
pub(crate) struct RiceSearch {
    // Per partition and k: sum of folded >> k; rows merge in place from finest level up.
    sums: [u64; FINEST_PARTITIONS * PARAMETER_SLOTS],
    totals: [u64; FINEST_PARTITIONS],
    // Level P starts at 2^P - 1.
    level_parameters: [u32; 2 * FINEST_PARTITIONS],
    trial: RiceCoding,
    wide: RiceCoding,
}

impl Default for RiceSearch {
    fn default() -> Self {
        Self {
            sums: [0; FINEST_PARTITIONS * PARAMETER_SLOTS],
            totals: [0; FINEST_PARTITIONS],
            level_parameters: [0; 2 * FINEST_PARTITIONS],
            trial: RiceCoding::default(),
            wide: RiceCoding::default(),
        }
    }
}

fn partition(folded: &[u32], p: usize, size: usize, order: usize) -> &[u32] {
    let start = if p == 0 { order } else { p * size };
    folded.get(start..(p + 1) * size).unwrap_or_default()
}

fn count_of(p: usize, size: usize, order: usize) -> u64 {
    u64::try_from(if p == 0 { size - order } else { size }).unwrap_or(u64::MAX)
}

fn slot(row: usize, k: u32) -> usize {
    row + usize::try_from(k).unwrap_or(PARAMETER_SLOTS)
}

impl RiceSearch {
    fn sum(&self, row: usize, k: u32) -> u64 {
        self.sums.get(slot(row, k)).copied().unwrap_or(0)
    }

    fn set_sum(&mut self, row: usize, k: u32, value: u64) {
        if let Some(cell) = self.sums.get_mut(slot(row, k)) {
            *cell = value;
        }
    }

    #[must_use]
    pub const fn trial(&self) -> &RiceCoding {
        &self.trial
    }

    // Exact search pruned by a strict lower bound; stores result in `trial` iff `< budget`.
    pub fn choose(&mut self, folded: &[u32], order: usize, length: usize, budget: i64) -> bool {
        let mut finest = MAX_PARTITION_ORDER;
        while finest > 0 && (!length.is_multiple_of(1 << finest) || length >> finest <= order) {
            finest -= 1;
        }
        let size = length >> finest;
        let mut bound = 2.0 + 4.0 + 4.0; // method + partition order + min one 4-bit param
        for p in 0..1_usize << finest {
            let total: u64 = partition(folded, p, size, order)
                .iter()
                .map(|&u| u64::from(u))
                .sum();
            if let Some(cell) = self.totals.get_mut(p) {
                *cell = total;
            }
            bound += rice_lower_bound(exact_f64(total), exact_f64(count_of(p, size, order)));
        }
        if bound >= exact_f64_signed(budget) {
            return false;
        }
        let wants_wider = self.search(folded, order, length, finest, RICE_LIMIT, 4, false);
        if wants_wider {
            let _ = self.search(folded, order, length, finest, RICE2_LIMIT, 5, true);
            if self.wide.bits < self.trial.bits {
                self.trial = self.wide;
            }
        }
        i64::try_from(self.trial.bits).is_ok_and(|bits| bits < budget)
    }

    // Exact search over orders 0..=finest and k in 0..=limit (convexity keeps merged optima within finest optima).
    // Returns whether any partition wanted k > limit.
    #[expect(
        clippy::too_many_arguments,
        reason = "the page's #searchRice signature: residual, warm-up, length, finest order, limit, width, target"
    )]
    fn search(
        &mut self,
        folded: &[u32],
        order: usize,
        length: usize,
        finest: u32,
        limit: u32,
        parameter_bits: u32,
        into_wide: bool,
    ) -> bool {
        let partitions = 1_usize << finest;
        let size = length >> finest;
        let mut low = limit;
        let mut high = 0;
        for p in 0..partitions {
            let mean = exact_f64(self.totals.get(p).copied().unwrap_or(0))
                / exact_f64(count_of(p, size, order));
            let estimate = if mean < 1.0 {
                0
            } else {
                floor_log2_index(mean).min(limit)
            };
            low = low.min(estimate.saturating_sub(1));
            high = high.max(limit.min(estimate + 1));
        }
        if size <= LANE_LIMIT {
            self.sum_columns(folded, order, finest, size, low, high);
        } else {
            for k in low..=high {
                self.sum_column(folded, order, finest, size, k);
            }
        }
        loop {
            let mut widen_low = false;
            let mut widen_high = false;
            for p in 0..partitions {
                let count = count_of(p, size, order);
                let row = p * PARAMETER_SLOTS;
                // Convex in k: rising at `low` means a smaller k may be cheaper; falling at `high`, a larger one.
                if low > 0 && count + self.sum(row, low + 1) > self.sum(row, low) {
                    widen_low = true;
                }
                if high < limit && self.sum(row, high - 1) > count + self.sum(row, high) {
                    widen_high = true;
                }
            }
            if !widen_low && !widen_high {
                break;
            }
            if widen_low {
                low -= 1;
                self.sum_column(folded, order, finest, size, low);
            }
            if widen_high {
                high += 1;
                self.sum_column(folded, order, finest, size, high);
            }
        }
        let wants_wider =
            high == limit && limit < RICE2_LIMIT && self.reaches_limit(order, finest, size, limit);

        let mut best_bits = u64::MAX;
        let mut best_order = 0;
        for level in (0..=finest).rev() {
            let nodes = 1_usize << level;
            let node_size = length >> level;
            let mut level_bits = 0_u64;
            for node in 0..nodes {
                let count = count_of(node, node_size, order);
                let row = node * PARAMETER_SLOTS;
                let mut node_best = u64::MAX;
                let mut node_parameter = low;
                for k in low..=high {
                    let bits = count * u64::from(k + 1) + self.sum(row, k);
                    if bits < node_best {
                        node_best = bits;
                        node_parameter = k;
                    }
                }
                if let Some(cell) = self.level_parameters.get_mut(nodes - 1 + node) {
                    *cell = node_parameter;
                }
                level_bits += u64::from(parameter_bits) + node_best;
            }
            if level_bits <= best_bits {
                best_bits = level_bits;
                best_order = level;
            }
            if level > 0 {
                for node in 0..nodes >> 1 {
                    for k in low..=high {
                        let merged = self.sum(2 * node * PARAMETER_SLOTS, k)
                            + self.sum((2 * node + 1) * PARAMETER_SLOTS, k);
                        self.set_sum(node * PARAMETER_SLOTS, k, merged);
                    }
                }
            }
        }
        let first = (1_usize << best_order) - 1;
        let out = if into_wide {
            &mut self.wide
        } else {
            &mut self.trial
        };
        out.partition_order = best_order;
        out.parameter_bits = parameter_bits;
        for (node, parameter) in out.parameters.iter_mut().take(1 << best_order).enumerate() {
            *parameter = self
                .level_parameters
                .get(first + node)
                .copied()
                .unwrap_or(0);
        }
        out.bits = 2 + 4 + best_bits;
        wants_wider
    }

    // sum(u >> (k + 1)) = (sum(u >> k) - count_bit_k) / 2, packing 6 bit-counts per pass.
    fn sum_columns(
        &mut self,
        folded: &[u32],
        order: usize,
        finest: u32,
        size: usize,
        low: u32,
        high: u32,
    ) {
        for p in 0..1_usize << finest {
            let row = p * PARAMETER_SLOTS;
            let residuals = partition(folded, p, size, order);
            let mut group = low;
            while group == low || group < high {
                let mut base = 0_u64;
                let mut lanes = 0_u64;
                for &u in residuals {
                    let shifted = u >> group;
                    base += u64::from(shifted);
                    lanes += BIT_LANES
                        .get(usize::try_from(shifted & 63).unwrap_or(0))
                        .copied()
                        .unwrap_or(0);
                }
                self.set_sum(row, group, base);
                for k in group..high.min(group + LANE_BITS) {
                    let ones = (lanes >> (8 * (k - group))) & 0xff;
                    let next = (self.sum(row, k) - ones) / 2;
                    self.set_sum(row, k + 1, next);
                }
                group += LANE_BITS;
            }
        }
    }

    fn sum_column(&mut self, folded: &[u32], order: usize, finest: u32, size: usize, k: u32) {
        for p in 0..1_usize << finest {
            let sum = partition(folded, p, size, order)
                .iter()
                .map(|&u| u64::from(u >> k))
                .sum();
            self.set_sum(p * PARAMETER_SLOTS, k, sum);
        }
    }

    fn reaches_limit(&self, order: usize, finest: u32, size: usize, limit: u32) -> bool {
        (0..1_usize << finest).any(|p| {
            let count = count_of(p, size, order);
            let row = p * PARAMETER_SLOTS;
            count * u64::from(limit) + self.sum(row, limit - 1)
                > count * u64::from(limit + 1) + self.sum(row, limit)
        })
    }
}
