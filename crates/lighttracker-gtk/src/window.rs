use core::fmt;
use std::path::PathBuf;

use async_channel::Sender;
use gio::prelude::FileExt;
use glib::object::Cast;
use glib::prelude::{ObjectExt, StaticType, ToVariant};
use gtk4::gdk;
use gtk4::prelude::{ActionableExt, BoxExt, EventControllerExt, GtkWindowExt, WidgetExt};
use lighttracker_app::{
    LoadFailure, LoadId, LoadedState, Message, Model, Notice, OutputState, TransportPlayState,
};
use lighttracker_engine::{ModuleError, read_formats_words};

use crate::actions::{ActionId, ORDER_STEP_KEYS, detailed_name};
use crate::controls_view::ControlsView;
use crate::export_choice::ExportChoice;
use crate::export_view::ExportView;
use crate::order_strip_view::OrderStripView;
use crate::pattern_view::PatternView;
use crate::playlist_view::PlaylistView;
use crate::screens::{
    BannerWidgets, FailedWidgets, LoadingWidgets, ReadyWidgets, append_all, build_banner,
    build_empty_screen, build_failed_screen, build_header, build_loading_screen,
    build_ready_screen,
};
use crate::slice_rows::BindCounters;
use crate::song_text_view::SongTextView;
use crate::subsong_view::SubsongView;
use crate::warning_words::{warning_details, warning_summary};

const SCREEN_EMPTY: &str = "empty";
const SCREEN_LOADING: &str = "loading";
const SCREEN_READY: &str = "ready";
const SCREEN_FAILED: &str = "failed";

/// Initial window `(width, height)` in px.
pub const OPENING_SIZE: (i32, i32) = (960, 680);

