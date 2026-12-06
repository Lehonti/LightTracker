#![forbid(unsafe_code)]

use core::fmt::Write as _;
use core::sync::atomic::AtomicBool;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;

use lighttracker_app::{Effect, LoadedState, Message, Model, update};
use lighttracker_engine::{
    MOD_FILTER_DEFAULT, MOD_FILTERS, ModFilter, PLAY_AS, PLAY_AS_DEFAULT, ParseWarning, PlayAs,
    PlaybackMode, STEREO_SEPARATION_NEUTRAL,
};
use lighttracker_gtk::io_worker::{IoDelayHooks, prepare_song_blocking};
use lighttracker_gtk::song_render::{ExportedSong, export_blocking};
use lighttracker_transport::{
    AudioStreamConfig, NativeTransport, OutputSampleFormat, RecordingAudioOutput, RecordingDriver,
    ToTransport, TransportConfig, TransportReport,
};
use lighttracker_wav::{DITHER_SEED, EXPORT_BLOCK_FRAMES, EXPORT_RATE, WavStreamWriter};

const SHA256_K: [u32; 64] = [
    0x428a_2f98,
    0x7137_4491,
    0xb5c0_fbcf,
    0xe9b5_dba5,
    0x3956_c25b,
    0x59f1_11f1,
    0x923f_82a4,
    0xab1c_5ed5,
    0xd807_aa98,
    0x1283_5b01,
    0x2431_85be,
    0x550c_7dc3,
    0x72be_5d74,
    0x80de_b1fe,
    0x9bdc_06a7,
    0xc19b_f174,
    0xe49b_69c1,
    0xefbe_4786,
    0x0fc1_9dc6,
    0x240c_a1cc,
    0x2de9_2c6f,
    0x4a74_84aa,
    0x5cb0_a9dc,
    0x76f9_88da,
    0x983e_5152,
    0xa831_c66d,
    0xb003_27c8,
    0xbf59_7fc7,
    0xc6e0_0bf3,
    0xd5a7_9147,
    0x06ca_6351,
    0x1429_2967,
    0x27b7_0a85,
    0x2e1b_2138,
    0x4d2c_6dfc,
    0x5338_0d13,
    0x650a_7354,
    0x766a_0abb,
    0x81c2_c92e,
    0x9272_2c85,
    0xa2bf_e8a1,
    0xa81a_664b,
    0xc24b_8b70,
    0xc76c_51a3,
    0xd192_e819,
    0xd699_0624,
    0xf40e_3585,
    0x106a_a070,
    0x19a4_c116,
    0x1e37_6c08,
    0x2748_774c,
    0x34b0_bcb5,
    0x391c_0cb3,
    0x4ed8_aa4a,
    0x5b9c_ca4f,
    0x682e_6ff3,
    0x748f_82ee,
    0x78a5_636f,
    0x84c8_7814,
    0x8cc7_0208,
    0x90be_fffa,
    0xa450_6ceb,
    0xbef9_a3f7,
    0xc671_78f2,
];

const SHA256_IV: [u32; 8] = [
    0x6a09_e667,
    0xbb67_ae85,
    0x3c6e_f372,
    0xa54f_f53a,
    0x510e_527f,
    0x9b05_688c,
    0x1f83_d9ab,
    0x5be0_cd19,
];

struct Sha256 {
    state: [u32; 8],
    block: [u8; 64],
    block_len: usize,
    total_bits: u64,
}

impl Sha256 {
    const fn new() -> Self {
        Self {
            state: SHA256_IV,
            block: [0_u8; 64],
            block_len: 0,
            total_bits: 0,
        }
    }

