#![cfg(feature = "test-api")]

use std::error::Error;
use std::num::{NonZeroU8, NonZeroU32};
use std::sync::Arc;

use lighttracker_engine::{
    Amplification, Channel, ChannelCount, ChannelPan, Direction, Effect, EngineSnapshot,
    EngineState, EngineView, FrequencyModel, GlobalVolume, InstrumentParts, LoopKind, LoopSpan,
    MIDDLE_C_RATE, MiddleCRate, Module, ModuleFormat, ModuleParts, NonEmptyVec, OplStage,
    OplTables, OplVoice, PassTimeline, Pattern, PatternRows, PlaybackMode, RenderError,
    RetrigVolume, Sample, SampleLoop, SampleParts, SampleVolume, ScreamTrackerRuleOptions,
    SeekError, StereoSeparationError, Tempo, Tuning, VibratoType, VoiceFilter, advance_song_frame,
    clamp_seek_target, clamp_stereo_separation, create_opl_voice, fast_tracker_rules,
    find_snapshot, has_played, mark_row, move_to, release_opl_voice, restart, restore_snapshot,
    retrig_volume_of, scream_tracker_rules, snapshot_of, start_pass, starting_pan, step_opl_frame,
    strike, trigger_opl_patch,
};

struct Xorshift32 {
    state: u32,
}

impl Xorshift32 {
    const fn new(seed: u32) -> Self {
        Self {
            state: if seed == 0 { 1 } else { seed },
        }
    }

    const fn next_u32(&mut self) -> u32 {
        let mut x = self.state;
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        self.state = x;
        x
    }

    fn next_u8(&mut self) -> u8 {
        u8::try_from(self.next_u32() & 0xff).unwrap_or(0)
    }

    const fn next_bool(&mut self) -> bool {
        (self.next_u32() & 1) != 0
    }
}

type TestResult = Result<(), Box<dyn Error>>;

const LASTING_EFFECTS: [Effect; 6] = [
    Effect::FrequencySlideUp,
    Effect::FrequencySlideDown,
    Effect::FrequencyPorta,
    Effect::FrequencyVibrato,
    Effect::BalanceSlide,
    Effect::SlotRetrig,
];

fn u64_to_exact_f64(value: u64) -> f64 {
    let hi = u32::try_from(value >> 32).unwrap_or(0);
    let lo = u32::try_from(value & 0xffff_ffff).unwrap_or(0);
    f64::from(hi) * 4_294_967_296.0 + f64::from(lo)
}

fn build_synthetic_module(
    channels: u8,
    ft2: bool,
    with_opl: bool,
) -> Result<Arc<Module>, Box<dyn Error>> {
    let chan_count = ChannelCount::new(channels)?;
    let rows = PatternRows::new(32)?;
    let cells = vec![0_u8; usize::from(rows.get()) * usize::from(channels) * 5].into_boxed_slice();
    let pattern = Pattern::new(rows, chan_count, cells)?;
    let vol64 = SampleVolume::new(64.0)?;
    let c4_rate = MiddleCRate::new(f64::from(MIDDLE_C_RATE))?;
    let nz8 = NonZeroU32::new(8).ok_or("zero loop length")?;
    let loop_span = LoopSpan::new(0, nz8)?;
    let pcm_sample_a = Sample::new(SampleParts {
        name: Box::from("pcm-a"),
        data: Box::from([0.25_f32; 16]),
        right_data: None,
        loop_: SampleLoop::PingPong(loop_span),
        volume: vol64,
        panning: Some(128),
        tuning: Tuning::MiddleC { rate: c4_rate },
        opl: None,
    })?;
    let pcm_sample_b = Sample::new(SampleParts {
        name: Box::from("pcm-b"),
        data: Box::from([-0.5_f32; 8]),
        right_data: None,
        loop_: SampleLoop::None,
        volume: vol64,
        panning: Some(64),
        tuning: Tuning::MiddleC { rate: c4_rate },
        opl: None,
    })?;
    let mut instruments = Vec::new();
    let pcm_inst = lighttracker_engine::Instrument::new(InstrumentParts {
        name: Box::from("pcm"),
        samples: Box::from([pcm_sample_a, pcm_sample_b]),
        keymap: [0_u8; 96],
        volume_envelope: None,
        panning_envelope: None,
        vibrato_type: VibratoType::Sine,
        vibrato_sweep: 0,
        vibrato_depth: 0,
        vibrato_rate: 0,
        fadeout: 256,
    })?;
    instruments.push(pcm_inst);

    if with_opl {
        let opl_sample = Sample::new(SampleParts {
            name: Box::from("fm"),
            data: Box::new([]),
            right_data: None,
            loop_: SampleLoop::None,
            volume: vol64,
            panning: None,
            tuning: Tuning::MiddleC { rate: c4_rate },
            opl: Some([
                0xf3, 0xd5, 0x92, 0x47, 0xb6, 0xa5, 0x54, 0x63, 0x05, 0x03, 0x0f,
            ]),
        })?;
        let opl_inst = lighttracker_engine::Instrument::new(InstrumentParts {
            name: Box::from("fm"),
            samples: Box::from([opl_sample]),
            keymap: [0_u8; 96],
            volume_envelope: None,
            panning_envelope: None,
            vibrato_type: VibratoType::Sine,
            vibrato_sweep: 0,
            vibrato_depth: 0,
            vibrato_rate: 0,
            fadeout: 0,
        })?;
        instruments.push(opl_inst);
    }

    let rules = if ft2 {
        fast_tracker_rules(FrequencyModel::Linear)
    } else {
        scream_tracker_rules(ScreamTrackerRuleOptions {
            mod_range_limits: false,
            fast_slides: false,
            shared_memory: true,
            swaps_sample: true,
        })
    };
    let speed = NonZeroU8::new(6).ok_or("zero speed")?;
    let tempo = Tempo::new(125.0)?;
    let gv = GlobalVolume::new(64)?;
    let amp = Amplification::new(1.0)?;
    let module = Module::new(ModuleParts {
        format: if ft2 {
            ModuleFormat::Xm
        } else {
            ModuleFormat::S3m
        },
        rules,
        title: Box::from("state-test"),
        tracker: Box::from("test"),
        channels: chan_count,
        channel_pans: None,
        orders: NonEmptyVec::from_head_and_tail(0, vec![0]),
        sequence_ends: Box::new([]),
        jump_targets: None,
        extra_orders: None,
        message: None,
        restart_order: 0,
        patterns: Box::from([pattern]),
        instruments: instruments.into_boxed_slice(),
        default_speed: speed,
        default_tempo: tempo,
        global_volume: gv,
        amplification: amp,
    })?;
    Ok(Arc::new(module))
}

fn populate_opl_voice(rng: &mut Xorshift32, tables: &OplTables, make_pristine: bool) -> OplVoice {
    if make_pristine {
        return create_opl_voice();
    }
    let mut voice = create_opl_voice();
    let patch = [
        0xc0 | (rng.next_u8() & 0x3f),
        0xc0 | (rng.next_u8() & 0x3f),
        0x40 | (rng.next_u8() & 0x3f),
        0x40 | (rng.next_u8() & 0x1f),
        0x50 | (rng.next_u8() & 0xaf),
        0x50 | (rng.next_u8() & 0xaf),
        0x30 | (rng.next_u8() & 0xcf),
        0x30 | (rng.next_u8() & 0xcf),
        (rng.next_u8() & 0x06) | 0x01,
        (rng.next_u8() & 0x06) | 0x01,
        0x02 | (rng.next_u8() & 0x0d),
    ];
    trigger_opl_patch(&mut voice, &patch);
    let freq = 220.0 + f64::from(rng.next_u32() % 660);
    let vol = 20.0 + f64::from(rng.next_u32() % 45);
    let steps = (rng.next_u32() % 6) + 2;
    for _ in 0..steps {
        let _ = step_opl_frame(&mut voice, tables, freq, vol, 48_000.0);
    }
    if (rng.next_u32() & 3) == 0 {
        release_opl_voice(&mut voice);
        let _ = step_opl_frame(&mut voice, tables, freq, vol, 48_000.0);
    }
    voice
}