const APP_CSS: &str = concat!(
    "*:focus-visible{outline:2px solid #f8fafc;outline-offset:2px;}",
    ".export-choice>button{border-top-right-radius:0;border-bottom-right-radius:0;}.export-choice>dropdown>button{background-color:#202b40;background-image:none;color:#e2e8f0;font-weight:600;min-width:24px;min-height:24px;padding:5px 8px;border:1px solid #7084a8;border-left-width:0;border-radius:0 6px 6px 0;box-shadow:none;}.export-choice>dropdown>button:hover{background-color:#26334d;}.export-choice popover>contents{background-color:#1b2333;color:#e2e8f0;border:1px solid #7084a8;}.export-choice popover row:selected{background-color:#26334d;}",
    "window.lt-window{background-color:#131722;color:#eef2f9;font-family:sans-serif;}button,togglebutton{background-image:none;box-shadow:none;text-shadow:none;}button:disabled,togglebutton:disabled{background-color:#1b2333;color:#8292ae;border-color:#2b364f;opacity:0.75;}.top-bar,.song-header{background-color:#1b2232;border-bottom:1px solid #2c3750;padding:10px 14px;}.brand-title,.song-title{font-size:18px;font-weight:700;color:#f8fafc;}.brand-subtitle,.footer-status{font-size:12px;color:#9ba8c0;}",
    ".sidebar-pane{min-width:245px;background-color:#171d2b;border-right:1px solid #2a344b;padding:8px 10px;}.section-title{font-size:13px;font-weight:700;color:#d6e0f0;}.muted-text{color:#98a6be;font-size:13px;}.playlist-list,.pattern-list{background-color:#121722;color:#e6edf8;}.playlist-row{padding:5px 6px;border-radius:5px;}.playlist-row-active{background-color:#1e3d3d;border-left:3px solid #2dd4bf;}.row-index,.pattern-meta,.clock-label,.value-readout{font-family:monospace;font-size:12px;color:#b8c4d9;}.playlist-name{font-size:13px;color:#eef2f9;}.row-remove-btn{min-width:24px;min-height:24px;padding:0 6px;background-color:#1c2538;color:#cbd5e1;border:1px solid #7084a8;border-radius:4px;}",
    ".stage-card{background-color:#1a2132;border:1px solid #2e3b56;border-radius:10px;padding:28px 32px;margin:28px;}.failed-card{background-color:#241923;border:2px solid #ef4444;border-radius:10px;padding:26px 30px;margin:28px;}.hero-heading{font-size:22px;font-weight:700;color:#f8fafc;}.hero-body{font-size:14px;color:#cbd5e1;}.error-detail{font-size:14px;font-weight:600;color:#fecaca;background-color:#3a1d24;border:1px solid #b91c1c;border-radius:6px;padding:10px 12px;}",
    ".badge{background-color:#27324a;color:#e2e8f0;border-radius:999px;padding:2px 10px;font-size:12px;font-weight:600;}.badge-playing{background-color:#14532d;color:#bbf7d0;}.badge-suspended{background-color:#7c2d12;color:#fed7aa;}.badge-warning{background-color:#713f12;color:#fef08a;}.pattern-pane{padding:10px 14px;}.pattern-grid-row{border-left:3px solid transparent;padding:0 8px 0 0;margin:0;}.channel-bar{padding-top:2px;padding-bottom:6px;}.channel-mute-btn{font-family:monospace;font-size:12px;font-weight:700;padding:2px 6px;margin:0;min-width:24px;min-height:24px;background-color:#24314a;color:#f1f5f9;border:1px solid #7084a8;border-radius:5px;}.sound-panel{border-top:1px solid #2a344b;padding-top:6px;}.channel-muted{background-color:#991b1b;color:#ffffff;border:1px solid #fca5a5;box-shadow:inset 0 0 0 1px #fca5a5;text-decoration-line:line-through;}",
    ".pattern-list-clip,listview.pattern-list,listview.pattern-list > row{padding:0;margin:0;border:0;}.pattern-row{background-color:transparent;color:#e2e8f0;}.pattern-row.pattern-row-active{background-color:#1f4b4a;color:#ffffff;border-left-color:#2dd4bf;}.pattern-row-num{font-family:monospace;font-size:12px;padding:2px 8px 2px 6px;margin:0;color:#9ba8c0;}.pattern-row.pattern-row-active .pattern-row-num{color:#ffffff;}.pattern-cell{font-family:monospace;font-size:12px;padding:2px 8px;margin:0;border-left:1px solid #263147;color:#e2e8f0;}.pattern-row.pattern-row-active .pattern-cell{color:#ffffff;border-left-color:#2c6664;}.output-banner-absent{background-color:#452f0c;color:#fef3c7;border-bottom:1px solid #d97706;padding:8px 14px;}.output-banner-lost{background-color:#4c171d;color:#fee2e2;border-bottom:1px solid #ef4444;padding:8px 14px;}.notice-banner{background-color:#1f2c44;color:#dbeafe;border-bottom:1px solid #3b82f6;padding:8px 14px;}",
    ".export-banner{background-color:#192b3a;color:#e0f2fe;border-bottom:1px solid #38bdf8;padding:10px 14px;}.export-title{font-size:13px;font-weight:700;color:#f0f9ff;}.export-stereo-notice{font-size:13px;font-weight:700;color:#fef08a;background-color:#4a340d;border:1px solid #f59e0b;border-radius:5px;padding:6px 10px;}progressbar text{color:#f8fafc;font-weight:700;font-size:12px;}progressbar trough{background-color:#0b1322;border:1px solid #7084a8;border-radius:5px;min-height:10px;}progressbar progress{background-color:#38bdf8;background-image:none;border-radius:4px;min-height:10px;}",
    "scale trough{background-color:#26324a;border:1px solid #7084a8;min-height:6px;border-radius:3px;}scale highlight{background-color:#2dd4bf;border-radius:3px;}scale slider{background-color:#f8fafc;background-image:none;border:2px solid #0f766e;min-width:14px;min-height:14px;border-radius:999px;}scale:disabled slider{background-color:#475569;border-color:#334155;}scrollbar trough{background-color:#131a29;}scrollbar slider{background-color:#7084a8;border-radius:4px;min-width:8px;min-height:8px;}.controls-dock{background-color:#1b2232;border-top:1px solid #2c3750;padding:10px 14px;}.primary-btn{background-color:#0f766e;color:#ffffff;font-weight:700;padding:6px 14px;border-radius:6px;border:1px solid #14b8a6;}.transport-btn{background-color:#26334d;color:#f8fafc;font-weight:600;padding:6px 12px;border-radius:6px;border:1px solid #7084a8;}.subtle-btn{background-color:#202b40;color:#e2e8f0;font-weight:600;padding:5px 10px;border-radius:6px;border:1px solid #7084a8;}.control-label{font-size:12px;font-weight:600;color:#cbd5e1;}.control-hint{font-size:12px;color:#98a6be;}.mode-btn{background-color:#202b40;color:#e2e8f0;font-weight:600;padding:3px 8px;border:1px solid #7084a8;}.mode-btn:checked{background-color:#0f766e;color:#ffffff;border-color:#5eead4;border-bottom-width:3px;font-weight:700;}.subsong-label{font-size:13px;font-weight:600;color:#e2e8f0;padding:0 4px;}.song-text{padding:14px 16px;}textview.song-text-body,textview.song-text-body text{background-color:#121722;color:#e6edf8;}textview.song-text-body{font-size:13px;padding:10px 12px;border:1px solid #2c3750;border-radius:6px;}",
    ".order-strip{background-color:#171d2b;border-top:1px solid #2c3750;padding:4px 10px;}.order-row{padding:3px 2px;}.order-btn{font-family:monospace;font-size:12px;font-weight:600;min-width:28px;min-height:24px;padding:2px 6px;background-color:#202b40;color:#cbd5e1;border:1px solid #7084a8;border-radius:5px;}.order-btn:hover{background-color:#2a3852;color:#f8fafc;}.order-btn.order-current{background-color:#0f766e;color:#ffffff;border-color:#5eead4;border-bottom-width:3px;font-weight:700;}.order-arrow{min-width:24px;min-height:24px;padding:2px 8px;}"
);

