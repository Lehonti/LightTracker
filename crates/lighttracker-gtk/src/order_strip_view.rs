use core::fmt;
use core::sync::atomic::{AtomicBool, AtomicI64, AtomicU64, AtomicUsize, Ordering};
use std::sync::Arc;

use gio::prelude::ActionMapExt;
use glib::object::Cast;
use glib::prelude::ToVariant;
use gtk4::gdk;
use gtk4::prelude::{
    AccessibleExt, AccessibleExtManual, ActionableExt, AdjustmentExt, BoxExt, EventControllerExt,
    WidgetExt,
};
use lighttracker_app::{LoadId, ReadySong};

use crate::actions::{ActionId, action_name, detailed_name};
use crate::screens::nav_arrow_button;

const SLACK: f64 = 0.5;
const REST_MICROS: i64 = 4_000_000;
const NONE_PENDING: usize = usize::MAX;

#[derive(Debug, Clone, Copy, PartialEq)]
struct Span {
    pub left: f64,
    pub right: f64,
}

fn first_at(spans: &[Span], index: usize, max: f64) -> f64 {
    if index == 0 {
        return 0.0;
    }
    spans
        .get(index)
        .map_or(max, |span| span.left.clamp(0.0, max))
}

// Matches `web/src/lib/view/strip-pages.ts`.
#[must_use]
fn page_target(spans: &[Span], value: f64, page: f64, upper: f64, forward: bool) -> f64 {
    let max = (upper - page).max(0.0);
    let at_end = if forward {
        value >= max - SLACK
    } else {
        value <= SLACK
    };
    if spans.is_empty() || at_end {
        return value;
    }
    if forward {
        let end = value + page + SLACK;
        let Some(next) = spans.iter().position(|span| span.right > end) else {
            return max;
        };
        let target = first_at(spans, next, max);
        // Button wider than viewport: advance to the next button.
        return if target > value + SLACK {
            target
        } else {
            first_at(spans, next.saturating_add(1), max)
        };
    }
    let start = value - SLACK;
    let Some(before) = spans.iter().rposition(|span| span.left < start) else {
        return 0.0;
    };
    // Shift to the next whole button so the first visible order is not clipped.
    let ending = spans.get(before).map_or(0.0, |span| span.right) - page;
    let target = spans
        .iter()
        .position(|span| span.left >= ending - SLACK)
        .map_or(0.0, |first| first_at(spans, first, max));
    if target < value - SLACK {
        target
    } else {
        first_at(spans, before, max)
    }
}

#[must_use]
fn center_target(span: Span, page: f64, upper: f64) -> f64 {
    let max = (upper - page).max(0.0);
    (span.left - (page - (span.right - span.left)) / 2.0).clamp(0.0, max)
}

fn whole_in_view(spans: &[Span], value: f64, page: f64) -> usize {
    let (start, end) = (value - SLACK, value + page + SLACK);
    spans
        .iter()
        .filter(|span| span.left >= start && span.right <= end)
        .count()
        .max(1)
}

// Shared with signal handlers: monotonic µs rest deadline, hover, last self-set offset (f64 bits), pending index.
#[derive(Debug)]
struct Follow {
    rest_until: AtomicI64,
    hovered: AtomicBool,
    placed: AtomicU64,
    pending: AtomicUsize,
}

impl Follow {
    fn new() -> Self {
        Self {
            rest_until: AtomicI64::new(0),
            hovered: AtomicBool::new(false),
            placed: AtomicU64::new(0.0_f64.to_bits()),
            pending: AtomicUsize::new(NONE_PENDING),
        }
    }

    fn rest(&self) {
        let until = glib::monotonic_time().saturating_add(REST_MICROS);
        self.rest_until.store(until, Ordering::Relaxed);
    }

    fn resting(&self) -> bool {
        self.hovered.load(Ordering::Relaxed)
            || glib::monotonic_time() < self.rest_until.load(Ordering::Relaxed)
    }

    fn place(&self, adjustment: &gtk4::Adjustment, value: f64) {
        self.placed.store(value.to_bits(), Ordering::Relaxed);
        adjustment.set_value(value);
    }
}

fn spans_of(row: &gtk4::Box) -> Vec<Span> {
    let mut spans = Vec::new();
    let mut child = row.first_child();
    while let Some(widget) = child {
        if let Some(bounds) = widget.compute_bounds(row) {
            let left = f64::from(bounds.x());
            spans.push(Span {
                left,
                right: left + f64::from(bounds.width()),
            });
        }
        child = widget.next_sibling();
    }
    spans
}