fn populate_channel(
    ch: &mut Channel,
    rng: &mut Xorshift32,
    tables: &OplTables,
    idx: usize,
    pre_frames: u64,
    pre_muted: bool,
) {
    let inst_choice = rng.next_u32() % 3;
    let inst_num = match inst_choice {
        0 => NonZeroU8::new(1),
        1 => NonZeroU8::new(2),
        _ => None,
    };
    let sample_inst = if rng.next_bool() {
        NonZeroU8::new(1)
    } else {
        NonZeroU8::new(2)
    };
    let sample_idx = if sample_inst == NonZeroU8::new(1) {
        Some(rng.next_u8() & 1)
    } else {
        Some(0)
    };
    let retrig_vol = retrig_volume_of(rng.next_u8() & 0x0f);
    let lasting = if rng.next_bool() {
        LASTING_EFFECTS
            .get(usize::try_from(rng.next_u32() % 6).unwrap_or(0))
            .copied()
    } else {
        None
    };
    let make_pristine = (idx + usize::try_from(rng.next_u32() & 3).unwrap_or(0)).is_multiple_of(5);
    let opl = populate_opl_voice(rng, tables, make_pristine);
    let finetune_raw = i16::try_from(rng.next_u32() % 255).unwrap_or(0) - 128;
    let note_ft_raw = i16::try_from(rng.next_u32() % 369).unwrap_or(0) - 128;
    let held_loop = NonZeroU32::new(rng.next_u32() % 64 + 1)
        .and_then(|length| LoopSpan::new(rng.next_u32() % 256, length).ok())
        .filter(|_| rng.next_bool())
        .map(SampleLoop::PingPong);

    *ch = Channel {
        instrument_number: inst_num,
        sample_instrument: sample_inst,
        sample_index: sample_idx,
        note: NonZeroU8::new((rng.next_u8() % 96).saturating_add(1)),
        active: rng.next_bool(),
        position: f64::from(rng.next_u32() % 4_096) * 0.125,
        direction: if rng.next_bool() {
            Direction::Forward
        } else {
            Direction::Backward
        },
        step: 0.125 + f64::from(rng.next_u32() % 1_024) / 256.0,
        period: 128.0 + f64::from(rng.next_u32() % 6_000) * 0.5,
        target_period: 128.0 + f64::from(rng.next_u32() % 6_000) * 0.5,
        volume: f64::from(rng.next_u32() % 257) * 0.25,
        pan: f64::from(rng.next_u32() % 256),
        key_on: rng.next_bool(),
        fade: u16::try_from((rng.next_u32() % 32_768) + 1).unwrap_or(1024),
        volume_envelope_tick: (rng.next_u32() % 500) + 1,
        panning_envelope_tick: (rng.next_u32() % 500) + 1,
        auto_vibrato_position: rng.next_u8().wrapping_add(1),
        auto_vibrato_ticks: (rng.next_u32() % 1_000) + 1,
        vibrato_position: (rng.next_u8() & 0x3f).saturating_add(1),
        tremolo_position: (rng.next_u8() & 0x3f).saturating_add(1),
        vibrato_control: rng.next_u8() & 0x07,
        tremolo_control: rng.next_u8() & 0x07,
        vibrato_speed: (rng.next_u8() & 0x0f).saturating_add(1),
        vibrato_depth: (rng.next_u8() & 0x1f).saturating_add(1),
        tremolo_speed: (rng.next_u8() & 0x0f).saturating_add(1),
        tremolo_depth: (rng.next_u8() & 0x0f).saturating_add(1),
        porta_up_memory: rng.next_u8().saturating_add(1),
        porta_down_memory: rng.next_u8().saturating_add(1),
        tone_porta_memory: rng.next_u8().saturating_add(1),
        vol_slide_memory: u16::try_from((rng.next_u32() % 2_040) + 1).unwrap_or(16),
        fine_up_memory: (rng.next_u8() & 0x0f).saturating_add(1),
        fine_down_memory: (rng.next_u8() & 0x0f).saturating_add(1),
        fine_vol_up_memory: (rng.next_u8() & 0x0f).saturating_add(1),
        fine_vol_down_memory: (rng.next_u8() & 0x0f).saturating_add(1),
        extra_fine_up_memory: (rng.next_u8() & 0x0f).saturating_add(1),
        extra_fine_down_memory: (rng.next_u8() & 0x0f).saturating_add(1),
        sample_offset_memory: u16::try_from((rng.next_u32() % 1_020) + 1).unwrap_or(8),
        high_sample_offset: (rng.next_u32() & 0x0f).saturating_mul(0x1_0000),
        loop_exited: rng.next_bool(),
        pan_slide_memory: rng.next_u8().saturating_add(1),
        retrig_memory: (rng.next_u8() & 0x0f).saturating_add(1),
        retrig_vol_memory: retrig_vol,
        retrig_counter: (rng.next_u32() % 32) + 1,
        tremor_memory: rng.next_u8().saturating_add(1),
        tremor_position: (rng.next_u32() % 32) + 1,
        tremor_muted: rng.next_bool(),
        global_slide_memory: rng.next_u8().saturating_add(1),
        porta_memory: rng.next_u8().saturating_add(1),
        arpeggio_memory: rng.next_u8().saturating_add(1),
        retrig_parameter: rng.next_u8().saturating_add(1),
        retrig_ticks: (rng.next_u32() % 64) + 1,
        extended_memory: rng.next_u8().saturating_add(1),
        tempo_memory: rng.next_u8().saturating_add(1),
        rate_override: if rng.next_bool() {
            Some(u16::try_from(7_895 + (rng.next_u32() % 863)).unwrap_or(8_363))
        } else {
            None
        },
        loop_row: u16::try_from(rng.next_u32() % 32).unwrap_or(0),
        loop_count: rng.next_u8() & 0x0f,
        finetune_override: if rng.next_bool() {
            Some(finetune_raw)
        } else {
            None
        },
        glissando: rng.next_bool(),
        sliding: rng.next_bool(),
        note_finetune: if rng.next_bool() {
            Some(note_ft_raw)
        } else {
            None
        },
        stacked_offset: u64::from(rng.next_u32() % 65_536) + 1,
        delay_tick: if rng.next_bool() {
            Some((rng.next_u8() & 0x07).saturating_add(1))
        } else {
            None
        },
        delay_note: rng.next_u8() % 98,
        delay_instrument: rng.next_u8() & 0x03,
        delay_volume: rng.next_u8(),
        gain_left: if pre_muted {
            0.0
        } else {
            0.05 + f64::from(rng.next_u32() % 64) / 128.0
        },
        gain_right: if pre_muted {
            0.0
        } else {
            0.05 + f64::from(rng.next_u32() % 64) / 128.0
        },
        gain_step_left: if pre_muted {
            0.0
        } else {
            (f64::from(rng.next_u32() % 33) - 16.0) / 1_024.0
        },
        gain_step_right: if pre_muted {
            0.0
        } else {
            (f64::from(rng.next_u32() % 33) - 16.0) / 1_024.0
        },
        gain_target_left: if pre_muted {
            0.0
        } else {
            0.1 + f64::from(rng.next_u32() % 64) / 128.0
        },
        gain_target_right: if pre_muted {
            0.0
        } else {
            0.1 + f64::from(rng.next_u32() % 64) / 128.0
        },
        ramp_frames: if pre_muted {
            0
        } else {
            i32::try_from((rng.next_u32() % 64) + 1).unwrap_or(8)
        },
        quick_ramp: rng.next_bool(),
        level: f64::from(rng.next_u32() % 101) / 100.0,
        triggered_at: if (idx + usize::try_from(rng.next_u32() & 1).unwrap_or(0)) & 1 == 0 {
            Some(pre_frames)
        } else {
            None
        },
        muted: pre_muted,
        lasting,
        lasting_parameter: rng.next_u8().saturating_add(1),
        frequency_adjust: (f64::from(rng.next_u32() % 129) - 64.0) * 1.5,
        far_port_step: f64::from(rng.next_u32() % 97) * 0.75,
        retrig_count: (rng.next_u32() % 32) + 1,
        opl_freq_hz: 110.0 + f64::from(rng.next_u32() % 880) * 0.5,
        opl_volume: f64::from(rng.next_u32() % 257) * 0.25,
        opl,
        filter: VoiceFilter {
            on: rng.next_bool(),
            a0: f64::from(rng.next_u32() % 1_000) / 4_096.0,
            b0: 1.0 + f64::from(rng.next_u32() % 1_000) / 1_024.0,
            b1: -f64::from(rng.next_u32() % 1_000) / 1_024.0,
            left: [0.5, -0.25].map(|scale| scale * f64::from(rng.next_u32() % 64)),
            right: [-0.125, 0.75].map(|scale| scale * f64::from(rng.next_u32() % 64)),
        },
        held_loop,
        surround: rng.next_bool(),
        next_sample: NonZeroU8::new(rng.next_u8() % 32).filter(|_| rng.next_bool()),
        invert_speed: rng.next_u8() % 16,
        invert_count: rng.next_u8() % 128,
        invert_offset: rng.next_u32() % 4096,
    };
}