#[must_use]
const fn visible_screen_name(loaded: &LoadedState) -> &'static str {
    match loaded {
        LoadedState::Empty => SCREEN_EMPTY,
        LoadedState::Loading { .. } => SCREEN_LOADING,
        LoadedState::Ready(_) => SCREEN_READY,
        LoadedState::Failed { .. } => SCREEN_FAILED,
    }
}

const fn play_state_label(state: TransportPlayState) -> &'static str {
    match state {
        TransportPlayState::Cued => "Cued",
        TransportPlayState::Playing => "Playing",
        TransportPlayState::Paused => "Paused",
        TransportPlayState::Ended => "Ended",
        TransportPlayState::Suspended { .. } => "Suspended (audio lost)",
    }
}

fn install_app_css() {
    if let Some(display) = gdk::Display::default() {
        let provider = gtk4::CssProvider::new();
        provider.load_from_data(APP_CSS);
        gtk4::style_context_add_provider_for_display(
            &display,
            &provider,
            gtk4::STYLE_PROVIDER_PRIORITY_APPLICATION,
        );
    }
}

#[derive(Debug, Clone, Default)]
pub(crate) struct WindowBindCounters {
    pub playlist: BindCounters,
    pub pattern: BindCounters,
}

pub(crate) struct WindowView {
    window: gtk4::ApplicationWindow,
    header_open_files_btn: gtk4::Button,
    header_open_folder_btn: gtk4::Button,
    export_choice: ExportChoice,
    output_banner: BannerWidgets,
    notice_banner: BannerWidgets,
    stack: gtk4::Stack,
    loading: LoadingWidgets,
    ready: ReadyWidgets,
    subsong: SubsongView,
    song_text: SongTextView,
    failed: FailedWidgets,
    playlist: PlaylistView,
    pattern: PatternView,
    orders: OrderStripView,
    controls: ControlsView,
    export: ExportView,
    warnings_load: Option<LoadId>,
}

impl fmt::Debug for WindowView {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("WindowView")
            .field("screen", &self.stack.visible_child_name())
            .finish_non_exhaustive()
    }
}

