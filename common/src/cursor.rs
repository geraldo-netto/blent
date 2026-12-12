//! How the host presents the pointer on a virtual display (T2129). Platform
//! adapters decide where an overlay exists; this contract carries the choice.
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Scope {
    /// Blent draws the pointer on every output of the session, so crossing
    /// between the tablet and a monitor never switches cursor paths.
    #[default]
    Continuous,
    /// Blent draws the pointer only while it is on the tablet's output.
    Surface,
    /// The display server draws the pointer; Blent adds nothing.
    Native,
}

impl Scope {
    pub const ALL: [Self; 3] = [Self::Continuous, Self::Surface, Self::Native];

    pub fn name(self) -> &'static str {
        match self {
            Self::Continuous => "continuous",
            Self::Surface => "surface",
            Self::Native => "native",
        }
    }

    /// Exact names only; anything else is rejected rather than defaulted.
    pub fn parse(text: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|scope| scope.name() == text)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::FileConfig;

    #[test]
    fn t2129_scope_names_round_trip_and_reject_other_text() {
        assert_eq!(Scope::default(), Scope::Continuous);
        for scope in Scope::ALL {
            assert_eq!(Scope::parse(scope.name()), Some(scope));
        }
        for rejected in ["", "Continuous", "surface ", " native", "unknown", "0", "é"] {
            assert_eq!(Scope::parse(rejected), None, "{rejected:?}");
        }
    }

    #[test]
    fn t2129_saved_scope_uses_the_same_names_and_rejects_unknown_values() {
        assert_eq!(FileConfig::default().cursor_scope, Scope::Continuous);
        for scope in Scope::ALL {
            let text = format!("cursor_scope = \"{}\"\n", scope.name());
            let parsed: FileConfig = toml::from_str(&text).unwrap();
            assert_eq!(parsed.cursor_scope, scope);
            let saved = toml::to_string(&parsed).unwrap();
            assert!(saved.contains(text.trim()), "{saved}");
        }
        for rejected in ["\"Continuous\"", "\"\"", "\"all\"", "1", "true"] {
            let text = format!("cursor_scope = {rejected}\n");
            assert!(toml::from_str::<FileConfig>(&text).is_err(), "{rejected}");
        }
    }

    #[test]
    fn t2129_changing_the_scope_requires_a_display_restart() {
        let saved = FileConfig::default();
        let mut edited = saved.clone();
        assert!(!edited.requires_restart_from(&saved));
        edited.cursor_scope = Scope::Native;
        assert!(edited.requires_restart_from(&saved));
    }
}
