use core::fmt;
use core::fmt::Write as _;

use gio::prelude::ListModelExt;
use glib::SignalHandlerId;
use glib::object::Cast;
use glib::prelude::{ObjectExt, ToVariant};
use gtk4::prelude::{AdjustmentExt, BoxExt, ListItemExt, WidgetExt};
use lighttracker_app::{LoadId, ReadySong, SongPatternWords};

use crate::actions::{ActionId, detailed_name};
use crate::channel_header::{COLUMN_GAP, ChannelHeader, ColumnGroups};
use crate::slice_rows::{BindCounters, clamped_offset, rows_area};

const VISIBLE_PATTERN_ROWS: u32 = 32;

pub(crate) struct PatternView {
    root: gtk4::Box,
    header_label: gtk4::Label,
    header: ChannelHeader,
    scroller: gtk4::ScrolledWindow,
    scrollbar: gtk4::Scrollbar,
    store: gio::ListStore,
    slice: gtk4::SliceListModel,
    vadj: gtk4::Adjustment,
    vadj_handler: SignalHandlerId,
    list_view: gtk4::ListView,
    loaded_pattern: Option<(LoadId, usize, u8)>,
    selected_row: Option<u32>,
    highlighted_row: Option<u32>,
    synced_offset: u32,
}

impl fmt::Debug for PatternView {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PatternView")
            .field("rows", &self.store.n_items())
            .field("loaded_pattern", &self.loaded_pattern)
            .field("selected_row", &self.selected_row)
            .finish_non_exhaustive()
    }
}

#[must_use]
fn encode_pattern_row(
    order: usize,
    pattern_words: &SongPatternWords,
    pattern_idx: usize,
    row_idx: usize,
    channels: usize,
) -> String {
    let empty = pattern_words.empty_cell.as_str();
    let mut line = String::with_capacity(16 + channels.saturating_mul(1 + empty.len()));
    let _ = write!(line, "{order}\t{row_idx}\t{row_idx:02X}");
    let cells = pattern_words
        .patterns
        .get(pattern_idx)
        .and_then(|rows| rows.get(row_idx));
    for ch in 0..channels {
        let cell = cells.and_then(|r| r.get(ch)).map_or(empty, String::as_str);
        line.push('\t');
        line.push_str(cell);
    }
    line
}

fn decode_pattern_item(raw: &str) -> (u32, u32, &str, core::str::Split<'_, char>) {
    let mut parts = raw.split('\t');
    let order = parts
        .next()
        .and_then(|s| s.parse::<u32>().ok())
        .unwrap_or(0);
    let row = parts
        .next()
        .and_then(|s| s.parse::<u32>().ok())
        .unwrap_or(0);
    let row_hex = parts.next().unwrap_or("");
    (order, row, row_hex, parts)
}

