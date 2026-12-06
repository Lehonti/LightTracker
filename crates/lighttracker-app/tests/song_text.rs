#![forbid(unsafe_code)]

use lighttracker_app::{NamedInstrument, SongText};
use lighttracker_engine::Song;

type TestResult<T = ()> = Result<T, String>;

fn text_of_bytes(bytes: &[u8], file: &str, notes: Vec<String>) -> TestResult<SongText> {
    let song = Song::open(bytes).map_err(|err| format!("{file} refused: {err}"))?;
    Ok(SongText::of(song.module(), &song.words(), notes, file))
}

fn named(number: &str, name: &str, samples: &[&str]) -> NamedInstrument {
    NamedInstrument {
        number: number.to_owned(),
        name: name.to_owned(),
        samples: samples.iter().map(|&sample| sample.to_owned()).collect(),
    }
}

fn copy_truncated(dst: &mut [u8], src: &[u8]) {
    for (slot, &byte) in dst.iter_mut().zip(src.iter()) {
        *slot = byte;
    }
}

fn patch_u16_le(buf: &mut [u8], offset: usize, value: u16) {
    if let Some(slot) = buf.get_mut(offset..offset.saturating_add(2)) {
        slot.copy_from_slice(&value.to_le_bytes());
    }
}

fn build_xm_with_instruments(instruments: &[(&str, &[&str])]) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(b"Extended Module: ");
    let mut title = [b' '; 20];
    copy_truncated(&mut title, b"Showcase Lead");
    out.extend_from_slice(&title);
    out.push(0x1a);
    let mut tracker = [b' '; 20];
    copy_truncated(&mut tracker, b"FastTracker v2.00");
    out.extend_from_slice(&tracker);
    out.extend_from_slice(&0x0104_u16.to_le_bytes());
    out.extend_from_slice(&276_u32.to_le_bytes());
    out.extend_from_slice(&1_u16.to_le_bytes()); // song length
    out.extend_from_slice(&0_u16.to_le_bytes()); // restart
    out.extend_from_slice(&4_u16.to_le_bytes()); // channels
    out.extend_from_slice(&1_u16.to_le_bytes()); // patterns
    out.extend_from_slice(&u16::try_from(instruments.len()).unwrap_or(0).to_le_bytes());
    out.extend_from_slice(&1_u16.to_le_bytes()); // linear frequencies
    out.extend_from_slice(&4_u16.to_le_bytes()); // speed
    out.extend_from_slice(&125_u16.to_le_bytes()); // tempo
    out.extend_from_slice(&[0_u8; 256]); // orders

    // Empty 1-row pattern.
    out.extend_from_slice(&9_u32.to_le_bytes());
    out.push(0);
    out.extend_from_slice(&1_u16.to_le_bytes());
    out.extend_from_slice(&0_u16.to_le_bytes());

    for &(inst_name, sample_names) in instruments {
        let mut name_field = [0_u8; 22];
        copy_truncated(&mut name_field, inst_name.as_bytes());
        if sample_names.is_empty() {
            out.extend_from_slice(&29_u32.to_le_bytes());
            out.extend_from_slice(&name_field);
            out.push(0);
            out.extend_from_slice(&0_u16.to_le_bytes());
        } else {
            out.extend_from_slice(&263_u32.to_le_bytes());
            out.extend_from_slice(&name_field);
            out.push(0);
            out.extend_from_slice(&u16::try_from(sample_names.len()).unwrap_or(0).to_le_bytes());
            out.extend_from_slice(&40_u32.to_le_bytes());
            out.extend_from_slice(&[0_u8; 230]);
            for &sample_name in sample_names {
                let mut hdr = [0_u8; 40];
                hdr[12] = 64; // volume
                hdr[15] = 128; // panning
                if let Some(name_dst) = hdr.get_mut(18..40) {
                    copy_truncated(name_dst, sample_name.as_bytes());
                }
                out.extend_from_slice(&hdr);
            }
        }
    }
    out
}

