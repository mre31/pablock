//! Non-secret UI preferences (theme) stored next to the user's config.

use std::path::PathBuf;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum ThemePref {
    #[default]
    System,
    Light,
    Dark,
}

#[derive(Default, Debug)]
pub struct Prefs {
    pub theme: ThemePref,
}

fn path() -> Option<PathBuf> {
    dirs::config_dir().map(|d| d.join("pablock").join("ui.conf"))
}

impl Prefs {
    pub fn load() -> Self {
        let mut p = Prefs::default();
        if let Some(text) = path().and_then(|p| std::fs::read_to_string(p).ok()) {
            for line in text.lines() {
                if let Some(v) = line.strip_prefix("theme=") {
                    p.theme = match v.trim() {
                        "light" => ThemePref::Light,
                        "dark" => ThemePref::Dark,
                        _ => ThemePref::System,
                    };
                }
            }
        }
        p
    }

    pub fn save(&self) {
        let Some(p) = path() else { return };
        if let Some(dir) = p.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let theme = match self.theme {
            ThemePref::System => "system",
            ThemePref::Light => "light",
            ThemePref::Dark => "dark",
        };
        let _ = std::fs::write(p, format!("theme={theme}\n"));
    }

    pub fn egui_pref(&self) -> egui::ThemePreference {
        match self.theme {
            ThemePref::System => egui::ThemePreference::System,
            ThemePref::Light => egui::ThemePreference::Light,
            ThemePref::Dark => egui::ThemePreference::Dark,
        }
    }
}
