use async_channel::Sender;
use gio::prelude::ActionMapExt;
use glib::{Variant, VariantTy};
use gtk4::gdk;
use gtk4::prelude::GtkApplicationExt;
use lighttracker_app::{EntryId, Message, RepeatMode};
use lighttracker_encoders::ExportFormat;
use lighttracker_engine::{INTERPOLATION_MODES, MOD_FILTERS, PLAY_AS};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ActionId {
    OpenFiles,
    OpenFolder,
    ChooseTrack,
    CueTrack,
    RemoveTrack,
    ClearPlaylist,
    Play,
    Pause,
    TogglePlayPause,
    Stop,
    Next,
    Previous,
    NextSubsong,
    PreviousSubsong,
    ToggleSongText,
    CloseSongText,
    SeekSeconds,
    SeekBySeconds,
    SeekOrderRow,
    PreviousOrder,
    NextOrder,
    OrdersEarlier,
    OrdersLater,
    ToggleChannelMute,
    CycleRepeat,
    SetRepeat,
    SetVolume,
    SetStereoSeparation,
    CycleInterpolation,
    SetInterpolation,
    CycleModFilter,
    SetModFilter,
    CyclePlayAs,
    SetPlayAs,
    SetExportFormat,
    Export,
    CancelExport,
    DismissExport,
    RetryOutput,
    DismissNotice,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ActionSpec {
    pub id: ActionId,
    pub name: &'static str,
    pub detailed_name: &'static str,
    param_signature: Option<&'static str>,
    accels: &'static [&'static str],
}

macro_rules! spec {
    ($id:expr, $name:literal, $param:expr, $accels:expr) => {
        ActionSpec {
            id: $id,
            name: $name,
            detailed_name: concat!("win.", $name),
            param_signature: $param,
            accels: $accels,
        }
    };
}

#[must_use]
const fn spec_of(id: ActionId) -> ActionSpec {
    match id {
        ActionId::OpenFiles => spec!(id, "open-files", None, &["<Primary>o"]),
        ActionId::OpenFolder => spec!(id, "open-folder", None, &["<Primary><Shift>o"]),
        ActionId::ChooseTrack => spec!(id, "choose-track", Some("t"), &[]),
        ActionId::CueTrack => spec!(id, "cue-track", Some("t"), &[]),
        ActionId::RemoveTrack => spec!(id, "remove-track", Some("t"), &[]),
        ActionId::ClearPlaylist => spec!(id, "clear-playlist", None, &[]),
        ActionId::Play => spec!(id, "play", None, &[]),
        ActionId::Pause => spec!(id, "pause", None, &[]),
        ActionId::TogglePlayPause => spec!(id, "toggle-play-pause", None, &["space"]),
        ActionId::Stop => spec!(id, "stop", None, &["s"]),
        ActionId::Next => spec!(id, "next", None, &["n"]),
        ActionId::Previous => spec!(id, "previous", None, &["p"]),
        ActionId::NextSubsong => spec!(id, "next-subsong", None, &["period"]),
        ActionId::PreviousSubsong => spec!(id, "previous-subsong", None, &["comma"]),
        ActionId::ToggleSongText => spec!(id, "toggle-song-text", None, &["t"]),
        ActionId::CloseSongText => spec!(id, "close-song-text", None, &[]),
        ActionId::SeekSeconds => spec!(id, "seek-seconds", Some("d"), &[]),
        ActionId::SeekBySeconds => spec!(id, "seek-by-seconds", Some("d"), &[]),
        ActionId::SeekOrderRow => spec!(id, "seek-order-row", Some("(uu)"), &[]),
        // Handled in `window.rs` key handler so focused sliders/lists keep arrow keys.
        ActionId::PreviousOrder => spec!(id, "previous-order", None, &[]),
        ActionId::NextOrder => spec!(id, "next-order", None, &[]),
        // Handled locally by the order strip; not dispatched to `app::Message`.
        ActionId::OrdersEarlier => spec!(id, "orders-earlier", None, &[]),
        ActionId::OrdersLater => spec!(id, "orders-later", None, &[]),
        ActionId::ToggleChannelMute => spec!(id, "toggle-channel-mute", Some("u"), &[]),
        ActionId::CycleRepeat => spec!(id, "cycle-repeat", None, &["r"]),
        ActionId::SetRepeat => spec!(id, "set-repeat", Some("s"), &[]),
        ActionId::SetVolume => spec!(id, "set-volume", Some("d"), &[]),
        ActionId::SetStereoSeparation => spec!(id, "set-stereo-separation", Some("d"), &[]),
        ActionId::CycleInterpolation => spec!(id, "cycle-interpolation", None, &["i"]),
        ActionId::SetInterpolation => spec!(id, "set-interpolation", Some("s"), &[]),
        ActionId::CycleModFilter => spec!(id, "cycle-mod-filter", None, &["f"]),
        ActionId::SetModFilter => spec!(id, "set-mod-filter", Some("s"), &[]),
        ActionId::CyclePlayAs => spec!(id, "cycle-play-as", None, &["c"]),
        ActionId::SetPlayAs => spec!(id, "set-play-as", Some("s"), &[]),
        ActionId::SetExportFormat => spec!(id, "set-export-format", Some("s"), &[]),
        ActionId::Export => spec!(id, "export", None, &["<Primary>e"]),
        ActionId::CancelExport => spec!(id, "cancel-export", None, &["Escape"]),
        ActionId::DismissExport => spec!(id, "dismiss-export", None, &[]),
        ActionId::RetryOutput => spec!(id, "retry-output", None, &[]),
        ActionId::DismissNotice => spec!(id, "dismiss-notice", None, &[]),
    }
}

