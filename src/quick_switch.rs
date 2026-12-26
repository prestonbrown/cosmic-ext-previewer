// SPDX-License-Identifier: GPL-3.0-only

//! The window's on/off switch for quick preview: the state of the COSMIC
//! shortcut, and what turning it on or off does.

use crate::quick_preview::shortcut::{self, Binding, ShortcutError};
use std::path::PathBuf;

/// The files and the executable the switch works with.
#[derive(Clone, Debug)]
pub struct Setup {
    pub custom: PathBuf,
    pub defaults: Option<PathBuf>,
    pub exe: PathBuf,
}

/// Why the switch did not turn.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Problem {
    /// `key` already does something else; `others` are free keys.
    Taken {
        key: String,
        by: String,
        others: Vec<String>,
    },
    Failed(String),
}

#[derive(Clone, Debug)]
pub struct Switch {
    setup: Setup,
    /// The key that runs quick preview, `None` when it is off.
    pub key: Option<String>,
    pub problem: Option<Problem>,
}

/// Whether this desktop and this kind of install can have the shortcut: a
/// Flatpak must not write the desktop's shortcuts, and an AppImage runs from
/// a mount that is gone once it exits.
pub fn offered(desktop: Option<&str>, flatpak: bool, appimage: bool) -> bool {
    crate::overlay::on_cosmic(desktop) && !flatpak && !appimage
}

/// The switch for this session, when one is offered.
pub fn from_env() -> Option<Switch> {
    let desktop = std::env::var("XDG_CURRENT_DESKTOP").ok();
    let appimage = std::env::var_os("APPIMAGE").is_some_and(|v| !v.is_empty());
    if !offered(
        desktop.as_deref(),
        crate::viewers::office::in_flatpak(),
        appimage,
    ) {
        return None;
    }
    Some(Switch::new(Setup {
        custom: shortcut::custom_path()?,
        defaults: shortcut::defaults_path(),
        exe: std::env::current_exe()
            .and_then(std::fs::canonicalize)
            .ok()?,
    }))
}

impl Switch {
    pub fn new(setup: Setup) -> Self {
        let mut switch = Self {
            setup,
            key: None,
            problem: None,
        };
        switch.refresh();
        switch
    }

    /// Reads the shortcuts file again; the user may edit it in Settings.
    pub fn refresh(&mut self) {
        let read = match std::fs::read_to_string(&self.setup.custom) {
            Ok(text) => shortcut::installed_key(Some(&text)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => {
                self.key = None;
                self.problem = Some(Problem::Failed(e.to_string()));
                return;
            }
        };
        match read {
            Ok(key) => self.key = key,
            Err(e) => {
                self.key = None;
                self.problem = Some(Problem::Failed(e.to_string()));
            }
        }
    }

    pub fn set(&mut self, on: bool) {
        if on {
            self.turn_on(None);
        } else {
            self.problem = shortcut::turn_off(&self.setup.custom).err().map(problem);
            self.refresh();
        }
    }

    /// Turns quick preview on with another key than the default.
    pub fn use_key(&mut self, key: &str) {
        match Binding::parse(key) {
            Ok(key) => self.turn_on(Some(&key)),
            Err(e) => self.problem = Some(Problem::Failed(e.to_string())),
        }
    }

    fn turn_on(&mut self, key: Option<&Binding>) {
        let Setup {
            custom,
            defaults,
            exe,
        } = &self.setup;
        self.problem = shortcut::turn_on(custom, defaults.as_deref(), exe, key)
            .err()
            .map(problem);
        // A problem found while reading must not replace the one from turning.
        let turned = self.problem.clone();
        self.refresh();
        self.problem = turned.or(self.problem.take());
    }
}

fn problem(error: shortcut::Failure) -> Problem {
    match error {
        shortcut::Failure::Refused(ShortcutError::Conflict {
            key,
            action,
            suggestions,
            ..
        }) => Problem::Taken {
            key,
            by: holder(&action),
            others: suggestions,
        },
        other => Problem::Failed(other.to_string()),
    }
}

/// A name for what a raw shortcut action does.
fn holder(action: &str) -> String {
    if let Some(command) = shortcut::spawn_command(action) {
        return shortcut::program_name(&command);
    }
    let inner = action
        .strip_prefix("System(")
        .and_then(|a| a.strip_suffix(')'))
        .unwrap_or(action);
    let name = inner.split('(').next().unwrap_or(inner);
    if name == "Disable" {
        return "a disabled shortcut".to_string();
    }
    let mut words = String::new();
    for c in name.chars() {
        if c.is_uppercase() && !words.is_empty() {
            words.push(' ');
            words.extend(c.to_lowercase());
        } else {
            words.push(c);
        }
    }
    words
}

#[cfg(test)]
mod tests {
    use super::*;