fn set_arrows(adjustment: &gtk4::Adjustment, earlier: &gtk4::Button, later: &gtk4::Button) {
    let max = (adjustment.upper() - adjustment.page_size()).max(0.0);
    earlier.set_sensitive(adjustment.value() > SLACK);
    later.set_sensitive(adjustment.value() < max - SLACK);
}

fn follow_play(adjustment: &gtk4::Adjustment, row: &gtk4::Box, follow: &Follow) {
    let pending = follow.pending.load(Ordering::Relaxed);
    if pending == NONE_PENDING || follow.resting() || row.focus_child().is_some() {
        return;
    }
    let Some(span) = spans_of(row)
        .get(pending)
        .copied()
        .filter(|span| span.right > span.left)
    else {
        return;
    };
    follow.pending.store(NONE_PENDING, Ordering::Relaxed);
    let target = center_target(span, adjustment.page_size(), adjustment.upper());
    follow.place(adjustment, target);
}

fn arrow(text: &str, action: ActionId, name: &str, tooltip: &str) -> gtk4::Button {
    let button = nav_arrow_button(text, action, name, tooltip);
    button.add_css_class("order-arrow");
    button.set_sensitive(false);
    button
}

fn order_accessible_label(base: &str, current: bool) -> String {
    if current {
        format!("{base}, current")
    } else {
        String::from(base)
    }
}

pub(crate) struct OrderStripView {
    root: gtk4::Box,
    scroller: gtk4::ScrolledWindow,
    row: gtk4::Box,
    buttons: Vec<(gtk4::Button, String)>,
    shown: Option<(LoadId, usize)>,
    marked: Option<usize>,
    follow: Arc<Follow>,
}

impl fmt::Debug for OrderStripView {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("OrderStripView")
            .field("orders", &self.buttons.len())
            .field("marked", &self.marked)
            .finish_non_exhaustive()
    }
}

impl OrderStripView {
    #[must_use]
    pub fn new() -> Self {
        let root = gtk4::Box::new(gtk4::Orientation::Horizontal, 4);
        root.add_css_class("order-strip");
        root.set_accessible_role(gtk4::AccessibleRole::Group);
        root.update_property(&[gtk4::accessible::Property::Label("Orders of the song")]);
        let earlier = arrow(
            "‹",
            ActionId::OrdersEarlier,
            "Earlier orders",
            "Earlier orders (Page Up in the strip)",
        );
        let later = arrow(
            "›",
            ActionId::OrdersLater,
            "Later orders",
            "Later orders (Page Down in the strip)",
        );
        let row = gtk4::Box::new(gtk4::Orientation::Horizontal, 4);
        row.add_css_class("order-row");
        let viewport = gtk4::Viewport::new(None::<&gtk4::Adjustment>, None::<&gtk4::Adjustment>);
        viewport.set_scroll_to_focus(true);
        viewport.set_child(Some(&row));
        let scroller = gtk4::ScrolledWindow::new();
        scroller.set_policy(gtk4::PolicyType::External, gtk4::PolicyType::Never);
        scroller.set_hexpand(true);
        scroller.set_propagate_natural_height(true);
        scroller.set_child(Some(&viewport));
        root.append(&earlier);
        root.append(&scroller);
        root.append(&later);

        let follow = Arc::new(Follow::new());
        let adjustment = scroller.hadjustment();
        let (rest, left, right) = (Arc::clone(&follow), earlier.clone(), later.clone());
        adjustment.connect_value_changed(move |adjustment| {
            let placed = f64::from_bits(rest.placed.load(Ordering::Relaxed));
            if (adjustment.value() - placed).abs() > 1.0 {
                rest.rest();
            }
            set_arrows(adjustment, &left, &right);
        });
        let (waiting, laid_out, left, right) = (Arc::clone(&follow), row.clone(), earlier, later);
        adjustment.connect_changed(move |adjustment| {
            set_arrows(adjustment, &left, &right);
            follow_play(adjustment, &laid_out, &waiting);
        });

        // Vertical wheel scrolls horizontally; GTK uses page^(2/3) px per notch.
        let wheel = gtk4::EventControllerScroll::new(gtk4::EventControllerScrollFlags::VERTICAL);
        wheel.set_propagation_phase(gtk4::PropagationPhase::Capture);
        let (turned, scrolled) = (Arc::clone(&follow), adjustment.clone());
        wheel.connect_scroll(move |wheel, _, dy| {
            if dy.abs() < f64::EPSILON {
                return glib::Propagation::Proceed;
            }
            let unit = if wheel.unit() == gdk::ScrollUnit::Surface {
                1.0
            } else {
                scrolled.page_size().powf(2.0 / 3.0)
            };
            turned.rest();
            scrolled.set_value(scrolled.value() + dy * unit);
            glib::Propagation::Stop
        });
        scroller.add_controller(wheel);

        let pointer = gtk4::EventControllerMotion::new();
        let entered = Arc::clone(&follow);
        pointer.connect_enter(move |_, _, _| entered.hovered.store(true, Ordering::Relaxed));
        let left_strip = Arc::clone(&follow);
        pointer.connect_leave(move |_| left_strip.hovered.store(false, Ordering::Relaxed));
        root.add_controller(pointer);

        let keys = gtk4::EventControllerKey::new();
        let (focused_row, paged) = (row.clone(), adjustment);
        keys.connect_key_pressed(move |_, key, _, _| {
            let buttons: Vec<gtk4::Widget> =
                core::iter::successors(focused_row.first_child(), WidgetExt::next_sibling)
                    .collect();
            let Some(from) = buttons.iter().position(WidgetExt::has_focus) else {
                return glib::Propagation::Proceed;
            };
            let last = buttons.len().saturating_sub(1);
            let size = whole_in_view(&spans_of(&focused_row), paged.value(), paged.page_size());
            let next = if key == gdk::Key::Page_Up {
                from.saturating_sub(size)
            } else if key == gdk::Key::Page_Down {
                from.saturating_add(size).min(last)
            } else if key == gdk::Key::Home {
                0
            } else if key == gdk::Key::End {
                last
            } else {
                return glib::Propagation::Proceed;
            };
            if let Some(button) = buttons.get(next) {
                button.grab_focus();
            }
            glib::Propagation::Stop
        });
        row.add_controller(keys);

        Self {
            root,
            scroller,
            row,
            buttons: Vec::new(),
            shown: None,
            marked: None,
            follow,
        }
    }