fn scramble_channel(ch: &mut Channel, post_muted: bool) {
    *ch = Channel {
        instrument_number: NonZeroU8::new(99),
        sample_instrument: NonZeroU8::new(99),
        sample_index: Some(77),
        note: NonZeroU8::new(97),
        active: !ch.active,
        position: 99_999.75,
        direction: match ch.direction {
            Direction::Forward => Direction::Backward,
            Direction::Backward => Direction::Forward,
        },
        step: 77.5,
        period: 9_999.0,
        target_period: 8_888.0,
        volume: 0.125,
        pan: 255.0 - ch.pan,
        key_on: !ch.key_on,
        fade: 12_345,
        volume_envelope_tick: 99_999,
        panning_envelope_tick: 88_888,
        auto_vibrato_position: ch.auto_vibrato_position.wrapping_add(73),
        auto_vibrato_ticks: 77_777,
        vibrato_position: ch.vibrato_position.wrapping_add(19),
        tremolo_position: ch.tremolo_position.wrapping_add(23),
        vibrato_control: ch.vibrato_control ^ 0x07,
        tremolo_control: ch.tremolo_control ^ 0x07,
        vibrato_speed: ch.vibrato_speed.wrapping_add(31),
        vibrato_depth: ch.vibrato_depth.wrapping_add(37),
        tremolo_speed: ch.tremolo_speed.wrapping_add(41),
        tremolo_depth: ch.tremolo_depth.wrapping_add(43),
        porta_up_memory: ch.porta_up_memory.wrapping_add(47),
        porta_down_memory: ch.porta_down_memory.wrapping_add(53),
        tone_porta_memory: ch.tone_porta_memory.wrapping_add(59),
        vol_slide_memory: ch.vol_slide_memory.wrapping_add(61),
        fine_up_memory: ch.fine_up_memory.wrapping_add(67),
        fine_down_memory: ch.fine_down_memory.wrapping_add(71),
        fine_vol_up_memory: ch.fine_vol_up_memory.wrapping_add(73),
        fine_vol_down_memory: ch.fine_vol_down_memory.wrapping_add(79),
        extra_fine_up_memory: ch.extra_fine_up_memory.wrapping_add(83),
        extra_fine_down_memory: ch.extra_fine_down_memory.wrapping_add(89),
        sample_offset_memory: ch.sample_offset_memory.wrapping_add(97),
        high_sample_offset: ch.high_sample_offset.wrapping_add(0x3_0000),
        loop_exited: !ch.loop_exited,
        pan_slide_memory: ch.pan_slide_memory.wrapping_add(101),
        retrig_memory: ch.retrig_memory.wrapping_add(103),
        retrig_vol_memory: RetrigVolume::Double,
        retrig_counter: ch.retrig_counter.wrapping_add(107),
        tremor_memory: ch.tremor_memory.wrapping_add(109),
        tremor_position: ch.tremor_position.wrapping_add(113),
        tremor_muted: !ch.tremor_muted,
        global_slide_memory: ch.global_slide_memory.wrapping_add(127),
        porta_memory: ch.porta_memory.wrapping_add(131),
        arpeggio_memory: ch.arpeggio_memory.wrapping_add(137),
        retrig_parameter: ch.retrig_parameter.wrapping_add(139),
        retrig_ticks: ch.retrig_ticks.wrapping_add(149),
        extended_memory: ch.extended_memory.wrapping_add(151),
        tempo_memory: ch.tempo_memory.wrapping_add(157),
        rate_override: Some(9_999),
        loop_row: ch.loop_row.wrapping_add(163),
        loop_count: ch.loop_count.wrapping_add(167),
        finetune_override: Some(-999),
        glissando: !ch.glissando,
        sliding: !ch.sliding,
        note_finetune: Some(999),
        stacked_offset: ch.stacked_offset.wrapping_add(173),
        delay_tick: Some(99),
        delay_note: ch.delay_note.wrapping_add(179),
        delay_instrument: ch.delay_instrument.wrapping_add(181),
        delay_volume: ch.delay_volume.wrapping_add(191),
        gain_left: 0.99,
        gain_right: 0.88,
        gain_step_left: 0.77,
        gain_step_right: 0.66,
        gain_target_left: 0.55,
        gain_target_right: 0.44,
        ramp_frames: 1_999,
        quick_ramp: !ch.quick_ramp,
        level: 0.99,
        triggered_at: Some(7_777_777),
        muted: post_muted,
        lasting: Some(Effect::SlotRetrig),
        lasting_parameter: ch.lasting_parameter.wrapping_add(193),
        frequency_adjust: -777.5,
        far_port_step: ch.far_port_step + 11.5,
        retrig_count: ch.retrig_count.wrapping_add(197),
        opl_freq_hz: 12_345.0,
        opl_volume: 63.75,
        opl: OplVoice {
            pristine: false,
            active: true,
            key_on: true,
            mod_am: true,
            mod_vib: true,
            mod_egt: true,
            mod_ksr: true,
            mod_mult2: 30,
            mod_ksl: 3,
            mod_tl: 61,
            mod_ar: 14,
            mod_dr: 13,
            mod_sl: 480,
            mod_rr: 12,
            mod_ws: 7,
            car_am: true,
            car_vib: true,
            car_egt: true,
            car_ksr: true,
            car_mult2: 24,
            car_ksl: 2,
            car_tl: 59,
            car_ar: 11,
            car_dr: 10,
            car_sl: 448,
            car_rr: 9,
            car_ws: 6,
            fb: 7,
            additive: true,
            mod_phase: 777_777,
            car_phase: 888_888,
            mod_env: 333,
            car_env: 222,
            mod_stage: OplStage::Release,
            car_stage: OplStage::Decay,
            mod_counter: 12_345,
            car_counter: 23_456,
            fb0: -0.75,
            fb1: 0.625,
            lfo_counter: 99_999,
            prev_sample: -0.375,
            curr_sample: 0.875,
            resample_phase: 0.9375,
        },
        filter: VoiceFilter {
            on: !ch.filter.on,
            a0: ch.filter.a0 + 0.5,
            b0: ch.filter.b0 - 0.25,
            b1: ch.filter.b1 + 0.125,
            left: [7.5, -7.5],
            right: [-6.25, 6.25],
        },
        held_loop: match ch.held_loop {
            Some(_) => None,
            None => NonZeroU32::new(9)
                .and_then(|length| LoopSpan::new(3, length).ok())
                .map(SampleLoop::Forward),
        },
        surround: !ch.surround,
        next_sample: match ch.next_sample {
            Some(_) => None,
            None => NonZeroU8::new(5),
        },
        invert_speed: (ch.invert_speed + 3) % 16,
        invert_count: ch.invert_count.wrapping_add(41) % 128,
        invert_offset: ch.invert_offset.wrapping_add(613),
    };
}

fn assert_opl_bits_eq(actual: &OplVoice, expected: &OplVoice) {
    let OplVoice {
        pristine,
        active,
        key_on,
        mod_am,
        mod_vib,
        mod_egt,
        mod_ksr,
        mod_mult2,
        mod_ksl,
        mod_tl,
        mod_ar,
        mod_dr,
        mod_sl,
        mod_rr,
        mod_ws,
        car_am,
        car_vib,
        car_egt,
        car_ksr,
        car_mult2,
        car_ksl,
        car_tl,
        car_ar,
        car_dr,
        car_sl,
        car_rr,
        car_ws,
        fb,
        additive,
        mod_phase,
        car_phase,
        mod_env,
        car_env,
        mod_stage,
        car_stage,
        mod_counter,
        car_counter,
        fb0,
        fb1,
        lfo_counter,
        prev_sample,
        curr_sample,
        resample_phase,
    } = *actual;

    assert_eq!(pristine, expected.pristine);
    assert_eq!(active, expected.active);
    assert_eq!(key_on, expected.key_on);
    assert_eq!(mod_am, expected.mod_am);
    assert_eq!(mod_vib, expected.mod_vib);
    assert_eq!(mod_egt, expected.mod_egt);
    assert_eq!(mod_ksr, expected.mod_ksr);
    assert_eq!(mod_mult2, expected.mod_mult2);
    assert_eq!(mod_ksl, expected.mod_ksl);
    assert_eq!(mod_tl, expected.mod_tl);
    assert_eq!(mod_ar, expected.mod_ar);
    assert_eq!(mod_dr, expected.mod_dr);
    assert_eq!(mod_sl, expected.mod_sl);
    assert_eq!(mod_rr, expected.mod_rr);
    assert_eq!(mod_ws, expected.mod_ws);
    assert_eq!(car_am, expected.car_am);
    assert_eq!(car_vib, expected.car_vib);
    assert_eq!(car_egt, expected.car_egt);
    assert_eq!(car_ksr, expected.car_ksr);
    assert_eq!(car_mult2, expected.car_mult2);
    assert_eq!(car_ksl, expected.car_ksl);
    assert_eq!(car_tl, expected.car_tl);
    assert_eq!(car_ar, expected.car_ar);
    assert_eq!(car_dr, expected.car_dr);
    assert_eq!(car_sl, expected.car_sl);
    assert_eq!(car_rr, expected.car_rr);
    assert_eq!(car_ws, expected.car_ws);
    assert_eq!(fb, expected.fb);
    assert_eq!(additive, expected.additive);
    assert_eq!(mod_phase, expected.mod_phase);
    assert_eq!(car_phase, expected.car_phase);
    assert_eq!(mod_env, expected.mod_env);
    assert_eq!(car_env, expected.car_env);
    assert_eq!(mod_stage, expected.mod_stage);
    assert_eq!(car_stage, expected.car_stage);
    assert_eq!(mod_counter, expected.mod_counter);
    assert_eq!(car_counter, expected.car_counter);
    assert_eq!(fb0.to_bits(), expected.fb0.to_bits());
    assert_eq!(fb1.to_bits(), expected.fb1.to_bits());
    assert_eq!(lfo_counter, expected.lfo_counter);
    assert_eq!(prev_sample.to_bits(), expected.prev_sample.to_bits());
    assert_eq!(curr_sample.to_bits(), expected.curr_sample.to_bits());
    assert_eq!(resample_phase.to_bits(), expected.resample_phase.to_bits());
}