impl PatternView {
    #[must_use]
    pub fn new(counters: BindCounters) -> Self {
        let root = gtk4::Box::new(gtk4::Orientation::Vertical, 6);
        root.set_vexpand(true);
        root.set_hexpand(true);
        root.add_css_class("pattern-pane");

        let header_label = gtk4::Label::new(Some("Pattern 00 · 0 rows"));
        header_label.set_xalign(0.0);
        header_label.add_css_class("pattern-meta");

        let columns = ColumnGroups::new();
        let store = gio::ListStore::new::<gtk4::StringObject>();
        let slice = gtk4::SliceListModel::new(Some(store.clone()), 0, VISIBLE_PATTERN_ROWS);
        let selection = gtk4::NoSelection::new(Some(slice.clone()));

        let vadj = gtk4::Adjustment::new(
            0.0,
            0.0,
            f64::from(VISIBLE_PATTERN_ROWS),
            1.0,
            16.0,
            f64::from(VISIBLE_PATTERN_ROWS),
        );
        let slice_for_vadj = slice.clone();
        let vadj_handler = vadj.connect_value_changed(move |adj| {
            let max_off = (adj.upper() - adj.page_size()).max(0.0);
            let off = clamped_offset(adj.value(), max_off);
            if slice_for_vadj.offset() != off {
                slice_for_vadj.set_offset(off);
            }
        });

        let factory = gtk4::SignalListItemFactory::new();
        factory.connect_setup(|_, obj| {
            let Ok(item) = obj.clone().downcast::<gtk4::ListItem>() else {
                return;
            };
            let row_box = gtk4::Box::new(gtk4::Orientation::Horizontal, COLUMN_GAP);
            row_box.add_css_class("pattern-grid-row");
            row_box.add_css_class("pattern-row");
            let row_num = gtk4::Label::new(None);
            row_num.set_xalign(0.0);
            row_num.set_selectable(false);
            row_num.add_css_class("pattern-row-num");
            row_box.append(&row_num);
            item.set_child(Some(&row_box));
        });

        let on_bind = counters.clone();
        let bind_columns = columns.clone();
        factory.connect_bind(move |_, obj| {
            let Ok(item) = obj.clone().downcast::<gtk4::ListItem>() else {
                return;
            };
            let Some(text_obj) = item
                .item()
                .and_then(|o| o.downcast::<gtk4::StringObject>().ok())
            else {
                return;
            };
            let Some(row_box) = item.child().and_then(|w| w.downcast::<gtk4::Box>().ok()) else {
                return;
            };
            let Some(row_num) = row_box
                .first_child()
                .and_then(|w| w.downcast::<gtk4::Label>().ok())
            else {
                return;
            };
            row_box.remove_css_class("pattern-row-active");
            let raw = text_obj.string();
            let (_, row, row_hex, cells) = decode_pattern_item(raw.as_str());
            row_box.set_widget_name(&format!("pat-row-{row}"));
            row_num.set_text(row_hex);
            bind_columns.add_widget(0, &row_num);

            let mut existing = row_num.next_sibling();
            for (ch, cell_text) in cells.enumerate() {
                let col = ch.saturating_add(1);
                if let Some(cell_widget) = existing {
                    existing = cell_widget.next_sibling();
                    if let Ok(cell_lbl) = cell_widget.downcast::<gtk4::Label>() {
                        cell_lbl.set_text(cell_text);
                        bind_columns.add_widget(col, &cell_lbl);
                    }
                } else {
                    let cell_lbl = gtk4::Label::new(Some(cell_text));
                    cell_lbl.set_xalign(0.0);
                    cell_lbl.set_selectable(false);
                    cell_lbl.add_css_class("pattern-cell");
                    row_box.append(&cell_lbl);
                    bind_columns.add_widget(col, &cell_lbl);
                }
            }
            while let Some(extra) = existing {
                existing = extra.next_sibling();
                row_box.remove(&extra);
            }
            on_bind.bound();
        });

        let unbind_columns = columns.clone();
        factory.connect_unbind(move |_, obj| {
            if let Ok(item) = obj.clone().downcast::<gtk4::ListItem>()
                && let Some(row_box) = item.child().and_then(|w| w.downcast::<gtk4::Box>().ok())
            {
                row_box.remove_css_class("pattern-row-active");
                let mut col = 0_usize;
                let mut child = row_box.first_child();
                while let Some(widget) = child {
                    child = widget.next_sibling();
                    unbind_columns.remove_widget(col, &widget);
                    col = col.saturating_add(1);
                }
            }
            counters.unbound();
        });

        let list_view = gtk4::ListView::new(Some(selection), Some(factory));
        list_view.add_css_class("pattern-list");
        list_view.set_single_click_activate(true);
        list_view.connect_activate(|lv, pos| {
            let Some(text_obj) = lv
                .model()
                .and_then(|m| m.item(pos))
                .and_then(|o| o.downcast::<gtk4::StringObject>().ok())
            else {
                return;
            };
            let raw = text_obj.string();
            let (order, row, _, _) = decode_pattern_item(raw.as_str());
            let _ = lv.activate_action(
                detailed_name(ActionId::SeekOrderRow),
                Some(&(order, row).to_variant()),
            );
        });

        let list_clip = gtk4::ScrolledWindow::new();
        list_clip.add_css_class("pattern-list-clip");
        list_clip.set_has_frame(false);
        list_clip.set_overlay_scrolling(false);
        list_clip.set_policy(gtk4::PolicyType::Never, gtk4::PolicyType::External);
        list_clip.set_vexpand(true);
        list_clip.set_hexpand(true);
        list_clip.set_child(Some(&list_view));

        // Vertical scroll is driven solely by `SliceListModel`; block internal `ListView` scroll from clipping the top row.
        list_clip.vadjustment().connect_value_changed(|rows| {
            if rows.value() > 0.0 {
                rows.set_value(0.0);
            }
        });

        let header = ChannelHeader::new(columns);

        let grid_column = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
        grid_column.set_vexpand(true);
        grid_column.set_hexpand(true);
        grid_column.append(header.bar());
        grid_column.append(&list_clip);

        let scroller = gtk4::ScrolledWindow::new();
        scroller.set_overlay_scrolling(false);
        scroller.set_policy(gtk4::PolicyType::Automatic, gtk4::PolicyType::Never);
        scroller.set_vexpand(true);
        scroller.set_hexpand(true);
        scroller.set_child(Some(&grid_column));

        let (list_area, scrollbar) = rows_area(&scroller, &vadj);

        root.append(&header_label);
        root.append(&list_area);

        Self {
            root,
            header_label,
            header,
            scroller,
            scrollbar,
            store,
            slice,
            vadj,
            vadj_handler,
            list_view,
            loaded_pattern: None,
            selected_row: None,
            highlighted_row: None,
            synced_offset: 0,
        }
    }

