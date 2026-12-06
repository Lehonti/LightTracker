use lighttracker_engine::{CellWords, Module, song_title};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NamedInstrument {
    pub number: String,
    pub name: String,
    /// Non-blank sample names that differ from `name`.
    pub samples: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SongText {
    /// Module title, or `file` when blank.
    pub title: String,
    pub origin: String,
    pub message: Vec<String>,
    /// Truncated after the last slot with a non-blank instrument or sample name.
    pub instruments: Vec<NamedInstrument>,
    pub notes: Vec<String>,
}

// Reuses engine's song_title whitespace rule.
fn trimmed(text: &str) -> &str {
    song_title(text, "")
}

impl SongText {
    #[must_use]
    pub fn of(module: &Module, words: &CellWords, notes: Vec<String>, file: &str) -> Self {
        let mut instruments: Vec<NamedInstrument> = module
            .instruments()
            .iter()
            .enumerate()
            .map(|(index, instrument)| {
                let place = index.saturating_add(1);
                NamedInstrument {
                    number: words
                        .instruments()
                        .get(place)
                        .map_or_else(|| place.to_string(), ToString::to_string),
                    name: instrument.name().to_owned(),
                    samples: instrument
                        .samples()
                        .iter()
                        .map(|sample| sample.name())
                        .filter(|name| !trimmed(name).is_empty() && *name != instrument.name())
                        .map(ToOwned::to_owned)
                        .collect(),
                }
            })
            .collect();
        let named = instruments
            .iter()
            .rposition(|instrument| {
                !trimmed(&instrument.name).is_empty() || !instrument.samples.is_empty()
            })
            .map_or(0, |last| last.saturating_add(1));
        instruments.truncate(named);
        let format = module.format().tracker_name();
        let tracker = trimmed(module.tracker());
        let origin = if tracker.is_empty() || tracker == format {
            format!("{format} module")
        } else {
            format!("{format} module, saved by {tracker}")
        };
        Self {
            title: song_title(module.title(), file).to_owned(),
            origin,
            message: module
                .message()
                .map(|lines| lines.iter().map(ToString::to_string).collect())
                .unwrap_or_default(),
            instruments,
            notes,
        }
    }
}

fn is_reserved_device_stem(stem: &str) -> bool {
    let head = stem.split('.').next().unwrap_or(stem).trim_end_matches(' ');
    let upper = head.to_ascii_uppercase();
    matches!(upper.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || upper
            .strip_prefix("COM")
            .or_else(|| upper.strip_prefix("LPT"))
            .is_some_and(|rest| {
                let mut cs = rest.chars();
                matches!(
                    (cs.next(), cs.next()),
                    (Some('0'..='9' | '\u{00b9}' | '\u{00b2}' | '\u{00b3}'), None)
                )
            })
}

fn truncate_utf8_bytes(s: &str, max_bytes: usize) -> &str {
    s.get(..s.floor_char_boundary(max_bytes)).unwrap_or("")
}

pub(crate) fn sanitize_suggested_stem(raw_stem: &str, max_bytes: usize) -> &str {
    let trimmed = raw_stem.trim_end_matches(['.', ' ']);
    let bounded = truncate_utf8_bytes(trimmed, max_bytes).trim_end_matches(['.', ' ']);
    if bounded.is_empty() || is_reserved_device_stem(bounded) {
        "module"
    } else {
        bounded
    }
}