    fn compress(state: &mut [u32; 8], chunk: &[u8; 64]) {
        let mut w = [0_u32; 64];
        for (idx, word) in chunk.chunks_exact(4).enumerate() {
            if let (Some(slot), Ok(arr)) = (w.get_mut(idx), <[u8; 4]>::try_from(word)) {
                *slot = u32::from_be_bytes(arr);
            }
        }
        for i in 16..64 {
            let w15 = w.get(i - 15).copied().unwrap_or(0);
            let w2 = w.get(i - 2).copied().unwrap_or(0);
            let w16 = w.get(i - 16).copied().unwrap_or(0);
            let w7 = w.get(i - 7).copied().unwrap_or(0);
            let s0 = w15.rotate_right(7) ^ w15.rotate_right(18) ^ (w15 >> 3);
            let s1 = w2.rotate_right(17) ^ w2.rotate_right(19) ^ (w2 >> 10);
            if let Some(slot) = w.get_mut(i) {
                *slot = w16.wrapping_add(s0).wrapping_add(w7).wrapping_add(s1);
            }
        }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut h] = *state;
        for (wi, ki) in w.iter().zip(SHA256_K.iter()) {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let temp1 = h
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(*ki)
                .wrapping_add(*wi);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let temp2 = s0.wrapping_add(maj);

            h = g;
            g = f;
            f = e;
            e = d.wrapping_add(temp1);
            d = c;
            c = b;
            b = a;
            a = temp1.wrapping_add(temp2);
        }
        let next = [a, b, c, d, e, f, g, h];
        for (s, delta) in state.iter_mut().zip(next.iter()) {
            *s = s.wrapping_add(*delta);
        }
    }

    fn update(&mut self, mut data: &[u8]) {
        let added_bits = u64::try_from(data.len()).unwrap_or(0).saturating_mul(8);
        self.total_bits = self.total_bits.saturating_add(added_bits);

        if self.block_len > 0 {
            let take = (64 - self.block_len).min(data.len());
            if let (Some(dst), Some(src)) = (
                self.block.get_mut(self.block_len..self.block_len + take),
                data.get(..take),
            ) {
                dst.copy_from_slice(src);
                self.block_len += take;
                data = data.get(take..).unwrap_or(&[]);
            }
            if self.block_len == 64 {
                let blk = self.block;
                Self::compress(&mut self.state, &blk);
                self.block_len = 0;
            }
        }

        for chunk in data.chunks_exact(64) {
            if let Ok(arr) = <[u8; 64]>::try_from(chunk) {
                Self::compress(&mut self.state, &arr);
            }
        }
        let rem = data.chunks_exact(64).remainder();
        if !rem.is_empty()
            && let Some(dst) = self.block.get_mut(..rem.len())
        {
            dst.copy_from_slice(rem);
            self.block_len = rem.len();
        }
    }

    fn finalize_hex(mut self) -> String {
        let total_bits = self.total_bits;
        if let Some(slot) = self.block.get_mut(self.block_len) {
            *slot = 0x80;
        }
        self.block_len += 1;
        if self.block_len > 56 {
            if let Some(rest) = self.block.get_mut(self.block_len..64) {
                rest.fill(0);
            }
            let blk = self.block;
            Self::compress(&mut self.state, &blk);
            self.block.fill(0);
        } else if let Some(rest) = self.block.get_mut(self.block_len..56) {
            rest.fill(0);
        }
        if let Some(len_dst) = self.block.get_mut(56..64) {
            len_dst.copy_from_slice(&total_bits.to_be_bytes());
        }
        let blk = self.block;
        Self::compress(&mut self.state, &blk);

        let mut hex = String::with_capacity(64);
        for word in self.state {
            let _ = write!(hex, "{word:08x}");
        }
        hex
    }
}

fn sha256_hex(bytes: &[u8]) -> String {
    let mut h = Sha256::new();
    h.update(bytes);
    h.finalize_hex()
}

fn write_stdout(line: &str) {
    let mut out = io::stdout().lock();
    match writeln!(out, "{line}") {
        Ok(()) | Err(_) => {}
    }
}

