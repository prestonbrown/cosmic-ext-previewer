pub mod app;
pub mod dbus;
mod drag_tracker;
pub mod keys;
pub mod mouse_area;
pub mod quicklook;
pub mod registry;
pub mod thumbnail;
pub mod viewers;

use cosmic::app::Settings;
use std::path::PathBuf;

/// Parsed command line: a file to preview, or `--dbus-service` mode.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Args {
    Standalone(PathBuf),
    Service,
    /// `--thumbnail <input> <output.png> <size>`: draw one image, no window.
    Thumbnail {
        input: String,
        output: PathBuf,
        size: u32,
    },
    /// `--quicklook`: preview the file selected in COSMIC Files.
    QuickLook,
    /// `--install-shortcut`: bind Alt+Space to `--quicklook`.
    InstallShortcut,
    /// `--remove-shortcut`: drop that binding.
    RemoveShortcut,
    /// `--hold-clipboard`: serve the clipboard saved by `--quicklook`
    /// (read from stdin) until something else is copied.
    HoldClipboard,
}

pub fn parse_args(args: impl IntoIterator<Item = String>) -> Result<Args, String> {
    let args: Vec<String> = args.into_iter().collect();
    if let Some(i) = args.iter().skip(1).position(|a| a == "--thumbnail") {
        let rest = &args[i + 2..];
        let [input, output, size] = rest else {
            return Err("usage: --thumbnail <input> <output.png> <size>".to_string());
        };
        let size = size
            .parse::<u32>()
            .ok()
            .filter(|s| *s > 0)
            .ok_or_else(|| format!("bad thumbnail size {size}"))?;
        return Ok(Args::Thumbnail {
            input: input.clone(),
            output: PathBuf::from(output),
            size,
        });
    }
    for (flag, mode) in [
        ("--dbus-service", Args::Service),
        ("--quicklook", Args::QuickLook),
        ("--install-shortcut", Args::InstallShortcut),
        ("--remove-shortcut", Args::RemoveShortcut),
        ("--hold-clipboard", Args::HoldClipboard),
    ] {
        if args.iter().skip(1).any(|a| a == flag) {
            return Ok(mode);
        }
    }
    let arg = args
        .into_iter()
        .nth(1)
        .ok_or_else(|| "no file given".to_string())?;
    if arg.starts_with('-') {
        return Err(format!("unknown flag {arg}"));
    }
    Ok(Args::Standalone(PathBuf::from(arg)))
}

/// Whether winit will pick its Wayland backend: mirrors winit's own rule
/// (a non-empty `WAYLAND_DISPLAY`, else a non-empty `WAYLAND_SOCKET`).
fn uses_wayland_backend(wayland_display: Option<&str>, wayland_socket: Option<&str>) -> bool {
    wayland_display
        .filter(|v| !v.is_empty())
        .or(wayland_socket)
        .is_some_and(|v| !v.is_empty())
}

/// A transparent main window is only safe on Wayland. On X11 it asks
/// winit for a depth-32 ARGB visual, and the CPU renderer's softbuffer
/// backend only accepts depth-24 visuals, so window creation panics.
fn main_window_transparent() -> bool {
    uses_wayland_backend(
        std::env::var("WAYLAND_DISPLAY").ok().as_deref(),
        std::env::var("WAYLAND_SOCKET").ok().as_deref(),
    )
}

pub fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args = match parse_args(std::env::args()) {
        Ok(a) => a,
        Err(e) => {
            eprintln!("cosmic-previewer: {e}");
            std::process::exit(1);
        }
    };
    if let Args::Thumbnail {
        input,
        output,
        size,
    } = &args
    {
        std::process::exit(thumbnail::run(input, output, *size));
    }
    let quicklook_path = match &args {
        Args::InstallShortcut | Args::RemoveShortcut => {
            std::process::exit(edit_shortcut(args == Args::InstallShortcut))
        }
        Args::HoldClipboard => match quicklook::hold_clipboard() {
            Ok(()) => std::process::exit(0),
            Err(e) => {
                eprintln!("cosmic-previewer: {e}");
                std::process::exit(1);
            }
        },
        Args::QuickLook => match quicklook::run() {
            Some(path) => Some(path),
            None => std::process::exit(0),
        },
        _ => None,
    };
    let settings = Settings::default()
        .transparent(main_window_transparent())
        .size(cosmic::iced::Size::new(480.0, 600.0))
        .size_limits(
            cosmic::iced::Limits::NONE
                .min_width(360.0)
                .min_height(180.0),
        );
    let (settings, flags) = match args {
        Args::Standalone(path) => (
            settings,
            app::Flags {
                path: Some(path),
                dbus_service: false,
                quicklook: false,
            },
        ),
        Args::Thumbnail { .. } => unreachable!("handled before the window settings"),
        Args::QuickLook => (
            settings,
            app::Flags {
                path: quicklook_path,
                dbus_service: false,
                quicklook: true,
            },
        ),
        Args::InstallShortcut | Args::RemoveShortcut | Args::HoldClipboard => {
            unreachable!("handled before the window settings")
        }
        // Service mode: no window until the first ShowFile method call.
        Args::Service => (
            settings.no_main_window(true),
            app::Flags {
                path: None,
                dbus_service: true,
                quicklook: false,
            },
        ),
    };
    cosmic::app::run::<app::App>(settings, flags)?;
    Ok(())
}

