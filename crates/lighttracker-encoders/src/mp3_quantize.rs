use alloc::boxed::Box;
use alloc::vec;

use crate::convert::{exact_f64_signed, whole_i64};
use crate::encoder::EncodeError;
use crate::mp3_huffman::{GranuleCode, HuffmanCoder};
use crate::mp3_tables::{GRANULE_LINES, MAX_QUANTIZED};
use crate::powers::{pow2_sixteenths, pow43};

pub(crate) const FRAME_GRANULES: usize = 4;
const LARGEST_GAIN: i64 = 255;
const GAINS: usize = 256;
// 12-bit part2_3_length field limit.
const MAX_PART23_BITS: i64 = 4095;
const INFEASIBLE: i64 = i64::MAX;
const MAX_QUANTIZED_F64: f64 = 8206.0;
const _: () = assert!(
    MAX_QUANTIZED == 8206,
    "MAX_QUANTIZED_F64 follows MAX_QUANTIZED"
);

#[derive(Debug)]
pub(crate) struct QuantizerTables {
    // 1 - 2^(-3/4): nearest-midpoint threshold between 0 and 1 after q^(4/3) reconstruction.
    rounding: f64,
    // 2^(-3(gain - 210)/16).
    scale: [f64; GAINS],
    // 2^((gain - 210)/4).
    step: [f64; GAINS],
    pow43: Box<[f64]>,
}

fn gain_index(gain: i64) -> Option<usize> {
    usize::try_from(gain).ok().filter(|&index| index < GAINS)
}

impl Default for QuantizerTables {
    fn default() -> Self {
        let shifted = |gain: usize| i32::try_from(gain).unwrap_or(0) - 210;
        Self {
            rounding: 1.0 - pow2_sixteenths(-12),
            scale: core::array::from_fn(|gain| pow2_sixteenths(-3 * shifted(gain))),
            step: core::array::from_fn(|gain| pow2_sixteenths(4 * shifted(gain))),
            pow43: (0..=8206_u32).map(pow43).collect(),
        }
    }
}

impl QuantizerTables {
    fn scale_at(&self, gain: i64) -> f64 {
        gain_index(gain)
            .and_then(|index| self.scale.get(index))
            .copied()
            .unwrap_or(0.0)
    }

    fn quantized(&self, power: f64, gain: i64) -> f64 {
        libm::floor(power * self.scale_at(gain) + self.rounding)
    }

    // Finest gain keeping peak <= MAX_QUANTIZED.
    fn floor_gain(&self, peak: f64) -> Result<i64, EncodeError> {
        if peak <= 0.0 {
            return Ok(0);
        }
        let estimate = libm::ceil(
            210.0 + (16.0 / 3.0) * libm::log2(peak / (MAX_QUANTIZED_F64 + 1.0 - self.rounding)),
        );
        let mut gain = whole_i64(estimate.clamp(0.0, 255.0));
        while gain > 0 && self.quantized(peak, gain - 1) <= MAX_QUANTIZED_F64 {
            gain -= 1;
        }
        while gain <= LARGEST_GAIN && self.quantized(peak, gain) > MAX_QUANTIZED_F64 {
            gain += 1;
        }
        if gain > LARGEST_GAIN {
            return Err(EncodeError::BeyondFormat);
        }
        Ok(gain)
    }
}

#[derive(Debug)]
pub(crate) struct RateControl {
    // Layout: gr0 ch0, gr0 ch1, gr1 ch0, gr1 ch1.
    pub spectra: Box<[f64]>,
    powers: Box<[f64]>,
    peaks: [f64; FRAME_GRANULES],
    floors: [i64; FRAME_GRANULES],
    energies: [f64; FRAME_GRANULES],
    trial: Box<GranuleCode>,
    error: f64,
    gains: [i64; FRAME_GRANULES],
    bits: [i64; FRAME_GRANULES],
    errors: [f64; FRAME_GRANULES],
    // -1 = no finer gain available.
    next_gains: [i64; FRAME_GRANULES],
    next_bits: [i64; FRAME_GRANULES],
    next_errors: [f64; FRAME_GRANULES],
    cached_stamp: Box<[u32]>,
    cached_bits: Box<[i64]>,
    cached_zero: Box<[usize]>,
    cached_split: Box<[usize]>,
    cached_tables: Box<[u32]>,
    stamp: u32,
    prepared: u32,
}

