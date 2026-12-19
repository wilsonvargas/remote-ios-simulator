//! What the app remembers between runs. Passwords are never saved.

use std::{fs, path::PathBuf};

use serde::{Deserialize, Serialize};

use crate::ssh::Login;

const MAX_RECENT: usize = 5;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Recent {
    pub host: String,
    pub port: u16,
    pub user: String,
}

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// The Macs used before, starting with the last one.
    pub recent: Vec<Recent>,
    #[serde(skip)]
    path: Option<PathBuf>,
}

impl Settings {
    pub fn load(path: Option<PathBuf>) -> Self {
        let saved = path.as_ref().and_then(|path| fs::read(path).ok());
        let settings = saved.and_then(|json| serde_json::from_slice(&json).ok());
        Self {
            path,
            ..settings.unwrap_or_default()
        }
    }

    pub fn remember(&mut self, login: &Login) {
        let used = Recent {
            host: login.host.clone(),
            port: login.port,
            user: login.user.clone(),
        };
        self.recent.retain(|recent| *recent != used);
        self.recent.insert(0, used);
        self.recent.truncate(MAX_RECENT);
        self.save();
    }

    pub fn forget(&mut self, index: usize) {
        self.recent.remove(index);
        self.save();
    }

    fn save(&self) {
        let Some(path) = &self.path else { return };
        // Losing this list is not worth interrupting anyone.
        if let Some(folder) = path.parent() {
            let _ = fs::create_dir_all(folder);
        }
        if let Ok(json) = serde_json::to_vec_pretty(self) {
            let _ = fs::write(path, json);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remembers_the_last_macs_without_passwords() {
        let folder = std::env::temp_dir().join(format!("rsim-settings-{}", std::process::id()));
        let path = folder.join("settings.json");
        let login = |host: usize| Login {
            host: format!("mac-{host}"),
            port: 22,
            user: "ana".into(),
            password: "secret".into(),
        };
        let mut settings = Settings::load(Some(path.clone()));
        for host in [1, 2, 3, 4, 5, 6, 3] {
            settings.remember(&login(host));
        }
        settings.forget(1);
        let json = fs::read_to_string(&path).unwrap();
        let hosts: Vec<_> = Settings::load(Some(path))
            .recent
            .into_iter()
            .map(|recent| recent.host)
            .collect();
        fs::remove_dir_all(folder).unwrap();
        assert_eq!(hosts, ["mac-3", "mac-5", "mac-4", "mac-2"]);
        assert!(!json.contains("secret"));
    }
}
