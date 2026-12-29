//! What the client and the agent agree on about the projects that are built on the Mac.

use std::collections::BTreeMap;

/// The files of a project, with `/` in their paths, and something that changes with each content.
pub type Files = BTreeMap<String, String>;

/// Whether a path stays inside of the folder it is relative to, on any system.
pub fn is_inside(path: &str) -> bool {
    !path.contains(['\0', '\\']) && path.split('/').all(|part| !matches!(part, "" | "." | ".."))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_cannot_leave_the_project() {
        for path in ["a", "lib/main.dart", ".env", "a..b/...c", "Mi año/x y"] {
            assert!(is_inside(path), "{path}");
        }
        for path in [
            "",
            "/etc/passwd",
            "../a",
            "a/../../b",
            "a//b",
            "a/",
            "./a",
            "a\\..\\b",
        ] {
            assert!(!is_inside(path), "{path}");
        }
    }
}