fn build_s3m_with_instruments(instruments: &[&str]) -> Vec<u8> {
    let ins_count = instruments.len();
    let mut buf = Vec::new();
    let mut title = [0_u8; 28];
    copy_truncated(&mut title, b"Showcase Stereo");
    buf.extend_from_slice(&title);
    buf.push(0x1a);
    buf.push(16);
    buf.extend_from_slice(&[0, 0]);
    buf.extend_from_slice(&2_u16.to_le_bytes()); // 2 orders
    buf.extend_from_slice(&u16::try_from(ins_count).unwrap_or(0).to_le_bytes());
    buf.extend_from_slice(&1_u16.to_le_bytes()); // 1 pattern
    buf.extend_from_slice(&0_u16.to_le_bytes());
    buf.extend_from_slice(&0x2100_u16.to_le_bytes()); // Imago Orpheus 1.00
    buf.extend_from_slice(&2_u16.to_le_bytes());
    buf.extend_from_slice(b"SCRM");
    buf.extend_from_slice(&[64, 4, 125, 0xc0, 16, 0x00]);
    buf.extend_from_slice(&[0_u8; 10]);
    let mut channels = [0xff_u8; 32];
    channels[0] = 0;
    buf.extend_from_slice(&channels);
    buf.extend_from_slice(&[0, 0]); // orders
    let ins_ptr_at = buf.len();
    buf.resize(buf.len() + ins_count * 2, 0);
    let pat_ptr_at = buf.len();
    buf.resize(buf.len() + 2, 0);

    let pad16 = |out: &mut Vec<u8>| {
        let rem = out.len() % 16;
        if rem != 0 {
            out.resize(out.len() + (16 - rem), 0);
        }
    };

    for (i, &name) in instruments.iter().enumerate() {
        pad16(&mut buf);
        let para = u16::try_from(buf.len() / 16).unwrap_or(0);
        patch_u16_le(&mut buf, ins_ptr_at + i * 2, para);
        buf.push(if name.is_empty() && i + 1 == ins_count {
            0
        } else {
            1
        });
        buf.extend_from_slice(&[0_u8; 47]);
        let mut nf = [0_u8; 28];
        if let Some(name_dst) = nf.get_mut(..27) {
            copy_truncated(name_dst, name.as_bytes());
        }
        buf.extend_from_slice(&nf);
        buf.extend_from_slice(b"SCRS");
    }

    pad16(&mut buf);
    let pat_para = u16::try_from(buf.len() / 16).unwrap_or(0);
    patch_u16_le(&mut buf, pat_ptr_at, pat_para);
    buf.extend_from_slice(&66_u16.to_le_bytes());
    buf.extend_from_slice(&[0_u8; 64]);
    buf
}

#[test]
fn a_fasttracker_2_greeting_reads_as_its_instruments_and_samples_names_numbered_as_its_patterns_show_them()
-> TestResult {
    let bytes = build_xm_with_instruments(&[
        ("Lead Synth", &["Saw Lead", "Detune Saw"]),
        ("Pingpong Pad", &["Warm Pad"]),
        ("Pluck Bass", &["Dry Pluck"]),
        ("", &[]),
        ("Wide Bell", &["Left Bell"]),
        ("Wide Choir", &["Right Choir"]),
        ("Drum Hit", &["Kick"]),
        ("FX Tail", &["Snare"]),
        ("", &[]),
        ("", &[]),
    ]);
    let lead = text_of_bytes(&bytes, "showcase-lead.xm", Vec::new())?;
    assert_eq!(
        lead.origin,
        "FastTracker 2 module, saved by FastTracker v2.00"
    );
    assert!(lead.message.is_empty());
    let first: Vec<(&str, &str)> = lead
        .instruments
        .iter()
        .take(4)
        .map(|instrument| (instrument.number.as_str(), instrument.name.as_str()))
        .collect();
    assert_eq!(
        first,
        [
            ("01", "Lead Synth"),
            ("02", "Pingpong Pad"),
            ("03", "Pluck Bass"),
            ("04", ""),
        ]
    );
    let find = |number: &str| {
        lead.instruments
            .iter()
            .find(|instrument| instrument.number == number)
            .cloned()
    };
    assert_eq!(
        find("01"),
        Some(named("01", "Lead Synth", &["Saw Lead", "Detune Saw"]))
    );
    assert_eq!(
        lead.instruments.last(),
        Some(&named("08", "FX Tail", &["Snare"]))
    );
    assert_eq!(find("04"), Some(named("04", "", &[])));
    Ok(())
}