/// `--install-shortcut` / `--remove-shortcut`; returns the exit code.
fn edit_shortcut(install: bool) -> i32 {
    use quicklook::shortcut;
    let Some(path) = shortcut::custom_path() else {
        eprintln!("cosmic-previewer: no home directory");
        return 1;
    };
    let result = if install {
        let exe = std::env::current_exe().and_then(std::fs::canonicalize);
        let command = match exe {
            Ok(exe) => shortcut::quicklook_command(&exe),
            Err(e) => {
                eprintln!("cosmic-previewer: cannot find this executable: {e}");
                return 1;
            }
        };
        let defaults = shortcut::defaults_path().and_then(|p| std::fs::read_to_string(p).ok());
        shortcut::edit_file(&path, |custom| {
            shortcut::install(custom, defaults.as_deref(), &command)
        })
    } else {
        shortcut::edit_file(&path, shortcut::remove)
    };
    match (install, result) {
        (_, Err(e)) => {
            eprintln!("cosmic-previewer: {e}");
            return 1;
        }
        (true, Ok(true)) => {
            println!("Alt+Space now previews the selected file in COSMIC Files.")
        }
        (true, Ok(false)) => println!("The quick look shortcut is already installed."),
        (false, Ok(true)) => println!("Removed the quick look shortcut."),
        (false, Ok(false)) => println!("No quick look shortcut to remove."),
    }
    println!("Shortcuts file: {}", path.display());
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_args_takes_first_path() {
        let args = ["cosmic-previewer".into(), "/tmp/a.txt".into()];
        assert_eq!(
            parse_args(args).unwrap(),
            Args::Standalone(PathBuf::from("/tmp/a.txt"))
        );
    }

    #[test]
    fn parse_args_rejects_unknown_flag() {
        let args = ["cosmic-previewer".into(), "--bogus".into()];
        assert!(parse_args(args).unwrap_err().contains("--bogus"));
    }

    #[test]
    fn parse_args_no_file() {
        let args = ["cosmic-previewer".into()];
        assert_eq!(parse_args(args).unwrap_err(), "no file given");
    }

    #[test]
    fn wayland_backend_follows_winit_env_rule() {
        assert!(uses_wayland_backend(Some("wayland-1"), None));
        assert!(uses_wayland_backend(None, Some("3")));
        assert!(uses_wayland_backend(Some(""), Some("3")));
        assert!(!uses_wayland_backend(None, None));
        assert!(!uses_wayland_backend(Some(""), None));
        assert!(!uses_wayland_backend(Some(""), Some("")));
    }

    #[test]
    fn parse_args_dbus_service_flag() {
        let args = ["cosmic-previewer".into(), "--dbus-service".into()];
        assert_eq!(parse_args(args).unwrap(), Args::Service);
    }

    #[test]
    fn parse_args_quicklook_modes() {
        for (flag, want) in [
            ("--quicklook", Args::QuickLook),
            ("--install-shortcut", Args::InstallShortcut),
            ("--remove-shortcut", Args::RemoveShortcut),
            ("--hold-clipboard", Args::HoldClipboard),
        ] {
            let args = ["cosmic-previewer".to_string(), flag.to_string()];
            assert_eq!(parse_args(args).unwrap(), want, "{flag}");
        }
    }

    #[test]
    fn parse_args_thumbnail_mode() {
        let args = [
            "cosmic-previewer",
            "--thumbnail",
            "/a/b.stl",
            "/tmp/o.png",
            "256",
        ]
        .map(String::from);
        assert_eq!(
            parse_args(args).unwrap(),
            Args::Thumbnail {
                input: "/a/b.stl".into(),
                output: PathBuf::from("/tmp/o.png"),
                size: 256
            }
        );
    }

    #[test]
    fn parse_args_thumbnail_needs_three_operands_and_a_positive_size() {
        for bad in [
            vec!["p", "--thumbnail"],
            vec!["p", "--thumbnail", "a", "b"],
            vec!["p", "--thumbnail", "a", "b", "x"],
            vec!["p", "--thumbnail", "a", "b", "0"],
            vec!["p", "--thumbnail", "a", "b", "8", "extra"],
        ] {
            assert!(
                parse_args(bad.iter().map(|s| s.to_string())).is_err(),
                "{bad:?}"
            );
        }
    }
}