pub const ACTION_SPECS: &[ActionSpec] = &[
    spec_of(ActionId::OpenFiles),
    spec_of(ActionId::OpenFolder),
    spec_of(ActionId::ChooseTrack),
    spec_of(ActionId::CueTrack),
    spec_of(ActionId::RemoveTrack),
    spec_of(ActionId::ClearPlaylist),
    spec_of(ActionId::Play),
    spec_of(ActionId::Pause),
    spec_of(ActionId::TogglePlayPause),
    spec_of(ActionId::Stop),
    spec_of(ActionId::Next),
    spec_of(ActionId::Previous),
    spec_of(ActionId::NextSubsong),
    spec_of(ActionId::PreviousSubsong),
    spec_of(ActionId::ToggleSongText),
    spec_of(ActionId::CloseSongText),
    spec_of(ActionId::SeekSeconds),
    spec_of(ActionId::SeekBySeconds),
    spec_of(ActionId::SeekOrderRow),
    spec_of(ActionId::PreviousOrder),
    spec_of(ActionId::NextOrder),
    spec_of(ActionId::OrdersEarlier),
    spec_of(ActionId::OrdersLater),
    spec_of(ActionId::ToggleChannelMute),
    spec_of(ActionId::CycleRepeat),
    spec_of(ActionId::SetRepeat),
    spec_of(ActionId::SetVolume),
    spec_of(ActionId::SetStereoSeparation),
    spec_of(ActionId::CycleInterpolation),
    spec_of(ActionId::SetInterpolation),
    spec_of(ActionId::CycleModFilter),
    spec_of(ActionId::SetModFilter),
    spec_of(ActionId::CyclePlayAs),
    spec_of(ActionId::SetPlayAs),
    spec_of(ActionId::SetExportFormat),
    spec_of(ActionId::Export),
    spec_of(ActionId::CancelExport),
    spec_of(ActionId::DismissExport),
    spec_of(ActionId::RetryOutput),
    spec_of(ActionId::DismissNotice),
];

pub(crate) const ORDER_STEP_KEYS: [(gdk::Key, &str, ActionId); 2] = [
    (gdk::Key::Left, "\u{2190}", ActionId::PreviousOrder),
    (gdk::Key::Right, "\u{2192}", ActionId::NextOrder),
];

/// Display labels (e.g. `"Ctrl+O"`, `"←"`) for `id`'s shortcuts.
#[must_use]
pub fn key_labels(id: ActionId) -> Vec<String> {
    let accels = spec_of(id)
        .accels
        .iter()
        .filter_map(|&accel| gtk4::accelerator_parse(accel))
        .map(|(key, mods)| gtk4::accelerator_get_label(key, mods).to_string());
    let steps = ORDER_STEP_KEYS
        .into_iter()
        .filter(|&(_, _, action)| action == id)
        .map(|(_, arrow, _)| String::from(arrow));
    accels.chain(steps).collect()
}

#[must_use]
pub(crate) const fn action_name(id: ActionId) -> &'static str {
    spec_of(id).name
}

