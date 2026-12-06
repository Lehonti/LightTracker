use alloc::boxed::Box;
use alloc::vec;

const MAX_UNIFIED_ORDERS: usize = 65_535;

/// Omitted post-end order entries and full-list navigation tables for subsongs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExtraOrders {
    orders: Box<[u8]>,
    next_order: Box<[u16]>,
    jump_targets: Box<[u16]>,
    file_scan_order: Box<[u16]>,
}

impl ExtraOrders {
    /// # Errors
    /// Returns an error if `first_orders_len == 0`, `orders` is empty, total orders exceed `65_535`,
    /// table lengths or targets are out of bounds, or `file_scan_order` is not a permutation of `0..total_orders`.
    pub fn new(
        first_orders_len: usize,
        orders: Box<[u8]>,
        next_order: Box<[u16]>,
        jump_targets: Box<[u16]>,
        file_scan_order: Box<[u16]>,
    ) -> Result<Self, &'static str> {
        if first_orders_len == 0 || orders.is_empty() {
            return Err("extra orders require non-empty primary and omitted lists");
        }
        let Some(total_orders) = first_orders_len.checked_add(orders.len()) else {
            return Err("total order count overflow");
        };
        if total_orders > MAX_UNIFIED_ORDERS {
            return Err("total order count exceeds maximum");
        }
        if next_order.len() != total_orders || file_scan_order.len() != total_orders {
            return Err("navigation table length does not match total orders");
        }
        if jump_targets.len() > MAX_UNIFIED_ORDERS {
            return Err("jump target table exceeds maximum orders");
        }
        if next_order.iter().any(|&n| usize::from(n) > total_orders) {
            return Err("next_order entry exceeds total orders");
        }
        if jump_targets.iter().any(|&t| usize::from(t) > total_orders) {
            return Err("jump_targets entry exceeds total orders");
        }
        let mut seen = vec![false; total_orders];
        for &ord in &file_scan_order {
            let idx = usize::from(ord);
            let Some(slot) = seen.get_mut(idx) else {
                return Err("file_scan_order entry out of range");
            };
            if *slot {
                return Err("file_scan_order contains duplicate entry");
            }
            *slot = true;
        }
        Ok(Self {
            orders,
            next_order,
            jump_targets,
            file_scan_order,
        })
    }

    /// Omitted post-end pattern numbers in ascending file order.
    #[must_use]
    pub fn orders(&self) -> &[u8] {
        &self.orders
    }

    /// Sequential successor per unified order (`total_orders` = end of list).
    #[must_use]
    pub fn next_order(&self) -> &[u16] {
        &self.next_order
    }

    /// Raw file-order index to unified order (`total_orders` = end of list).
    #[must_use]
    pub fn jump_targets(&self) -> &[u16] {
        &self.jump_targets
    }

    /// Unified order indices `0..total_orders` in ascending file-table order.
    #[must_use]
    pub fn file_scan_order(&self) -> &[u16] {
        &self.file_scan_order
    }
}
