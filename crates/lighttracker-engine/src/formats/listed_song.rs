use alloc::boxed::Box;
use alloc::vec;
use alloc::vec::Vec;

use crate::formats::shared::{SCREAM_TRACKER_CODES, build_extra_orders};
use crate::model::diagnostics::ParseWarning;
use crate::model::order_list::ExtraOrders;

const END: u8 = 0xff;
const MARKER: u8 = 0xfe;

pub(super) struct ListedSong {
    pub(super) orders: Vec<u8>,
    pub(super) sequence_ends: Box<[u16]>,
    pub(super) restart_order: u16,
    pub(super) restart_warning: Option<ParseWarning>,
    pub(super) extra_orders: Option<Box<ExtraOrders>>,
}

// Restart past first_end joins entries from restart_at to the next 0xFF if it contains a pattern.
fn restart_run(
    entries: &[u8],
    first_end: usize,
    restart_at: usize,
    marker_restarts_next: bool,
) -> Option<(usize, usize)> {
    if restart_at <= first_end {
        return None;
    }
    let landed = *entries.get(restart_at)?;
    if landed == END || (landed == MARKER && !marker_restarts_next) {
        return None;
    }
    let run_end = entries
        .get(restart_at..)?
        .iter()
        .position(|&entry| entry == END)
        .map_or(entries.len(), |offset| restart_at.saturating_add(offset));
    entries
        .get(restart_at..run_end)?
        .iter()
        .any(|&entry| entry != MARKER)
        .then_some((restart_at, run_end))
}

// FAR/669 order lists (no jumps): keeps orders up to first 0xFF (skipping 0xFE), plus a valid restart run past 0xFF.
pub(super) fn listed_song(
    entries: &[u8],
    restart_at: u8,
    marker_restarts_next: bool,
) -> ListedSong {
    let first_end = entries
        .iter()
        .position(|&entry| entry == END)
        .unwrap_or(entries.len());
    let stated_restart = restart_at;
    let restart_at = usize::from(restart_at);
    let mut kept = vec![false; entries.len()];
    for (slot, &entry) in kept.iter_mut().zip(entries).take(first_end) {
        *slot = entry != MARKER;
    }
    let first_len = kept.iter().filter(|&&is_kept| is_kept).count();
    let run = (first_len > 0)
        .then(|| restart_run(entries, first_end, restart_at, marker_restarts_next))
        .flatten();
    if let Some((start, end)) = run {
        for (slot, &entry) in kept.iter_mut().zip(entries).take(end).skip(start) {
            *slot = entry != MARKER;
        }
    }

    let mut orders = Vec::with_capacity(entries.len());
    let mut order_at = vec![u16::MAX; entries.len()];
    let mut restart = None;
    for (at, (&entry, &is_kept)) in entries.iter().zip(&kept).enumerate() {
        let restarts_here =
            at == restart_at && (is_kept || (entry == MARKER && marker_restarts_next));
        if restarts_here && (at < first_end || run.is_some()) {
            restart = Some(orders.len());
        }
        if is_kept {
            if let Some(slot) = order_at.get_mut(at) {
                *slot = u16::try_from(orders.len()).unwrap_or(u16::MAX);
            }
            orders.push(entry);
        }
    }
    let restart_order = restart
        .filter(|&order| order < orders.len())
        .and_then(|order| u16::try_from(order).ok());
    let sequence_ends: Box<[u16]> = run
        .and_then(|_| u16::try_from(first_len.saturating_sub(1)).ok())
        .into_iter()
        .collect();
    let extra_orders = build_extra_orders(
        entries,
        SCREAM_TRACKER_CODES,
        &kept,
        orders.len(),
        &order_at,
    );
    ListedSong {
        restart_order: restart_order.unwrap_or(0),
        restart_warning: restart_order
            .is_none()
            .then_some(ParseWarning::RestartOutOfRange {
                restart_order: u16::from(stated_restart),
            }),
        sequence_ends,
        extra_orders,
        orders,
    }
}

#[cfg(test)]
mod tests {
    use alloc::vec;

    use super::{END, MARKER, listed_song};
    use crate::model::diagnostics::ParseWarning;

    #[test]
    fn the_song_runs_to_its_first_end_code_and_names_its_restart_there() {
        let song = listed_song(&[1, MARKER, 0, 7, 1, END, 0], 4, false);
        assert_eq!(song.orders, [1, 0, 7, 1]);
        assert_eq!((song.restart_order, song.restart_warning), (3, None));
        assert!(song.sequence_ends.is_empty());
        assert_eq!(
            song.extra_orders.as_deref().map(|extra| extra.orders()),
            Some(&[0][..])
        );
        let on_marker = listed_song(&[1, MARKER, 0, END], 1, false);
        assert_eq!(on_marker.restart_order, 0);
        assert_eq!(
            on_marker.restart_warning,
            Some(ParseWarning::RestartOutOfRange { restart_order: 1 })
        );
        assert_eq!(listed_song(&[1, MARKER, 0, END], 1, true).restart_order, 1);
    }

    #[test]
    fn a_restart_past_the_end_code_joins_its_orders_to_the_song() {
        let song = listed_song(&[0, END, 5, 1, 2, END, 3], 3, false);
        assert_eq!(song.orders, [0, 1, 2]);
        assert_eq!(&*song.sequence_ends, [0]);
        assert_eq!((song.restart_order, song.restart_warning), (1, None));
        let extra = song.extra_orders.as_deref();
        assert_eq!(extra.map(|extra| extra.orders()), Some(&[5, 3][..]));
        assert_eq!(
            extra.map(|extra| extra.file_scan_order()),
            Some(&[0, 3, 1, 2, 4][..])
        );
        assert_eq!(
            extra.map(|extra| extra.next_order()),
            Some(&[5, 2, 5, 1, 5][..])
        );

        let on_marker = listed_song(&[0, END, MARKER, 1], 2, true);
        assert_eq!((on_marker.orders, on_marker.restart_order), (vec![0, 1], 1));
        let not_on_marker = listed_song(&[0, END, MARKER, 1], 2, false);
        assert_eq!(
            (not_on_marker.orders, not_on_marker.restart_order),
            (vec![0], 0)
        );
        assert!(not_on_marker.sequence_ends.is_empty());
        assert_eq!(
            not_on_marker.restart_warning,
            Some(ParseWarning::RestartOutOfRange { restart_order: 2 })
        );
    }

    #[test]
    fn a_restart_on_an_end_code_past_the_list_or_after_no_song_is_repaired_to_order_0() {
        for (entries, restart) in [
            (&[0, END, 1][..], 1),
            (&[0, END, 1][..], 3),
            (&[0, END, MARKER, END, 1][..], 2),
        ] {
            let song = listed_song(entries, restart, true);
            assert_eq!(song.orders, [0], "{entries:?} restart {restart}");
            assert_eq!(
                (song.restart_order, song.restart_warning),
                (
                    0,
                    Some(ParseWarning::RestartOutOfRange {
                        restart_order: u16::from(restart)
                    })
                )
            );
        }
        assert!(listed_song(&[END, 0, 1], 1, false).orders.is_empty());
    }
}
