//! Support copies (O1.3). They carry versions, states, typed codes and identifiers, never a path,
//! raw error text, goal, note content, key or credential.

use crate::error::LaunchError;

/// How the profile root was chosen. Support copies name the class, never the path.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RootClass {
    /// The sibling `data/` folder of the portable bundle.
    Portable,
    /// An absolute `--data-dir`.
    Explicit,
    Unavailable,
}

impl RootClass {
    pub fn for_launch(explicit: bool) -> Self {
        if explicit {
            Self::Explicit
        } else {
            Self::Portable
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Portable => "portable",
            Self::Explicit => "explicit",
            Self::Unavailable => "unavailable",
        }
    }
}

/// A typed code as copied. Anything else, such as text from an unexpected runner, is replaced.
pub fn safe_code(code: &str) -> &str {
    let typed = (1..=64).contains(&code.len())
        && code
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
        && code.as_bytes()[0].is_ascii_lowercase();
    if typed {
        code
    } else {
        "unrecognized"
    }
}

/// A version string as copied: digits, letters and `.+-` only.
pub fn safe_version(version: &str) -> &str {
    let plain = (1..=64).contains(&version.len())
        && version
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'+' | b'-'));
    if plain {
        version
    } else {
        "unrecognized"
    }
}

/// The text that "Copy diagnostics" puts on the clipboard before the window exists. The dialog
/// itself may show the launch message; the copy keeps only the code and the root class.
pub fn launch_summary(error: &LaunchError, root: RootClass, windows_build: Option<&str>) -> String {
    [
        "Apollo Desktop diagnostics".to_string(),
        format!("desktop_version: {}", env!("CARGO_PKG_VERSION")),
        "stage: before_window".to_string(),
        format!("code: {}", safe_code(error.code())),
        format!("profile_root: {}", root.as_str()),
        format!(
            "windows_build: {}",
            windows_build.map_or("unknown", safe_version)
        ),
    ]
    .join("\r\n")
        + "\r\n"
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const CANARY: &str = "APOLLOCANARY7Q";

    #[test]
    fn launch_copy_keeps_the_code_and_drops_paths_and_text() {
        let home = r"C:\Users\Canary APOLLOCANARY7Q";
        let error = LaunchError::typed_with_details(
            "profile_acl_unsafe",
            format!("cannot open {home}\\data: Access is denied. (os error 5) sk-{CANARY}"),
            json!({ "path": format!("{home}\\data"), "raw": format!("Bearer {CANARY}") }),
        );
        let text = launch_summary(&error, RootClass::Explicit, Some("26300.1"));
        assert!(text.contains("code: profile_acl_unsafe"), "{text}");
        assert!(text.contains("profile_root: explicit"), "{text}");
        assert!(text.contains("windows_build: 26300.1"), "{text}");
        for leaked in [
            CANARY,
            "Users",
            "Access is denied",
            "os error",
            "Bearer",
            ":\\",
        ] {
            assert!(!text.contains(leaked), "{leaked} in {text}");
        }
    }

    #[test]
    fn untyped_codes_and_versions_are_replaced() {
        let error = LaunchError::typed(format!(r"C:\{CANARY}"), "x");
        let text = launch_summary(&error, RootClass::Portable, Some("10.0 / C:\\x"));
        assert!(text.contains("code: unrecognized"), "{text}");
        assert!(text.contains("windows_build: unrecognized"), "{text}");
        assert!(!text.contains(CANARY), "{text}");
        assert_eq!(safe_code("profile_locked"), "profile_locked");
        assert_eq!(safe_code("Profile_locked"), "unrecognized");
        assert_eq!(safe_code("_x"), "unrecognized");
        assert_eq!(safe_code(""), "unrecognized");
        assert_eq!(safe_version("1.0.0-dev+3"), "1.0.0-dev+3");
        assert_eq!(safe_version("1.0 beta"), "unrecognized");
    }
}