impl Default for RateControl {
    fn default() -> Self {
        let lines = FRAME_GRANULES * GRANULE_LINES;
        let slots = FRAME_GRANULES * GAINS;
        Self {
            spectra: vec![0.0; lines].into_boxed_slice(),
            powers: vec![0.0; lines].into_boxed_slice(),
            peaks: [0.0; FRAME_GRANULES],
            floors: [0; FRAME_GRANULES],
            energies: [0.0; FRAME_GRANULES],
            trial: Box::default(),
            error: 0.0,
            gains: [0; FRAME_GRANULES],
            bits: [0; FRAME_GRANULES],
            errors: [0.0; FRAME_GRANULES],
            next_gains: [0; FRAME_GRANULES],
            next_bits: [0; FRAME_GRANULES],
            next_errors: [0.0; FRAME_GRANULES],
            cached_stamp: vec![0; slots].into_boxed_slice(),
            cached_bits: vec![0; slots].into_boxed_slice(),
            cached_zero: vec![GRANULE_LINES; slots].into_boxed_slice(),
            cached_split: vec![0; slots].into_boxed_slice(),
            cached_tables: vec![0; slots].into_boxed_slice(),
            stamp: 0,
            prepared: 0,
        }
    }
}

fn read<T: Copy>(values: &[T], index: usize, absent: T) -> T {
    values.get(index).copied().unwrap_or(absent)
}

fn write<T>(values: &mut [T], index: usize, value: T) {
    if let Some(slot) = values.get_mut(index) {
        *slot = value;
    }
}

fn slot_of(granule: usize, gain: i64) -> usize {
    granule * GAINS + gain_index(gain).unwrap_or(0)
}

impl RateControl {
    pub const fn prepare(&mut self) {
        self.stamp = self.stamp.wrapping_add(1);
        self.prepared = 0;
    }

    fn ensure(&mut self, tables: &QuantizerTables, granule: usize) -> Result<(), EncodeError> {
        let mask = 1 << granule;
        if self.prepared & mask != 0 {
            return Ok(());
        }
        self.prepared |= mask;
        let mut peak = 0.0;
        let mut energy = 0.0;
        let base = granule * GRANULE_LINES;
        let lines = self
            .spectra
            .get(base..base + GRANULE_LINES)
            .unwrap_or_default();
        for (power_slot, &value) in self.powers.iter_mut().skip(base).zip(lines) {
            energy += value * value;
            let size = value.abs();
            let power = libm::sqrt(size * libm::sqrt(size)); // size^(3/4)
            *power_slot = power;
            if power > peak {
                peak = power;
            }
        }
        write(&mut self.peaks, granule, peak);
        write(&mut self.energies, granule, energy);
        write(&mut self.floors, granule, tables.floor_gain(peak)?);
        Ok(())
    }

    pub fn frame_bits(
        &mut self,
        tables: &QuantizerTables,
        huffman: &mut HuffmanCoder,
        gain: i64,
        budget: i64,
    ) -> Result<i64, EncodeError> {
        let mut total = 0;
        for granule in 0..FRAME_GRANULES {
            self.ensure(tables, granule)?;
            if gain < read(&self.floors, granule, 0) {
                return Ok(INFEASIBLE);
            }
            let bits = self.evaluate(tables, huffman, granule, gain, false);
            if bits > MAX_PART23_BITS {
                return Ok(INFEASIBLE);
            }
            total += bits;
            if total > budget {
                return Ok(INFEASIBLE);
            }
        }
        Ok(total)
    }

    pub fn common_gain(
        &mut self,
        tables: &QuantizerTables,
        huffman: &mut HuffmanCoder,
        budget: i64,
        start: i64,
    ) -> Result<i64, EncodeError> {
        let mut lowest = 0;
        for granule in 0..FRAME_GRANULES {
            self.ensure(tables, granule)?;
            lowest = lowest.max(read(&self.floors, granule, 0));
        }
        let mut feasible = LARGEST_GAIN.min(lowest.max(start));
        let mut infeasible = lowest - 1;
        if self.frame_bits(tables, huffman, feasible, budget)? <= budget {
            let mut step = 1;
            while feasible > lowest {
                let probe = lowest.max(feasible - step);
                if self.frame_bits(tables, huffman, probe, budget)? > budget {
                    infeasible = probe;
                    break;
                }
                feasible = probe;
                step *= 2;
            }
        } else {
            infeasible = feasible;
            let mut step = 1;
            loop {
                if infeasible == LARGEST_GAIN {
                    return Err(EncodeError::BeyondFormat);
                }
                let probe = LARGEST_GAIN.min(infeasible + step);
                if self.frame_bits(tables, huffman, probe, budget)? <= budget {
                    feasible = probe;
                    break;
                }
                infeasible = probe;
                step *= 2;
            }
        }
        while feasible - infeasible > 1 {
            let middle = (feasible + infeasible) >> 1;
            if self.frame_bits(tables, huffman, middle, budget)? <= budget {
                feasible = middle;
            } else {
                infeasible = middle;
            }
        }
        Ok(feasible)
    }

