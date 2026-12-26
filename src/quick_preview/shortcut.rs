// SPDX-License-Identifier: GPL-3.0-only

//! `--install-shortcut [KEY]` / `--remove-shortcut`: add or remove the quick
//! preview binding (Alt+Space unless another key is given) in the user's COSMIC custom shortcuts.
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
    /// `key` is already bound to `action` in the `file` (custom or defaults).
    /// `suggestions` are free keys worth trying instead.
    Conflict {
        key: String,
        file: &'static str,
        action: String,
        suggestions: Vec<String>,
    },
    /// The requested key is not a usable binding.
    BadKey(String),
    /// The custom shortcuts file is not a RON map.
    Parse(String),
}

impl std::fmt::Display for ShortcutError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Conflict {
                key,
                file,
                action,
                suggestions,
            } => {
                write!(
                    f,
                    "{key} is already bound to {action} in the {file} shortcuts."
                )?;
                if suggestions.is_empty() {
                    write!(f, " Pick another key: --install-shortcut KEY")
                } else {
                    write!(f, " Try: --install-shortcut {}", suggestions.join(" or "))
                }
            }
            Self::BadKey(e) => f.write_str(e),
            Self::Parse(e) => write!(f, "cannot read the custom shortcuts file: {e}"),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, serde::Deserialize)]
pub enum Modifier {
    Super,
    Ctrl,
    Alt,
    Shift,
}

impl Modifier {
    fn parse(word: &str) -> Option<Self> {
        match word.to_ascii_lowercase().as_str() {
            "super" | "logo" | "meta" | "win" => Some(Self::Super),
            "ctrl" | "control" => Some(Self::Ctrl),
            "alt" => Some(Self::Alt),
            "shift" => Some(Self::Shift),
            _ => None,
        }
    }
}

/// Key names COSMIC accepts besides a single letter or digit, spelled the
/// way the defaults file spells them.
const NAMED_KEYS: &[&str] = &[
    "space",
    "Tab",
    "Return",
    "Escape",
    "BackSpace",
    "Delete",
    "Insert",
    "Home",
    "End",
    "Page_Up",
    "Page_Down",
    "Left",
    "Right",
    "Up",
    "Down",
    "Print",
    "comma",
    "period",
    "slash",
    "minus",
    "equal",
    "grave",
    "semicolon",
    "apostrophe",
    "bracketleft",
    "bracketright",
    "backslash",
];

/// A modifier set plus a key; modifier order and key case do not matter.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Binding {
    modifiers: std::collections::BTreeSet<Modifier>,
    /// Canonical spelling (`space`, `Tab`, `F4`, `q`).
    key: String,
}

/// Free alternatives offered when the requested key is taken.
const SUGGESTIONS: [&str; 2] = ["Super+Shift+Space", "Ctrl+Alt+Space"];

impl Binding {
    /// The default key: Alt+Space.
    pub fn alt_space() -> Self {
        Self::parse("Alt+Space").expect("the default key parses")
    }

    /// Parse `Super+Shift+Space`. Refuses a key typed alone or with Shift
    /// alone: it would be taken from every text field.
    pub fn parse(text: &str) -> Result<Self, ShortcutError> {
        let bad = |why: String| ShortcutError::BadKey(why);
        let words: Vec<&str> = text.split('+').map(str::trim).collect();
        let (key, mods) = words.split_last().expect("split yields one word");
        let mut modifiers = std::collections::BTreeSet::new();
        for m in mods {
            let m = Modifier::parse(m).ok_or_else(|| {
                bad(format!(
                    "unknown modifier {m:?} in {text:?}; use Super, Ctrl, Alt or Shift"
                ))
            })?;
            modifiers.insert(m);
        }
        let key = canonical_key(key).ok_or_else(|| {
            bad(format!(
                "unknown key {key:?} in {text:?}; use a letter, a digit, F1-F24 or a name like Space or Tab"
            ))
        })?;
        if modifiers.is_empty() || modifiers == [Modifier::Shift].into() {
            return Err(bad(format!(
                "{text:?} would be taken from typing in every app; add Super, Ctrl or Alt \
                 (for example {})",
                SUGGESTIONS[0]
            )));
        }
        Ok(Self { modifiers, key })
    }