fn assert_channel_bits_eq(actual: &Channel, expected: &Channel) {
    let Channel {
        instrument_number,
        sample_instrument,
        sample_index,
        note,
        active,
        position,
        direction,
        step,
        period,
        target_period,
        volume,
        pan,
        key_on,
        fade,
        volume_envelope_tick,
        panning_envelope_tick,
        auto_vibrato_position,
        auto_vibrato_ticks,
        vibrato_position,
        tremolo_position,
        vibrato_control,
        tremolo_control,
        vibrato_speed,
        vibrato_depth,
        tremolo_speed,
        tremolo_depth,
        porta_up_memory,
        porta_down_memory,
        tone_porta_memory,
        vol_slide_memory,
        fine_up_memory,
        fine_down_memory,
        fine_vol_up_memory,
        fine_vol_down_memory,
        extra_fine_up_memory,
        extra_fine_down_memory,
        sample_offset_memory,
        high_sample_offset,
        loop_exited,
        pan_slide_memory,
        retrig_memory,
        retrig_vol_memory,
        retrig_counter,
        tremor_memory,
        tremor_position,
        tremor_muted,
        global_slide_memory,
        porta_memory,
        arpeggio_memory,
        retrig_parameter,
        retrig_ticks,
        extended_memory,
        tempo_memory,
        rate_override,
        loop_row,
        loop_count,
        finetune_override,
        glissando,
        sliding,
        note_finetune,
        stacked_offset,
        delay_tick,
        delay_note,
        delay_instrument,
        delay_volume,
        gain_left,
        gain_right,
        gain_step_left,
        gain_step_right,
        gain_target_left,
        gain_target_right,
        ramp_frames,
        quick_ramp,
        level,
        triggered_at,
        muted,
        lasting,
        lasting_parameter,
        frequency_adjust,
        far_port_step,
        retrig_count,
        opl_freq_hz,
        opl_volume,
        ref opl,
        filter,
        held_loop,
        surround,
        next_sample,
        invert_speed,
        invert_count,
        invert_offset,
    } = *actual;

    assert_eq!(instrument_number, expected.instrument_number);
    assert_eq!(sample_instrument, expected.sample_instrument);
    assert_eq!(sample_index, expected.sample_index);
    assert_eq!(note, expected.note);
    assert_eq!(active, expected.active);
    assert_eq!(position.to_bits(), expected.position.to_bits());
    assert_eq!(direction, expected.direction);
    assert_eq!(step.to_bits(), expected.step.to_bits());
    assert_eq!(period.to_bits(), expected.period.to_bits());
    assert_eq!(target_period.to_bits(), expected.target_period.to_bits());
    assert_eq!(volume.to_bits(), expected.volume.to_bits());
    assert_eq!(pan.to_bits(), expected.pan.to_bits());
    assert_eq!(key_on, expected.key_on);
    assert_eq!(fade, expected.fade);
    assert_eq!(volume_envelope_tick, expected.volume_envelope_tick);
    assert_eq!(panning_envelope_tick, expected.panning_envelope_tick);
    assert_eq!(auto_vibrato_position, expected.auto_vibrato_position);
    assert_eq!(auto_vibrato_ticks, expected.auto_vibrato_ticks);
    assert_eq!(vibrato_position, expected.vibrato_position);
    assert_eq!(tremolo_position, expected.tremolo_position);
    assert_eq!(vibrato_control, expected.vibrato_control);
    assert_eq!(tremolo_control, expected.tremolo_control);
    assert_eq!(vibrato_speed, expected.vibrato_speed);
    assert_eq!(vibrato_depth, expected.vibrato_depth);
    assert_eq!(tremolo_speed, expected.tremolo_speed);
    assert_eq!(tremolo_depth, expected.tremolo_depth);
    assert_eq!(porta_up_memory, expected.porta_up_memory);
    assert_eq!(porta_down_memory, expected.porta_down_memory);
    assert_eq!(tone_porta_memory, expected.tone_porta_memory);
    assert_eq!(vol_slide_memory, expected.vol_slide_memory);
    assert_eq!(fine_up_memory, expected.fine_up_memory);
    assert_eq!(fine_down_memory, expected.fine_down_memory);
    assert_eq!(fine_vol_up_memory, expected.fine_vol_up_memory);
    assert_eq!(fine_vol_down_memory, expected.fine_vol_down_memory);
    assert_eq!(extra_fine_up_memory, expected.extra_fine_up_memory);
    assert_eq!(extra_fine_down_memory, expected.extra_fine_down_memory);
    assert_eq!(sample_offset_memory, expected.sample_offset_memory);
    assert_eq!(high_sample_offset, expected.high_sample_offset);
    assert_eq!(loop_exited, expected.loop_exited);
    assert_eq!(pan_slide_memory, expected.pan_slide_memory);
    assert_eq!(retrig_memory, expected.retrig_memory);
    assert_eq!(retrig_vol_memory, expected.retrig_vol_memory);
    assert_eq!(retrig_counter, expected.retrig_counter);
    assert_eq!(tremor_memory, expected.tremor_memory);
    assert_eq!(tremor_position, expected.tremor_position);
    assert_eq!(tremor_muted, expected.tremor_muted);
    assert_eq!(global_slide_memory, expected.global_slide_memory);
    assert_eq!(porta_memory, expected.porta_memory);
    assert_eq!(arpeggio_memory, expected.arpeggio_memory);
    assert_eq!(retrig_parameter, expected.retrig_parameter);
    assert_eq!(retrig_ticks, expected.retrig_ticks);
    assert_eq!(extended_memory, expected.extended_memory);
    assert_eq!(tempo_memory, expected.tempo_memory);
    assert_eq!(rate_override, expected.rate_override);
    assert_eq!(loop_row, expected.loop_row);
    assert_eq!(loop_count, expected.loop_count);
    assert_eq!(finetune_override, expected.finetune_override);
    assert_eq!(glissando, expected.glissando);
    assert_eq!(sliding, expected.sliding);
    assert_eq!(note_finetune, expected.note_finetune);
    assert_eq!(stacked_offset, expected.stacked_offset);
    assert_eq!(delay_tick, expected.delay_tick);
    assert_eq!(delay_note, expected.delay_note);
    assert_eq!(delay_instrument, expected.delay_instrument);
    assert_eq!(delay_volume, expected.delay_volume);
    assert_eq!(gain_left.to_bits(), expected.gain_left.to_bits());
    assert_eq!(gain_right.to_bits(), expected.gain_right.to_bits());
    assert_eq!(gain_step_left.to_bits(), expected.gain_step_left.to_bits());
    assert_eq!(
        gain_step_right.to_bits(),
        expected.gain_step_right.to_bits()
    );
    assert_eq!(
        gain_target_left.to_bits(),
        expected.gain_target_left.to_bits()
    );
    assert_eq!(
        gain_target_right.to_bits(),
        expected.gain_target_right.to_bits()
    );
    assert_eq!(ramp_frames, expected.ramp_frames);
    assert_eq!(quick_ramp, expected.quick_ramp);
    assert_eq!(level.to_bits(), expected.level.to_bits());
    assert_eq!(triggered_at, expected.triggered_at);
    assert_eq!(muted, expected.muted);
    assert_eq!(lasting, expected.lasting);
    assert_eq!(lasting_parameter, expected.lasting_parameter);
    assert_eq!(
        frequency_adjust.to_bits(),
        expected.frequency_adjust.to_bits()
    );
    assert_eq!(far_port_step.to_bits(), expected.far_port_step.to_bits());
    assert_eq!(retrig_count, expected.retrig_count);
    assert_eq!(opl_freq_hz.to_bits(), expected.opl_freq_hz.to_bits());
    assert_eq!(opl_volume.to_bits(), expected.opl_volume.to_bits());
    assert_opl_bits_eq(opl, &expected.opl);
    let filter_bits = |filter: VoiceFilter| {
        (
            filter.on,
            [filter.a0, filter.b0, filter.b1].map(f64::to_bits),
            filter.left.map(f64::to_bits),
            filter.right.map(f64::to_bits),
        )
    };
    assert_eq!(filter_bits(filter), filter_bits(expected.filter));
    assert_eq!(held_loop, expected.held_loop);
    assert_eq!(surround, expected.surround);
    assert_eq!(next_sample, expected.next_sample);
    assert_eq!(invert_speed, expected.invert_speed);
    assert_eq!(invert_count, expected.invert_count);
    assert_eq!(invert_offset, expected.invert_offset);
}

