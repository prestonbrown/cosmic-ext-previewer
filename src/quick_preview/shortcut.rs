// SPDX-License-Identifier: GPL-3.0-only

//! `--install-shortcut` / `--remove-shortcut`: add or remove the Alt+Space
//! binding in the user's COSMIC custom shortcuts.
//!
//! The file is a RON map `Binding → Action`, merged over the system
//! `defaults` by cosmic-settings-daemon and edited in Settings (Keyboard →
//! Custom shortcuts). Every entry is carried over as its raw RON text, so
//! actions from a newer COSMIC than this code knows survive an edit.

use std::path::{Path, PathBuf};

pub const SHORTCUTS_ID: &str = "com.system76.CosmicSettings.Shortcuts";
pub const DESCRIPTION: &str = concat!("Quick preview (", crate::bin_name!(), ")");

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Edit {
    Unchanged,
    Write(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ShortcutError {
    /// Alt+Space is already bound to `action` in the `file` (custom or defaults).
    Conflict { file: &'static str, action: String },
    /// The custom shortcuts file is not a RON map.
    Parse(String),
}

impl std::fmt::Display for ShortcutError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Conflict { file, action } => write!(
                f,
                "Alt+Space is already bound to {action} in the {file} shortcuts; \
                 add the shortcut by hand in Settings → Input Devices → Keyboard → \
                 Keyboard shortcuts → Custom shortcuts \
                 with another key"
            ),
            Self::Parse(e) => write!(f, "cannot read the custom shortcuts file: {e}"),
        }
    }
}

/// One `binding: action` pair, both as raw RON text.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Entry {
    key: String,
    value: String,
}

/// The entries of a shortcuts map; empty or missing text is an empty map.
fn entries(text: Option<&str>) -> Result<Vec<Entry>, ShortcutError> {
    use ron::value::RawValue;
    struct Entries;
    impl<'de> serde::de::Visitor<'de> for Entries {
        type Value = Vec<Entry>;
        fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
            f.write_str("a map of shortcuts")
        }
        fn visit_map<M: serde::de::MapAccess<'de>>(
            self,
            mut map: M,
        ) -> Result<Vec<Entry>, M::Error> {
            let mut out = Vec::new();
            while let Some((key, value)) = map.next_entry::<&RawValue, &RawValue>()? {
                out.push(Entry {
                    key: key.get_ron().trim().to_string(),
                    value: value.get_ron().trim().to_string(),
                });
            }
            Ok(out)
        }
    }
    let Some(text) = text.filter(|t| !t.trim().is_empty()) else {
        return Ok(Vec::new());
    };
    let parse_err = |e: ron::error::SpannedError| ShortcutError::Parse(e.to_string());
    let mut de = ron::Deserializer::from_str(text).map_err(parse_err)?;
    let list = serde::Deserializer::deserialize_map(&mut de, Entries)
        .map_err(|e| ShortcutError::Parse(de.span_error(e).to_string()))?;
    de.end()
        .map_err(|e| ShortcutError::Parse(de.span_error(e).to_string()))?;
    Ok(list)
}

/// Whether a raw binding is Alt+Space (by key name, any case).
fn is_alt_space(key: &str) -> bool {
    #[derive(serde::Deserialize, PartialEq)]
    enum Modifier {
        Super,
        Ctrl,
        Alt,
        Shift,
    }
    #[derive(serde::Deserialize)]
    struct Binding {
        #[serde(default)]
        modifiers: Vec<Modifier>,
        /// `key: "space"`: a bare string, not `Some("space")`.
        #[serde(default, deserialize_with = "bare_some")]
        key: Option<String>,
    }
    fn bare_some<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
        <String as serde::Deserialize>::deserialize(d).map(Some)
    }
    ron::from_str::<Binding>(key).is_ok_and(|b| {
        b.modifiers == [Modifier::Alt] && b.key.is_some_and(|k| k.eq_ignore_ascii_case("space"))
    })
}

/// The command of a raw `Spawn("…")` action.
fn spawn_command(value: &str) -> Option<String> {
    #[derive(serde::Deserialize)]
    enum Action {
        Spawn(String),
    }
    ron::from_str::<Action>(value)
        .ok()
        .map(|Action::Spawn(c)| c)
}

fn is_ours(entry: &Entry) -> bool {
    spawn_command(&entry.value).is_some_and(|c| is_quick_preview_command(&c))
}

fn ron_string(s: &str) -> String {
    ron::to_string(s).expect("a string always serializes")
}

fn spawn_value(command: &str) -> String {
    format!("Spawn({})", ron_string(command))
}