#[test]
fn a_scream_tracker_3_song_names_its_tracker_and_a_sample_named_as_its_instrument_is_not_named_twice()
-> TestResult {
    let bytes = build_s3m_with_instruments(&[
        "Showcase Lead",
        "",
        "Time: 0:54",
        "Bass Saw",
        "Arp Pulse",
        "Pad Tri",
        "Snare Noise",
        "Hat Tick",
        "",
    ]);
    let stereo = text_of_bytes(&bytes, "showcase-stereo.s3m", Vec::new())?;
    assert_eq!(
        stereo.origin,
        "Scream Tracker 3 module, saved by Imago Orpheus 1.00"
    );
    let names: Vec<&str> = stereo
        .instruments
        .iter()
        .take(3)
        .map(|instrument| instrument.name.as_str())
        .collect();
    assert_eq!(names, ["Showcase Lead", "", "Time: 0:54"]);
    assert!(
        stereo
            .instruments
            .iter()
            .all(|instrument| instrument.samples.is_empty())
    );
    assert_eq!(
        stereo
            .instruments
            .last()
            .map(|instrument| instrument.number.as_str()),
        Some("08")
    );
    Ok(())
}

fn mtm_with_comment(comment: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(b"MTM\x10");
    out.extend_from_slice(&[b' '; 20]); // the title
    out.extend_from_slice(&1_u16.to_le_bytes()); // tracks saved
    out.extend_from_slice(&[0, 0]); // last pattern, last order
    out.extend_from_slice(&u16::try_from(comment.len()).unwrap_or(0).to_le_bytes());
    out.extend_from_slice(&[1, 0, 64, 2]); // samples, attribute, rows, channels
    out.extend_from_slice(&[3, 12]); // pan positions
    out.extend_from_slice(&[0_u8; 30]);
    out.extend_from_slice(&[0_u8; 22]); // the sample's name
    for word in [64_u32, 0, 64] {
        out.extend_from_slice(&word.to_le_bytes()); // length, loop start, loop end
    }
    out.extend_from_slice(&[0, 64, 0]); // finetune, volume, attribute
    out.push(0);
    out.extend_from_slice(&[0xFF_u8; 127]); // the order list
    out.extend_from_slice(&[0_u8; 64 * 3]); // one silent track
    out.extend_from_slice(&1_u16.to_le_bytes());
    out.extend_from_slice(&[0_u8; 31 * 2]); // pattern 0's tracks
    out.extend_from_slice(comment);
    out.extend_from_slice(&[0x80_u8; 64]); // the sample's frames
    out
}

#[test]
fn a_message_comes_line_by_line_the_title_falls_back_to_the_file_and_each_note_is_kept()
-> TestResult {
    let mut comment = Vec::new();
    for line in [&b"Hello,"[..], b"", b"  world"] {
        comment.extend_from_slice(line);
        comment.resize(comment.len() + 40 - line.len(), b' ');
    }
    let notes = vec![String::from(
        "Order 1 names pattern 3, which the file lacks: it plays as an empty pattern",
    )];
    let shown = text_of_bytes(&mtm_with_comment(&comment), "hello.mtm", notes.clone())?;
    assert_eq!(
        shown,
        SongText {
            title: String::from("hello.mtm"),
            origin: String::from("MultiTracker module, saved by MultiTracker 1.0"),
            message: vec![
                String::from("Hello,"),
                String::new(),
                String::from("  world")
            ],
            instruments: Vec::new(),
            notes,
        }
    );
    Ok(())
}