fn write_stderr(line: &str) {
    let mut err = io::stderr().lock();
    match writeln!(err, "{line}") {
        Ok(()) | Err(_) => {}
    }
}

fn json_escape(input: &str) -> String {
    let mut out = String::with_capacity(input.len() + 2);
    out.push('"');
    for ch in input.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if u32::from(c) < 0x20 => {
                let _ = write!(out, "\\u{:04x}", u32::from(c));
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

const fn warning_kind_snake(warning: ParseWarning) -> &'static str {
    match warning {
        ParseWarning::Truncated { .. } => "truncated",
        ParseWarning::ShortHeader { .. } => "short_header",
        ParseWarning::OrderOutOfRange { .. } => "order_out_of_range",
        ParseWarning::RestartOutOfRange { .. } => "restart_out_of_range",
        ParseWarning::SpeedOutOfRange { .. } => "speed_out_of_range",
        ParseWarning::TempoOutOfRange { .. } => "tempo_out_of_range",
        ParseWarning::GlobalVolumeOutOfRange { .. } => "global_volume_out_of_range",
        ParseWarning::KeymapOutOfRange { .. } => "keymap_out_of_range",
        ParseWarning::VibratoTypeOutOfRange { .. } => "vibrato_type_out_of_range",
        ParseWarning::EnvelopePointsOutOfRange { .. } => "envelope_points_out_of_range",
        ParseWarning::EnvelopeValueOutOfRange { .. } => "envelope_value_out_of_range",
        ParseWarning::EnvelopeSustainOutOfRange { .. } => "envelope_sustain_out_of_range",
        ParseWarning::EnvelopeLoopOutOfRange { .. } => "envelope_loop_out_of_range",
        ParseWarning::SampleVolumeOutOfRange { .. } => "sample_volume_out_of_range",
        ParseWarning::SampleLoopOutOfRange { .. } => "sample_loop_out_of_range",
        ParseWarning::SampleRateOutOfRange { .. } => "sample_rate_out_of_range",
        ParseWarning::SamplePacked { .. } => "sample_packed",
        ParseWarning::OplSilent { .. } => "opl_silent",
        ParseWarning::NoteOutOfRange { .. } => "note_out_of_range",
        ParseWarning::NotePastModRange { .. } => "note_past_mod_range",
        ParseWarning::VolumeOutOfRange { .. } => "volume_out_of_range",
        ParseWarning::EffectNotPlayed { .. } => "effect_not_played",
        ParseWarning::VolumeNotPlayed { .. } => "volume_not_played",
        ParseWarning::ImpulseValueOutOfRange { .. } => "impulse_value_out_of_range",
        ParseWarning::EnvelopeLoopCut { .. } => "envelope_loop_cut",
        ParseWarning::SampleCountOutOfRange { .. } => "sample_count_out_of_range",
        ParseWarning::PatternRowsOutOfRange { .. } => "pattern_rows_out_of_range",
        ParseWarning::PatternRowLeftOut { .. } => "pattern_row_left_out",
        ParseWarning::CellsPastLastChannel { .. } => "cells_past_last_channel",
    }
}

fn warnings_json(warnings: &[ParseWarning]) -> String {
    let items: Vec<String> = warnings
        .iter()
        .map(|&w| json_escape(warning_kind_snake(w)))
        .collect();
    format!("[{}]", items.join(","))
}

struct PreparedModelInfo {
    model: Model,
    bytes: Arc<[u8]>,
    title: String,
    duration_secs: f64,
    warnings: Vec<ParseWarning>,
}

fn prepare_model(
    song_path: &Path,
    mod_filter: ModFilter,
    play_as: PlayAs,
) -> Result<PreparedModelInfo, String> {
    let (model, _) = update(Model::new(), Message::ModFilterSet(mod_filter));
    let (model, _) = update(model, Message::PlayAsSet(play_as));
    let (model, effects) = update(
        model,
        Message::PathsScanned {
            scan_epoch: 0,
            paths: vec![song_path.to_path_buf()],
            empty_dir: false,
            error: None,
        },
    );
    let load_id = effects
        .into_iter()
        .find_map(|eff| {
            if let Effect::PrepareSong { load_id, .. } = eff {
                Some(load_id)
            } else {
                None
            }
        })
        .ok_or_else(|| {
            format!(
                "PathsScanned emitted no PrepareSong for {}",
                song_path.display()
            )
        })?;
    let prepared =
        prepare_song_blocking(song_path, EXPORT_RATE, 0, play_as, &IoDelayHooks::default());
    let (model, _) = update(
        model,
        Message::SongPrepared {
            load_id,
            outcome: prepared,
        },
    );
    let LoadedState::Ready(ref ready) = model.loaded else {
        return Err(format!(
            "model did not reach Ready for {}: {:?}",
            song_path.display(),
            model.loaded
        ));
    };
    Ok(PreparedModelInfo {
        bytes: Arc::clone(&ready.bytes),
        title: ready.title.clone(),
        duration_secs: ready.duration_secs,
        warnings: ready.warnings.clone(),
        model,
    })
}

fn run_player_export(
    model: Model,
    stereo_percent: f64,
    dest_path: &Path,
) -> Result<Vec<u8>, String> {
    let (model, _) = update(model, Message::StereoSeparationSet(stereo_percent));
    if model.stereo_separation.as_f64().to_bits() != stereo_percent.to_bits() {
        return Err(format!(
            "model stereo separation mismatch: expected {stereo_percent}, got {}",
            model.stereo_separation.as_f64()
        ));
    }
    let (model, effects) = update(model, Message::ExportRequested);
    let dialog_id = effects
        .into_iter()
        .find_map(|eff| {
            if let Effect::OpenExportSaveDialog { dialog_id, .. } = eff {
                Some(dialog_id)
            } else {
                None
            }
        })
        .ok_or_else(|| String::from("ExportRequested emitted no OpenExportSaveDialog"))?;
    let (model, effects) = update(
        model,
        Message::ExportDestinationChosen {
            dialog_id,
            dest_path: dest_path.to_path_buf(),
        },
    );
    let export = effects
        .into_iter()
        .find_map(|eff| {
            if let Effect::Export {
                job_id,
                source_path,
                subsong,
                dest_path,
                interpolation,
                mod_filter,
                play_as,
                format,
            } = eff
            {
                Some((
                    job_id,
                    source_path,
                    subsong,
                    dest_path,
                    interpolation,
                    mod_filter,
                    play_as,
                    format,
                ))
            } else {
                None
            }
        })
        .ok_or_else(|| String::from("ExportDestinationChosen emitted no Effect::Export"))?;
    let (job_id, src, subsong, dst, interpolation, mod_filter, play_as, format) = export;
    let cancel = AtomicBool::new(false);
    let outcome = export_blocking(
        &ExportedSong {
            source: &src,
            subsong,
            interpolation,
            mod_filter,
            play_as,
            format,
        },
        &dst,
        &cancel,
        |_| {},
    )
    .map_err(|err| err.to_string());
    let _ = update(model, Message::ExportFinished { job_id, outcome });
    let bytes = fs::read(&dst)
        .map_err(|err| format!("failed to read exported WAV {}: {err}", dst.display()))?;
    verify_wav_header(&bytes, "player export")?;
    Ok(bytes)
}

fn verify_wav_header(wav: &[u8], label: &str) -> Result<(), String> {
    if wav.len() < 44 {
        return Err(format!("{label} WAV shorter than 44 bytes ({})", wav.len()));
    }
    if wav.get(0..4) != Some(b"RIFF")
        || wav.get(8..12) != Some(b"WAVE")
        || wav.get(36..40) != Some(b"data")
    {
        return Err(format!("{label} WAV missing RIFF/WAVE/data header"));
    }
    let data_bytes = wav
        .get(40..44)
        .and_then(|s| <[u8; 4]>::try_from(s).ok())
        .map(u32::from_le_bytes)
        .ok_or_else(|| format!("{label} WAV missing data chunk size"))?;
    if usize::try_from(data_bytes).unwrap_or(usize::MAX) != wav.len().saturating_sub(44) {
        return Err(format!(
            "{label} WAV data size mismatch: header={data_bytes} actual={}",
            wav.len().saturating_sub(44)
        ));
    }
    Ok(())
}

struct RecordedPortWav {
    wav_bytes: Vec<u8>,
    cut_frames: u64,
    trailing_all_zero: bool,
}

fn record_via_transport_port(
    transport: &mut NativeTransport,
    driver: &RecordingDriver,
    song_id: u64,
    bytes: Arc<[u8]>,
    stereo_percent: f64,
    mod_filter: ModFilter,
    play_as: PlayAs,
) -> Result<RecordedPortWav, String> {
    let vol_seq = transport
        .send(ToTransport::Volume { gain: 1.0_f32 })
        .map_err(|err| format!("Volume command failed: {err}"))?;
    let sep_seq = transport
        .send(ToTransport::StereoSeparation {
            percent: stereo_percent,
        })
        .map_err(|err| format!("StereoSeparation command failed: {err}"))?;
    let mod_filter_seq = transport
        .send(ToTransport::ModFilter { model: mod_filter })
        .map_err(|err| format!("ModFilter command failed: {err}"))?;
    let load_seq = transport
        .send(ToTransport::Load {
            id: song_id,
            bytes,
            mode: PlaybackMode::Pass,
            song: 0,
            play_as,
        })
        .map_err(|err| format!("Load command failed: {err}"))?;
    let play_seq = transport
        .send(ToTransport::Play)
        .map_err(|err| format!("Play command failed: {err}"))?;
    transport.wait_processed(
        vol_seq
            .max(sep_seq)
            .max(mod_filter_seq)
            .max(load_seq)
            .max(play_seq),
    );

    // Drain stale reports from earlier songs before pumping `song_id`.
    let _ = transport.poll_reports();
    driver.clear_recorded_f32();

    let mut interleaved: Vec<f32> = Vec::new();
    let mut reports: Vec<TransportReport> = Vec::new();
    let mut ended_seconds: Option<f64> = None;
    let schedule: [usize; 3] = [1024, 512, 768];
    let mut step_idx: usize = 0;

    // Cap for 1 h at 48 kHz (>= 512 frames/callback => <= 340k callbacks).
    for _ in 0..400_000 {
        let block = schedule
            .get(step_idx % schedule.len())
            .copied()
            .unwrap_or(512);
        step_idx = step_idx.saturating_add(1);
        let chunk = driver
            .pump_f32_frames(block)
            .map_err(|err| format!("pump_f32_frames failed on song {song_id}: {err}"))?;
        driver.clear_recorded_f32();
        interleaved.extend_from_slice(&chunk);

        reports.clear();
        transport.poll_reports_into(&mut reports);
        for rep in &reports {
            if let TransportReport::Refused { id, error } = rep
                && *id == song_id
            {
                return Err(format!("transport refused song {song_id}: {error}"));
            }
            if let TransportReport::Ended { id, view } = rep
                && *id == song_id
            {
                ended_seconds = Some(view.seconds);
            }
        }
        if ended_seconds.is_some() {
            break;
        }
    }

    let Some(secs) = ended_seconds else {
        return Err(format!("transport did not emit Ended for song {song_id}"));
    };
    let frames_f64 = (secs * f64::from(EXPORT_RATE)).round();
    if !frames_f64.is_finite() || frames_f64 < 0.0 || frames_f64 > f64::from(u32::MAX) {
        return Err(format!(
            "invalid ended frame count {frames_f64} from seconds={secs}"
        ));
    }
    #[expect(
        clippy::as_conversions,
        reason = "bounded non-negative rounded song frame count fits cleanly in u64"
    )]
    let cut_frames = frames_f64 as u64;
    let cut_frames_usize =
        usize::try_from(cut_frames).map_err(|err| format!("cut_frames overflow: {err}"))?;
    let cut_samples = cut_frames_usize
        .checked_mul(2)
        .ok_or_else(|| String::from("cut_samples overflow"))?;
    if interleaved.len() < cut_samples {
        return Err(format!(
            "recorded port samples ({}) shorter than transport end ({cut_samples})",
            interleaved.len()
        ));
    }

    // `Engine::render` mixes one boundary frame on end without advancing `song_frame`, then fills trailing frames with 0.0.
    let trailing_all_zero = interleaved
        .get(cut_samples.saturating_add(2)..)
        .is_none_or(|tail| tail.iter().all(|&s| s.to_bits() == 0.0_f32.to_bits()));

    let mut writer = WavStreamWriter::new(EXPORT_RATE, DITHER_SEED, Some(cut_frames))
        .map_err(|err| format!("WavStreamWriter::new failed: {err}"))?;
    let header = writer
        .header()
        .map_err(|err| format!("WavStreamWriter::header failed: {err}"))?;
    let total_wav_bytes = 44_usize.saturating_add(cut_frames_usize.saturating_mul(4));
    let mut wav_bytes = Vec::with_capacity(total_wav_bytes);
    wav_bytes.extend_from_slice(&header);

    let mut left = vec![0.0_f32; EXPORT_BLOCK_FRAMES];
    let mut right = vec![0.0_f32; EXPORT_BLOCK_FRAMES];
    let mut pcm = Vec::with_capacity(EXPORT_BLOCK_FRAMES.saturating_mul(4));
    let mut done_frames = 0_usize;
    while done_frames < cut_frames_usize {
        let count = cut_frames_usize
            .saturating_sub(done_frames)
            .min(EXPORT_BLOCK_FRAMES);
        let sample_start = done_frames.saturating_mul(2);
        let sample_end = done_frames.saturating_add(count).saturating_mul(2);
        let Some(slice) = interleaved.get(sample_start..sample_end) else {
            return Err(String::from("interleaved slice out of bounds"));
        };
        for ((pair, l_dst), r_dst) in slice
            .chunks_exact(2)
            .zip(left.iter_mut())
            .zip(right.iter_mut())
        {
            *l_dst = pair.first().copied().unwrap_or(0.0_f32);
            *r_dst = pair.get(1).copied().unwrap_or(0.0_f32);
        }
        pcm.clear();
        let (Some(sl), Some(sr)) = (left.get(..count), right.get(..count)) else {
            return Err(String::from("planar slice shorter than block"));
        };
        writer
            .write_block_into(sl, sr, &mut pcm)
            .map_err(|err| format!("WavStreamWriter::write_block_into failed: {err}"))?;
        wav_bytes.extend_from_slice(&pcm);
        done_frames = done_frames.saturating_add(count);
    }
    writer
        .finish()
        .map_err(|err| format!("WavStreamWriter::finish failed: {err}"))?;
    verify_wav_header(&wav_bytes, "recording port")?;

    let drain_seq = transport
        .request_drain_retired()
        .map_err(|err| format!("request_drain_retired failed: {err}"))?;
    transport.wait_processed(drain_seq);

    Ok(RecordedPortWav {
        wav_bytes,
        cut_frames,
        trailing_all_zero,
    })
}