    // Refines per-granule gains greedily by max squared-error reduction per added bit.
    pub fn allocate(
        &mut self,
        tables: &QuantizerTables,
        huffman: &mut HuffmanCoder,
        budget: i64,
        common: i64,
        codes: &mut [GranuleCode; FRAME_GRANULES],
    ) -> Result<(), EncodeError> {
        let mut total = 0;
        for granule in 0..FRAME_GRANULES {
            self.ensure(tables, granule)?;
            write(&mut self.gains, granule, common);
            let bits = self.evaluate(tables, huffman, granule, common, true);
            write(&mut self.bits, granule, bits);
            write(&mut self.errors, granule, self.error);
            total += bits;
            self.propose(tables, huffman, granule);
        }
        loop {
            let mut chosen = None;
            let mut best_gain = 0.0;
            for granule in 0..FRAME_GRANULES {
                if read(&self.next_gains, granule, -1) < 0 {
                    continue;
                }
                let bits = read(&self.next_bits, granule, 0);
                let added = bits - read(&self.bits, granule, 0);
                let removed =
                    read(&self.errors, granule, 0.0) - read(&self.next_errors, granule, 0.0);
                if bits > MAX_PART23_BITS || total + added > budget || removed <= 0.0 {
                    continue;
                }
                let gain_per_bit = removed / exact_f64_signed(added.max(1));
                if gain_per_bit > best_gain {
                    best_gain = gain_per_bit;
                    chosen = Some(granule);
                }
            }
            let Some(chosen) = chosen else {
                break;
            };
            total += read(&self.next_bits, chosen, 0) - read(&self.bits, chosen, 0);
            write(&mut self.gains, chosen, read(&self.next_gains, chosen, 0));
            write(&mut self.bits, chosen, read(&self.next_bits, chosen, 0));
            write(
                &mut self.errors,
                chosen,
                read(&self.next_errors, chosen, 0.0),
            );
            self.propose(tables, huffman, chosen);
        }
        for (granule, code) in codes.iter_mut().enumerate() {
            let gain = read(&self.gains, granule, 0);
            let slot = slot_of(granule, gain);
            let zero_start = read(&self.cached_zero, slot, GRANULE_LINES);
            let split = read(&self.cached_split, slot, 0);
            let chosen_tables = read(&self.cached_tables, slot, 0);
            quantize(
                &self.powers,
                tables,
                granule,
                gain,
                &mut code.values,
                zero_start,
            );
            if let Some(rest) = code.values.get_mut(zero_start..) {
                rest.fill(0);
            }
            code.global_gain = gain;
            code.zero_start = zero_start;
            code.big_values = split & 0x3ff;
            code.region0_count = (split >> 10) & 0xf;
            code.region1_count = (split >> 14) & 0x7;
            code.count1_table = u32::try_from((split >> 17) & 0x1).unwrap_or(0);
            code.table_select = [
                chosen_tables & 0xff,
                (chosen_tables >> 8) & 0xff,
                (chosen_tables >> 16) & 0xff,
            ];
            code.part23_length = read(&self.bits, granule, 0);
            let base = granule * GRANULE_LINES;
            for (line, value) in code.values.iter_mut().enumerate().take(zero_start) {
                if read(&self.spectra, base + line, 0.0) < 0.0 {
                    *value = -*value;
                }
            }
        }
        Ok(())
    }

    fn propose(&mut self, tables: &QuantizerTables, huffman: &mut HuffmanCoder, granule: usize) {
        let peak = read(&self.peaks, granule, 0.0);
        let gain = read(&self.gains, granule, 0);
        let mut next = gain - 1;
        if read(&self.bits, granule, 0) == 0 && peak > 0.0 {
            // Skip silent gains directly to the coarsest gain where peak quantizes to 1.
            let coarsest =
                libm::floor(210.0 + (16.0 / 3.0) * libm::log2(peak / (1.0 - tables.rounding)));
            next = next.min(whole_i64(coarsest));
            while next < LARGEST_GAIN && tables.quantized(peak, next + 1) >= 1.0 {
                next += 1;
            }
            while next >= 0 && tables.quantized(peak, next) < 1.0 {
                next -= 1;
            }
            next = next.min(gain - 1);
        }
        if peak <= 0.0 || next < read(&self.floors, granule, 0) {
            write(&mut self.next_gains, granule, -1);
            return;
        }
        write(&mut self.next_gains, granule, next);
        let bits = self.evaluate(tables, huffman, granule, next, true);
        write(&mut self.next_bits, granule, bits);
        write(&mut self.next_errors, granule, self.error);
    }