fn render(list: &[Entry]) -> String {
    let mut out = String::from("{\n");
    for e in list {
        out.push_str(&format!("    {}: {},\n", e.key, e.value));
    }
    out.push_str("}\n");
    out
}

/// Add the Alt+Space → `command` binding to the `custom` file text (`None`:
/// no file yet), refusing when `custom` or `defaults` binds Alt+Space to
/// anything else. A quick preview binding already there keeps its key (the
/// user may have moved it in Settings) and gets `command`.
pub fn install(
    custom: Option<&str>,
    defaults: Option<&str>,
    command: &str,
) -> Result<Edit, ShortcutError> {
    let mut list = entries(custom)?;
    let value = spawn_value(command);
    if list.iter().any(is_ours) {
        let mut changed = false;
        for e in list.iter_mut().filter(|e| is_ours(e)) {
            if e.value != value {
                e.value = value.clone();
                changed = true;
            }
        }
        return Ok(if changed {
            Edit::Write(render(&list))
        } else {
            Edit::Unchanged
        });
    }
    if let Some(e) = list.iter().find(|e| is_alt_space(&e.key)) {
        return Err(ShortcutError::Conflict {
            file: "custom",
            action: e.value.clone(),
        });
    }
    // An unreadable defaults file binds nothing COSMIC could use either.
    if let Some(e) = entries(defaults)
        .unwrap_or_default()
        .into_iter()
        .find(|e| is_alt_space(&e.key))
    {
        return Err(ShortcutError::Conflict {
            file: "defaults",
            action: e.value,
        });
    }
    list.push(Entry {
        key: format!(
            "(modifiers: [Alt], key: \"space\", description: Some({}))",
            ron_string(DESCRIPTION)
        ),
        value,
    });
    Ok(Edit::Write(render(&list)))
}

/// Remove every quick preview binding from the `custom` file text.
pub fn remove(custom: Option<&str>) -> Result<Edit, ShortcutError> {
    let list = entries(custom)?;
    let kept: Vec<Entry> = list.iter().filter(|e| !is_ours(e)).cloned().collect();
    Ok(if kept.len() == list.len() {
        Edit::Unchanged
    } else {
        Edit::Write(render(&kept))
    })
}

/// The command the shortcut runs: this executable's absolute path, quoted
/// for `/bin/sh` when it needs it, plus `--quick-preview`.
pub fn quick_preview_command(exe: &Path) -> String {
    let path = exe.to_string_lossy();
    let plain = path
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || "/._+-".contains(c));
    if plain {
        format!("{path} --quick-preview")
    } else {
        format!("'{}' --quick-preview", path.replace('\'', r"'\''"))
    }
}

/// Split off the first `/bin/sh` word (single quotes and backslash escapes
/// only, which is all [`quick_preview_command`] writes).
fn first_word(command: &str) -> (String, &str) {
    let command = command.trim_start();
    let mut word = String::new();
    let mut quoted = false;
    let mut chars = command.char_indices();
    while let Some((i, c)) = chars.next() {
        match c {
            '\'' => quoted = !quoted,
            '\\' if !quoted => {
                if let Some((_, next)) = chars.next() {
                    word.push(next);
                }
            }
            c if c.is_whitespace() && !quoted => return (word, &command[i..]),
            c => word.push(c),
        }
    }
    (word, "")
}

/// Whether a Spawn command is one this module wrote: the
/// [`crate::BIN_NAME`] executable (any path) run with `--quick-preview`.
pub fn is_quick_preview_command(command: &str) -> bool {
    let (program, rest) = first_word(command);
    Path::new(&program).file_name() == Some(crate::BIN_NAME.as_ref())
        && rest.split_whitespace().any(|a| a == "--quick-preview")
}

fn shortcuts_dir() -> PathBuf {
    Path::new("cosmic").join(SHORTCUTS_ID).join("v1")
}

/// `$XDG_CONFIG_HOME/cosmic/<id>/v1/custom`.
pub fn custom_path() -> Option<PathBuf> {
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))?;
    Some(base.join(shortcuts_dir()).join("custom"))
}

/// The system `defaults` file, searched like cosmic-config does: the XDG
/// data home, then each XDG data dir.
pub fn defaults_path() -> Option<PathBuf> {
    let home = std::env::var_os("XDG_DATA_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/share")));
    let dirs = std::env::var("XDG_DATA_DIRS")
        .ok()
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| "/usr/local/share:/usr/share".to_string());
    home.into_iter()
        .chain(dirs.split(':').map(PathBuf::from))
        .map(|d| d.join(shortcuts_dir()).join("defaults"))
        .find(|p| p.is_file())
}