/// Window-prefixed action name (e.g. `"win.play"`).
#[must_use]
pub const fn detailed_name(id: ActionId) -> &'static str {
    spec_of(id).detailed_name
}

#[must_use]
fn decode_action_message(id: ActionId, param: Option<&Variant>) -> Option<Message> {
    match id {
        ActionId::OpenFiles => Some(Message::OpenFilesRequested),
        ActionId::OpenFolder => Some(Message::OpenFolderRequested),
        ActionId::ChooseTrack => param?
            .get::<u64>()
            .map(|v| Message::TrackChosen(EntryId::new(v))),
        ActionId::CueTrack => param?
            .get::<u64>()
            .map(|v| Message::TrackCued(EntryId::new(v))),
        ActionId::RemoveTrack => param?
            .get::<u64>()
            .map(|v| Message::TrackRemoved(EntryId::new(v))),
        ActionId::ClearPlaylist => Some(Message::PlaylistCleared),
        ActionId::Play => Some(Message::PlayRequested),
        ActionId::Pause => Some(Message::PauseRequested),
        ActionId::TogglePlayPause => Some(Message::PlayPauseToggled),
        ActionId::Stop => Some(Message::StopRequested),
        ActionId::Next => Some(Message::NextRequested),
        ActionId::Previous => Some(Message::PreviousRequested),
        ActionId::NextSubsong => Some(Message::NextSubsongRequested),
        ActionId::PreviousSubsong => Some(Message::PreviousSubsongRequested),
        ActionId::ToggleSongText => Some(Message::SongTextToggled),
        ActionId::CloseSongText => Some(Message::SongTextClosed),
        ActionId::SeekSeconds => param?.get::<f64>().map(Message::SeekToSecondsRequested),
        ActionId::SeekBySeconds => param?.get::<f64>().map(Message::SeekBySecondsRequested),
        ActionId::SeekOrderRow => {
            let (order, row) = param?.get::<(u32, u32)>()?;
            Some(Message::SeekToOrderRowRequested {
                order: usize::try_from(order).ok()?,
                row: usize::try_from(row).ok()?,
            })
        }
        ActionId::PreviousOrder => Some(Message::PreviousOrderRequested),
        ActionId::NextOrder => Some(Message::NextOrderRequested),
        ActionId::OrdersEarlier | ActionId::OrdersLater => None,
        ActionId::ToggleChannelMute => {
            let ch = param?.get::<u32>()?;
            Some(Message::ChannelMuteToggled(usize::try_from(ch).ok()?))
        }
        ActionId::CycleRepeat => Some(Message::RepeatModeCycled),
        ActionId::SetRepeat => {
            let mode = match param?.get::<String>()?.as_str() {
                "off" => RepeatMode::Off,
                "all" => RepeatMode::All,
                "one" => RepeatMode::One,
                _ => return None,
            };
            Some(Message::RepeatModeSet(mode))
        }
        ActionId::SetVolume => param?.get::<f64>().map(Message::VolumeSet),
        ActionId::SetStereoSeparation => param?.get::<f64>().map(Message::StereoSeparationSet),
        ActionId::CycleInterpolation => Some(Message::InterpolationCycled),
        ActionId::SetInterpolation => {
            let name = param?.get::<String>()?;
            INTERPOLATION_MODES
                .into_iter()
                .find(|mode| mode.name() == name)
                .map(Message::InterpolationSet)
        }
        ActionId::CycleModFilter => Some(Message::ModFilterCycled),
        ActionId::SetModFilter => {
            let name = param?.get::<String>()?;
            MOD_FILTERS
                .into_iter()
                .find(|model| model.name() == name)
                .map(Message::ModFilterSet)
        }
        ActionId::CyclePlayAs => Some(Message::PlayAsCycled),
        ActionId::SetPlayAs => {
            let name = param?.get::<String>()?;
            PLAY_AS
                .into_iter()
                .find(|mode| mode.name() == name)
                .map(Message::PlayAsSet)
        }
        ActionId::SetExportFormat => {
            ExportFormat::from_key(&param?.get::<String>()?).map(Message::ExportFormatChosen)
        }
        ActionId::Export => Some(Message::ExportRequested),
        ActionId::CancelExport => Some(Message::ExportCanceled),
        ActionId::DismissExport => Some(Message::ExportDismissed),
        ActionId::RetryOutput => Some(Message::OutputRetryRequested),
        ActionId::DismissNotice => Some(Message::NoticeDismissed),
    }
}