impl WindowView {
    #[must_use]
    pub fn new(
        app: &gtk4::Application,
        drop_tx: Sender<Message>,
        counters: WindowBindCounters,
    ) -> Self {
        install_app_css();
        let window = gtk4::ApplicationWindow::builder()
            .application(app)
            .title("LightTracker")
            .default_width(OPENING_SIZE.0)
            .default_height(OPENING_SIZE.1)
            .build();
        window.add_css_class("lt-window");

        let export_choice = ExportChoice::new();
        let (top_bar, header_open_files_btn, header_open_folder_btn) =
            build_header(export_choice.widget().upcast_ref());
        let output_banner = build_banner("Retry Audio", ActionId::RetryOutput, "transport-btn");
        let notice_banner = build_banner("Dismiss", ActionId::DismissNotice, "subtle-btn");
        notice_banner.root.add_css_class("notice-banner");
        let export = ExportView::new();
        let playlist = PlaylistView::new(counters.playlist);
        let pattern = PatternView::new(counters.pattern);

        let stack = gtk4::Stack::new();
        stack.set_hexpand(true);
        stack.set_vexpand(true);
        stack.set_transition_type(gtk4::StackTransitionType::None);
        // Non-homogeneous in both axes so hidden screens (tall Failed card or unwrapped labels) don't inflate window size.
        stack.set_hhomogeneous(false);
        stack.set_vhomogeneous(false);
        stack.add_named(&build_empty_screen(), Some(SCREEN_EMPTY));
        let (loading_page, loading) = build_loading_screen();
        stack.add_named(&loading_page, Some(SCREEN_LOADING));
        let subsong = SubsongView::new();
        let orders = OrderStripView::new();
        let (ready_page, ready) =
            build_ready_screen(pattern.widget(), subsong.widget(), orders.widget());
        stack.add_named(&ready_page, Some(SCREEN_READY));
        let (failed_page, failed) = build_failed_screen();
        stack.add_named(&failed_page, Some(SCREEN_FAILED));

        let body = gtk4::Box::new(gtk4::Orientation::Horizontal, 0);
        body.set_vexpand(true);
        body.set_hexpand(true);
        append_all(&body, &[playlist.widget().upcast_ref(), stack.upcast_ref()]);

        let controls = ControlsView::new();
        playlist.widget().append(controls.sound_panel());
        let outer = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
        append_all(
            &outer,
            &[
                top_bar.upcast_ref(),
                output_banner.root.upcast_ref(),
                notice_banner.root.upcast_ref(),
                export.widget().upcast_ref(),
                body.upcast_ref(),
                controls.widget().upcast_ref(),
            ],
        );
        window.set_child(Some(&outer));
        install_drop_target(&window, drop_tx);
        install_order_keys(&window, orders.widget());
        let song_text = SongTextView::new(&window);

        Self {
            window,
            header_open_files_btn,
            header_open_folder_btn,
            export_choice,
            output_banner,
            notice_banner,
            stack,
            loading,
            ready,
            subsong,
            song_text,
            failed,
            playlist,
            pattern,
            orders,
            controls,
            export,
            warnings_load: None,
        }
    }

    pub fn connect_view_actions(&self) {
        self.orders.connect_actions(&self.window);
    }

    #[must_use]
    pub const fn window(&self) -> &gtk4::ApplicationWindow {
        &self.window
    }
    #[must_use]
    pub const fn stack(&self) -> &gtk4::Stack {
        &self.stack
    }
    #[must_use]
    pub const fn playlist(&self) -> &PlaylistView {
        &self.playlist
    }
    #[must_use]
    pub const fn pattern(&self) -> &PatternView {
        &self.pattern
    }
    #[must_use]
    pub const fn orders(&self) -> &OrderStripView {
        &self.orders
    }
    #[must_use]
    pub const fn controls(&self) -> &ControlsView {
        &self.controls
    }
    #[must_use]
    pub const fn subsong(&self) -> &SubsongView {
        &self.subsong
    }
    #[must_use]
    pub const fn song_text(&self) -> &SongTextView {
        &self.song_text
    }
    #[must_use]
    pub const fn export_choice(&self) -> &ExportChoice {
        &self.export_choice
    }

    pub fn render(&mut self, model: &Model) {
        let screen = visible_screen_name(&model.loaded);
        if self.stack.visible_child_name().as_deref() != Some(screen) {
            self.stack.set_visible_child_name(screen);
        }

        // Hide header Open buttons when Empty/Failed hero screens already show them.
        let show_header_open = !matches!(
            model.loaded,
            LoadedState::Empty | LoadedState::Failed { .. }
        );
        self.header_open_files_btn.set_visible(show_header_open);
        self.header_open_folder_btn.set_visible(show_header_open);
        self.export_choice.render(model);

        self.render_loaded(&model.loaded);
        self.subsong.render(&model.loaded);
        self.song_text.render(model);
        self.render_banners(&model.output, model.notice.as_ref());
        self.playlist.render(&model.playlist);
        self.export.render(model);
        self.controls.render(model);
    }

