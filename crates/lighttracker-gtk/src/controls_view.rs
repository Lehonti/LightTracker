use core::fmt;

use glib::SignalHandlerId;
use glib::prelude::{ObjectExt, ToVariant};
use gtk4::prelude::{
    AccessibleExt, AccessibleExtManual, ActionableExt, AdjustmentExt, BoxExt, ButtonExt, RangeExt,
    ScaleExt, WidgetExt,
};
use lighttracker_app::{LoadedState, Model, OutputState, RepeatMode, TransportPlayState};
use lighttracker_engine::{
    InterpolationMode, ModFilter, PlayAs, STEREO_SEPARATION_LEAST, STEREO_SEPARATION_MOST,
    STEREO_SEPARATION_NEUTRAL,
};

use crate::actions::{ActionId, detailed_name};
use crate::choice_group::ChoiceGroup;
use crate::interpolation_view::interpolation_choice;
use crate::mod_filter_view::mod_filter_choice;
use crate::play_as_view::play_as_choice;

const STEREO_STEP_INCREMENT: f64 = 5.0;
const STEREO_PAGE_INCREMENT: f64 = 20.0;

pub(crate) struct ControlsView {
    root: gtk4::Box,
    sound: gtk4::Box,
    prev_btn: gtk4::Button,
    play_pause_btn: gtk4::Button,
    play_pause_words: gtk4::Stack,
    stop_btn: gtk4::Button,
    next_btn: gtk4::Button,
    repeat_btn: gtk4::Button,
    repeat_words: gtk4::Stack,
    elapsed_label: gtk4::Label,
    seek_scale: gtk4::Scale,
    seek_handler: SignalHandlerId,
    duration_label: gtk4::Label,
    volume_scale: gtk4::Scale,
    volume_handler: SignalHandlerId,
    volume_value_label: gtk4::Label,
    stereo_scale: gtk4::Scale,
    stereo_handler: SignalHandlerId,
    stereo_value_label: gtk4::Label,
    interpolation: ChoiceGroup<InterpolationMode>,
    mod_filter: ChoiceGroup<ModFilter>,
    play_as: ChoiceGroup<PlayAs>,
    status_label: gtk4::Label,
}

impl fmt::Debug for ControlsView {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ControlsView")
            .field("stereo_value", &self.stereo_scale.value())
            .finish_non_exhaustive()
    }
}

#[expect(
    clippy::as_conversions,
    reason = "clamped finite non-negative playback seconds convert cleanly to integer minutes and seconds for display"
)]
fn format_clock(secs: f64) -> String {
    if !secs.is_finite() || secs <= 0.0 {
        return String::from("0:00");
    }
    let total = secs.floor().min(359_999.0) as u64;
    let mins = total / 60;
    let rem = total % 60;
    format!("{mins}:{rem:02}")
}

fn seek_value_text(elapsed: &str, duration: &str) -> String {
    format!("{elapsed} of {duration}")
}

fn percent_value_text(percent: f64) -> String {
    format!("{percent:.0}%")
}

const fn repeat_label(mode: RepeatMode) -> &'static str {
    match mode {
        RepeatMode::Off => "Repeat: Off",
        RepeatMode::All => "Repeat: All",
        RepeatMode::One => "Repeat: One",
    }
}

const PLAY_WORDS: [&str; 2] = ["Play", "Pause"];
const REPEAT_WORDS: [&str; 3] = [
    repeat_label(RepeatMode::Off),
    repeat_label(RepeatMode::All),
    repeat_label(RepeatMode::One),
];
const VOLUME_WIDTH: i32 = 140;

// Uses an hhomogeneous Stack so changing labels never shifts sibling buttons.
fn steady_button(
    words: &[&str],
    action: ActionId,
    css: &str,
    tooltip: &str,
) -> (gtk4::Button, gtk4::Stack) {
    let stack = gtk4::Stack::new();
    stack.set_hhomogeneous(true);
    for word in words {
        stack.add_named(&gtk4::Label::new(Some(word)), Some(word));
    }
    let button = gtk4::Button::new();
    button.set_child(Some(&stack));
    button.set_action_name(Some(detailed_name(action)));
    button.set_tooltip_text(Some(tooltip));
    button.add_css_class(css);
    if let Some(first) = words.first() {
        show_word(&button, &stack, first);
    }
    (button, stack)
}

fn show_word(button: &gtk4::Button, stack: &gtk4::Stack, word: &str) {
    if stack.visible_child_name().as_deref() != Some(word) {
        stack.set_visible_child_name(word);
        button.update_property(&[gtk4::accessible::Property::Label(word)]);
    }
}