pub(crate) fn install_window_actions(
    window: &gtk4::ApplicationWindow,
    app: &gtk4::Application,
    tx: &Sender<Message>,
) {
    for spec in ACTION_SPECS {
        let param_ty = spec
            .param_signature
            .and_then(|sig| VariantTy::new(sig).ok());
        let action = gio::SimpleAction::new(spec.name, param_ty);
        let id = spec.id;
        let sender = tx.clone();
        action.connect_activate(move |_, param| {
            if let Some(msg) = decode_action_message(id, param) {
                let _ = sender.try_send(msg);
            }
        });
        window.add_action(&action);
        if !spec.accels.is_empty() {
            app.set_accels_for_action(spec.detailed_name, spec.accels);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use glib::prelude::ToVariant;

    #[test]
    fn action_specs_align_with_spec_of_and_decode_every_variant() {
        for spec in ACTION_SPECS {
            assert_eq!(spec_of(spec.id), *spec);
        }
        assert!(matches!(
            decode_action_message(ActionId::ChooseTrack, Some(&7_u64.to_variant())),
            Some(Message::TrackChosen(id)) if id == EntryId::new(7)
        ));
        assert!(matches!(
            decode_action_message(ActionId::SeekOrderRow, Some(&(2_u32, 16_u32).to_variant())),
            Some(Message::SeekToOrderRowRequested { order: 2, row: 16 })
        ));
        assert!(matches!(
            decode_action_message(ActionId::SetStereoSeparation, Some(&60.0_f64.to_variant())),
            Some(Message::StereoSeparationSet(v)) if v.to_bits() == 60.0_f64.to_bits()
        ));
        assert!(matches!(
            decode_action_message(ActionId::SetRepeat, Some(&"one".to_variant())),
            Some(Message::RepeatModeSet(RepeatMode::One))
        ));
        assert!(decode_action_message(ActionId::SetRepeat, Some(&"bogus".to_variant())).is_none());
        for mode in INTERPOLATION_MODES {
            assert!(matches!(
                decode_action_message(ActionId::SetInterpolation, Some(&mode.name().to_variant())),
                Some(Message::InterpolationSet(decoded)) if decoded == mode
            ));
        }
        assert!(
            decode_action_message(ActionId::SetInterpolation, Some(&"Cubic".to_variant()))
                .is_none()
        );
        assert!(matches!(
            decode_action_message(ActionId::CycleInterpolation, None),
            Some(Message::InterpolationCycled)
        ));
        assert_eq!(spec_of(ActionId::CycleInterpolation).accels, ["i"]);
        for model in MOD_FILTERS {
            assert!(matches!(
                decode_action_message(ActionId::SetModFilter, Some(&model.name().to_variant())),
                Some(Message::ModFilterSet(decoded)) if decoded == model
            ));
        }
        assert!(
            decode_action_message(ActionId::SetModFilter, Some(&"A500".to_variant())).is_none()
        );
        assert!(matches!(
            decode_action_message(ActionId::CycleModFilter, None),
            Some(Message::ModFilterCycled)
        ));
        assert_eq!(spec_of(ActionId::CycleModFilter).accels, ["f"]);
        for mode in PLAY_AS {
            assert!(matches!(
                decode_action_message(ActionId::SetPlayAs, Some(&mode.name().to_variant())),
                Some(Message::PlayAsSet(decoded)) if decoded == mode
            ));
        }
        assert!(
            decode_action_message(ActionId::SetPlayAs, Some(&"OpenMPT".to_variant())).is_none()
        );
        assert!(matches!(
            decode_action_message(ActionId::CyclePlayAs, None),
            Some(Message::PlayAsCycled)
        ));
        assert_eq!(spec_of(ActionId::CyclePlayAs).accels, ["c"]);
        assert_eq!(spec_of(ActionId::PreviousSubsong).accels, ["comma"]);
        assert_eq!(spec_of(ActionId::NextSubsong).accels, ["period"]);
        assert_eq!(spec_of(ActionId::ToggleSongText).accels, ["t"]);
        assert!(matches!(
            decode_action_message(ActionId::CloseSongText, None),
            Some(Message::SongTextClosed)
        ));
        assert!(matches!(
            decode_action_message(ActionId::NextSubsong, None),
            Some(Message::NextSubsongRequested)
        ));
    }
}
