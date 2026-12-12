// SPDX-License-Identifier: GPL-3.0-only
//! Print what `--quick-preview` would see, touching nothing: the focused app_id,
//! whether that is COSMIC Files, and the current clipboard's types. Also
//! times the Wayland connection and the focus check.
//!
//! usage: cargo run --example quick_preview_probe

use cosmic_ext_previewer::quick_preview::{Desktop, FILES_APP_ID, wayland::WaylandDesktop};
use std::time::Instant;

fn main() {
    let start = Instant::now();
    let mut desktop = match WaylandDesktop::connect(true) {
        Ok(d) => d,
        Err(e) => {
            eprintln!("{e}");
            std::process::exit(1);
        }
    };
    let connected = start.elapsed();
    let focused = desktop.focused_app_id();
    let checked = start.elapsed();
    println!("connect + bind: {:.1} ms", connected.as_secs_f64() * 1000.0);
    println!("focus check:    {:.1} ms", checked.as_secs_f64() * 1000.0);
    println!("focused app:    {}", focused.as_deref().unwrap_or("(none)"));
    println!(
        "is Files:       {}",
        focused.as_deref() == Some(FILES_APP_ID)
    );
    for (app_id, activated) in desktop.toplevels() {
        println!(
            "  toplevel {app_id}{}",
            if activated { "  (activated)" } else { "" }
        );
    }
    match desktop.clipboard_types() {
        Some(types) => println!("clipboard:      {types:?}"),
        None => println!("clipboard:      (empty)"),
    }
}
