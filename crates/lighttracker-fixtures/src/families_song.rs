use lighttracker_engine::{
    CELL_BYTES, CellField, ChannelCount, Instrument, Module, NonEmptyVec, Pattern,
};

use crate::mod_families::mod_families;
use crate::mtm_families::mtm_families;
use crate::primitives::low_u8_usize;
use crate::s3m_families::s3m_families;
use crate::song::{Family, channel_pans_of, with_module_parts};
use crate::stm_families::stm_families;
use crate::ult_families::ult_families;

pub const CRAFTED_SONGS: [&str; 5] = [
    "crafted.s3m",
    "crafted.mtm",
    "crafted.stm",
    "crafted.ult",
    "crafted.mod",
];

/// Returns `Ok(None)` if `name` is not in [`CRAFTED_SONGS`].
///
/// # Errors
/// Fails if building or combining the families fails.
pub fn crafted_song(name: &str) -> Result<Option<Module>, String> {
    let families = match name {
        "crafted.s3m" => s3m_families()?,
        "crafted.mtm" => mtm_families()?,
        "crafted.stm" => stm_families()?,
        "crafted.ult" => ult_families()?,
        "crafted.mod" => mod_families()?,
        _ => return Ok(None),
    };
    Ok(Some(song_of_families(&families)?))
}

fn last_instrument_of(module: &Module) -> usize {
    let mut last = 0_u8;
    for pattern in module.patterns() {
        for cell in pattern.cells().chunks_exact(CELL_BYTES) {
            if let Some(&inst) = cell.get(CellField::Instrument.offset()) {
                last = last.max(inst);
            }
        }
    }
    usize::from(last)
}

/// Concatenates `families` into one [`Module`] using the first family's rules, tempo, and pans,
/// widening patterns to the max channel count and renumbering instruments sequentially.
///
/// # Errors
/// Fails if `families` is empty, total instruments exceed 255, or module invariants fail.
pub fn song_of_families(families: &[Family]) -> Result<Module, String> {
    let first = &families
        .first()
        .ok_or_else(|| String::from("a song of families needs one"))?
        .module;
    let channels_u8 = families
        .iter()
        .map(|family| family.module.channels().get())
        .max()
        .unwrap_or(1);
    let channels = usize::from(channels_u8);
    let channel_count = ChannelCount::new(channels_u8).map_err(|e| e.to_string())?;

    let mut patterns: Vec<Pattern> = Vec::new();
    let mut instruments: Vec<Instrument> = Vec::new();

    for family in families {
        let module = &family.module;
        let offset = instruments.len();
        let take = last_instrument_of(module).min(module.instruments().len());
        if let Some(slice) = module.instruments().get(..take) {
            instruments.extend_from_slice(slice);
        }
        let mod_channels = usize::from(module.channels().get());
        for pattern in module.patterns() {
            let rows = usize::from(pattern.rows().get());
            let mut cells = vec![0_u8; rows * channels * CELL_BYTES];
            let src_cells = pattern.cells();
            for row in 0..rows {
                for channel in 0..mod_channels {
                    let from = (row * mod_channels + channel) * CELL_BYTES;
                    let to = (row * channels + channel) * CELL_BYTES;
                    if let (Some(src), Some(dst)) = (
                        src_cells.get(from..from + CELL_BYTES),
                        cells.get_mut(to..to + CELL_BYTES),
                    ) {
                        dst.copy_from_slice(src);
                    }
                    if let Some(inst_slot) = cells.get_mut(to + CellField::Instrument.offset())
                        && *inst_slot != 0
                    {
                        *inst_slot = low_u8_usize(usize::from(*inst_slot) + offset);
                    }
                }
            }
            patterns.push(
                Pattern::new(pattern.rows(), channel_count, cells.into_boxed_slice())
                    .map_err(|e| e.to_string())?,
            );
        }
    }

    if instruments.len() > 0xff {
        return Err(String::from(
            "the families name more instruments than a cell holds",
        ));
    }

    let pans_f64: Vec<f64> = (0..channels)
        .map(|ch| {
            first
                .channel_pans()
                .and_then(|pans| pans.get(ch))
                .map_or(128.0, |pan| pan.get())
        })
        .collect();
    let channel_pans = Some(channel_pans_of(&pans_f64)?);
    let order_vec: Vec<u8> = (0..patterns.len()).map(low_u8_usize).collect();
    let orders = NonEmptyVec::try_from_vec(order_vec).map_err(|e| e.to_string())?;

    with_module_parts(first, |parts| {
        parts.channels = channel_count;
        parts.channel_pans = channel_pans;
        parts.orders = orders;
        parts.sequence_ends = Box::new([]);
        parts.jump_targets = None;
        parts.extra_orders = None;
        parts.patterns = patterns.into_boxed_slice();
        parts.instruments = instruments.into_boxed_slice();
    })
}