fn assert_state_bits_eq(actual: &EngineState, expected: &EngineState) {
    let EngineState {
        ref module,
        ref opl_tables,
        sample_rate,
        safe_rate,
        mode,
        rules,
        gain,
        quick_ramp_up_frames,
        quick_ramp_down_frames,
        ref channels,
        order,
        row,
        tick,
        speed,
        tempo,
        global_volume,
        ramped_global_volume,
        global_volume_moved,
        pattern_delay,
        tick_delay,
        ref sample_finetunes,
        jump_order,
        jump_row,
        frames,
        tick_frames_left,
        tick_carry,
        ended,
        outside_the_pass,
        restart_row,
        fine_tempo,
        song_frame,
        pass_elapsed_frames,
        loop_count,
        stride,
        ref played,
        ref first_frame,
        ref order_first_frame,
        loop_jump,
        pattern_end_order,
        next_pattern_row,
        pass_frame_limit,
        pass_frames,
        ref timeline,
        stereo_separation,
        interpolation,
        gain_db,
        gain_factor,
        ref mod_filter,
        led_filter,
        start_order,
        ref earlier_played,
        ref impulse,
        ref inverted,
        offset_decay,
        linear_freq_cache: _,
        mix_observer: _,
        finish_observer: _,
        skip_way_counts: _,
        snapshot_restore_counts: _,
    } = *actual;

    assert!(Arc::ptr_eq(module, &expected.module));
    assert!(Arc::ptr_eq(opl_tables, &expected.opl_tables));
    assert_eq!(interpolation, expected.interpolation);
    assert_eq!(gain_db.to_bits(), expected.gain_db.to_bits());
    assert_eq!(gain_factor.to_bits(), expected.gain_factor.to_bits());
    assert_eq!(mod_filter, &expected.mod_filter);
    assert_eq!(led_filter, expected.led_filter);
    assert_eq!(start_order, expected.start_order);
    assert_eq!(earlier_played, &expected.earlier_played);
    assert_eq!(impulse, &expected.impulse);
    assert_eq!(inverted, &expected.inverted);
    assert_eq!(
        offset_decay.left.to_bits(),
        expected.offset_decay.left.to_bits()
    );
    assert_eq!(
        offset_decay.right.to_bits(),
        expected.offset_decay.right.to_bits()
    );
    assert_eq!(sample_rate.to_bits(), expected.sample_rate.to_bits());
    assert_eq!(safe_rate.to_bits(), expected.safe_rate.to_bits());
    assert_eq!(mode, expected.mode);
    assert_eq!(rules, expected.rules);
    assert_eq!(gain.to_bits(), expected.gain.to_bits());
    assert_eq!(quick_ramp_up_frames, expected.quick_ramp_up_frames);
    assert_eq!(quick_ramp_down_frames, expected.quick_ramp_down_frames);
    assert_eq!(channels.len(), expected.channels.len());
    for (ca, ce) in channels.iter().zip(expected.channels.iter()) {
        assert_channel_bits_eq(ca, ce);
    }
    assert_eq!(order, expected.order);
    assert_eq!(row, expected.row);
    assert_eq!(tick, expected.tick);
    assert_eq!(speed, expected.speed);
    assert_eq!(tempo.to_bits(), expected.tempo.to_bits());
    assert_eq!(global_volume.to_bits(), expected.global_volume.to_bits());
    assert_eq!(
        ramped_global_volume.to_bits(),
        expected.ramped_global_volume.to_bits()
    );
    assert_eq!(global_volume_moved, expected.global_volume_moved);
    assert_eq!(pattern_delay, expected.pattern_delay);
    assert_eq!(tick_delay, expected.tick_delay);
    assert_eq!(sample_finetunes, &expected.sample_finetunes);
    assert_eq!(jump_order, expected.jump_order);
    assert_eq!(jump_row, expected.jump_row);
    assert_eq!(frames, expected.frames);
    assert_eq!(tick_frames_left, expected.tick_frames_left);
    assert_eq!(tick_carry.to_bits(), expected.tick_carry.to_bits());
    assert_eq!(ended, expected.ended);
    assert_eq!(outside_the_pass, expected.outside_the_pass);
    assert_eq!(restart_row, expected.restart_row);
    assert_eq!(fine_tempo, expected.fine_tempo);
    assert_eq!(song_frame, expected.song_frame);
    assert_eq!(pass_elapsed_frames, expected.pass_elapsed_frames);
    assert_eq!(loop_count, expected.loop_count);
    assert_eq!(stride, expected.stride);
    assert_eq!(played, &expected.played);
    assert_eq!(first_frame.len(), expected.first_frame.len());
    for (&fa, &fe) in first_frame.iter().zip(expected.first_frame.iter()) {
        assert_eq!(fa.to_bits(), fe.to_bits());
    }
    assert_eq!(order_first_frame.len(), expected.order_first_frame.len());
    for (&oa, &oe) in order_first_frame
        .iter()
        .zip(expected.order_first_frame.iter())
    {
        assert_eq!(oa.to_bits(), oe.to_bits());
    }
    assert_eq!(loop_jump, expected.loop_jump);
    assert_eq!(pattern_end_order, expected.pattern_end_order);
    assert_eq!(next_pattern_row, expected.next_pattern_row);
    assert_eq!(
        pass_frame_limit.to_bits(),
        expected.pass_frame_limit.to_bits()
    );
    assert_eq!(pass_frames, expected.pass_frames);
    assert_eq!(timeline.is_some(), expected.timeline.is_some());
    assert_eq!(
        stereo_separation.to_bits(),
        expected.stereo_separation.to_bits()
    );
}

#[test]
fn clamps_errors_display_timeline_shape_guards_and_trailing_view_slots_hold() -> TestResult {
    let _ = LoopKind::Forward;
    let sep_err = StereoSeparationError::NotANumber;
    let seek_err = SeekError::NaNCoordinate;
    let render_stereo_err = RenderError::StereoSliceOutOfBounds {
        offset: 4,
        frames: 8,
        left_len: 10,
        right_len: 12,
    };
    let render_mono_err = RenderError::MonoSliceOutOfBounds {
        offset: 2,
        frames: 6,
        len: 5,
    };
    assert_eq!(sep_err.to_string(), "a stereo separation that is no number");
    assert_eq!(seek_err.to_string(), "seek requires numeric order and row");
    assert_eq!(
        render_stereo_err.to_string(),
        "render of 8 frames at 4 into outputs of 10 and 12"
    );
    assert_eq!(
        render_mono_err.to_string(),
        "render of 6 frames at 2 into mono output of 5"
    );
    let dyn_errs: [&dyn Error; 4] = [&sep_err, &seek_err, &render_stereo_err, &render_mono_err];
    for e in dyn_errs {
        assert!(e.source().is_none());
    }

    assert_eq!(
        clamp_stereo_separation(f64::NAN),
        Err(StereoSeparationError::NotANumber)
    );
    assert_eq!(
        clamp_stereo_separation(-0.0).map(f64::to_bits),
        Ok(0.0_f64.to_bits())
    );
    assert_eq!(
        clamp_stereo_separation(33.7).map(f64::to_bits),
        Ok(33.7_f64.to_bits())
    );

    let mod32 = build_synthetic_module(32, false, true)?;
    let mod4 = build_synthetic_module(4, true, false)?;
    assert_eq!(
        clamp_seek_target(&mod4, f64::NAN, 0.0),
        Err(SeekError::NaNCoordinate)
    );
    assert_eq!(clamp_seek_target(&mod4, 99.0, 99.0), Ok((1, 31)));

    assert_eq!(starting_pan(&mod4, 0).to_bits(), 128.0_f64.to_bits());
    assert_eq!(starting_pan(&mod32, 0).to_bits(), 64.0_f64.to_bits());
    assert_eq!(starting_pan(&mod32, 1).to_bits(), 192.0_f64.to_bits());
    assert_eq!(starting_pan(&mod32, 2).to_bits(), 192.0_f64.to_bits());
    assert_eq!(starting_pan(&mod32, 3).to_bits(), 64.0_f64.to_bits());

    let tables = Arc::new(OplTables::new());
    let mut s32 = EngineState::new(
        Arc::clone(&mod32),
        Arc::clone(&tables),
        48_000.0,
        PlaybackMode::Pass,
    );

    s32.pass_frames = Some(10_000);
    s32.song_frame = 25_000;
    s32.set_mode(PlaybackMode::Loop);
    assert_eq!(s32.mode, PlaybackMode::Loop);
    assert_eq!(s32.song_frame, 10_000);

    let s_zero = EngineState::new(
        Arc::clone(&mod4),
        Arc::clone(&tables),
        0.0,
        PlaybackMode::Loop,
    );
    assert_eq!(s_zero.safe_rate.to_bits(), 0.0_f64.to_bits());

    for ch in &mut s32.channels {
        ch.active = true;
        ch.level = 0.5;
    }
    let mut shared_view = EngineView::empty(mod32.channels());
    s32.write_view_into(&mut shared_view);
    assert_eq!(shared_view.channels().len(), 32);

    let mut s4 = EngineState::new(
        Arc::clone(&mod4),
        Arc::clone(&tables),
        48_000.0,
        PlaybackMode::Loop,
    );
    let mut fresh_view4 = EngineView::empty(mod4.channels());
    s4.write_view_into(&mut fresh_view4);
    s4.write_view_into(&mut shared_view);
    assert_eq!(shared_view.channels().len(), 4);
    assert_eq!(shared_view, fresh_view4);

    let mut snap0 = snapshot_of(&s4);
    snap0.song_frame = 0;
    let mut snap1 = snapshot_of(&s4);
    snap1.song_frame = 24_000;
    let tl_pos = PassTimeline::from_parts(
        48_000.0,
        96_000,
        Box::from([0.0, 960.0, -1.0]),
        Box::from([0.0, 48_000.0, -1.0]),
        Box::from([snap0, snap1]),
    );
    assert_eq!(tl_pos.sample_rate().to_bits(), 48_000.0_f64.to_bits());
    assert_eq!(tl_pos.frames(), 96_000);
    assert_eq!(tl_pos.seconds().to_bits(), 2.0_f64.to_bits());
    assert_eq!(tl_pos.rows().len(), 3);
    assert_eq!(tl_pos.orders().len(), 3);
    let sf_list = tl_pos.snapshot_frames();
    assert_eq!(sf_list.len(), 2);
    assert_eq!(
        sf_list.first().copied().map(f64::to_bits),
        Some(0.0_f64.to_bits())
    );
    assert_eq!(
        sf_list.get(1).copied().map(f64::to_bits),
        Some(24_000.0_f64.to_bits())
    );
    let song_tl = tl_pos.to_song_timeline();
    assert_eq!(song_tl.seconds().to_bits(), 2.0_f64.to_bits());
    assert_eq!(song_tl.order_starts(), &[Some(0.0), Some(1.0), None]);

    for bad_rate in [0.0, -48_000.0, f64::NAN, f64::INFINITY] {
        let tl_deg = PassTimeline::from_parts(
            bad_rate,
            96_000,
            Box::from([0.0]),
            Box::from([0.0, 48_000.0, -1.0]),
            Box::new([]),
        );
        let deg_song_tl = tl_deg.to_song_timeline();
        assert_eq!(deg_song_tl.seconds().to_bits(), 0.0_f64.to_bits());
        assert_eq!(tl_deg.snapshot_frames().len(), 0);
        if bad_rate.is_infinite() && bad_rate.is_sign_positive() {
            assert_eq!(deg_song_tl.order_starts(), &[Some(0.0), Some(0.0), None]);
        } else {
            assert_eq!(deg_song_tl.order_starts(), &[None, None, None]);
        }
    }

    let snap_32 = snapshot_of(&s32);
    let mut bad_chan_snap = snapshot_of(&s4);
    bad_chan_snap.channels = snap_32.channels.clone();
    s4.order = 1;
    s4.row = 19;
    s4.song_frame = 7_777;
    s4.set_muted(0, true);
    let _ = s4.set_stereo_separation(150.0);
    restore_snapshot(&mut s4, &tl_pos, &bad_chan_snap);
    assert_eq!((s4.order, s4.row, s4.song_frame), (0, 0, 0));
    assert_eq!(s4.channels.first().map(|c| c.muted), Some(true));
    assert_eq!(s4.stereo_separation.to_bits(), 150.0_f64.to_bits());

    let mut bad_played_snap = snapshot_of(&s4);
    bad_played_snap.played = Box::from([1_u8; 3]);
    s4.order = 1;
    s4.row = 12;
    s4.song_frame = 8_888;
    restore_snapshot(&mut s4, &tl_pos, &bad_played_snap);
    assert_eq!((s4.order, s4.row, s4.song_frame), (0, 0, 0));

    let mut bad_ft_snap = snapshot_of(&s4);
    bad_ft_snap.sample_finetunes = Some(Box::from([Some(64), Some(32), None]));
    s4.order = 1;
    s4.row = 9;
    s4.song_frame = 9_999;
    restore_snapshot(&mut s4, &tl_pos, &bad_ft_snap);
    assert_eq!((s4.order, s4.row, s4.song_frame), (0, 0, 0));

    Ok(())
}

