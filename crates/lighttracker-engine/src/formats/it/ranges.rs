use alloc::vec::Vec;

use crate::model::diagnostics::{FilePart, OutOfRangeImpulseValue, ParseWarning};
use crate::model::impulse::ImpulseField;

pub(super) fn ranged<T>(
    field: ImpulseField,
    stated: T,
    what: FilePart,
    warnings: &mut Vec<ParseWarning>,
) -> T
where
    T: Copy + Into<i32> + TryFrom<i32>,
{
    let Ok(value) = OutOfRangeImpulseValue::new(field, stated.into()) else {
        return stated;
    };
    warnings.push(ParseWarning::ImpulseValueOutOfRange { what, value });
    T::try_from(value.played()).unwrap_or(stated)
}
