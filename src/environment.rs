//! The variables that tell programs which desktop they run in.

use std::{collections::HashMap, env};

use runome_settings_daemon::{Settings, settings::settings_file};
use tracing::warn;

pub type Variables = HashMap<String, String>;

const DESKTOP_VARIABLES: [(&str, &str); 3] = [
    ("XDG_CURRENT_DESKTOP", "RUNOME:GNOME"),
    ("XDG_SESSION_DESKTOP", "runome"),
    ("XDG_SESSION_TYPE", "wayland"),
];

/// Variables of the login that services started later need as well.
const LOGIN_VARIABLES: [&str; 8] = [
    "PATH",
    "LANG",
    "XDG_CONFIG_DIRS",
    "XDG_DATA_DIRS",
    "XDG_SEAT",
    "XDG_SESSION_CLASS",
    "XDG_SESSION_ID",
    "XDG_VTNR",
];

/// Variables that only make sense while the desktop runs.
pub const DISPLAY_VARIABLES: [&str; 3] = ["WAYLAND_DISPLAY", "DISPLAY", "XAUTHORITY"];

/// Variables for the way dates, numbers and units are written.
const FORMAT_VARIABLES: [&str; 5] = ["LC_TIME", "LC_NUMERIC", "LC_MONETARY", "LC_MEASUREMENT", "LC_PAPER"];

/// Returns the languages that the user chose instead of those of the computer.
fn language_variables(settings: &Settings) -> Variables {
    let mut variables = Variables::new();
    if !settings.language.is_empty() {
        variables.insert("LANG".to_owned(), settings.language.clone());
    }
    if !settings.formats.is_empty() {
        let formats = FORMAT_VARIABLES.map(|name| (name.to_owned(), settings.formats.clone()));
        variables.extend(formats);
    }
    variables
}

/// Reads the settings of the user, or uses the usual ones, because a login must not fail for them.
fn settings() -> Settings {
    let read = settings_file().and_then(|file| Settings::load(&file));
    read.unwrap_or_else(|error| {
        warn!(%error, "The language of the user is not known");
        Settings::default()
    })
}

/// Returns what programs of this session need to know from the start.
pub fn session_variables() -> Variables {
    let login = LOGIN_VARIABLES
        .iter()
        .filter_map(|name| Some(((*name).to_owned(), env::var(name).ok()?)));
    let desktop = DESKTOP_VARIABLES
        .iter()
        .map(|(name, value)| ((*name).to_owned(), (*value).to_owned()));
    login.chain(desktop).chain(language_variables(&settings())).collect()
}

/// Returns whether a name can be used for a variable.
pub fn is_valid_name(name: &str) -> bool {
    let is_allowed = |character: char| character.is_ascii_alphanumeric() || character == '_';
    !name.is_empty() && !name.starts_with(|first: char| first.is_ascii_digit()) && name.chars().all(is_allowed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn programs_learn_which_desktop_runs() {
        let variables = session_variables();
        assert_eq!(
            variables.get("XDG_CURRENT_DESKTOP").map(String::as_str),
            Some("RUNOME:GNOME")
        );
    }

    #[test]
    fn the_language_and_the_formats_can_differ() {
        assert!(language_variables(&Settings::default()).is_empty());
        let settings = Settings {
            language: "en_US.UTF-8".to_owned(),
            formats: "de_DE.UTF-8".to_owned(),
            ..Settings::default()
        };
        let variables = language_variables(&settings);
        assert_eq!(variables["LANG"], "en_US.UTF-8");
        assert_eq!(variables["LC_TIME"], "de_DE.UTF-8");
        assert_eq!(variables.len(), 1 + FORMAT_VARIABLES.len());
    }

    #[test]
    fn names_that_would_break_the_environment_are_refused() {
        assert!(is_valid_name("WAYLAND_DISPLAY"));
        for name in ["", "1ST", "A=B", "WITH SPACE", "LINE\n"] {
            assert!(!is_valid_name(name), "{name:?}");
        }
    }
}