/// Read `path`, apply `edit`, and replace the file atomically (temp file in
/// the same directory, fsync, rename). Returns whether it wrote.
pub fn edit_file(
    path: &Path,
    edit: impl FnOnce(Option<&str>) -> Result<Edit, ShortcutError>,
) -> Result<bool, String> {
    use std::io::Write;
    let current = match std::fs::read_to_string(path) {
        Ok(s) => Some(s),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => return Err(format!("{}: {e}", path.display())),
    };
    let Edit::Write(text) = edit(current.as_deref()).map_err(|e| e.to_string())? else {
        return Ok(false);
    };
    let dir = path
        .parent()
        .ok_or("custom shortcuts path has no directory")?;
    std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let tmp = dir.join(format!(
        ".custom.{}.{}",
        crate::BIN_NAME,
        std::process::id()
    ));
    let write = || -> std::io::Result<()> {
        let mut f = std::fs::File::create(&tmp)?;
        f.write_all(text.as_bytes())?;
        f.sync_all()?;
        std::fs::rename(&tmp, path)
    };
    write().map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        format!("{}: {e}", path.display())
    })?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::BIN_NAME;

    fn cmd() -> String {
        format!("/usr/bin/{BIN_NAME} --quick-preview")
    }

    fn written(edit: Edit) -> String {
        match edit {
            Edit::Write(s) => s,
            Edit::Unchanged => panic!("expected a write"),
        }
    }

    /// Parse the output the way COSMIC would see it: a map whose entries we
    /// can look up by (modifiers, key).
    fn spawn_for_alt_space(text: &str) -> Vec<String> {
        #[derive(serde::Deserialize, PartialEq)]
        enum M {
            Super,
            Ctrl,
            Alt,
            Shift,
        }
        #[derive(serde::Deserialize)]
        struct B {
            modifiers: Vec<M>,
            key: String,
            #[allow(dead_code)]
            description: Option<String>,
        }
        #[derive(serde::Deserialize)]
        enum A {
            Spawn(String),
        }
        // Other entries' actions are not Spawn: read them as raw text.
        let parsed: Vec<(Box<ron::value::RawValue>, Box<ron::value::RawValue>)> = parse_pairs(text);
        parsed
            .into_iter()
            .filter_map(|(k, v)| {
                let b: B = k.into_rust().ok()?;
                let A::Spawn(c) = v.into_rust().ok()?;
                (b.modifiers == [M::Alt] && b.key.eq_ignore_ascii_case("space")).then_some(c)
            })
            .collect()
    }

    fn parse_pairs<K, V>(text: &str) -> Vec<(K, V)>
    where
        K: serde::de::DeserializeOwned,
        V: serde::de::DeserializeOwned,
    {
        struct V2<K, V>(std::marker::PhantomData<(K, V)>);
        impl<'de, K: serde::Deserialize<'de>, V: serde::Deserialize<'de>> serde::de::Visitor<'de>
            for V2<K, V>
        {
            type Value = Vec<(K, V)>;
            fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                f.write_str("map")
            }
            fn visit_map<A: serde::de::MapAccess<'de>>(
                self,
                mut a: A,
            ) -> Result<Self::Value, A::Error> {
                let mut out = Vec::new();
                while let Some(e) = a.next_entry()? {
                    out.push(e);
                }
                Ok(out)
            }
        }
        let mut de = ron::Deserializer::from_str(text).unwrap();
        serde::Deserializer::deserialize_map(&mut de, V2(std::marker::PhantomData)).unwrap()
    }

    const OTHERS: &str = r#"{
    (modifiers: [Super], key: "t"): Spawn("ghostty"),
    (modifiers: [Super, Shift], key: "q"): Disable,
    (modifiers: [Ctrl, Alt], key: "x", description: Some("future")): SomethingNew(Thing(3), "a\"b"),
}"#;

    #[test]
    fn install_into_missing_file_writes_one_binding() {
        let out = written(install(None, None, &cmd()).unwrap());
        assert_eq!(spawn_for_alt_space(&out), vec![cmd()]);
    }

    #[test]
    fn install_into_empty_file_writes_one_binding() {
        let out = written(install(Some("  \n"), None, &cmd()).unwrap());
        assert_eq!(spawn_for_alt_space(&out), vec![cmd()]);
    }

    #[test]
    fn install_keeps_every_existing_entry_verbatim() {
        let out = written(install(Some(OTHERS), None, &cmd()).unwrap());
        for entry in [
            r#"(modifiers: [Super], key: "t"): Spawn("ghostty")"#,
            r#"(modifiers: [Super, Shift], key: "q"): Disable"#,
            r#"(modifiers: [Ctrl, Alt], key: "x", description: Some("future")): SomethingNew(Thing(3), "a\"b")"#,
        ] {
            assert!(out.contains(entry), "lost {entry} in\n{out}");
        }
        assert_eq!(spawn_for_alt_space(&out), vec![cmd()]);
    }

    #[test]
    fn install_twice_is_unchanged() {
        let once = written(install(Some(OTHERS), None, &cmd()).unwrap());
        assert_eq!(install(Some(&once), None, &cmd()).unwrap(), Edit::Unchanged);
    }

    #[test]
    fn install_updates_an_old_quick_preview_command() {
        let old = written(
            install(
                None,
                None,
                &format!("/home/u/target/release/{BIN_NAME} --quick-preview"),
            )
            .unwrap(),
        );
        let out = written(install(Some(&old), None, &cmd()).unwrap());
        assert_eq!(spawn_for_alt_space(&out), vec![cmd()]);
    }

    #[test]
    fn install_refuses_alt_space_bound_in_custom() {
        let custom = r#"{ (modifiers: [Alt], key: "space"): Spawn("rofi -show run") }"#;
        let err = install(Some(custom), None, &cmd()).unwrap_err();
        assert!(
            matches!(&err, ShortcutError::Conflict { file: "custom", action } if action.contains("rofi")),
            "{err:?}"
        );
        let custom = r#"{ (modifiers: [Alt], key: "Space"): Disable }"#;
        assert!(matches!(
            install(Some(custom), None, &cmd()),
            Err(ShortcutError::Conflict { file: "custom", .. })
        ));
    }

    #[test]
    fn install_refuses_alt_space_bound_in_defaults() {
        let defaults = r#"{ (modifiers: [Alt], key: "space"): System(Launcher) }"#;
        assert!(matches!(
            install(None, Some(defaults), &cmd()),
            Err(ShortcutError::Conflict {
                file: "defaults",
                ..
            })
        ));
    }

    #[test]
    fn other_space_and_alt_bindings_are_not_conflicts() {
        let defaults = r#"{
            (modifiers: [Alt, Shift], key: "space"): Close,
            (modifiers: [Super], key: "space"): System(Launcher),
            (modifiers: [Alt], key: "Tab"): System(WindowSwitcher),
        }"#;
        assert!(install(None, Some(defaults), &cmd()).is_ok());
    }

    #[test]
    fn install_refuses_a_file_that_is_not_a_map() {
        assert!(matches!(
            install(Some("{ (modifiers: [Alt], key: "), None, &cmd()),
            Err(ShortcutError::Parse(_))
        ));
    }

    #[test]
    fn remove_drops_only_the_quick_preview_binding() {
        let with = written(install(Some(OTHERS), None, &cmd()).unwrap());
        let out = written(remove(Some(&with)).unwrap());
        assert!(spawn_for_alt_space(&out).is_empty());
        assert!(out.contains(r#"(modifiers: [Super], key: "t"): Spawn("ghostty")"#));
        assert!(out.contains(r#"SomethingNew(Thing(3), "a\"b")"#));
    }

    #[test]
    fn remove_without_binding_or_file_is_unchanged() {
        assert_eq!(remove(None).unwrap(), Edit::Unchanged);
        assert_eq!(remove(Some(OTHERS)).unwrap(), Edit::Unchanged);
    }

    #[test]
    fn command_quotes_only_paths_that_need_it() {
        assert_eq!(
            quick_preview_command(&Path::new("/usr/bin").join(BIN_NAME)),
            format!("/usr/bin/{BIN_NAME} --quick-preview")
        );
        assert_eq!(
            quick_preview_command(&Path::new("/home/u/My Code/it's").join(BIN_NAME)),
            format!(r#"'/home/u/My Code/it'\''s/{BIN_NAME}' --quick-preview"#)
        );
    }

    #[test]
    fn recognizes_its_own_commands_only() {
        let ours = |s: &str| is_quick_preview_command(&s.replace("BIN", BIN_NAME));
        assert!(ours("/usr/bin/BIN --quick-preview"));
        assert!(ours("BIN --quick-preview"));
        assert!(is_quick_preview_command(&quick_preview_command(
            &Path::new("/home/u/My Code").join(BIN_NAME)
        )));
        assert!(!ours("/usr/bin/BIN /tmp/a.png"));
        assert!(!ours("other-tool --quick-preview"));
        assert!(!ours("/opt/BIN/bin/other --quick-preview"));
        assert!(!ours("echo BIN --quick-preview"));
    }
}