impl ControlsView {
    #[must_use]
    pub fn new() -> Self {
        let root = gtk4::Box::new(gtk4::Orientation::Vertical, 8);
        root.add_css_class("controls-dock");

        let seek_row = gtk4::Box::new(gtk4::Orientation::Horizontal, 10);
        let elapsed_label = gtk4::Label::new(Some("0:00"));
        elapsed_label.add_css_class("clock-label");
        elapsed_label.set_width_chars(5);
        elapsed_label.set_xalign(1.0);

        let seek_adj = gtk4::Adjustment::new(0.0, 0.0, 1.0, 1.0, 10.0, 0.0);
        let seek_scale = gtk4::Scale::new(gtk4::Orientation::Horizontal, Some(&seek_adj));
        seek_scale.set_hexpand(true);
        seek_scale.set_draw_value(false);
        seek_scale.set_sensitive(false);
        seek_scale.set_accessible_role(gtk4::AccessibleRole::Slider);
        seek_scale.update_property(&[
            gtk4::accessible::Property::Label("Playback position"),
            gtk4::accessible::Property::ValueText("0:00 of 0:00"),
        ]);
        let seek_handler = seek_scale.connect_value_changed(|scale| {
            let _ = scale.activate_action(
                detailed_name(ActionId::SeekSeconds),
                Some(&scale.value().to_variant()),
            );
        });

        let duration_label = gtk4::Label::new(Some("0:00"));
        duration_label.add_css_class("clock-label");
        duration_label.set_width_chars(5);
        duration_label.set_xalign(0.0);

        seek_row.append(&elapsed_label);
        seek_row.append(&seek_scale);
        seek_row.append(&duration_label);

        let main_row = gtk4::Box::new(gtk4::Orientation::Horizontal, 12);

        let transport_box = gtk4::Box::new(gtk4::Orientation::Horizontal, 6);
        let prev_btn = gtk4::Button::with_label("Prev");
        prev_btn.set_action_name(Some(detailed_name(ActionId::Previous)));
        prev_btn.set_tooltip_text(Some("Previous track (P)"));
        prev_btn.add_css_class("transport-btn");

        let (play_pause_btn, play_pause_words) = steady_button(
            &PLAY_WORDS,
            ActionId::TogglePlayPause,
            "primary-btn",
            "Play or pause (Space)",
        );

        let stop_btn = gtk4::Button::with_label("Stop");
        stop_btn.set_action_name(Some(detailed_name(ActionId::Stop)));
        stop_btn.set_tooltip_text(Some("Stop (S)"));
        stop_btn.add_css_class("transport-btn");

        let next_btn = gtk4::Button::with_label("Next");
        next_btn.set_action_name(Some(detailed_name(ActionId::Next)));
        next_btn.set_tooltip_text(Some("Next track (N)"));
        next_btn.add_css_class("transport-btn");

        let (repeat_btn, repeat_words) = steady_button(
            &REPEAT_WORDS,
            ActionId::CycleRepeat,
            "subtle-btn",
            "Cycle repeat mode (R)",
        );

        transport_box.append(&prev_btn);
        transport_box.append(&play_pause_btn);
        transport_box.append(&stop_btn);
        transport_box.append(&next_btn);
        transport_box.append(&repeat_btn);

        let spacer = gtk4::Box::new(gtk4::Orientation::Horizontal, 0);
        spacer.set_hexpand(true);

        let vol_box = gtk4::Box::new(gtk4::Orientation::Horizontal, 6);
        let vol_caption = gtk4::Label::new(Some("Volume"));
        vol_caption.add_css_class("control-label");
        let vol_adj = gtk4::Adjustment::new(1.0, 0.0, 1.0, 0.05, 0.1, 0.0);
        let volume_scale = gtk4::Scale::new(gtk4::Orientation::Horizontal, Some(&vol_adj));
        volume_scale.set_width_request(VOLUME_WIDTH);
        volume_scale.set_draw_value(false);
        volume_scale.set_accessible_role(gtk4::AccessibleRole::Slider);
        volume_scale.update_property(&[
            gtk4::accessible::Property::Label("Volume"),
            gtk4::accessible::Property::ValueText("100%"),
        ]);
        let volume_handler = volume_scale.connect_value_changed(|scale| {
            let _ = scale.activate_action(
                detailed_name(ActionId::SetVolume),
                Some(&scale.value().to_variant()),
            );
        });
        let volume_value_label = gtk4::Label::new(Some("100%"));
        volume_value_label.add_css_class("value-readout");
        volume_value_label.set_width_chars(4);
        volume_value_label.set_xalign(1.0);
        vol_box.append(&vol_caption);
        vol_box.append(&volume_scale);
        vol_box.append(&volume_value_label);

        let stereo_caption = gtk4::Label::new(Some("Stereo separation"));
        stereo_caption.add_css_class("control-label");
        stereo_caption.set_xalign(0.0);
        stereo_caption.set_hexpand(true);
        let stereo_adj = gtk4::Adjustment::new(
            STEREO_SEPARATION_NEUTRAL,
            STEREO_SEPARATION_LEAST,
            STEREO_SEPARATION_MOST,
            STEREO_STEP_INCREMENT,
            STEREO_PAGE_INCREMENT,
            0.0,
        );
        let stereo_scale = gtk4::Scale::new(gtk4::Orientation::Horizontal, Some(&stereo_adj));
        stereo_scale.set_hexpand(true);
        stereo_scale.set_digits(0);
        stereo_scale.set_draw_value(false);
        stereo_scale.set_focusable(true);
        stereo_scale.set_can_focus(true);
        stereo_scale.set_accessible_role(gtk4::AccessibleRole::Slider);
        stereo_scale.update_property(&[
            gtk4::accessible::Property::Label("Stereo separation"),
            gtk4::accessible::Property::ValueText("100%"),
        ]);
        let stereo_handler = stereo_scale.connect_value_changed(|scale| {
            let _ = scale.activate_action(
                detailed_name(ActionId::SetStereoSeparation),
                Some(&scale.value().to_variant()),
            );
        });
        let stereo_value_label = gtk4::Label::new(Some("100%"));
        stereo_value_label.add_css_class("value-readout");
        stereo_value_label.set_width_chars(4);
        stereo_value_label.set_xalign(1.0);
        let stereo_head = gtk4::Box::new(gtk4::Orientation::Horizontal, 6);
        stereo_head.append(&stereo_caption);
        stereo_head.append(&stereo_value_label);

        main_row.append(&transport_box);
        main_row.append(&spacer);
        main_row.append(&vol_box);

        let interpolation = interpolation_choice();
        let mod_filter = mod_filter_choice();
        let play_as = play_as_choice();
        let sound = gtk4::Box::new(gtk4::Orientation::Vertical, 4);
        sound.add_css_class("sound-panel");
        sound.append(&stereo_head);
        sound.append(&stereo_scale);
        sound.append(interpolation.widget());
        sound.append(mod_filter.widget());
        sound.append(play_as.widget());

        let status_label = gtk4::Label::new(Some("Output: initializing..."));
        status_label.set_xalign(0.0);
        status_label.add_css_class("footer-status");

        root.append(&seek_row);
        root.append(&main_row);
        root.append(&status_label);

        Self {
            root,
            sound,
            prev_btn,
            play_pause_btn,
            play_pause_words,
            stop_btn,
            next_btn,
            repeat_btn,
            repeat_words,
            elapsed_label,
            seek_scale,
            seek_handler,
            duration_label,
            volume_scale,
            volume_handler,
            volume_value_label,
            stereo_scale,
            stereo_handler,
            stereo_value_label,
            interpolation,
            mod_filter,
            play_as,
            status_label,
        }
    }