    fn evaluate(
        &mut self,
        tables: &QuantizerTables,
        huffman: &mut HuffmanCoder,
        granule: usize,
        gain: i64,
        measure: bool,
    ) -> i64 {
        let slot = slot_of(granule, gain);
        let hit = read(&self.cached_stamp, slot, 0) == self.stamp;
        let mut bits = if hit {
            read(&self.cached_bits, slot, 0)
        } else {
            -1
        };
        let mut zero_start = if hit {
            read(&self.cached_zero, slot, GRANULE_LINES)
        } else {
            GRANULE_LINES
        };
        if hit && !measure {
            return bits;
        }
        if hit {
            quantize(
                &self.powers,
                tables,
                granule,
                gain,
                &mut self.trial.values,
                zero_start,
            );
        } else {
            quantize(
                &self.powers,
                tables,
                granule,
                gain,
                &mut self.trial.values,
                GRANULE_LINES,
            );
            let trial = &mut self.trial;
            bits = huffman.choose(trial);
            zero_start = trial.zero_start;
            let split = trial.big_values
                | (trial.region0_count << 10)
                | (trial.region1_count << 14)
                | (usize::try_from(trial.count1_table).unwrap_or(0) << 17);
            let [t0, t1, t2] = trial.table_select;
            write(&mut self.cached_stamp, slot, self.stamp);
            write(&mut self.cached_bits, slot, bits);
            write(&mut self.cached_zero, slot, zero_start);
            write(&mut self.cached_split, slot, split);
            write(&mut self.cached_tables, slot, t0 | (t1 << 8) | (t2 << 16));
        }
        if measure {
            let step = gain_index(gain)
                .and_then(|index| tables.step.get(index))
                .copied()
                .unwrap_or(0.0);
            let base = granule * GRANULE_LINES;
            let mut error = read(&self.energies, granule, 0.0);
            for (line, &value) in self.trial.values.iter().enumerate().take(zero_start) {
                let rebuilt = read(&tables.pow43, usize::try_from(value).unwrap_or(0), 0.0) * step;
                error += rebuilt * (rebuilt - 2.0 * read(&self.spectra, base + line, 0.0).abs());
            }
            self.error = error;
        }
        bits
    }
}