#[test]
fn one_thousand_generated_engine_states_round_trip_across_all_fields_and_mutes() -> TestResult {
    let channel_counts: [u8; 5] = [1, 4, 8, 16, 32];
    let tables = Arc::new(OplTables::new());
    let mut rng = Xorshift32::new(0x1000_0303);
    let mut completed = 0_usize;
    let mut mute_transitions = [0_usize; 4];

    for &ch_count in &channel_counts {
        let module = build_synthetic_module(ch_count, (ch_count & 1) == 0, true)?;
        for case_idx in 0..200_usize {
            let pre_mode = if (case_idx & 1) == 0 {
                PlaybackMode::Loop
            } else {
                PlaybackMode::Pass
            };
            let mut state =
                EngineState::new(Arc::clone(&module), Arc::clone(&tables), 48_000.0, pre_mode);
            let tl_frames = 240_000_u64;
            let mut tl_rows = Vec::with_capacity(state.first_frame.len());
            for k in 0..state.first_frame.len() {
                tl_rows.push(if k.is_multiple_of(3) {
                    -1.0
                } else {
                    f64::from(u32::try_from(k * 960).unwrap_or(0))
                });
            }
            let tl_orders: Box<[f64]> = Box::from([0.0_f64, 30_720.0_f64]);
            let timeline = PassTimeline::from_parts(
                48_000.0,
                tl_frames,
                tl_rows.clone().into_boxed_slice(),
                tl_orders.clone(),
                Box::new([]),
            );

            let pre_frames = 10_000_u64 + u64::from(rng.next_u32() % 50_000);
            let pre_song_frame = u64::from(rng.next_u32() % 90_000);
            state.pass_frames = Some(tl_frames);
            state.song_frame = pre_song_frame;
            state.order = usize::try_from(rng.next_u32() & 1).unwrap_or(0);
            state.row = usize::try_from(rng.next_u32() % 32).unwrap_or(0);
            state.tick = rng.next_u32() % 12;
            state.speed = (rng.next_u32() % 16) + 1;
            state.tempo = 40.0 + f64::from(rng.next_u32() % 180) * 0.5;
            state.global_volume = f64::from(rng.next_u32() % 65);
            state.ramped_global_volume = f64::from(rng.next_u32() % 65);
            state.global_volume_moved = rng.next_bool();
            state.pattern_delay = rng.next_u8() & 0x0f;
            state.tick_delay = u16::from(rng.next_u8() & 0x1f);
            if !case_idx.is_multiple_of(3) {
                for (inst_idx, slot) in state.sample_finetunes.iter_mut().enumerate() {
                    *slot = if ((case_idx + inst_idx) & 1) == 0 {
                        Some((rng.next_u8() & 0x0f).saturating_mul(16))
                    } else {
                        None
                    };
                }
            } else {
                state.sample_finetunes.fill(None);
            }
            state.jump_order = if rng.next_bool() {
                Some(usize::try_from(rng.next_u32() & 3).unwrap_or(0))
            } else {
                None
            };
            state.jump_row = if rng.next_bool() {
                Some(usize::try_from(rng.next_u32() % 32).unwrap_or(0))
            } else {
                None
            };
            state.frames = pre_frames;
            state.tick_frames_left = usize::try_from(rng.next_u32() % 960).unwrap_or(0);
            state.tick_carry = f64::from(rng.next_u32() % 128) / 128.0;
            state.ended = rng.next_bool();
            state.outside_the_pass = rng.next_bool();
            state.restart_row = rng.next_bool();
            state.fine_tempo = i16::try_from(rng.next_u32() % 200).unwrap_or(0) - 100;
            state.loop_jump = rng.next_bool();
            state.pattern_end_order = if rng.next_bool() {
                Some(usize::try_from(rng.next_u32() & 1).unwrap_or(0))
            } else {
                None
            };
            state.next_pattern_row = if rng.next_bool() {
                Some(usize::try_from(rng.next_u32() % 32).unwrap_or(0))
            } else {
                None
            };
            let _ = state.set_stereo_separation(f64::from(rng.next_u32() % 201));

            for slot in &mut state.played {
                *slot = rng.next_u8() & 1;
            }
            for (idx, ch) in state.channels.iter_mut().enumerate() {
                let pre_muted = ((case_idx + idx) & 3) >= 2;
                populate_channel(ch, &mut rng, &tables, idx, pre_frames, pre_muted);
            }
            mark_row(&mut state);
            assert!(has_played(&state, state.order, state.row));

            // Build expected state directly from pre-snapshot state, independent of restore_snapshot.
            let mut expected = state.clone();
            let snap: EngineSnapshot = snapshot_of(&state);
            if state.sample_finetunes.iter().all(Option::is_none) {
                assert!(snap.sample_finetunes.is_none());
            } else {
                assert!(snap.sample_finetunes.is_some());
            }

            let post_frames = 500_000_u64 + u64::from(rng.next_u32() % 200_000);
            let post_sep = f64::from(rng.next_u32() % 201);
            let post_mode = match pre_mode {
                PlaybackMode::Loop => PlaybackMode::Pass,
                PlaybackMode::Pass => PlaybackMode::Loop,
            };
            let post_outside = !state.outside_the_pass;
            let mut post_mutes = Vec::with_capacity(state.channels.len());
            for (idx, ch) in state.channels.iter().enumerate() {
                let post_muted = ((case_idx + idx) & 1) == 1;
                let bucket = (usize::from(ch.muted) << 1) | usize::from(post_muted);
                if let Some(cnt) = mute_transitions.get_mut(bucket) {
                    *cnt += 1;
                }
                post_mutes.push(post_muted);
            }

            expected.frames = post_frames;
            expected.stereo_separation = post_sep;
            expected.mode = post_mode;
            expected.outside_the_pass = post_outside;
            expected.pass_elapsed_frames = pre_song_frame;
            expected.tick_frames_left = 0;
            expected.ended = false;
            for (ch, &pm) in expected.channels.iter_mut().zip(post_mutes.iter()) {
                let was_triggered = ch.triggered_at.is_some();
                ch.muted = pm;
                if pm {
                    ch.gain_left = 0.0;
                    ch.gain_right = 0.0;
                    ch.gain_step_left = 0.0;
                    ch.gain_step_right = 0.0;
                    ch.gain_target_left = 0.0;
                    ch.gain_target_right = 0.0;
                    ch.ramp_frames = 0;
                }
                ch.triggered_at = if was_triggered {
                    Some(post_frames)
                } else {
                    None
                };
            }
            let target_sf = u64_to_exact_f64(pre_song_frame);
            for (dst, &f) in expected.first_frame.iter_mut().zip(tl_rows.iter()) {
                *dst = if f >= 0.0 && f < target_sf { f } else { -1.0 };
            }
            for (dst, &f) in expected.order_first_frame.iter_mut().zip(tl_orders.iter()) {
                *dst = if f >= 0.0 && f < target_sf { f } else { -1.0 };
            }
            let mut expected_view = EngineView::empty(module.channels());
            expected.write_view_into(&mut expected_view);

            let saved_pre_mutes: Vec<bool> = state.channels.iter().map(|c| c.muted).collect();
            let saved_pre_sep = state.stereo_separation;
            let saved_pre_pass_frames = state.pass_frames;
            let saved_pre_outside = state.outside_the_pass;
            restart(&mut state);
            let mut fresh_restarted =
                EngineState::new(Arc::clone(&module), Arc::clone(&tables), 48_000.0, pre_mode);
            fresh_restarted.frames = pre_frames;
            fresh_restarted.stereo_separation = saved_pre_sep;
            fresh_restarted.pass_frames = saved_pre_pass_frames;
            fresh_restarted.outside_the_pass = saved_pre_outside;
            for (ch, &m) in fresh_restarted
                .channels
                .iter_mut()
                .zip(saved_pre_mutes.iter())
            {
                ch.muted = m;
            }
            assert_state_bits_eq(&state, &fresh_restarted);

            state.order = 99;
            state.row = 99;
            state.tick = 999;
            state.speed = 99;
            state.tempo = 255.0;
            state.global_volume = 1.0;
            state.ramped_global_volume = 2.0;
            state.global_volume_moved = !expected.global_volume_moved;
            state.pattern_delay = 15;
            state.tick_delay = 99;
            state.sample_finetunes.fill(Some(240));
            state.jump_order = Some(77);
            state.jump_row = Some(88);
            state.frames = post_frames;
            state.tick_frames_left = 777;
            state.tick_carry = 0.9875;
            state.ended = true;
            state.outside_the_pass = post_outside;
            state.restart_row = !expected.restart_row;
            state.fine_tempo = expected.fine_tempo.wrapping_add(37);
            state.song_frame = 239_999;
            state.played.fill(1);
            state.first_frame.fill(999_999.0);
            state.order_first_frame.fill(888_888.0);
            state.loop_jump = !expected.loop_jump;
            state.pattern_end_order = Some(66);
            state.next_pattern_row = Some(55);
            let _ = state.set_stereo_separation(post_sep);
            state.mode = post_mode;
            advance_song_frame(&mut state, 5_000);
            strike(&mut state, 0, 0, 5);
            for (ch, &pm) in state.channels.iter_mut().zip(post_mutes.iter()) {
                scramble_channel(ch, pm);
            }

            restore_snapshot(&mut state, &timeline, &snap);

            assert_state_bits_eq(&state, &expected);
            let mut actual_view = EngineView::empty(module.channels());
            state.write_view_into(&mut actual_view);
            assert_eq!(actual_view, expected_view);

            for ch in &state.channels {
                let inst_ref = ch.instrument(&state.module);
                match ch.instrument_number.map(NonZeroU8::get) {
                    Some(1) => assert_eq!(inst_ref.map(|i| i.name()), Some("pcm")),
                    Some(2) => {
                        assert_eq!(inst_ref.map(|i| i.name()), Some("fm"));
                        assert!(
                            inst_ref
                                .and_then(|i| i.samples().first())
                                .and_then(|s| s.opl())
                                .is_some()
                        );
                    }
                    _ => assert!(inst_ref.is_none()),
                }
                let sample_ref = ch.sample(&state.module);
                match (ch.sample_instrument.map(NonZeroU8::get), ch.sample_index) {
                    (Some(1), Some(0)) => assert_eq!(sample_ref.map(Sample::name), Some("pcm-a")),
                    (Some(1), Some(1)) => assert_eq!(sample_ref.map(Sample::name), Some("pcm-b")),
                    (Some(2), Some(0)) => assert_eq!(sample_ref.map(Sample::name), Some("fm")),
                    _ => assert!(sample_ref.is_none()),
                }
            }
            completed += 1;
        }
    }

    assert_eq!(completed, 1_000);
    for count in mute_transitions {
        assert!(count > 0);
    }
    let empty_snaps: [EngineSnapshot; 0] = [];
    assert!(find_snapshot(&empty_snaps, 0.0).is_none());
    Ok(())
}

