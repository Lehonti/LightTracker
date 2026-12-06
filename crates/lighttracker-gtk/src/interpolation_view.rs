use lighttracker_engine::{INTERPOLATION_MODES, InterpolationMode};

use crate::actions::ActionId;
use crate::choice_group::{ChoiceGroup, ChoiceGroupSpec};

#[must_use]
pub(crate) const fn interpolation_words(mode: InterpolationMode) -> (&'static str, &'static str) {
    match mode {
        InterpolationMode::None => ("Nearest", "Zero-order hold, crisp and aliased"),
        InterpolationMode::Linear => ("Linear", "smooth"),
        InterpolationMode::Cubic => ("Cubic", "smoother still"),
    }
}

#[must_use]
pub(crate) fn interpolation_choice() -> ChoiceGroup<InterpolationMode> {
    let spec = ChoiceGroupSpec {
        caption: "Interpolation",
        spacing: 3,
        homogeneous: true,
        action: ActionId::SetInterpolation,
        hint: None,
    };
    ChoiceGroup::new(
        &spec,
        &INTERPOLATION_MODES,
        |mode| interpolation_words(mode).0,
        |mode| {
            let (name, sound) = interpolation_words(mode);
            format!("{name}: {sound} (I cycles)")
        },
        InterpolationMode::name,
    )
}