    #[must_use]
    pub const fn widget(&self) -> &gtk4::Box {
        &self.root
    }

    #[must_use]
    pub const fn store(&self) -> &gio::ListStore {
        &self.store
    }

    fn rows_in_view(&self) -> u32 {
        let row_height = self
            .list_view
            .first_child()
            .map_or(0, |row| row.height())
            .max(1);
        let rows = self.list_view.height() / row_height;
        u32::try_from(rows)
            .ok()
            .filter(|&rows| rows > 0)
            .map_or(VISIBLE_PATTERN_ROWS, |rows| {
                rows.clamp(2, VISIBLE_PATTERN_ROWS)
            })
    }

    #[must_use]
    pub const fn channel_bar(&self) -> &gtk4::Box {
        self.header.bar()
    }

    #[must_use]
    pub const fn scroller(&self) -> &gtk4::ScrolledWindow {
        &self.scroller
    }

    #[must_use]
    pub const fn list_view(&self) -> &gtk4::ListView {
        &self.list_view
    }

    fn apply_cursor_highlight(&self, target_row: Option<u32>) -> bool {
        let wanted = target_row.map(|r| format!("pat-row-{r}"));
        let mut matched = false;
        let mut child = self.list_view.first_child();
        while let Some(row_widget) = child {
            if let Some(inner) = row_widget.first_child() {
                let is_target = wanted
                    .as_deref()
                    .is_some_and(|name| inner.widget_name().as_str() == name);
                if is_target {
                    inner.add_css_class("pattern-row-active");
                    matched = true;
                } else {
                    inner.remove_css_class("pattern-row-active");
                }
            }
            child = row_widget.next_sibling();
        }
        matched
    }