fn quantize(
    powers: &[f64],
    tables: &QuantizerTables,
    granule: usize,
    gain: i64,
    values: &mut [i32; GRANULE_LINES],
    limit: usize,
) {
    let scale = tables.scale_at(gain);
    let base = granule * GRANULE_LINES;
    let powers = powers.get(base..base + GRANULE_LINES).unwrap_or_default();
    for (value, &power) in values.iter_mut().zip(powers).take(limit) {
        *value = i32::try_from(whole_i64(libm::floor(power * scale + tables.rounding)))
            .unwrap_or(i32::MAX);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bit_writer::BitWriter;
    use crate::mp3_tables::RATE_PARAMETERS;

    fn pow075(size: f64) -> f64 {
        libm::sqrt(size * libm::sqrt(size))
    }

    fn fill_spectra(control: &mut RateControl, seed: u32) {
        let mut state = seed;
        let mut next = || -> f64 {
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (f64::from(state) + 0.5) / 4_294_967_296.0
        };
        for granule in 0..FRAME_GRANULES {
            let r = next();
            let scale = 0.3 * r * r;
            let decay = 30.0 + 300.0 * next();
            for line in 0..GRANULE_LINES {
                let size = -libm::log(next())
                    * scale
                    * libm::exp(-f64::from(u32::try_from(line).unwrap_or(0)) / decay);
                let signed = if next() < 0.5 { -size } else { size };
                write(&mut control.spectra, granule * GRANULE_LINES + line, signed);
            }
        }
        control.prepare();
    }

    #[test]
    fn quantize_threshold_and_every_reconstruction_point_holds() {
        let tables = QuantizerTables::default();
        for gain in [0_i64, 100, 179, 210, 255] {
            let step = libm::exp2(f64::from(i32::try_from(gain - 210).unwrap_or(0)) / 4.0);
            assert_eq!(
                whole_i64(tables.quantized(pow075(0.5 * step * (1.0 + 1e-9)), gain)),
                1,
                "gain {gain}"
            );
            assert_eq!(
                whole_i64(tables.quantized(pow075(0.5 * step * (1.0 - 1e-9)), gain)),
                0,
                "gain {gain}"
            );
        }
        for gain in [60_i64, 210] {
            let step = gain_index(gain)
                .and_then(|idx| tables.step.get(idx))
                .copied()
                .unwrap_or(0.0);
            for q in 0..=MAX_QUANTIZED {
                let p43 = read(&tables.pow43, q, 0.0);
                assert_eq!(
                    whole_i64(tables.quantized(pow075(p43 * step), gain)),
                    i64::try_from(q).unwrap_or(-1),
                    "q {q} at gain {gain}"
                );
            }
        }
    }

    #[test]
    fn floor_gain_is_finest_gain_within_bitstream_limit() -> Result<(), EncodeError> {
        let tables = QuantizerTables::default();
        assert_eq!(tables.floor_gain(0.0)?, 0);
        let mut state = 8206_u32;
        for _ in 0..500 {
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let peak = 1e-6 + (f64::from(state) / 4_294_967_296.0) * 3000.0;
            let gain = tables.floor_gain(peak)?;
            assert!(tables.quantized(peak, gain) <= MAX_QUANTIZED_F64);
            if gain > 0 {
                assert!(tables.quantized(peak, gain - 1) > MAX_QUANTIZED_F64);
            }
        }
        Ok(())
    }

    #[test]
    fn common_gain_and_allocation_are_optimal_and_non_degrading() -> Result<(), EncodeError> {
        let tables = QuantizerTables::default();
        let sfb = RATE_PARAMETERS
            .first()
            .map_or(&[0; 23], |rate| &rate.sfb_long);
        let mut huffman = HuffmanCoder::new(*sfb);
        let mut control = RateControl::default();
        for case in 1_u32..=25 {
            let budget = 2000 + i64::from((case * 233) % 6065);
            fill_spectra(&mut control, case * 1152 + 7);
            let first_gain = control.common_gain(&tables, &mut huffman, budget, 0)?;
            for start in [120_i64, 200, 255] {
                assert_eq!(
                    control.common_gain(&tables, &mut huffman, budget, start)?,
                    first_gain
                );
            }
            assert!(control.frame_bits(&tables, &mut huffman, first_gain, budget)? <= budget);
            if first_gain > 0 {
                assert!(
                    control.frame_bits(&tables, &mut huffman, first_gain - 1, budget)? > budget
                );
            }
            let mut codes: [GranuleCode; FRAME_GRANULES] =
                core::array::from_fn(|_| GranuleCode::default());
            control.allocate(&tables, &mut huffman, budget, first_gain, &mut codes)?;
            let mut total = 0;
            for (granule, code) in codes.iter().enumerate() {
                assert!(code.global_gain <= first_gain && code.part23_length <= MAX_PART23_BITS);
                total += code.part23_length;
                let mut writer = BitWriter::with_capacity(600);
                huffman.write(&mut writer, code);
                assert_eq!(
                    i64::try_from(writer.bit_position()).unwrap_or(-1),
                    code.part23_length
                );
                let step_refined = gain_index(code.global_gain)
                    .and_then(|idx| tables.step.get(idx))
                    .copied()
                    .unwrap_or(0.0);
                let step_common = gain_index(first_gain)
                    .and_then(|idx| tables.step.get(idx))
                    .copied()
                    .unwrap_or(0.0);
                let mut refined_err = 0.0;
                let mut unrefined_err = 0.0;
                for line in 0..GRANULE_LINES {
                    let value = read(&control.spectra, granule * GRANULE_LINES + line, 0.0);
                    let q = code.values.get(line).copied().unwrap_or(0);
                    let q_abs = usize::try_from(q.unsigned_abs()).unwrap_or(0);
                    let q_sign = if q < 0 {
                        -1.0
                    } else if q > 0 {
                        1.0
                    } else {
                        0.0
                    };
                    let rebuilt = q_sign * read(&tables.pow43, q_abs, 0.0) * step_refined;
                    refined_err += (value - rebuilt) * (value - rebuilt);
                    let at_common = usize::try_from(whole_i64(
                        tables.quantized(pow075(value.abs()), first_gain),
                    ))
                    .unwrap_or(0);
                    let diff = value.abs() - read(&tables.pow43, at_common, 0.0) * step_common;
                    unrefined_err += diff * diff;
                    if q != 0 {
                        assert_eq!(q < 0, value < 0.0);
                    }
                }
                assert!(refined_err <= unrefined_err * (1.0 + 1e-12));
            }
            assert!(total <= budget);
        }
        Ok(())
    }
}
