use lighttracker_engine::{ChannelView, EngineView, PassTimeline, Song};

use crate::wire_diag_encode::encode_parsed_parts_wire;
use crate::wire_tags::{MAGIC_CELL_WORDS, MAGIC_PASS, WireWriter, u64_to_f64, usize_to_f64};

pub(crate) const VIEW_HEADER_F64S: usize = 13;
pub(crate) const VIEW_CHANNEL_STRIDE_F64S: usize = 9;

#[must_use]
pub(crate) fn encode_song_parsed(song: &Song) -> Vec<u8> {
    encode_parsed_parts_wire(song.module(), song.warnings())
}

#[must_use]
pub(crate) fn encode_song_words(song: &Song) -> Vec<u8> {
    let words = song.words();
    let mut writer = WireWriter::new();
    writer.put_bytes(&MAGIC_CELL_WORDS);
    for text in words.notes() {
        writer.put_str(text);
    }
    for text in words.instruments() {
        writer.put_str(text);
    }
    for text in words.volumes() {
        writer.put_str(text);
    }
    writer.put_usize_as_u32(words.effect_keys().len());
    for &key in words.effect_keys() {
        writer.put_u16(key);
    }
    for text in words.effect_words() {
        writer.put_str(text);
    }
    writer.into_vec()
}

#[must_use]
pub(crate) fn encode_pass_timeline(pass: &PassTimeline) -> Vec<u8> {
    let snap_frames = pass.snapshot_frames();
    let song_timeline = pass.to_song_timeline();
    let mut writer = WireWriter::new();
    writer.put_bytes(&MAGIC_PASS);
    writer.put_f64_bits(pass.sample_rate());
    writer.put_f64_bits(u64_to_f64(pass.frames()));
    writer.put_f64_bits(pass.seconds());
    writer.put_usize_as_u32(pass.rows().len());
    writer.put_usize_as_u32(pass.orders().len());
    writer.put_usize_as_u32(snap_frames.len());
    writer.put_usize_as_u32(song_timeline.order_starts().len());
    for &frame in pass.rows() {
        writer.put_f64_bits(frame);
    }
    for &frame in pass.orders() {
        writer.put_f64_bits(frame);
    }
    for &frame in &snap_frames {
        writer.put_f64_bits(frame);
    }
    for &opt in song_timeline.order_starts() {
        writer.put_f64_bits(opt.unwrap_or(f64::NAN));
    }
    writer.into_vec()
}

pub(crate) fn write_engine_view(view: &EngineView, out: &mut [f64]) {
    let mut idx = 0_usize;
    let mut put = |value: f64| {
        if let Some(slot) = out.get_mut(idx) {
            *slot = value;
        }
        idx = idx.saturating_add(1);
    };
    let channels = view.channels();
    put(usize_to_f64(view.order));
    put(f64::from(view.pattern));
    put(usize_to_f64(view.row));
    put(f64::from(view.rows));
    put(f64::from(view.tick));
    put(f64::from(view.speed));
    put(view.tempo);
    put(view.global_volume);
    put(u64_to_f64(view.frames));
    put(view.seconds);
    put(f64::from(u8::from(view.ended)));
    put(usize_to_f64(channels.len()));
    put(u64_to_f64(view.loop_count));
    for ch in channels {
        channel_view_f64s(ch).into_iter().for_each(&mut put);
    }
}

#[must_use]
fn channel_view_f64s(ch: &ChannelView) -> [f64; VIEW_CHANNEL_STRIDE_F64S] {
    [
        f64::from(u8::from(ch.active)),
        ch.instrument.map_or(-1.0, |n| f64::from(n.get())),
        ch.sample_index.map_or(-1.0, f64::from),
        ch.position,
        ch.step,
        ch.level,
        ch.pan,
        ch.note.map_or(-1.0, |n| f64::from(n.get())),
        ch.triggered_at.map_or(-1.0, u64_to_f64),
    ]
}
