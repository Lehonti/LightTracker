use lighttracker_engine::{MOD_FILTERS, ModFilter};

use crate::actions::ActionId;
use crate::choice_group::{ChoiceGroup, ChoiceGroupSpec};

#[must_use]
pub(crate) const fn mod_filter_words(model: ModFilter) -> &'static str {
    match model {
        ModFilter::Off => "Off",
        ModFilter::A500 => "A500",
        ModFilter::A1200 => "A1200",
    }
}

const MOD_FILTER_HINT: &str = "Hardware low-pass and LED filter stage, on MOD files only.";

#[must_use]
pub(crate) fn mod_filter_choice() -> ChoiceGroup<ModFilter> {
    let spec = ChoiceGroupSpec {
        caption: "MOD filter",
        spacing: 3,
        homogeneous: true,
        action: ActionId::SetModFilter,
        hint: Some(MOD_FILTER_HINT),
    };
    ChoiceGroup::new(
        &spec,
        &MOD_FILTERS,
        mod_filter_words,
        |model| format!("{} (F cycles)", mod_filter_words(model)),
        ModFilter::name,
    )
}