fn spawn_recording_transport(
    initial_stereo: f64,
) -> Result<(NativeTransport, RecordingDriver), String> {
    let cfg = AudioStreamConfig {
        sample_rate: EXPORT_RATE,
        channels: 2,
        sample_format: OutputSampleFormat::F32,
    };
    let (out, driver) = RecordingAudioOutput::new_manual(cfg);
    let transport_cfg = TransportConfig {
        initial_stereo_separation: initial_stereo,
        initial_volume: 1.0_f32,
        ..TransportConfig::default()
    };
    let transport = NativeTransport::spawn(Box::new(out), transport_cfg, Box::new(|_| {}))
        .map_err(|err| format!("NativeTransport::spawn failed: {err}"))?;
    Ok((transport, driver))
}

fn cmd_batch_100(list_path: &Path, tmp_dir: &Path) -> Result<(), String> {
    fs::create_dir_all(tmp_dir)
        .map_err(|err| format!("failed to create {}: {err}", tmp_dir.display()))?;
    let list_text = fs::read_to_string(list_path)
        .map_err(|err| format!("failed to read {}: {err}", list_path.display()))?;
    let paths: Vec<PathBuf> = list_text
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .map(PathBuf::from)
        .collect();
    if paths.is_empty() {
        return Err(String::from("batch-100 list file is empty"));
    }

    let (mut transport, driver) = spawn_recording_transport(STEREO_SEPARATION_NEUTRAL)?;
    let export_tmp = tmp_dir.join("player-export-scratch.wav");

    for (idx, path) in paths.iter().enumerate() {
        let info = prepare_model(path, MOD_FILTER_DEFAULT, PLAY_AS_DEFAULT)?;
        let export_wav = run_player_export(info.model, STEREO_SEPARATION_NEUTRAL, &export_tmp)?;
        let _ = fs::remove_file(&export_tmp);

        let song_id = u64::try_from(idx.saturating_add(1)).unwrap_or(u64::MAX);
        let recorded = record_via_transport_port(
            &mut transport,
            &driver,
            song_id,
            info.bytes,
            STEREO_SEPARATION_NEUTRAL,
            MOD_FILTER_DEFAULT,
            PLAY_AS_DEFAULT,
        )?;

        let export_pcm = export_wav.get(44..).unwrap_or(&[]);
        let port_pcm = recorded.wav_bytes.get(44..).unwrap_or(&[]);

        write_stdout(&format!(
            "FOUR_WAY_PLAYER_ROW={{\"index\":{idx},\"title\":{},\"durationSecs\":{},\"warnings\":{},\"exportWavSha256\":{},\"exportPcmSha256\":{},\"exportWavBytes\":{},\"portWavSha256\":{},\"portPcmSha256\":{},\"portWavBytes\":{},\"cutFrames\":{},\"trailingAllZero\":{}}}",
            json_escape(&info.title),
            info.duration_secs,
            warnings_json(&info.warnings),
            json_escape(&sha256_hex(&export_wav)),
            json_escape(&sha256_hex(export_pcm)),
            export_wav.len(),
            json_escape(&sha256_hex(&recorded.wav_bytes)),
            json_escape(&sha256_hex(port_pcm)),
            recorded.wav_bytes.len(),
            recorded.cut_frames,
            recorded.trailing_all_zero,
        ));
    }

    Ok(())
}