    fn render_loaded(&mut self, loaded: &LoadedState) {
        match loaded {
            LoadedState::Empty => {
                self.loading.spinner.stop();
                self.pattern.clear();
                self.orders.clear();
            }
            LoadedState::Loading { path, .. } => {
                let name = path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("module");
                self.loading.file_label.set_text(&format!("File: {name}"));
                self.loading.spinner.start();
                self.pattern.clear();
                self.orders.clear();
            }
            LoadedState::Ready(ready) => {
                self.loading.spinner.stop();
                self.ready.title.set_text(&ready.title);
                self.ready.format.set_text(&ready.format_name);
                self.ready.state.set_text(play_state_label(ready.play));
                self.ready.state.remove_css_class("badge-playing");
                self.ready.state.remove_css_class("badge-suspended");
                if matches!(ready.play, TransportPlayState::Playing) {
                    self.ready.state.add_css_class("badge-playing");
                } else if matches!(ready.play, TransportPlayState::Suspended { .. }) {
                    self.ready.state.add_css_class("badge-suspended");
                }
                if self.warnings_load != Some(ready.load_id) {
                    self.warnings_load = Some(ready.load_id);
                    let summary = warning_summary(&ready.warnings);
                    self.ready.warnings.set_visible(summary.is_some());
                    self.ready
                        .warnings
                        .set_text(summary.as_deref().unwrap_or(""));
                    let details = warning_details(&ready.warnings).join("\n");
                    self.ready.warnings.set_tooltip_text(
                        Some(&details).filter(|d| !d.is_empty()).map(String::as_str),
                    );
                }
                self.pattern.render_ready(ready);
                self.orders.render(ready);
            }
            LoadedState::Failed {
                entry,
                path,
                reason,
            } => {
                self.loading.spinner.stop();
                self.pattern.clear();
                self.orders.clear();
                let name = path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("unknown");
                self.failed.file.set_text(&format!("File: {name}"));
                let detail = match reason {
                    LoadFailure::FileUnreadable(msg) => format!("Could not read file ({msg})."),
                    LoadFailure::TooLarge { bytes } => {
                        format!("File is {bytes} bytes, exceeding the 64 MiB limit.")
                    }
                    LoadFailure::UnsupportedOrInvalid(ModuleError::UnknownFormat) => format!(
                        "Unrecognized or corrupt module format (supported: {}).",
                        read_formats_words()
                    ),
                    LoadFailure::UnsupportedOrInvalid(err) => {
                        format!("Corrupt or invalid tracker module ({err}).")
                    }
                };
                self.failed.reason.set_text(&format!("Reason: {detail}"));
                self.failed
                    .remove_btn
                    .set_action_target_value(Some(&entry.get().to_variant()));
            }
        }
    }

    fn render_banners(&self, output: &OutputState, notice: Option<&Notice>) {
        let out = &self.output_banner;
        match output {
            OutputState::Available { .. } => out.root.set_visible(false),
            OutputState::Absent { reason } => {
                out.root.set_visible(true);
                out.root.remove_css_class("output-banner-lost");
                out.root.add_css_class("output-banner-absent");
                out.label.set_text(&format!(
                    "No audio output available ({reason}). Pattern view and export remain usable."
                ));
            }
            OutputState::Lost { reason } => {
                out.root.set_visible(true);
                out.root.remove_css_class("output-banner-absent");
                out.root.add_css_class("output-banner-lost");
                out.label.set_text(&format!(
                    "Audio output lost ({reason}). Playback suspended — click Retry Audio to reconnect."
                ));
            }
        }

        let nb = &self.notice_banner;
        let Some(item) = notice else {
            nb.root.set_visible(false);
            return;
        };
        nb.root.set_visible(true);
        let text = match item {
            Notice::EmptyFolder => {
                String::from("No supported tracker modules were found in that folder.")
            }
            Notice::ScanFailed(msg) => format!("Could not scan files: {msg}"),
            Notice::SessionCorrupt(msg) => {
                format!("Previous session file could not be read ({msg}); using defaults.")
            }
            Notice::SessionSaveFailed(msg) => {
                format!("Could not save session preferences: {msg}")
            }
        };
        nb.label.set_text(&text);
    }
}