    fn setup(dir: &std::path::Path, defaults: &str) -> Setup {
        let path = dir.join("defaults");
        std::fs::write(&path, defaults).unwrap();
        Setup {
            custom: dir.join("cosmic/custom"),
            defaults: Some(path),
            exe: PathBuf::from("/usr/bin/cosmic-ext-previewer"),
        }
    }

    #[test]
    fn offered_only_on_cosmic_outside_a_flatpak_or_appimage() {
        assert!(offered(Some("COSMIC"), false, false));
        assert!(offered(Some("pop:cosmic"), false, false));
        assert!(!offered(Some("GNOME"), false, false));
        assert!(!offered(None, false, false));
        assert!(!offered(Some("COSMIC"), true, false));
        assert!(!offered(Some("COSMIC"), false, true));
    }

    #[test]
    fn the_switch_turns_on_and_off_and_follows_the_file() {
        let dir = tempfile::tempdir().unwrap();
        let mut switch = Switch::new(setup(dir.path(), "{}"));
        assert_eq!(switch.key, None);

        switch.set(true);
        assert_eq!(switch.key.as_deref(), Some("Alt+Space"));
        assert_eq!(switch.problem, None);
        let written = std::fs::read_to_string(dir.path().join("cosmic/custom")).unwrap();
        assert!(
            written.contains(r#"Spawn("/usr/bin/cosmic-ext-previewer --quick-preview")"#),
            "{written}"
        );

        // Moved by another program.
        std::fs::write(
            dir.path().join("cosmic/custom"),
            written.replace("[Alt]", "[Super]"),
        )
        .unwrap();
        switch.refresh();
        assert_eq!(switch.key.as_deref(), Some("Super+Space"));

        switch.set(false);
        assert_eq!(switch.key, None);
        let written = std::fs::read_to_string(dir.path().join("cosmic/custom")).unwrap();
        assert!(!written.contains("--quick-preview"), "{written}");
    }

    #[test]
    fn a_taken_key_changes_nothing_and_offers_others() {
        let dir = tempfile::tempdir().unwrap();
        let defaults = r#"{ (modifiers: [Alt], key: "space"): System(Launcher) }"#;
        let mut switch = Switch::new(setup(dir.path(), defaults));
        switch.set(true);
        assert_eq!(switch.key, None);
        assert_eq!(
            switch.problem,
            Some(Problem::Taken {
                key: "Alt+Space".into(),
                by: "Launcher".into(),
                others: vec!["Super+Shift+Space".into(), "Ctrl+Alt+Space".into()],
            })
        );
        assert!(!dir.path().join("cosmic/custom").exists());

        switch.use_key("Ctrl+Alt+Space");
        assert_eq!(switch.key.as_deref(), Some("Ctrl+Alt+Space"));
        assert_eq!(switch.problem, None);
    }

    #[test]
    fn an_unreadable_shortcuts_file_is_off_and_left_alone() {
        let dir = tempfile::tempdir().unwrap();
        let s = setup(dir.path(), "{}");
        std::fs::create_dir_all(dir.path().join("cosmic")).unwrap();
        std::fs::write(&s.custom, "not a map").unwrap();
        let mut switch = Switch::new(s.clone());
        assert_eq!(switch.key, None);
        switch.set(true);
        assert!(matches!(switch.problem, Some(Problem::Failed(_))));
        assert_eq!(std::fs::read_to_string(&s.custom).unwrap(), "not a map");
    }

    #[test]
    fn what_holds_a_key_is_named() {
        assert_eq!(holder(r#"Spawn("/usr/bin/rofi -show run")"#), "rofi");
        assert_eq!(holder("System(WindowSwitcher)"), "Window switcher");
        assert_eq!(holder("Close"), "Close");
        assert_eq!(holder("Focus(Left)"), "Focus");
        assert_eq!(holder("Disable"), "a disabled shortcut");
    }
}
