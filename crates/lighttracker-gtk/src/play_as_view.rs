use lighttracker_engine::{PLAY_AS, PlayAs};

use crate::actions::ActionId;
use crate::choice_group::{ChoiceGroup, ChoiceGroupSpec};

#[must_use]
const fn play_as_words(mode: PlayAs) -> &'static str {
    match mode {
        PlayAs::Tracker => "Tracker",
        PlayAs::Openmpt => "OpenMPT",
    }
}

const PLAY_AS_HINT: &str = "How files are read: each format's tracker, or OpenMPT.";

#[must_use]
pub(crate) fn play_as_choice() -> ChoiceGroup<PlayAs> {
    let spec = ChoiceGroupSpec {
        caption: "Play as",
        spacing: 2,
        homogeneous: false,
        action: ActionId::SetPlayAs,
        hint: Some(PLAY_AS_HINT),
    };
    ChoiceGroup::new(
        &spec,
        &PLAY_AS,
        play_as_words,
        |mode| format!("{} (C cycles)", play_as_words(mode)),
        PlayAs::name,
    )
}