// Left/Right step orders unless focus is on a widget that uses arrows (sliders, toggles, lists, order strip).
fn install_order_keys(window: &gtk4::ApplicationWindow, strip: &gtk4::Box) {
    let keys = gtk4::EventControllerKey::new();
    keys.set_propagation_phase(gtk4::PropagationPhase::Capture);
    let (owner, strip) = (window.downgrade(), strip.downgrade());
    keys.connect_key_pressed(move |_, key, _, held| {
        let Some((_, _, action)) = ORDER_STEP_KEYS
            .into_iter()
            .find(|&(step, _, _)| step == key)
        else {
            return glib::Propagation::Proceed;
        };
        let modifiers = gdk::ModifierType::SHIFT_MASK
            | gdk::ModifierType::CONTROL_MASK
            | gdk::ModifierType::ALT_MASK
            | gdk::ModifierType::SUPER_MASK
            | gdk::ModifierType::META_MASK;
        let (Some(window), Some(strip)) = (owner.upgrade(), strip.upgrade()) else {
            return glib::Propagation::Proceed;
        };
        let arrows_taken = window.focus().is_some_and(|focus| {
            focus.is::<gtk4::Range>()
                || focus.is::<gtk4::ToggleButton>()
                || focus.ancestor(gtk4::ListView::static_type()).is_some()
                || focus.is_ancestor(&strip)
        });
        if held.intersects(modifiers) || arrows_taken {
            return glib::Propagation::Proceed;
        }
        let _ = window.activate_action(detailed_name(action), None);
        glib::Propagation::Stop
    });
    window.add_controller(keys);
}

fn install_drop_target(window: &gtk4::ApplicationWindow, drop_tx: Sender<Message>) {
    let drop_target = gtk4::DropTarget::new(gdk::FileList::static_type(), gdk::DragAction::COPY);
    drop_target.connect_drop(move |_, value, _, _| {
        let Ok(list) = value.get::<gdk::FileList>() else {
            return false;
        };
        let paths: Vec<PathBuf> = list.files().into_iter().filter_map(|f| f.path()).collect();
        if paths.is_empty() {
            return false;
        }
        let _ = drop_tx.try_send(Message::ExternalPathsSubmitted { paths });
        true
    });
    window.add_controller(drop_target);
}

#[cfg(test)]
mod tests {
    use super::APP_CSS;

    fn linearize(channel: u8) -> f64 {
        let s = f64::from(channel) / 255.0;
        if s <= 0.04045 {
            s / 12.92
        } else {
            ((s + 0.055) / 1.055).powf(2.4)
        }
    }

    fn contrast_ratio(a: (u8, u8, u8), b: (u8, u8, u8)) -> f64 {
        let lum = |(r, g, b): (u8, u8, u8)| {
            0.2126 * linearize(r) + 0.7152 * linearize(g) + 0.0722 * linearize(b)
        };
        let (hi, lo) = if lum(a) >= lum(b) {
            (lum(a), lum(b))
        } else {
            (lum(b), lum(a))
        };
        (hi + 0.05) / (lo + 0.05)
    }

