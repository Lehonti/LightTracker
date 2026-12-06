use core::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use gtk4::gdk;
use gtk4::prelude::{AdjustmentExt, BoxExt, EventControllerExt, WidgetExt};

#[derive(Debug, Clone, Default)]
pub(crate) struct BindCounters {
    pub bind_calls: Arc<AtomicUsize>,
    pub live_bound: Arc<AtomicUsize>,
}

impl BindCounters {
    pub(crate) fn bound(&self) {
        self.bind_calls.fetch_add(1, Ordering::Relaxed);
        self.live_bound.fetch_add(1, Ordering::Relaxed);
    }

    pub(crate) fn unbound(&self) {
        self.live_bound
            .update(Ordering::Relaxed, Ordering::Relaxed, |v| {
                v.saturating_sub(1)
            });
    }
}

#[expect(
    clippy::as_conversions,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "clamped non-negative scroll row offset fits cleanly into u32"
)]
pub(crate) fn clamped_offset(value: f64, max_offset: f64) -> u32 {
    value.clamp(0.0, max_offset.max(0.0)).floor() as u32
}

fn scroll_key_target(key: gdk::Key, value: f64, upper: f64, page: f64) -> Option<f64> {
    let max_off = (upper - page).max(0.0);
    if max_off <= 0.0 {
        return None;
    }
    let page_step = page.max(1.0);
    let target = if key == gdk::Key::Up {
        (value - 1.0).clamp(0.0, max_off)
    } else if key == gdk::Key::Down {
        (value + 1.0).clamp(0.0, max_off)
    } else if key == gdk::Key::Page_Up {
        (value - page_step).clamp(0.0, max_off)
    } else if key == gdk::Key::Page_Down {
        (value + page_step).clamp(0.0, max_off)
    } else if key == gdk::Key::Home {
        0.0
    } else if key == gdk::Key::End {
        max_off
    } else {
        return None;
    };
    ((target - value).abs() > f64::EPSILON).then_some(target)
}

pub(crate) fn rows_area(
    scrolled: &gtk4::ScrolledWindow,
    vadj: &gtk4::Adjustment,
) -> (gtk4::Box, gtk4::Scrollbar) {
    let scroll_ctrl = gtk4::EventControllerScroll::new(gtk4::EventControllerScrollFlags::VERTICAL);
    scroll_ctrl.set_propagation_phase(gtk4::PropagationPhase::Capture);
    let vadj_for_wheel = vadj.clone();
    scroll_ctrl.connect_scroll(move |ctrl, _dx, dy| {
        if ctrl
            .current_event_state()
            .contains(gdk::ModifierType::SHIFT_MASK)
            || dy == 0.0
        {
            return glib::Propagation::Proceed;
        }
        let max_off = (vadj_for_wheel.upper() - vadj_for_wheel.page_size()).max(0.0);
        let next = (vadj_for_wheel.value() + dy * 3.0).clamp(0.0, max_off);
        vadj_for_wheel.set_value(next);
        glib::Propagation::Stop
    });
    scrolled.add_controller(scroll_ctrl);

    let key_ctrl = gtk4::EventControllerKey::new();
    let vadj_for_keys = vadj.clone();
    key_ctrl.connect_key_pressed(move |_, key, _, held| {
        let modifiers = gdk::ModifierType::CONTROL_MASK
            | gdk::ModifierType::ALT_MASK
            | gdk::ModifierType::SUPER_MASK
            | gdk::ModifierType::META_MASK;
        if held.intersects(modifiers) {
            return glib::Propagation::Proceed;
        }
        let Some(next) = scroll_key_target(
            key,
            vadj_for_keys.value(),
            vadj_for_keys.upper(),
            vadj_for_keys.page_size(),
        ) else {
            return glib::Propagation::Proceed;
        };
        vadj_for_keys.set_value(next);
        glib::Propagation::Stop
    });
    scrolled.add_controller(key_ctrl);

    let scrollbar = gtk4::Scrollbar::new(gtk4::Orientation::Vertical, Some(vadj));
    scrollbar.set_visible(false);
    let list_area = gtk4::Box::new(gtk4::Orientation::Horizontal, 2);
    list_area.set_vexpand(true);
    list_area.set_hexpand(true);
    list_area.append(scrolled);
    list_area.append(&scrollbar);
    (list_area, scrollbar)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keyboard_scroll_targets_move_and_clamp_sliced_adjustment() {
        assert_eq!(
            scroll_key_target(gdk::Key::Down, 0.0, 100.0, 28.0),
            Some(1.0)
        );
        assert_eq!(
            scroll_key_target(gdk::Key::Page_Down, 1.0, 100.0, 28.0),
            Some(29.0)
        );
        assert_eq!(
            scroll_key_target(gdk::Key::End, 29.0, 100.0, 28.0),
            Some(72.0)
        );
        assert_eq!(scroll_key_target(gdk::Key::Down, 72.0, 100.0, 28.0), None);
        assert_eq!(
            scroll_key_target(gdk::Key::Page_Up, 72.0, 100.0, 28.0),
            Some(44.0)
        );
        assert_eq!(
            scroll_key_target(gdk::Key::Up, 44.0, 100.0, 28.0),
            Some(43.0)
        );
        assert_eq!(
            scroll_key_target(gdk::Key::Home, 43.0, 100.0, 28.0),
            Some(0.0)
        );
        assert_eq!(scroll_key_target(gdk::Key::Down, 0.0, 28.0, 28.0), None);
        assert_eq!(scroll_key_target(gdk::Key::Left, 10.0, 100.0, 28.0), None);
    }
}