fn cmd_single(
    song_path: &Path,
    stereo_percent: f64,
    out_port_wav: &Path,
    out_export_wav: Option<&Path>,
    mod_filter: ModFilter,
    play_as: PlayAs,
) -> Result<(), String> {
    let info = prepare_model(song_path, mod_filter, play_as)?;
    let (mut transport, driver) = spawn_recording_transport(stereo_percent)?;
    let recorded = record_via_transport_port(
        &mut transport,
        &driver,
        1,
        info.bytes,
        stereo_percent,
        mod_filter,
        play_as,
    )?;
    if let Some(parent) = out_port_wav.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)
            .map_err(|err| format!("failed to create {}: {err}", parent.display()))?;
    }
    fs::write(out_port_wav, &recorded.wav_bytes)
        .map_err(|err| format!("failed to write {}: {err}", out_port_wav.display()))?;

    let mut export_sha_field = String::from("null");
    if let Some(export_path) = out_export_wav {
        let export_bytes = run_player_export(info.model, stereo_percent, export_path)?;
        export_sha_field = json_escape(&sha256_hex(&export_bytes));
    }

    let port_pcm = recorded.wav_bytes.get(44..).unwrap_or(&[]);
    write_stdout(&format!(
        "FOUR_WAY_PLAYER_SINGLE={{\"title\":{},\"durationSecs\":{},\"warnings\":{},\"portWavSha256\":{},\"portPcmSha256\":{},\"portWavBytes\":{},\"exportWavSha256\":{export_sha_field},\"cutFrames\":{},\"trailingAllZero\":{}}}",
        json_escape(&info.title),
        info.duration_secs,
        warnings_json(&info.warnings),
        json_escape(&sha256_hex(&recorded.wav_bytes)),
        json_escape(&sha256_hex(port_pcm)),
        recorded.wav_bytes.len(),
        recorded.cut_frames,
        recorded.trailing_all_zero,
    ));
    Ok(())
}

