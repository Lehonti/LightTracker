use std::io::{self, Read, Write};
use std::process::ExitCode;

use lighttracker_encoders::{ExportFormat, StreamEncoder};

fn encoder(format: &str, rate: u32) -> Result<Box<dyn StreamEncoder>, String> {
    let kind = ExportFormat::from_key(format).ok_or_else(|| format!("no encoder for {format}"))?;
    kind.encoder(rate, None).map_err(|error| error.to_string())
}

fn encode(format: &str, rate: u32, chunk: usize, frames: &[f32]) -> Result<Vec<u8>, String> {
    let mut encoder = encoder(format, rate)?;
    let (left, right): (Vec<f32>, Vec<f32>) = frames
        .chunks_exact(2)
        .filter_map(|pair| {
            if let [l, r] = *pair {
                Some((l, r))
            } else {
                None
            }
        })
        .unzip();
    let mut body = Vec::new();
    for (l, r) in left.chunks(chunk.max(1)).zip(right.chunks(chunk.max(1))) {
        encoder
            .write_into(l, r, &mut body)
            .map_err(|error| error.to_string())?;
    }
    let head = encoder
        .finish_into(&mut body)
        .map_err(|error| error.to_string())?;
    if head.len() != encoder.head_len() {
        return Err(format!(
            "head of {} bytes, promised {}",
            head.len(),
            encoder.head_len()
        ));
    }
    Ok([head, body].concat())
}

fn read_frames() -> Result<Vec<f32>, String> {
    let mut bytes = Vec::new();
    io::stdin()
        .read_to_end(&mut bytes)
        .map_err(|error| error.to_string())?;
    Ok(bytes
        .chunks_exact(4)
        .filter_map(|b| <[u8; 4]>::try_from(b).ok().map(f32::from_le_bytes))
        .collect())
}

fn self_check() -> Result<(), String> {
    let mut state = 0x2545_f491_u32;
    let frames: Vec<f32> = (0..2 * 10_000)
        .map(|n| {
            state ^= state << 13;
            state ^= state >> 17;
            state ^= state << 5;
            let noise = f32::from(u16::try_from(state >> 16).unwrap_or(0)) / 65_536.0 - 0.5;
            let tone = f32::from(u16::try_from(n % 200).unwrap_or(0)) / 200.0 - 0.5;
            0.6 * tone + 0.1 * noise
        })
        .collect();
    for (format, magic) in [("flac", &b"fLaC"[..]), ("mp3", &[0xff_u8][..])] {
        let whole = encode(format, 48_000, 1 << 20, &frames)?;
        for chunk in [1, 1000, 4096, 4097] {
            if encode(format, 48_000, chunk, &frames)? != whole {
                return Err(format!(
                    "{format}: writes of {chunk} frames change the file"
                ));
            }
        }
        if !whole.starts_with(magic) {
            return Err(format!("the {format} file does not start as one"));
        }
    }
    Ok(())
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let result = match args
        .iter()
        .map(String::as_str)
        .collect::<Vec<_>>()
        .as_slice()
    {
        ["--encode", format, rate, chunk] => match (rate.parse(), chunk.parse()) {
            (Ok(rate), Ok(chunk)) => read_frames()
                .and_then(|frames| encode(format, rate, chunk, &frames))
                .and_then(|file| {
                    io::stdout()
                        .lock()
                        .write_all(&file)
                        .map_err(|error| error.to_string())
                }),
            _ => Err(format!("bad rate or chunk: {rate} {chunk}")),
        },
        _ => self_check(),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            let _ = writeln!(io::stderr(), "encode_parity: {message}");
            ExitCode::FAILURE
        }
    }
}
