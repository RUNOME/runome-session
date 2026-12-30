//! The variables that tell programs which desktop they run in.

use std::{collections::HashMap, env};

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

/// Returns what programs of this session need to know from the start.
pub fn session_variables() -> Variables {
    let login = LOGIN_VARIABLES
        .iter()
        .filter_map(|name| Some(((*name).to_owned(), env::var(name).ok()?)));
    let desktop = DESKTOP_VARIABLES
        .iter()
        .map(|(name, value)| ((*name).to_owned(), (*value).to_owned()));
    login.chain(desktop).collect()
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
    fn names_that_would_break_the_environment_are_refused() {
        assert!(is_valid_name("WAYLAND_DISPLAY"));
        for name in ["", "1ST", "A=B", "WITH SPACE", "LINE\n"] {
            assert!(!is_valid_name(name), "{name:?}");
        }
    }
}
