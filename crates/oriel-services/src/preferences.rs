use serde::{Deserialize, Serialize};

/// What the user has decided about the app on this computer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Preferences {
    /// The keys that open the search from every application. `None` if the user wants none.
    pub hotkey: Option<String>,
    /// After its window is closed, so that the hotkey and the browsers go on working.
    pub keeps_running: bool,
    /// The user has seen that it does.
    pub knows_it_runs: bool,
}

impl Default for Preferences {
    fn default() -> Self {
        Self {
            hotkey: Some(oriel_platform::DEFAULT_HOTKEY.to_owned()),
            keeps_running: true,
            knows_it_runs: false,
        }
    }
}

pub const FILE: &str = "preferences.json";