    /// Read a raw RON binding key such as `(modifiers: [Alt], key: "space")`.
    /// Unreadable text and bindings without a key are `None`.
    fn from_ron(raw: &str) -> Option<Self> {
        #[derive(serde::Deserialize)]
        struct Raw {
            #[serde(default)]
            modifiers: Vec<Modifier>,
            /// `key: "space"`: a bare string, not `Some("space")`.
            #[serde(default, deserialize_with = "bare_some")]
            key: Option<String>,
        }
        fn bare_some<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
            <String as serde::Deserialize>::deserialize(d).map(Some)
        }
        let raw: Raw = ron::from_str(raw).ok()?;
        let key = raw.key?;
        Some(Self {
            modifiers: raw.modifiers.into_iter().collect(),
            key: canonical_key(&key).unwrap_or(key),
        })
    }

    /// `Super+Shift+Space`, modifiers in a fixed order.
    pub fn display(&self) -> String {
        let mut out = String::new();
        for m in &self.modifiers {
            out.push_str(&format!("{m:?}+"));
        }
        let mut key = self.key.clone();
        if let Some(c) = key.get_mut(..1) {
            c.make_ascii_uppercase();
        }
        out + &key
    }

    fn ron(&self) -> String {
        let mods: Vec<String> = self.modifiers.iter().map(|m| format!("{m:?}")).collect();
        format!(
            "(modifiers: [{}], key: {}, description: Some({}))",
            mods.join(", "),
            ron_string(&self.key),
            ron_string(DESCRIPTION)
        )
    }
}

/// The canonical spelling of a key name, or `None` for an unusable one.
fn canonical_key(name: &str) -> Option<String> {
    let mut chars = name.chars();
    match (chars.next(), chars.next()) {
        (Some(c), None) if c.is_ascii_alphanumeric() => {
            return Some(c.to_ascii_lowercase().to_string());
        }
        _ => {}
    }
    if let Some(n) = name
        .strip_prefix(['f', 'F'])
        .and_then(|n| n.parse::<u8>().ok())
        .filter(|n| (1..=24).contains(n))
    {
        return Some(format!("F{n}"));
    }
    NAMED_KEYS
        .iter()
        .find(|k| k.eq_ignore_ascii_case(name))
        .map(|k| k.to_string())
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

/// The key quick preview is bound to in the `custom` file text, if any.
pub fn installed_key(custom: Option<&str>) -> Result<Option<String>, ShortcutError> {
    Ok(entries(custom)?
        .iter()
        .find(|e| is_ours(e))
        .map(|e| Binding::from_ron(&e.key).map_or_else(|| e.key.clone(), |b| b.display())))
}

/// Why the shortcuts file was not changed.
#[derive(Clone, Debug)]
pub enum Failure {
    Refused(ShortcutError),
    File(String),
}

impl std::fmt::Display for Failure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Refused(e) => e.fmt(f),
            Self::File(e) => f.write_str(e),
        }
    }
}

/// Applies `edit` to the file at `path`, keeping a refusal as itself.
fn change(
    path: &Path,
    edit: impl FnOnce(Option<&str>) -> Result<Edit, ShortcutError>,
) -> Result<bool, Failure> {
    let mut refused = None;
    let result = edit_file(path, |text| {
        edit(text).inspect_err(|e| refused = Some(e.clone()))
    });
    result.map_err(|e| refused.map_or(Failure::File(e), Failure::Refused))
}

/// [`install`] on the files: binds `exe` in `custom`, checking the system
/// `defaults`. Returns whether it wrote.
pub fn turn_on(
    custom: &Path,
    defaults: Option<&Path>,
    exe: &Path,
    key: Option<&Binding>,
) -> Result<bool, Failure> {
    let defaults = defaults.and_then(|p| std::fs::read_to_string(p).ok());
    let command = quick_preview_command(exe);
    change(custom, |text| {
        install(text, defaults.as_deref(), &command, key)
    })
}

/// [`remove`] on the file. Returns whether it wrote.
pub fn turn_off(custom: &Path) -> Result<bool, Failure> {
    change(custom, remove)
}

/// The name of the program a `Spawn` command runs.
pub fn program_name(command: &str) -> String {
    let (program, _) = first_word(command);
    Path::new(&program)
        .file_name()
        .map_or(program.clone(), |n| n.to_string_lossy().into_owned())
}

/// The command of a raw `Spawn("…")` action.
pub fn spawn_command(value: &str) -> Option<String> {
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

/// The first entry of `list` bound to `key`.
fn bound<'a>(list: &'a [Entry], key: &Binding) -> Option<&'a Entry> {
    list.iter()
        .find(|e| Binding::from_ron(&e.key).as_ref() == Some(key))
}

/// Add the `key` (default Alt+Space) → `command` binding to the `custom`
/// file text (`None`: no file yet), refusing when `custom` or `defaults`
/// binds that key to anything else. Without an explicit `key`, a quick
/// preview binding already there keeps its key (the user may have moved it
/// in Settings) and gets `command`; with one, it moves to `key`.
pub fn install(
    custom: Option<&str>,
    defaults: Option<&str>,
    command: &str,
    key: Option<&Binding>,
) -> Result<Edit, ShortcutError> {
    let mut list = entries(custom)?;
    let value = spawn_value(command);
    let Some(key) = key else {
        if !list.iter().any(is_ours) {
            return add(list, defaults, &Binding::alt_space(), value);
        }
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
    };
    let ours: Vec<&Entry> = list.iter().filter(|e| is_ours(e)).collect();
    if let [only] = ours[..]
        && only.value == value
        && Binding::from_ron(&only.key).as_ref() == Some(key)
    {
        return Ok(Edit::Unchanged);
    }
    list.retain(|e| !is_ours(e));
    add(list, defaults, key, value)
}

