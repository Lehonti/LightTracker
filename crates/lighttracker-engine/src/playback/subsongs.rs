use alloc::sync::Arc;
use alloc::vec;
use alloc::vec::Vec;
use core::fmt;
#[cfg(test)]
use core::sync::atomic::{AtomicUsize, Ordering};

use crate::model::order_list::ExtraOrders;
use crate::model::{Module, rows_of};
use crate::playback::opl_tables::OplTables;
use crate::playback::seek::walk_subsong_visited;

#[cfg(test)]
static SUBSONG_DISCOVERIES: AtomicUsize = AtomicUsize::new(0);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SubsongError {
    OutOfRange { index: usize, count: usize },
}

impl fmt::Display for SubsongError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match *self {
            Self::OutOfRange { index, count } => {
                write!(f, "sub-song index {index} out of range (count {count})")
            }
        }
    }
}

impl core::error::Error for SubsongError {}

// Max 255 sub-songs (`0..=254`); `u8::MAX` marks unvisited slots.
const MAX_DISCOVERED_SUBSONGS: usize = 255;

#[derive(Debug, Clone)]
pub(super) struct SubsongSpec {
    pub(super) start_order: usize,
    pub(super) earlier_played: Option<(Arc<[u8]>, u8)>,
}

#[derive(Debug, Clone)]
pub(super) struct SubsongPlan {
    specs: alloc::boxed::Box<[SubsongSpec]>,
}

impl SubsongPlan {
    #[must_use]
    pub(super) fn count(&self) -> usize {
        self.specs.len()
    }

    pub(super) fn get(&self, index: usize) -> Result<&SubsongSpec, SubsongError> {
        self.specs.get(index).ok_or(SubsongError::OutOfRange {
            index,
            count: self.specs.len(),
        })
    }
}

fn order_has_any_visited(
    module: &Module,
    first_subsong: &[u8],
    stride: usize,
    order: usize,
) -> bool {
    let rows = usize::from(rows_of(module, order));
    let base = order.saturating_mul(stride);
    first_subsong
        .get(base..base.saturating_add(rows))
        .is_some_and(|slice| slice.iter().any(|&owner| owner != u8::MAX))
}

fn next_unplayed_order(
    module: &Module,
    first_subsong: &[u8],
    stride: usize,
    extra: Option<&ExtraOrders>,
    cursor: &mut usize,
) -> Option<usize> {
    let pat_count = module.patterns().len();
    if let Some(extra_orders) = extra {
        let scan = extra_orders.file_scan_order();
        while let Some(&ord_u16) = scan.get(*cursor) {
            *cursor = cursor.saturating_add(1);
            let ord = usize::from(ord_u16);
            if module
                .order_pattern(ord)
                .is_some_and(|pat| usize::from(pat) < pat_count)
                && !order_has_any_visited(module, first_subsong, stride, ord)
            {
                return Some(ord);
            }
        }
        return None;
    }
    let total = module.total_orders();
    while *cursor < total {
        let ord = *cursor;
        *cursor = cursor.saturating_add(1);
        if module
            .order_pattern(ord)
            .is_some_and(|pat| usize::from(pat) < pat_count)
            && !order_has_any_visited(module, first_subsong, stride, ord)
        {
            return Some(ord);
        }
    }
    None
}

#[must_use]
pub(super) fn discover_subsongs(module: &Arc<Module>, opl_tables: &Arc<OplTables>) -> SubsongPlan {
    #[cfg(test)]
    let _ = SUBSONG_DISCOVERIES.fetch_add(1, Ordering::Relaxed);

    let total_orders = module.total_orders();
    let mut stride = 1_usize;
    for ord in 0..total_orders {
        let rows = usize::from(rows_of(module, ord));
        if rows > stride {
            stride = rows;
        }
    }
    let mut first_subsong = vec![u8::MAX; total_orders.saturating_mul(stride)];
    let mut start_orders = Vec::new();
    start_orders.push(0_usize);

    if walk_subsong_visited(
        Arc::clone(module),
        Arc::clone(opl_tables),
        0,
        0,
        &mut first_subsong,
    ) {
        let extra = module.extra_orders();
        let mut cursor = 0_usize;
        while start_orders.len() < MAX_DISCOVERED_SUBSONGS
            && let Some(start_order) =
                next_unplayed_order(module, &first_subsong, stride, extra, &mut cursor)
        {
            let Ok(idx) = u8::try_from(start_orders.len()) else {
                break;
            };
            start_orders.push(start_order);
            if !walk_subsong_visited(
                Arc::clone(module),
                Arc::clone(opl_tables),
                start_order,
                idx,
                &mut first_subsong,
            ) {
                break;
            }
        }
    }

    let shared_owners = (start_orders.len() > 1).then(|| Arc::<[u8]>::from(first_subsong));
    let mut specs = Vec::with_capacity(start_orders.len());
    for (idx, start_order) in start_orders.into_iter().enumerate() {
        let earlier_played = if idx > 0 {
            shared_owners
                .as_ref()
                .zip(u8::try_from(idx).ok())
                .map(|(shared, subsong_index)| (Arc::clone(shared), subsong_index))
        } else {
            None
        };
        specs.push(SubsongSpec {
            start_order,
            earlier_played,
        });
    }

    SubsongPlan {
        specs: specs.into_boxed_slice(),
    }
}

#[cfg(test)]
pub(super) fn subsong_discoveries_count() -> usize {
    SUBSONG_DISCOVERIES.load(Ordering::Relaxed)
}
