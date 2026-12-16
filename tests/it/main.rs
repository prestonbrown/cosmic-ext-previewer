// SPDX-License-Identifier: GPL-3.0-only

//! The integration tests, built as one test binary so the crate links once.
//!
//! Every test starts its own previewer process and, where it needs a display
//! or a bus, its own Xvfb and `dbus-daemon`, so the modules share no state
//! beyond the helpers in `common`.

mod common;

mod dbus_service;
mod gui_archive;
mod gui_autosize;
mod gui_font;
mod gui_image;
mod gui_mesh;
mod gui_office;
#[cfg(feature = "pdf")]
mod gui_pdf;
mod gui_text;
mod gui_text_formats;
mod gui_title;
mod standalone_x11;
mod thumbnail_cli;
mod thumbnail_maker_formats;