fn build_module_with_cells(
    ft2: bool,
    default_tempo_bpm: f64,
    row_effects: &[(usize, u8, u8)],
    explicit_pans: Option<Box<[ChannelPan]>>,
) -> Result<Arc<Module>, Box<dyn Error>> {
    let chan_count = ChannelCount::new(4)?;
    let rows = PatternRows::new(8)?;
    let mut cells = vec![0_u8; usize::from(rows.get()) * 4 * 5];
    for &(row, effect_byte, param_byte) in row_effects {
        let base = row * 4 * 5;
        if let Some(slot) = cells.get_mut(base + 3) {
            *slot = effect_byte;
        }
        if let Some(slot) = cells.get_mut(base + 4) {
            *slot = param_byte;
        }
    }
    let pattern = Pattern::new(rows, chan_count, cells.into_boxed_slice())?;
    let vol64 = SampleVolume::new(64.0)?;
    let c4_rate = MiddleCRate::new(f64::from(MIDDLE_C_RATE))?;
    let sample = Sample::new(SampleParts {
        name: Box::from("pcm"),
        data: Box::from([0.25_f32; 16]),
        right_data: None,
        loop_: SampleLoop::None,
        volume: vol64,
        panning: Some(128),
        tuning: Tuning::MiddleC { rate: c4_rate },
        opl: None,
    })?;
    let inst = lighttracker_engine::Instrument::new(InstrumentParts {
        name: Box::from("pcm"),
        samples: Box::from([sample]),
        keymap: [0_u8; 96],
        volume_envelope: None,
        panning_envelope: None,
        vibrato_type: VibratoType::Sine,
        vibrato_sweep: 0,
        vibrato_depth: 0,
        vibrato_rate: 0,
        fadeout: 0,
    })?;
    let rules = if ft2 {
        fast_tracker_rules(FrequencyModel::Linear)
    } else {
        scream_tracker_rules(ScreamTrackerRuleOptions {
            mod_range_limits: false,
            fast_slides: false,
            shared_memory: true,
            swaps_sample: true,
        })
    };
    let speed = NonZeroU8::new(6).ok_or("zero speed")?;
    let tempo = Tempo::new(default_tempo_bpm)?;
    let gv = GlobalVolume::new(64)?;
    let amp = Amplification::new(1.0)?;
    let module = Module::new(ModuleParts {
        format: if ft2 {
            ModuleFormat::Xm
        } else {
            ModuleFormat::S3m
        },
        rules,
        title: Box::from("edge-test"),
        tracker: Box::from("test"),
        channels: chan_count,
        channel_pans: explicit_pans,
        orders: NonEmptyVec::from_head_and_tail(0, vec![0]),
        sequence_ends: Box::new([]),
        jump_targets: None,
        extra_orders: None,
        message: None,
        restart_order: 0,
        patterns: Box::from([pattern]),
        instruments: Box::from([inst]),
        default_speed: speed,
        default_tempo: tempo,
        global_volume: gv,
        amplification: amp,
    })?;
    Ok(Arc::new(module))
}

fn build_module_with_cell(
    ft2: bool,
    default_tempo_bpm: f64,
    effect_byte: u8,
    param_byte: u8,
    explicit_pans: Option<Box<[ChannelPan]>>,
) -> Result<Arc<Module>, Box<dyn Error>> {
    build_module_with_cells(
        ft2,
        default_tempo_bpm,
        &[(0, effect_byte, param_byte)],
        explicit_pans,
    )
}