fn run_main() -> Result<(), String> {
    if sha256_hex(b"abc") != "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad" {
        return Err(String::from("internal SHA-256 self-check failed"));
    }

    let args: Vec<String> = std::env::args().collect();
    match args.get(1).map(String::as_str) {
        Some("batch-100") => {
            let (Some(list_path), Some(tmp_dir)) = (args.get(2), args.get(3)) else {
                return Err(String::from(
                    "usage: four_way_player batch-100 <list-file> <tmp-dir>",
                ));
            };
            cmd_batch_100(Path::new(list_path), Path::new(tmp_dir))
        }
        Some("single") => {
            let (Some(song_path), Some(stereo_raw), Some(out_port_wav)) =
                (args.get(2), args.get(3), args.get(4))
            else {
                return Err(String::from(
                    "usage: four_way_player single <song-file> <stereo-percent> <out-port-wav> [out-export-wav] [--mod-filter MODEL] [--play-as MODE]",
                ));
            };
            let stereo_percent: f64 = stereo_raw
                .parse()
                .map_err(|err| format!("invalid stereo-percent '{stereo_raw}': {err}"))?;
            let mut out_export_wav: Option<PathBuf> = None;
            let mut mod_filter = MOD_FILTER_DEFAULT;
            let mut play_as = PLAY_AS_DEFAULT;
            let mut idx = 5_usize;
            while let Some(arg) = args.get(idx).map(String::as_str) {
                match arg {
                    "--mod-filter" => {
                        let raw = args
                            .get(idx + 1)
                            .ok_or_else(|| String::from("missing value after --mod-filter"))?;
                        mod_filter = MOD_FILTERS
                            .into_iter()
                            .find(|m| m.name() == raw)
                            .ok_or_else(|| format!("unknown --mod-filter '{raw}'"))?;
                        idx += 2;
                    }
                    "--play-as" => {
                        let raw = args
                            .get(idx + 1)
                            .ok_or_else(|| String::from("missing value after --play-as"))?;
                        play_as = PLAY_AS
                            .into_iter()
                            .find(|m| m.name() == raw)
                            .ok_or_else(|| format!("unknown --play-as '{raw}'"))?;
                        idx += 2;
                    }
                    other if out_export_wav.is_none() && !other.starts_with("--") => {
                        out_export_wav = Some(PathBuf::from(other));
                        idx += 1;
                    }
                    other => return Err(format!("unexpected argument '{other}'")),
                }
            }
            cmd_single(
                Path::new(song_path),
                stereo_percent,
                Path::new(out_port_wav),
                out_export_wav.as_deref(),
                mod_filter,
                play_as,
            )
        }
        _ => Err(String::from(
            "usage: four_way_player <batch-100|single> ...",
        )),
    }
}

fn main() -> ExitCode {
    match run_main() {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            write_stderr(&format!("four_way_player failed: {err}"));
            ExitCode::FAILURE
        }
    }
}