    #[must_use]
    pub const fn widget(&self) -> &gtk4::Box {
        &self.root
    }

    #[must_use]
    pub const fn scroller(&self) -> &gtk4::ScrolledWindow {
        &self.scroller
    }

    #[must_use]
    pub const fn row(&self) -> &gtk4::Box {
        &self.row
    }

    pub fn connect_actions(&self, window: &gtk4::ApplicationWindow) {
        for (id, forward) in [
            (ActionId::OrdersEarlier, false),
            (ActionId::OrdersLater, true),
        ] {
            let Some(action) = window
                .lookup_action(action_name(id))
                .and_then(|action| action.downcast::<gio::SimpleAction>().ok())
            else {
                continue;
            };
            let (row, adjustment, follow) = (
                self.row.clone(),
                self.scroller.hadjustment(),
                Arc::clone(&self.follow),
            );
            action.connect_activate(move |_, _| {
                let target = page_target(
                    &spans_of(&row),
                    adjustment.value(),
                    adjustment.page_size(),
                    adjustment.upper(),
                    forward,
                );
                follow.rest();
                adjustment.set_value(target);
            });
        }
    }

    pub fn render(&mut self, ready: &ReadySong) {
        let song = (ready.load_id, ready.subsong);
        if self.shown != Some(song) {
            self.build(ready);
            self.shown = Some(song);
        }
        let place = ready.order_place();
        if self.marked != Some(place) {
            if let Some((previous, base)) = self.marked.and_then(|index| self.buttons.get(index)) {
                previous.remove_css_class("order-current");
                previous.update_property(&[gtk4::accessible::Property::Label(base)]);
            }
            if let Some((current, base)) = self.buttons.get(place) {
                current.add_css_class("order-current");
                let label = order_accessible_label(base, true);
                current.update_property(&[gtk4::accessible::Property::Label(&label)]);
            }
            self.marked = Some(place);
            self.follow.pending.store(place, Ordering::Relaxed);
        }
        follow_play(&self.scroller.hadjustment(), &self.row, &self.follow);
    }

