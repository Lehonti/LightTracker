use alloc::vec;
use core::cell::Cell;

use crate::formats::shared::{SCREAM_TRACKER_CODES, list_with_song, song_jumping_by};
use crate::model::song::{CELL_BYTES, ChannelCount, Pattern, PatternRows, SongModelError};

#[test]
fn each_pattern_is_read_once_however_many_orders_name_it() -> Result<(), SongModelError> {
    let cells = vec![0_u8; 64 * 4 * CELL_BYTES].into_boxed_slice();
    let patterns = [Pattern::new(
        PatternRows::new(64)?,
        ChannelCount::new(4)?,
        cells,
    )?];
    let entries = vec![0_u8; 1_000];
    let Some(list) = list_with_song(&entries, SCREAM_TRACKER_CODES) else {
        unreachable!("an order list of pattern 0 holds a song")
    };
    let read = Cell::new(0_usize);
    let song = song_jumping_by(&list, &patterns, |_| {
        read.set(read.get() + 1);
        false
    });
    assert_eq!(song.orders.as_slice().len(), 1_000);
    assert_eq!(read.get(), 64 * 4);
    Ok(())
}
