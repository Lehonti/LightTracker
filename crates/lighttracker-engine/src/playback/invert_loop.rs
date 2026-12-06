use alloc::boxed::Box;
use alloc::vec;
use alloc::vec::Vec;
use core::num::NonZeroU8;

use crate::convert::u32_to_usize;
use crate::model::{CELL_BYTES, CellField, CommandsSet, Module, Sample, SampleLoop, SampleLoops};
use crate::playback::channel::Channel;
use crate::tables::Effect;

// ProTracker funkTable / libopenmpt ModEFxTable: per-tick accumulator increments; step triggers at 128.
const INVERT_SPEEDS: [u8; 16] = [0, 5, 6, 7, 8, 10, 11, 13, 16, 19, 22, 26, 32, 43, 64, 128];

const STEP_COUNT: u8 = 128;

const INVERT_LOOP_SUB_COMMAND: u8 = 0xf;

// 8-bit sample inversion is bitwise complement: (-1 - byte) / 128 = -level - 1/128.
const LEVEL_STEP: f32 = 1.0 / 128.0;

#[derive(Debug, Clone, PartialEq)]
struct InvertedSample {
    frames: Box<[f32]>,
    loop_start: usize,
    loop_length: usize,
    inverted: Box<[u64]>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct InvertedFrames(Box<[Option<Box<[u64]>>]>);

// Per-engine copy of forward-looped samples mutated in place by ProTracker EFx (shared across voices).
#[derive(Debug, Clone, PartialEq)]
pub struct InvertedLoops {
    samples: Box<[Option<InvertedSample>]>,
}

fn inverted_level(level: f32) -> f32 {
    -level - LEVEL_STEP
}

fn holds_invert_loop(module: &Module) -> bool {
    module.patterns().iter().any(|pattern| {
        pattern.cells().chunks_exact(CELL_BYTES).any(|cell| {
            let effect = cell.get(CellField::Effect.offset()).copied().unwrap_or(0);
            let parameter = cell
                .get(CellField::Parameter.offset())
                .copied()
                .unwrap_or(0);
            effect == Effect::Extended.as_u8() && parameter >> 4 == INVERT_LOOP_SUB_COMMAND
        })
    })
}

impl InvertedSample {
    fn toggle(&mut self, offset: usize) {
        if let Some(level) = self.frames.get_mut(self.loop_start + offset) {
            *level = inverted_level(*level);
        }
        if let Some(word) = self.inverted.get_mut(offset / 64) {
            *word ^= 1_u64 << (offset % 64);
        }
    }

    fn rebuild(&mut self, own: &[f32], inverted: &[u64]) {
        self.frames.copy_from_slice(own);
        self.inverted.copy_from_slice(inverted);
        if self.inverted.iter().all(|&word| word == 0) {
            return;
        }
        for offset in 0..self.loop_length {
            let set = self
                .inverted
                .get(offset / 64)
                .is_some_and(|word| word & (1_u64 << (offset % 64)) != 0);
            if set && let Some(level) = self.frames.get_mut(self.loop_start + offset) {
                *level = inverted_level(*level);
            }
        }
    }
}

impl InvertedLoops {
    #[must_use]
    pub(super) fn of(module: &Module) -> Option<Self> {
        let rules = module.rules();
        if matches!(rules.sample_loops, SampleLoops::Plain)
            || !matches!(rules.commands, CommandsSet::FastTracker)
            || !holds_invert_loop(module)
        {
            return None;
        }
        let samples = module
            .instruments()
            .iter()
            .map(|instrument| {
                let sample = instrument.samples().first();
                match sample.map(Sample::loop_) {
                    Some(SampleLoop::Forward(span)) => {
                        let loop_length = u32_to_usize(span.length().get());
                        Some(InvertedSample {
                            frames: sample.map_or_else(Box::default, |s| Box::from(s.data())),
                            loop_start: u32_to_usize(span.start()),
                            loop_length,
                            inverted: vec![0_u64; loop_length.div_ceil(64)].into_boxed_slice(),
                        })
                    }
                    Some(SampleLoop::None | SampleLoop::PingPong(_)) | None => None,
                }
            })
            .collect::<Vec<_>>()
            .into_boxed_slice();
        Some(Self { samples })
    }

    #[must_use]
    pub(super) fn frames_of(
        &self,
        instrument: Option<NonZeroU8>,
        sample_index: Option<u8>,
    ) -> Option<&[f32]> {
        if sample_index != Some(0) {
            return None;
        }
        let index = usize::from(instrument?.get()) - 1;
        self.samples
            .get(index)?
            .as_ref()
            .map(|sample| &*sample.frames)
    }

    pub(super) fn step(&mut self, channel: &mut Channel) {
        let add = INVERT_SPEEDS
            .get(usize::from(channel.invert_speed & 0x0f))
            .copied()
            .unwrap_or(0);
        if add == 0 {
            return;
        }
        channel.invert_count = channel.invert_count.wrapping_add(add);
        if channel.invert_count < STEP_COUNT {
            return;
        }
        channel.invert_count = 0;
        let Some(sample) = channel
            .instrument_number
            .and_then(|instrument| self.samples.get_mut(usize::from(instrument.get()) - 1))
            .and_then(Option::as_mut)
        else {
            return;
        };
        let next = u32_to_usize(channel.invert_offset) + 1;
        let offset = if next >= sample.loop_length { 0 } else { next };
        channel.invert_offset = u32::try_from(offset).unwrap_or(0);
        sample.toggle(offset);
    }

    #[must_use]
    pub(super) fn snapshot(&self) -> InvertedFrames {
        InvertedFrames(
            self.samples
                .iter()
                .map(|sample| sample.as_ref().map(|each| each.inverted.clone()))
                .collect::<Vec<_>>()
                .into_boxed_slice(),
        )
    }

    pub(super) fn restore(&mut self, module: &Module, snapshot: &InvertedFrames) {
        for ((sample, kept), instrument) in self
            .samples
            .iter_mut()
            .zip(snapshot.0.iter())
            .zip(module.instruments())
        {
            if let (Some(sample), Some(kept), Some(own)) =
                (sample.as_mut(), kept.as_ref(), instrument.samples().first())
                && kept.len() == sample.inverted.len()
                && own.data().len() == sample.frames.len()
            {
                sample.rebuild(own.data(), kept);
            }
        }
    }

    pub(super) fn reset(&mut self, module: &Module) {
        for (sample, instrument) in self.samples.iter_mut().zip(module.instruments()) {
            if let (Some(sample), Some(own)) = (sample.as_mut(), instrument.samples().first())
                && own.data().len() == sample.frames.len()
            {
                sample.frames.copy_from_slice(own.data());
                sample.inverted.fill(0);
            }
        }
    }
}