    #[must_use]
    pub const fn widget(&self) -> &gtk4::Box {
        &self.root
    }

    #[must_use]
    pub const fn sound_panel(&self) -> &gtk4::Box {
        &self.sound
    }

    #[must_use]
    pub const fn stereo_scale(&self) -> &gtk4::Scale {
        &self.stereo_scale
    }

    #[must_use]
    pub const fn interpolation(&self) -> &ChoiceGroup<InterpolationMode> {
        &self.interpolation
    }

    #[must_use]
    pub const fn mod_filter(&self) -> &ChoiceGroup<ModFilter> {
        &self.mod_filter
    }

    #[must_use]
    pub const fn play_as(&self) -> &ChoiceGroup<PlayAs> {
        &self.play_as
    }

    pub fn render(&self, model: &Model) {
        let has_multiple = model.playlist.entries.len() > 1;
        let output_ok = model.output.is_available();

        self.prev_btn.set_sensitive(has_multiple);
        self.next_btn.set_sensitive(has_multiple);
        show_word(
            &self.repeat_btn,
            &self.repeat_words,
            repeat_label(model.playlist.repeat),
        );

        match &model.loaded {
            LoadedState::Ready(ready) => {
                let is_playing = matches!(ready.play, TransportPlayState::Playing);
                show_word(
                    &self.play_pause_btn,
                    &self.play_pause_words,
                    if is_playing { "Pause" } else { "Play" },
                );
                self.play_pause_btn.set_sensitive(output_ok);
                self.stop_btn.set_sensitive(matches!(
                    ready.play,
                    TransportPlayState::Playing
                        | TransportPlayState::Paused
                        | TransportPlayState::Suspended { .. }
                ));

                let dur = ready.duration_secs.max(0.0);
                let is_ended = matches!(ready.play, TransportPlayState::Ended);
                let pos = if is_ended {
                    dur
                } else {
                    ready.pending_seek_secs.unwrap_or(ready.view.seconds)
                };
                let display_dur = if dur > 0.0 && dur < 1.0 { 1.0 } else { dur };
                let display_pos = if is_ended { display_dur } else { pos };
                let elapsed_text = format_clock(display_pos);
                let duration_text = format_clock(display_dur);
                if self.elapsed_label.text().as_str() != elapsed_text
                    || self.duration_label.text().as_str() != duration_text
                {
                    self.elapsed_label.set_text(&elapsed_text);
                    self.duration_label.set_text(&duration_text);
                    let value_text = seek_value_text(&elapsed_text, &duration_text);
                    self.seek_scale
                        .update_property(&[gtk4::accessible::Property::ValueText(&value_text)]);
                }
                self.seek_scale.set_sensitive(dur > 0.0);
                let upper = dur.max(0.01);
                self.seek_scale.block_signal(&self.seek_handler);
                self.seek_scale.adjustment().set_upper(upper);
                self.seek_scale.set_value(pos.clamp(0.0, upper));
                self.seek_scale.unblock_signal(&self.seek_handler);
            }
            LoadedState::Empty | LoadedState::Loading { .. } | LoadedState::Failed { .. } => {
                show_word(&self.play_pause_btn, &self.play_pause_words, "Play");
                self.play_pause_btn.set_sensitive(false);
                self.stop_btn.set_sensitive(false);
                if self.elapsed_label.text().as_str() != "0:00"
                    || self.duration_label.text().as_str() != "0:00"
                {
                    self.elapsed_label.set_text("0:00");
                    self.duration_label.set_text("0:00");
                    self.seek_scale
                        .update_property(&[gtk4::accessible::Property::ValueText("0:00 of 0:00")]);
                }
                self.seek_scale.set_sensitive(false);
                self.seek_scale.block_signal(&self.seek_handler);
                self.seek_scale.adjustment().set_upper(1.0);
                self.seek_scale.set_value(0.0);
                self.seek_scale.unblock_signal(&self.seek_handler);
            }
        }

        let vol = model.volume.as_f64();
        self.volume_scale.block_signal(&self.volume_handler);
        self.volume_scale.set_value(vol);
        self.volume_scale.unblock_signal(&self.volume_handler);
        let vol_text = percent_value_text(vol * 100.0);
        if self.volume_value_label.text().as_str() != vol_text {
            self.volume_value_label.set_text(&vol_text);
            self.volume_scale
                .update_property(&[gtk4::accessible::Property::ValueText(&vol_text)]);
        }

        let sep = model.stereo_separation.as_f64();
        self.stereo_scale.block_signal(&self.stereo_handler);
        self.stereo_scale.set_value(sep);
        self.stereo_scale.unblock_signal(&self.stereo_handler);
        let sep_text = percent_value_text(sep);
        if self.stereo_value_label.text().as_str() != sep_text {
            self.stereo_value_label.set_text(&sep_text);
            self.stereo_scale
                .update_property(&[gtk4::accessible::Property::ValueText(&sep_text)]);
        }
        self.interpolation.render(model.interpolation);
        self.mod_filter.render(model.mod_filter);
        self.play_as.render(model.play_as);

        let out_summary = match &model.output {
            OutputState::Available {
                sample_rate,
                channels,
            } => format!("Audio: {sample_rate} Hz ({channels} ch)"),
            OutputState::Absent { .. } => {
                String::from("Audio: unavailable (offline inspection mode)")
            }
            OutputState::Lost { .. } => String::from("Audio: device lost (retry to resume)"),
        };
        let bus_summary = match &model.bus {
            lighttracker_app::DesktopBusState::Connected => "Desktop media controls: connected",
            lighttracker_app::DesktopBusState::Unavailable { .. } => {
                "Desktop media controls: unavailable (local controls active)"
            }
        };
        self.status_label
            .set_text(&format!("{out_summary}  ·  {bus_summary}"));
    }
}

impl Default for ControlsView {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slider_value_text_formats_clock_and_percentages() {
        assert_eq!(seek_value_text("1:23", "3:45"), "1:23 of 3:45");
        assert_eq!(percent_value_text(100.0), "100%");
        assert_eq!(percent_value_text(0.0), "0%");
    }
}