    #[derive(Debug)]
    struct CssRule<'a> {
        selectors: Vec<&'a str>,
        decls: Vec<(&'a str, &'a str)>,
    }

    fn normalize_ws(text: &str) -> String {
        text.split_whitespace().collect::<Vec<_>>().join(" ")
    }

    fn strip_css_comments(css: &str) -> Result<String, String> {
        let mut out = String::with_capacity(css.len());
        let mut rest = css;
        while let Some(start) = rest.find("/*") {
            let before = rest
                .get(..start)
                .ok_or_else(|| String::from("invalid CSS comment start offset"))?;
            out.push_str(before);
            let after_open = rest
                .get(start + 2..)
                .ok_or_else(|| String::from("invalid CSS comment open offset"))?;
            let end = after_open
                .find("*/")
                .ok_or_else(|| String::from("unterminated CSS comment"))?;
            rest = after_open
                .get(end + 2..)
                .ok_or_else(|| String::from("invalid CSS comment end offset"))?;
        }
        out.push_str(rest);
        Ok(out)
    }

    fn parse_css_rules(css: &str) -> Result<Vec<CssRule<'_>>, String> {
        let mut rules = Vec::new();
        for chunk in css.split('}') {
            let trimmed = chunk.trim();
            if trimmed.is_empty() {
                continue;
            }
            let (sel_part, decl_part) = trimmed
                .split_once('{')
                .ok_or_else(|| format!("CSS rule missing '{{': '{trimmed}'"))?;
            if decl_part.contains('{') {
                return Err(format!("unexpected nested '{{' in CSS rule: '{trimmed}'"));
            }
            let selectors: Vec<&str> = sel_part
                .split(',')
                .map(str::trim)
                .filter(|sel| !sel.is_empty())
                .collect();
            if selectors.is_empty() {
                return Err(format!("CSS rule has no selectors: '{trimmed}'"));
            }
            let mut decls = Vec::new();
            for item in decl_part.split(';') {
                let entry = item.trim();
                if entry.is_empty() {
                    continue;
                }
                let (prop, val) = entry
                    .split_once(':')
                    .ok_or_else(|| format!("CSS declaration missing ':': '{entry}'"))?;
                decls.push((prop.trim(), val.trim()));
            }
            rules.push(CssRule { selectors, decls });
        }
        Ok(rules)
    }

    fn decl_for<'a>(rules: &[CssRule<'a>], selector: &str, property: &str) -> Option<&'a str> {
        let target = normalize_ws(selector);
        rules.iter().rev().find_map(|rule| {
            let matches_sel = rule.selectors.iter().any(|sel| normalize_ws(sel) == target);
            if !matches_sel {
                return None;
            }
            rule.decls
                .iter()
                .rev()
                .find_map(|(prop, val)| (*prop == property).then_some(*val))
        })
    }

    fn parse_px(value: &str) -> Result<f64, String> {
        let trimmed = value.trim();
        if trimmed == "0" {
            return Ok(0.0);
        }
        let num_str = trimmed
            .strip_suffix("px")
            .ok_or_else(|| format!("expected px value, got '{trimmed}'"))?;
        let px: f64 = num_str
            .trim()
            .parse()
            .map_err(|err| format!("invalid px number '{trimmed}': {err}"))?;
        if !px.is_finite() {
            return Err(format!("non-finite px value '{trimmed}'"));
        }
        Ok(px)
    }

    fn parse_hex_color(value: &str) -> Result<(u8, u8, u8), String> {
        for token in value.split_whitespace() {
            if let Some(hex) = token.strip_prefix('#')
                && hex.len() == 6
                && hex.is_ascii()
            {
                let r_hex = hex
                    .get(0..2)
                    .ok_or_else(|| format!("missing red channel in #{hex}"))?;
                let g_hex = hex
                    .get(2..4)
                    .ok_or_else(|| format!("missing green channel in #{hex}"))?;
                let b_hex = hex
                    .get(4..6)
                    .ok_or_else(|| format!("missing blue channel in #{hex}"))?;
                let r = u8::from_str_radix(r_hex, 16)
                    .map_err(|err| format!("invalid red hex '{r_hex}': {err}"))?;
                let g = u8::from_str_radix(g_hex, 16)
                    .map_err(|err| format!("invalid green hex '{g_hex}': {err}"))?;
                let b = u8::from_str_radix(b_hex, 16)
                    .map_err(|err| format!("invalid blue hex '{b_hex}': {err}"))?;
                return Ok((r, g, b));
            }
        }
        Err(format!("no #rrggbb color found in '{value}'"))
    }

    fn is_non_button_widget(selector: &str) -> bool {
        selector.starts_with("scale")
            || selector.starts_with("scrollbar")
            || selector.starts_with("progressbar")
    }

    #[test]
    fn app_css_satisfies_focus_target_size_non_color_cue_and_contrast_invariants()
    -> Result<(), String> {
        let stripped = strip_css_comments(APP_CSS)?;
        let rules = parse_css_rules(&stripped)?;
        assert!(!rules.is_empty(), "APP_CSS parsed zero rules");

        let focus_outline = decl_for(&rules, "*:focus-visible", "outline")
            .ok_or_else(|| String::from("missing outline on *:focus-visible"))?;
        let has_solid = focus_outline.split_whitespace().any(|tok| tok == "solid");
        assert!(
            has_solid,
            "*:focus-visible outline must be solid, got '{focus_outline}'"
        );
        let focus_width = focus_outline
            .split_whitespace()
            .find_map(|tok| parse_px(tok).ok())
            .ok_or_else(|| {
                format!("missing px width in *:focus-visible outline '{focus_outline}'")
            })?;
        assert!(
            focus_width >= 2.0,
            "*:focus-visible outline width {focus_width}px < 2px"
        );
        let focus_color = parse_hex_color(focus_outline)?;

        let focus_offset = decl_for(&rules, "*:focus-visible", "outline-offset")
            .ok_or_else(|| String::from("missing outline-offset on *:focus-visible"))?;
        let focus_offset_px = parse_px(focus_offset)?;
        assert!(
            focus_offset_px >= 2.0,
            "*:focus-visible outline-offset {focus_offset_px}px < 2px"
        );

        assert_eq!(
            decl_for(&rules, ".channel-muted", "text-decoration-line"),
            Some("line-through"),
            ".channel-muted must provide non-color strikethrough cue"
        );
        for active_sel in [".mode-btn:checked", ".order-btn.order-current"] {
            let width_raw = decl_for(&rules, active_sel, "border-bottom-width")
                .ok_or_else(|| format!("missing border-bottom-width on {active_sel}"))?;
            let width_px = parse_px(width_raw)?;
            assert!(
                (width_px - 3.0).abs() < 1e-6,
                "{active_sel} border-bottom-width must be 3px, got '{width_raw}'"
            );
        }

        let mut font_size_count = 0_usize;
        let mut target_size_count = 0_usize;
        for rule in &rules {
            let checks_target_size = rule
                .selectors
                .iter()
                .any(|sel| !is_non_button_widget(&normalize_ws(sel)));
            for &(prop, val) in &rule.decls {
                if prop == "font-size" {
                    let px = parse_px(val)?;
                    assert!(
                        px >= 12.0,
                        "rule {:?} sets font-size {px}px < 12px",
                        rule.selectors
                    );
                    font_size_count = font_size_count.saturating_add(1);
                } else if checks_target_size && (prop == "min-height" || prop == "min-width") {
                    let px = parse_px(val)?;
                    assert!(
                        px >= 24.0,
                        "interactive rule {:?} sets {prop} {px}px < 24px",
                        rule.selectors
                    );
                    target_size_count = target_size_count.saturating_add(1);
                }
            }
        }
        assert!(font_size_count > 0, "expected font-size rules in APP_CSS");
        assert!(
            target_size_count > 0,
            "expected interactive min-width/min-height rules in APP_CSS"
        );

        let mut borders = Vec::new();
        for (selector, prop) in [
            ("scale trough", "border"),
            (".subtle-btn", "border"),
            (".channel-mute-btn", "border"),
            ("scrollbar slider", "background-color"),
        ] {
            let raw = decl_for(&rules, selector, prop)
                .ok_or_else(|| format!("missing {prop} on {selector}"))?;
            borders.push((selector, parse_hex_color(raw)?));
        }

        let mut surfaces = Vec::new();
        for selector in [
            ".top-bar",
            ".subtle-btn",
            ".channel-mute-btn",
            "scrollbar trough",
        ] {
            let raw = decl_for(&rules, selector, "background-color")
                .ok_or_else(|| format!("missing background-color on {selector}"))?;
            surfaces.push((selector, parse_hex_color(raw)?));
        }

        for &(border_sel, border_rgb) in &borders {
            for &(surface_sel, surface_rgb) in &surfaces {
                let ratio = contrast_ratio(border_rgb, surface_rgb);
                assert!(
                    ratio >= 3.0,
                    "control border {border_sel} contrast {ratio:.2} < 3.0 against {surface_sel}"
                );
            }
        }

        let top_bar_bg = surfaces
            .iter()
            .find_map(|&(sel, rgb)| (sel == ".top-bar").then_some(rgb))
            .ok_or_else(|| String::from("missing parsed .top-bar surface color"))?;
        let focus_ratio = contrast_ratio(focus_color, top_bar_bg);
        assert!(
            focus_ratio >= 10.0,
            "focus outline contrast {focus_ratio:.2} < 10.0 against .top-bar"
        );
        Ok(())
    }
}