#[test]
fn pass_mark_row_strike_snapshot_boundary_restart_and_unheard_tempo_arms_hold() -> TestResult {
    let tables = Arc::new(OplTables::new());
    let pans = Box::from([
        ChannelPan::new(17.0)?,
        ChannelPan::new(85.0)?,
        ChannelPan::new(170.0)?,
        ChannelPan::new(238.0)?,
    ]);
    let mod_pans = build_module_with_cell(false, 125.0, 0, 0, Some(pans))?;
    assert_eq!(starting_pan(&mod_pans, 0).to_bits(), 17.0_f64.to_bits());
    assert_eq!(starting_pan(&mod_pans, 1).to_bits(), 85.0_f64.to_bits());
    assert_eq!(starting_pan(&mod_pans, 2).to_bits(), 170.0_f64.to_bits());
    assert_eq!(starting_pan(&mod_pans, 3).to_bits(), 238.0_f64.to_bits());
    assert_eq!(starting_pan(&mod_pans, 99).to_bits(), 128.0_f64.to_bits());

    let mod4 = build_synthetic_module(4, true, false)?;
    let mut s4 = EngineState::new(
        Arc::clone(&mod4),
        Arc::clone(&tables),
        48_000.0,
        PlaybackMode::Pass,
    );
    assert_eq!(s4.set_stereo_separation(145.5), Ok(()));
    assert_eq!(
        s4.set_stereo_separation(f64::NAN),
        Err(StereoSeparationError::NotANumber)
    );
    assert_eq!(s4.stereo_separation.to_bits(), 145.5_f64.to_bits());
    s4.set_muted(99, true);
    assert!(s4.channels.iter().all(|c| !c.muted));

    s4.order = 0;
    for row in 1..=5 {
        s4.row = row;
        s4.song_frame = u64::try_from(row).unwrap_or(0) * 960;
        mark_row(&mut s4);
        assert!(has_played(&s4, 0, row));
    }

    s4.order = 1;
    for (row, sf) in [(0, 6_720_u64), (1, 7_680), (2, 8_640), (3, 9_600)] {
        s4.row = row;
        s4.song_frame = sf;
        mark_row(&mut s4);
        assert!(has_played(&s4, 1, row));
    }

    let oob_order = s4.module.orders().len();
    s4.order = oob_order;
    s4.row = 0;
    s4.song_frame = 11_000;
    mark_row(&mut s4);
    assert!(!has_played(&s4, oob_order, 0));
    assert_eq!(
        s4.order_first_frame.first().copied().map(f64::to_bits),
        Some(960.0_f64.to_bits())
    );
    assert_eq!(
        s4.order_first_frame.get(1).copied().map(f64::to_bits),
        Some(6_720.0_f64.to_bits())
    );
    assert_eq!(
        s4.first_frame.get(2).copied().map(f64::to_bits),
        Some(1_920.0_f64.to_bits())
    );

    strike(&mut s4, 0, 2, 4);
    assert!(has_played(&s4, 0, 1));
    assert!(!has_played(&s4, 0, 2));
    assert!(!has_played(&s4, 0, 3));
    assert!(!has_played(&s4, 0, 4));
    assert!(has_played(&s4, 0, 5));
    for row in 0..=3 {
        assert!(has_played(&s4, 1, row));
    }
    assert_eq!(
        s4.first_frame.get(2).copied().map(f64::to_bits),
        Some(1_920.0_f64.to_bits())
    );

    strike(&mut s4, 1, 1, 2);
    assert!(has_played(&s4, 1, 0));
    assert!(!has_played(&s4, 1, 1));
    assert!(!has_played(&s4, 1, 2));
    assert!(has_played(&s4, 1, 3));
    assert!(has_played(&s4, 0, 1));
    assert!(has_played(&s4, 0, 5));

    s4.order = 0;
    s4.row = 2;
    s4.song_frame = 9_600;
    mark_row(&mut s4);
    s4.order = 1;
    s4.row = 1;
    s4.song_frame = 12_000;
    mark_row(&mut s4);
    assert!(has_played(&s4, 0, 2));
    assert!(has_played(&s4, 1, 1));
    assert_eq!(
        s4.first_frame.get(2).copied().map(f64::to_bits),
        Some(1_920.0_f64.to_bits())
    );
    assert_eq!(
        s4.first_frame.get(s4.stride + 1).copied().map(f64::to_bits),
        Some(7_680.0_f64.to_bits())
    );
    assert_eq!(
        s4.order_first_frame.first().copied().map(f64::to_bits),
        Some(960.0_f64.to_bits())
    );
    assert_eq!(
        s4.order_first_frame.get(1).copied().map(f64::to_bits),
        Some(6_720.0_f64.to_bits())
    );

    s4.tick = 5;
    s4.song_frame = 4_321;
    s4.frames = 9_876;
    s4.speed = 11;
    s4.tempo = 140.0;
    s4.jump_order = Some(0);
    s4.jump_row = Some(3);
    s4.loop_jump = true;
    s4.pattern_end_order = Some(1);
    s4.next_pattern_row = Some(4);
    s4.pattern_delay = 7;
    s4.tick_delay = 9;
    s4.tick_frames_left = 333;
    s4.ended = true;
    s4.restart_row = false;
    move_to(&mut s4, 1, 7);
    assert_eq!(s4.order, 1);
    assert_eq!(s4.row, 7);
    assert_eq!(s4.jump_order, None);
    assert_eq!(s4.jump_row, None);
    assert!(!s4.loop_jump);
    assert_eq!(s4.pattern_end_order, None);
    assert_eq!(s4.next_pattern_row, None);
    assert_eq!(s4.pattern_delay, 0);
    assert_eq!(s4.tick_delay, 0);
    assert_eq!(s4.tick_frames_left, 0);
    assert!(!s4.ended);
    assert!(s4.restart_row);
    assert_eq!(s4.tick, 5);
    assert_eq!(s4.song_frame, 4_321);
    assert_eq!(s4.frames, 9_876);
    assert_eq!(s4.speed, 11);
    assert_eq!(s4.tempo.to_bits(), 140.0_f64.to_bits());
    assert!(has_played(&s4, 0, 1));

    start_pass(&mut s4, 12_345);
    assert_eq!(s4.song_frame, 12_345);
    assert_eq!(s4.order, 1);
    assert_eq!(s4.row, 7);
    assert!(s4.played.iter().all(|&v| v == 0));
    assert!(
        s4.first_frame
            .iter()
            .all(|&f| f.to_bits() == (-1.0_f64).to_bits())
    );
    assert!(
        s4.order_first_frame
            .iter()
            .all(|&f| f.to_bits() == (-1.0_f64).to_bits())
    );

    s4.mode = PlaybackMode::Pass;
    s4.pass_frames = Some(10_000);
    s4.song_frame = 8_000;
    advance_song_frame(&mut s4, 5_000);
    assert_eq!(s4.song_frame, 13_000);

    s4.song_frame = u64::MAX - 10;
    advance_song_frame(&mut s4, 100);
    assert_eq!(s4.song_frame, u64::MAX);

    s4.mode = PlaybackMode::Loop;
    s4.pass_frames = None;
    s4.song_frame = 8_000;
    advance_song_frame(&mut s4, 5_000);
    assert_eq!(s4.song_frame, 13_000);

    s4.pass_frames = Some(10_000);
    s4.song_frame = 3_000;
    advance_song_frame(&mut s4, 4_000);
    assert_eq!(s4.song_frame, 7_000);

    s4.song_frame = 8_000;
    advance_song_frame(&mut s4, 5_000);
    assert_eq!(s4.song_frame, 10_000);
    s4.mode = PlaybackMode::Pass;
    s4.pass_frames = None;

    let mut tl_rows = vec![-1.0_f64; s4.first_frame.len()];
    if let Some(r0) = tl_rows.first_mut() {
        *r0 = 0.0;
    }
    if let Some(r1) = tl_rows.get_mut(1) {
        *r1 = 960.0;
    }
    if let Some(r2) = tl_rows.get_mut(2) {
        *r2 = 24_000.0;
    }
    if let Some(r3) = tl_rows.get_mut(3) {
        *r3 = 48_000.0;
    }
    let tl_boundary = PassTimeline::from_parts(
        48_000.0,
        72_000,
        tl_rows.into_boxed_slice(),
        Box::from([0.0_f64, 24_000.0]),
        Box::new([]),
    );
    s4.order = 1;
    s4.row = 0;
    s4.song_frame = 24_000;
    let boundary_snap = snapshot_of(&s4);
    s4.first_frame.fill(77_777.0);
    s4.order_first_frame.fill(88_888.0);
    restore_snapshot(&mut s4, &tl_boundary, &boundary_snap);
    assert_eq!(
        s4.first_frame.first().copied().map(f64::to_bits),
        Some(0.0_f64.to_bits())
    );
    assert_eq!(
        s4.first_frame.get(1).copied().map(f64::to_bits),
        Some(960.0_f64.to_bits())
    );
    assert_eq!(
        s4.first_frame.get(2).copied().map(f64::to_bits),
        Some((-1.0_f64).to_bits())
    );
    assert_eq!(
        s4.first_frame.get(3).copied().map(f64::to_bits),
        Some((-1.0_f64).to_bits())
    );
    assert_eq!(
        s4.order_first_frame.first().copied().map(f64::to_bits),
        Some(0.0_f64.to_bits())
    );
    assert_eq!(
        s4.order_first_frame.get(1).copied().map(f64::to_bits),
        Some((-1.0_f64).to_bits())
    );

    Ok(())
}