/// Append `key → value` to `list` unless `list` or `defaults` binds `key`.
fn add(
    mut list: Vec<Entry>,
    defaults: Option<&str>,
    key: &Binding,
    value: String,
) -> Result<Edit, ShortcutError> {
    // An unreadable defaults file binds nothing COSMIC could use either.
    let defaults = entries(defaults).unwrap_or_default();
    let taken = |k: &Binding| {
        bound(&list, k)
            .map(|e| ("custom", e))
            .or_else(|| bound(&defaults, k).map(|e| ("defaults", e)))
    };
    if let Some((file, e)) = taken(key) {
        let suggestions = SUGGESTIONS
            .iter()
            .filter_map(|s| Binding::parse(s).ok())
            .filter(|s| s != key && taken(s).is_none())
            .map(|s| s.display())
            .collect();
        return Err(ShortcutError::Conflict {
            key: key.display(),
            file,
            action: e.value.clone(),
            suggestions,
        });
    }
    list.push(Entry {
        key: key.ron(),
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
        let out = written(install(None, None, &cmd(), None).unwrap());
        assert_eq!(spawn_for_alt_space(&out), vec![cmd()]);
    }

    #[test]
    fn install_into_empty_file_writes_one_binding() {
        let out = written(install(Some("  \n"), None, &cmd(), None).unwrap());
        assert_eq!(spawn_for_alt_space(&out), vec![cmd()]);
    }

    #[test]
    fn install_keeps_every_existing_entry_verbatim() {
        let out = written(install(Some(OTHERS), None, &cmd(), None).unwrap());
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
        let once = written(install(Some(OTHERS), None, &cmd(), None).unwrap());
        assert_eq!(
            install(Some(&once), None, &cmd(), None).unwrap(),
            Edit::Unchanged
        );
    }

    #[test]
    fn install_updates_an_old_quick_preview_command() {
        let old = written(
            install(
                None,
                None,
                &format!("/home/u/target/release/{BIN_NAME} --quick-preview"),
                None,
            )
            .unwrap(),
        );
        let out = written(install(Some(&old), None, &cmd(), None).unwrap());
        assert_eq!(spawn_for_alt_space(&out), vec![cmd()]);
    }

    #[test]
    fn install_refuses_alt_space_bound_in_custom() {
        let custom = r#"{ (modifiers: [Alt], key: "space"): Spawn("rofi -show run") }"#;
        let err = install(Some(custom), None, &cmd(), None).unwrap_err();
        assert!(
            matches!(&err, ShortcutError::Conflict { file: "custom", action, .. } if action.contains("rofi")),
            "{err:?}"
        );
        let custom = r#"{ (modifiers: [Alt], key: "Space"): Disable }"#;
        assert!(matches!(
            install(Some(custom), None, &cmd(), None),
            Err(ShortcutError::Conflict { file: "custom", .. })
        ));
    }

    #[test]
    fn install_refuses_alt_space_bound_in_defaults() {
        let defaults = r#"{ (modifiers: [Alt], key: "space"): System(Launcher) }"#;
        assert!(matches!(
            install(None, Some(defaults), &cmd(), None),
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
        assert!(install(None, Some(defaults), &cmd(), None).is_ok());
    }

    #[test]
    fn install_refuses_a_file_that_is_not_a_map() {
        assert!(matches!(
            install(Some("{ (modifiers: [Alt], key: "), None, &cmd(), None),
            Err(ShortcutError::Parse(_))
        ));
    }

    #[test]
    fn remove_drops_only_the_quick_preview_binding() {
        let with = written(install(Some(OTHERS), None, &cmd(), None).unwrap());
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

    fn key(text: &str) -> Binding {
        Binding::parse(text).unwrap()
    }

    fn install_key(
        custom: Option<&str>,
        defaults: Option<&str>,
        k: &str,
    ) -> Result<Edit, ShortcutError> {
        install(custom, defaults, &cmd(), Some(&key(k)))
    }

    #[test]
    fn parse_ignores_modifier_order_and_case() {
        assert_eq!(key("shift+SUPER+space"), key("Super+Shift+Space"));
        assert_eq!(key("Ctrl+Alt+Space").display(), "Ctrl+Alt+Space");
        assert_eq!(key("super+shift+Q").display(), "Super+Shift+Q");
        assert_eq!(key("Super+f4").display(), "Super+F4");
        assert_eq!(key("Alt+tab").display(), "Alt+Tab");
    }

    #[test]
    fn parse_refuses_bare_and_shift_only_keys() {
        for bad in ["Space", "q", "Shift+Space", "Shift+a", "F5"] {
            let e = Binding::parse(bad).unwrap_err().to_string();
            assert!(e.contains("every app"), "{bad}: {e}");
        }
        assert!(Binding::parse("Shift+Ctrl+a").is_ok());
    }

    #[test]
    fn parse_refuses_unknown_modifiers_and_keys() {
        assert!(
            Binding::parse("Hyper+Space")
                .unwrap_err()
                .to_string()
                .contains("Hyper")
        );
        assert!(
            Binding::parse("Alt+Banana")
                .unwrap_err()
                .to_string()
                .contains("Banana")
        );
        assert!(Binding::parse("Alt+").is_err());
        assert!(Binding::parse("").is_err());
        assert!(Binding::parse("Alt+F25").is_err());
    }

    #[test]
    fn install_with_a_key_writes_that_binding_cosmic_can_read() {
        let out = written(install_key(Some(OTHERS), None, "Super+Shift+Space").unwrap());
        let found: Vec<_> =
            parse_pairs::<Box<ron::value::RawValue>, Box<ron::value::RawValue>>(&out)
                .into_iter()
                .filter_map(|(k, v)| {
                    let b = Binding::from_ron(k.get_ron())?;
                    let c = spawn_command(v.get_ron())?;
                    Some((b, c))
                })
                .filter(|(_, c)| is_quick_preview_command(c))
                .collect();
        assert_eq!(found, vec![(key("Super+Shift+Space"), cmd())]);
        assert!(
            out.contains(r#"modifiers: [Super, Shift], key: "space""#),
            "{out}"
        );
        assert!(out.contains(r#"SomethingNew(Thing(3), "a\"b")"#));
    }

    #[test]
    fn install_with_a_key_moves_an_existing_quick_preview_binding() {
        let alt = written(install(None, None, &cmd(), None).unwrap());
        let out = written(install_key(Some(&alt), None, "Ctrl+Alt+Space").unwrap());
        assert!(spawn_for_alt_space(&out).is_empty());
        assert!(
            out.contains(r#"modifiers: [Ctrl, Alt], key: "space""#),
            "{out}"
        );
        assert_eq!(out.matches(&cmd()).count(), 1);
        assert_eq!(
            install_key(Some(&out), None, "Ctrl+Alt+Space").unwrap(),
            Edit::Unchanged
        );
    }

    #[test]
    fn install_without_a_key_keeps_the_moved_binding() {
        let moved = written(install_key(None, None, "Ctrl+Alt+Space").unwrap());
        assert_eq!(
            install(Some(&moved), None, &cmd(), None).unwrap(),
            Edit::Unchanged
        );
    }

    #[test]
    fn install_refuses_a_taken_key_and_names_it_and_free_alternatives() {
        let defaults = r#"{ (modifiers: [Super, Shift], key: "space"): Spawn("launcher") }"#;
        let err = install_key(None, Some(defaults), "shift+super+SPACE").unwrap_err();
        let msg = err.to_string();
        assert!(msg.contains("Super+Shift+Space"), "{msg}");
        assert!(
            msg.contains("Spawn(\"launcher\")") && msg.contains("defaults"),
            "{msg}"
        );
        assert!(
            msg.contains("Ctrl+Alt+Space")
                && !msg.contains("Try: --install-shortcut Super+Shift+Space"),
            "{msg}"
        );

        let custom = r#"{ (modifiers: [Ctrl, Alt], key: "Space"): Disable }"#;
        let err = install_key(Some(custom), Some(defaults), "Super+Shift+Space").unwrap_err();
        let ShortcutError::Conflict { suggestions, .. } = err else {
            panic!()
        };
        assert!(suggestions.is_empty());
    }

    #[test]
    fn install_refuses_a_taken_custom_key() {
        let custom = r#"{ (modifiers: [Super], key: "t"): Spawn("ghostty") }"#;
        let err = install_key(Some(custom), None, "Super+T").unwrap_err();
        assert!(
            matches!(&err, ShortcutError::Conflict { file: "custom", action, .. } if action.contains("ghostty")),
            "{err:?}"
        );
    }

    #[test]
    fn remove_drops_the_binding_whatever_its_key() {
        let with = written(install_key(Some(OTHERS), None, "Ctrl+Alt+Space").unwrap());
        let out = written(remove(Some(&with)).unwrap());
        assert!(!out.contains("Ctrl+Alt") && !out.contains(&cmd()));
        assert!(out.contains(r#"Spawn("ghostty")"#));
    }
}