    fn build(&mut self, ready: &ReadySong) {
        while let Some(child) = self.row.first_child() {
            self.row.remove(&child);
        }
        self.buttons = ready
            .song_orders
            .iter()
            .map(|listed| {
                let (order, pattern) = (listed.order, listed.pattern);
                let button = gtk4::Button::with_label(&format!("{order:02X}"));
                button.add_css_class("order-btn");
                // Do not steal focus on click so the strip keeps auto-following playback.
                button.set_focus_on_click(false);
                button.set_action_name(Some(detailed_name(ActionId::SeekOrderRow)));
                let target = u32::try_from(order).unwrap_or(u32::MAX);
                button.set_action_target_value(Some(&(target, 0_u32).to_variant()));
                let base_label = format!("Order {order:02X}, pattern {pattern:02X}");
                button
                    .set_tooltip_text(Some(&format!("Order {order:02X} · pattern {pattern:02X}")));
                button.update_property(&[gtk4::accessible::Property::Label(&base_label)]);
                self.row.append(&button);
                (button, base_label)
            })
            .collect();
        self.marked = None;
        self.follow.rest_until.store(0, Ordering::Relaxed);
        self.follow.place(&self.scroller.hadjustment(), 0.0);
    }

    pub fn clear(&mut self) {
        if self.shown.take().is_some() {
            while let Some(child) = self.row.first_child() {
                self.row.remove(&child);
            }
            self.buttons.clear();
            self.marked = None;
            self.follow.pending.store(NONE_PENDING, Ordering::Relaxed);
        }
    }
}

impl Default for OrderStripView {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spans(count: usize) -> Vec<Span> {
        (0..count)
            .map(|index| {
                let left = f64::from(u32::try_from(index).unwrap_or(0)) * 36.0;
                Span {
                    left,
                    right: left + 32.0,
                }
            })
            .collect()
    }

    #[test]
    fn a_page_on_brings_the_first_order_past_the_view_first_and_a_page_back_returns() {
        let row = spans(40);
        let upper = row.last().map_or(0.0, |span| span.right);
        let on = page_target(&row, 0.0, 400.0, upper, true);
        assert!((on - 396.0).abs() < 1e-9, "{on}");
        let back = page_target(&row, on, 400.0, upper, false);
        assert!(back.abs() < 1e-9, "{back}");
        assert_eq!(whole_in_view(&row, 0.0, 400.0), 11);
    }

    #[test]
    fn the_ends_rest_and_pages_from_either_end_show_every_order() {
        let row = spans(40);
        let upper = row.last().map_or(0.0, |span| span.right);
        let max = upper - 400.0;
        assert!((page_target(&row, max, 400.0, upper, true) - max).abs() < 1e-9);
        assert!(page_target(&row, 0.0, 400.0, upper, false).abs() < 1e-9);
        for forward in [true, false] {
            let mut value = if forward { 0.0 } else { max };
            let mut seen = vec![false; row.len()];
            for _ in 0..row.len() {
                for (index, span) in row.iter().enumerate() {
                    if span.left >= value - SLACK
                        && span.right <= value + 400.0 + SLACK
                        && let Some(flag) = seen.get_mut(index)
                    {
                        *flag = true;
                    }
                }
                let next = page_target(&row, value, 400.0, upper, forward);
                if (next - value).abs() < 1e-9 {
                    break;
                }
                assert!(if forward { next > value } else { next < value });
                value = next;
            }
            assert!(seen.iter().all(|flag| *flag), "forward {forward}: {seen:?}");
        }
    }

    #[test]
    fn centering_holds_to_the_row() {
        let row = spans(40);
        let upper = row.last().map_or(0.0, |span| span.right);
        let middle = row.get(20).copied().unwrap_or(Span {
            left: 0.0,
            right: 0.0,
        });
        let value = center_target(middle, 400.0, upper);
        assert!(
            (value + 200.0 - (middle.left + 16.0)).abs() < 1e-9,
            "{value}"
        );
        let first = row.first().copied().unwrap_or(middle);
        assert!(center_target(first, 400.0, upper).abs() < 1e-9);
    }

    #[test]
    fn order_accessible_label_marks_active_order() {
        assert_eq!(
            order_accessible_label("Order 0F, pattern 12", false),
            "Order 0F, pattern 12"
        );
        assert_eq!(
            order_accessible_label("Order 0F, pattern 12", true),
            "Order 0F, pattern 12, current"
        );
    }
}
