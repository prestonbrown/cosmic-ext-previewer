pub mod app;
pub mod dbus;
mod drag_tracker;
pub mod keys;
pub mod mouse_area;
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
    if args.iter().skip(1).any(|a| a == "--dbus-service") {
        return Ok(Args::Service);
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
            },
        ),
        Args::Thumbnail { .. } => unreachable!("handled before the window settings"),
        // Service mode: no window until the first ShowFile method call.
        Args::Service => (
            settings.no_main_window(true),
            app::Flags {
                path: None,
                dbus_service: true,
            },
        ),
    };
    cosmic::app::run::<app::App>(settings, flags)?;
    Ok(())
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
