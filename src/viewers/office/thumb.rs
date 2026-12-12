// SPDX-License-Identifier: GPL-3.0-only

//! Thumbnails of office files from what the package carries: the preview
//! picture ODF and OOXML files embed, or for a spreadsheet without one, its
//! first rows drawn as a small grid. LibreOffice is never started here.

use super::package::{Budget, Package};
use super::{Kind, sheet};
use crate::viewers::load::CancelToken;
use image::{Rgba, RgbaImage};
use std::path::Path;
use std::time::Duration;

/// Picture parts a package may carry of itself, in the order tried.
const PICTURES: &[&str] = &[
    "Thumbnails/thumbnail.png",
    "docProps/thumbnail.jpeg",
    "docProps/thumbnail.jpg",
    "docProps/thumbnail.png",
];

/// Whether the thumbnail mode handles this kind at all.
pub fn handles(kind: Kind) -> bool {
    !matches!(
        kind,
        Kind::Doc | Kind::Ppt | Kind::Rtf | Kind::Spreadsheet(sheet::Format::Xls)
    )
}

pub fn render(
    path: &Path,
    kind: Kind,
    size: u32,
    cancel: &CancelToken,
    limit: Duration,
) -> Result<RgbaImage, String> {
    if !handles(kind) {
        return Err("no thumbnail for this kind of file".to_string());
    }
    let budget = Budget::new(cancel.clone(), limit);
    let mut pkg = Package::open(path, &budget)?;
    for name in PICTURES {
        if let Some(img) = pkg.picture(name)? {
            return Ok(img.thumbnail(size, size).to_rgba8());
        }
    }
    drop(pkg);
    if let Kind::Spreadsheet(format) = kind {
        let book = sheet::load(path, format, &budget)?;
        let first = book.sheets.first().ok_or("no sheets")?;
        if first.rows.is_empty() {
            return Err("the first sheet is empty".to_string());
        }
        return Ok(draw_grid(&first.rows, sheet::has_header(&first.rows), size));
    }
    Err("this file carries no preview picture".to_string())
}

const PAPER: Rgba<u8> = Rgba([0xff, 0xff, 0xff, 0xff]);
const HEADER: Rgba<u8> = Rgba([0xe4, 0xe8, 0xee, 0xff]);
const LINE: Rgba<u8> = Rgba([0xc8, 0xcc, 0xd2, 0xff]);
const INK: Rgba<u8> = Rgba([0x5a, 0x60, 0x68, 0xff]);
const HEADER_INK: Rgba<u8> = Rgba([0x26, 0x2a, 0x30, 0xff]);
/// Grid cells across and down a thumbnail.
const GRID_COLS: usize = 4;
const GRID_ROWS: usize = 12;

fn fill(img: &mut RgbaImage, x0: u32, y0: u32, x1: u32, y1: u32, color: Rgba<u8>) {
    for y in y0..y1.min(img.height()) {
        for x in x0..x1.min(img.width()) {
            img.put_pixel(x, y, color);
        }
    }
}

/// The first rows of a sheet as a grid, each filled cell a bar as long as
/// its text, numbers set to the right.
pub fn draw_grid(rows: &[Vec<String>], header: bool, size: u32) -> RgbaImage {
    let mut img = RgbaImage::from_pixel(size, size, PAPER);
    let cw = (size / GRID_COLS as u32).max(1);
    let rh = (size / GRID_ROWS as u32).max(1);
    if header {
        fill(&mut img, 0, 0, size, rh, HEADER);
    }
    for (r, row) in rows.iter().take(GRID_ROWS).enumerate() {
        for (c, cell) in row.iter().take(GRID_COLS).enumerate() {
            let chars = cell.chars().count();
            if chars == 0 {
                continue;
            }
            let room = cw.saturating_sub(cw / 4).max(1);
            let len = ((chars.min(12) as u32 * room) / 12).max(cw / 8).max(1);
            let x = c as u32 * cw + cw / 8;
            let x = if cell.parse::<f64>().is_ok() {
                x + room - len
            } else {
                x
            };
            let thick = (rh / 3).max(1);
            let y = r as u32 * rh + (rh - thick) / 2;
            let ink = if header && r == 0 { HEADER_INK } else { INK };
            fill(&mut img, x, y, x + len, y + thick, ink);
        }
    }
    for i in 1..GRID_COLS as u32 {
        fill(&mut img, i * cw, 0, i * cw + 1, size, LINE);
    }
    for i in 1..GRID_ROWS as u32 {
        fill(&mut img, 0, i * rh, size, i * rh + 1, LINE);
    }
    img
}