    pub fn render_ready(&mut self, ready: &ReadySong) {
        let channels = usize::from(ready.channels.get());
        self.header.build(channels);
        self.header.show_muted(&ready.muted);

        let order = ready.view.order;
        let pattern = ready.view.pattern;
        let pat_key = (ready.load_id, order, pattern);
        let row_count = usize::from(ready.view.rows.max(1));

        let last_order = ready.song_orders.last().map_or(0, |listed| listed.order);
        self.header_label.set_text(&format!(
            "Order {:02X}/{:02X} · Pattern {:02X} · Row {:02X}/{:02X} · {} ch · {:.0} BPM",
            order,
            last_order,
            pattern,
            ready.view.row,
            row_count.saturating_sub(1),
            channels,
            ready.view.tempo,
        ));

        if self.loaded_pattern != Some(pat_key) {
            let pat_idx = usize::from(pattern);
            let mut items = Vec::with_capacity(row_count);
            for row in 0..row_count {
                let encoded =
                    encode_pattern_row(order, &ready.pattern_words, pat_idx, row, channels);
                items.push(gtk4::StringObject::new(&encoded));
            }
            self.store.splice(0, self.store.n_items(), &items);
            self.slice.set_offset(0);
            let total = self.store.n_items();
            self.vadj.block_signal(&self.vadj_handler);
            self.vadj
                .set_upper(f64::from(total.max(VISIBLE_PATTERN_ROWS)));
            self.vadj.set_value(0.0);
            self.vadj.unblock_signal(&self.vadj_handler);
            self.loaded_pattern = Some(pat_key);
            self.selected_row = None;
            self.highlighted_row = None;
            self.synced_offset = 0;
        }

        let total = self.store.n_items();
        self.scrollbar.set_visible(total > VISIBLE_PATTERN_ROWS);
        if total == 0 {
            let _ = self.apply_cursor_highlight(None);
            self.selected_row = None;
            self.highlighted_row = None;
            return;
        }
        let target_row = u32::try_from(ready.view.row)
            .unwrap_or(0)
            .min(total.saturating_sub(1));
        let mut scrolled_this_frame = false;
        if self.slice.offset() != self.synced_offset {
            self.synced_offset = self.slice.offset();
            self.highlighted_row = None;
            scrolled_this_frame = true;
        }
        if self.selected_row != Some(target_row) {
            let max_off = total.saturating_sub(VISIBLE_PATTERN_ROWS);
            let mut offset = self.slice.offset().min(max_off);
            // Follow actual visible rows rather than `VISIBLE_PATTERN_ROWS` so short windows stay in view.
            let shown = self.rows_in_view();
            let lead = (shown / 4).min(4);
            if target_row < offset || target_row >= offset.saturating_add(shown.saturating_sub(1)) {
                offset = target_row.saturating_sub(lead).min(max_off);
                if self.slice.offset() != offset {
                    self.slice.set_offset(offset);
                    self.vadj.block_signal(&self.vadj_handler);
                    self.vadj.set_value(f64::from(offset));
                    self.vadj.unblock_signal(&self.vadj_handler);
                    self.synced_offset = offset;
                    scrolled_this_frame = true;
                }
            }
            self.selected_row = Some(target_row);
            self.highlighted_row = None;
        }
        if self.highlighted_row != Some(target_row) {
            let matched = self.apply_cursor_highlight(Some(target_row));
            if matched && !scrolled_this_frame {
                self.highlighted_row = Some(target_row);
            }
        }
    }

    pub fn clear(&mut self) {
        if self.store.n_items() > 0 {
            self.store.remove_all();
        }
        self.slice.set_offset(0);
        self.vadj.block_signal(&self.vadj_handler);
        self.vadj.set_upper(f64::from(VISIBLE_PATTERN_ROWS));
        self.vadj.set_value(0.0);
        self.vadj.unblock_signal(&self.vadj_handler);
        self.scroller.hadjustment().set_value(0.0);
        self.loaded_pattern = None;
        self.selected_row = None;
        self.highlighted_row = None;
        self.synced_offset = 0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_cell_the_pattern_lacks_shows_the_song_s_own_empty_cell() {
        let words = SongPatternWords {
            patterns: vec![vec![vec![String::from("C-5 01 v64 A06")]]],
            empty_cell: String::from("... .. ... ..."),
        };
        let row0 = encode_pattern_row(2, &words, 0, 0, 2);
        let (order, row, row_hex, cells) = decode_pattern_item(&row0);
        assert_eq!((order, row, row_hex), (2, 0, "00"));
        let collected: Vec<&str> = cells.collect();
        assert_eq!(collected, vec!["C-5 01 v64 A06", "... .. ... ..."]);

        let row1 = encode_pattern_row(0, &words, 0, 1, 1);
        let (_, row, row_hex, cells) = decode_pattern_item(&row1);
        assert_eq!((row, row_hex), (1, "01"));
        assert_eq!(cells.collect::<Vec<_>>(), vec!["... .. ... ..."]);

        let missing_pat = encode_pattern_row(0, &words, 3, 0, 1);
        let (_, row, row_hex, cells) = decode_pattern_item(&missing_pat);
        assert_eq!((row, row_hex), (0, "00"));
        assert_eq!(cells.collect::<Vec<_>>(), vec!["... .. ... ..."]);
    }
}
