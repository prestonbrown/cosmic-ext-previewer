// SPDX-License-Identifier: GPL-3.0-only

//! Office viewer, driven on a private Xvfb display (see `common::Gui`).
//! The LibreOffice tests use the installed LibreOffice and are skipped only
//! when it is not installed.

use crate::common::{Gui, diff_fraction};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

fn zip_of(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let mut w = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    let opts = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated);
    for (name, data) in entries {
        w.start_file(*name, opts).unwrap();
        w.write_all(data).unwrap();
    }
    w.finish().unwrap().into_inner()
}

fn xlsx_two_sheets() -> Vec<u8> {
    let sheet = |word: &str| {
        let rows: String = (1..=30)
            .map(|r| format!(r#"<row r="{r}"><c r="A{r}" t="inlineStr"><is><t>{word} {r}</t></is></c><c r="B{r}"><v>{}</v></c></row>"#, r * 7))
            .collect();
        format!(r#"<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetData>{rows}</sheetData></worksheet>"#)
    };
    let (one, two) = (sheet("alpha"), sheet("WWWWWWWWWWWWWWWWWWWWWWWW"));
    zip_of(&[
        ("[Content_Types].xml", br#"<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="xml" ContentType="application/xml"/><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/></Types>"#),
        ("_rels/.rels", br#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="xl/workbook.xml"/></Relationships>"#),
        ("xl/workbook.xml", br#"<workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><sheets><sheet name="One" sheetId="1" r:id="rId1"/><sheet name="Two" sheetId="2" r:id="rId2"/></sheets></workbook>"#),
        ("xl/_rels/workbook.xml.rels", br#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet1.xml"/><Relationship Id="rId2" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet2.xml"/></Relationships>"#),
        ("xl/worksheets/sheet1.xml", one.as_bytes()),
        ("xl/worksheets/sheet2.xml", two.as_bytes()),
    ])
}

#[test]
fn period_and_comma_switch_sheets() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("book.xlsx");
    std::fs::write(&file, xlsx_two_sheets()).unwrap();
    let mut gui = Gui::open(&file);
    let first = gui.capture();
    gui.key("period");
    let second = gui.capture();
    assert!(diff_fraction(&first, &second) > 0.01, "the second sheet is shown");
    gui.key("period");
    assert_eq!(diff_fraction(&second, &gui.capture()), 0.0, "there is no third sheet");
    gui.key("comma");
    assert_eq!(diff_fraction(&first, &gui.capture()), 0.0, "back on the first sheet");
}

/// A DOCX of `pages` pages, one line each.
fn docx(pages: usize) -> Vec<u8> {
    let ct = r#"<?xml version="1.0" encoding="UTF-8"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/></Types>"#;
    let rels = r#"<?xml version="1.0" encoding="UTF-8"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/></Relationships>"#;
    let body: Vec<String> = (1..=pages)
        .map(|p| format!(r#"<w:p><w:r><w:t>Page {p} {}</w:t></w:r></w:p>"#, "text ".repeat(p * 40)))
        .collect();
    // A4 with one-inch margins, whatever paper the locale would pick.
    let section = r#"<w:sectPr><w:pgSz w:w="11906" w:h="16838"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>"#;
    let doc = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?><w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:body>{}{section}</w:body></w:document>"#,
        body.join(r#"<w:p><w:r><w:br w:type="page"/></w:r></w:p>"#)
    );
    zip_of(&[
        ("[Content_Types].xml", ct.as_bytes()),
        ("_rels/.rels", rels.as_bytes()),
        ("word/document.xml", doc.as_bytes()),
    ])
}

/// The installed LibreOffice, or `None` after saying the test is skipped.
fn libreoffice() -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    let found = ["soffice", "libreoffice"].iter().find_map(|name| {
        std::env::split_paths(&path)
            .map(|d| d.join(name))
            .find(|p| p.is_file())
    });
    if found.is_none() {
        println!("skipped: soffice not installed");
    }
    found
}

/// LibreOffice processes whose command line names `marker` (the test's
/// private cache directory, which holds their profile).
fn libreoffice_running(marker: &Path) -> usize {
    let marker = marker.to_string_lossy().into_owned();
    std::fs::read_dir("/proc")
        .unwrap()
        .flatten()
        .filter(|e| {
            let stat = std::fs::read_to_string(e.path().join("stat")).unwrap_or_default();
            let zombie = stat.rsplit_once(')').is_some_and(|(_, r)| r.trim_start().starts_with('Z'));
            let cmd = std::fs::read(e.path().join("cmdline")).unwrap_or_default();
            !zombie && String::from_utf8_lossy(&cmd).contains(&marker)
        })
        .count()
}

fn wait_until(what: &str, limit: Duration, mut done: impl FnMut() -> bool) {
    let start = Instant::now();
    while !done() {
        assert!(start.elapsed() < limit, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

const WHITE: [u8; 4] = [255, 255, 255, 255];

/// Share of the window that is pure white: a rendered page.
fn white_share(img: &image::RgbaImage) -> f64 {
    let white = img.pixels().filter(|p| p.0 == WHITE).count();
    white as f64 / (img.width() * img.height()) as f64
}

#[test]
fn a_converted_document_turns_pages() {
    let Some(soffice) = libreoffice() else { return };
    let dir = tempfile::tempdir().unwrap();
    let cache = tempfile::tempdir().unwrap();
    let file = dir.path().join("two.docx");
    std::fs::write(&file, docx(2)).unwrap();
    let env: [(&str, &Path); 2] = [("XDG_CACHE_HOME", cache.path()), ("COSMIC_EXT_PREVIEWER_SOFFICE", &soffice)];
    let mut gui = Gui::open_with_env(&file, &env);
    wait_until("the converted page", Duration::from_secs(30), || white_share(&gui.capture()) > 0.3);
    gui.settle();
    let first = gui.capture();
    gui.key("period");
    let second = gui.capture();
    assert!(diff_fraction(&first, &second) > 0.0005, "page 2 is shown");
    gui.key("comma");
    assert_eq!(diff_fraction(&first, &gui.capture()), 0.0, "back on page 1");
}

/// The first pure-white column on the window's middle row: the page's left
/// edge.
fn page_left_edge(img: &image::RgbaImage) -> u32 {
    let y = img.height() / 2;
    (0..img.width())
        .find(|&x| img.get_pixel(x, y).0 == WHITE)
        .expect("a page on the middle row")
}

/// The leftmost pixel on the page that is not paper white: where the text
/// starts. Small text is drawn pale, so any tint counts.
fn ink_left_edge(img: &image::RgbaImage) -> u32 {
    let (left, width) = page_span(img);
    let (top, height) = page_column(img);
    // Inset past the page's own edges; the right side holds the scrollbar.
    (left + 2..left + width / 2)
        .find(|&x| (top + 2..top + height - 2).any(|y| img.get_pixel(x, y).0 != WHITE))
        .expect("text on the page")
}

/// The page's left margin as a share of the page's width.
fn left_margin(img: &image::RgbaImage) -> f64 {
    let (left, width) = page_span(img);
    (ink_left_edge(img) - left) as f64 / width as f64
}

/// The page's white span just inside its left edge: its top and height.
fn page_column(img: &image::RgbaImage) -> (u32, u32) {
    let x = page_left_edge(img) + 2;
    let white = |y: &u32| img.get_pixel(x, *y).0 == WHITE;
    let top = (0..img.height()).find(white).expect("a page");
    let bottom = (0..img.height()).rev().find(white).unwrap();
    (top, bottom - top + 1)
}

#[test]
fn a_converted_document_opens_as_the_whole_page_and_f_fits_its_width() {
    let Some(soffice) = libreoffice() else { return };
    let dir = tempfile::tempdir().unwrap();
    let cache = tempfile::tempdir().unwrap();
    let file = dir.path().join("one.docx");
    std::fs::write(&file, docx(1)).unwrap();
    let env: [(&str, &Path); 2] = [("XDG_CACHE_HOME", cache.path()), ("COSMIC_EXT_PREVIEWER_SOFFICE", &soffice)];
    let mut gui = Gui::open_with_env(&file, &env);
    wait_until("the converted page", Duration::from_secs(30), || white_share(&gui.capture()) > 0.3);
    gui.settle();
    let whole = gui.capture();
    let (_, width) = page_span(&whole);
    let (_, height) = page_column(&whole);
    // A4 is 210 x 297: a page cut off by the window has another shape.
    let shape = width as f64 / height as f64;
    assert!(
        (shape - 210.0 / 297.0).abs() < 0.01,
        "the whole page is in the window, not a {width} x {height} part of it"
    );
    // The document's margin is one inch of 8.27.
    let margin = left_margin(&whole);
    assert!(
        (margin - 0.121).abs() < 0.015,
        "the page shows with its own margins, not a left margin of {margin:.3}"
    );

    gui.key("f");
    let wide = gui.capture();
    let wide_edge = page_left_edge(&wide);
    assert!(
        wide_edge < 16,
        "f, fit to width: the page starts at the window's edge, not at x {wide_edge}"
    );
    // The width fit trims the side margins, so the text grows toward the
    // window's edges.
    let margin = left_margin(&wide);
    assert!(
        margin < 0.06,
        "width fit: the side margins are trimmed, not {margin:.3} of the page"
    );
    gui.key("f");
    assert_eq!(
        diff_fraction(&whole, &gui.capture()),
        0.0,
        "f again: back to the whole page"
    );
}

/// The page's white span on the window's middle row: its left edge and width.
fn page_span(img: &image::RgbaImage) -> (u32, u32) {
    let y = img.height() / 2;
    let white = |x: u32| img.get_pixel(x, y).0 == WHITE;
    let left = page_left_edge(img);
    let right = (left..img.width()).rev().find(|&x| white(x)).unwrap();
    (left, right - left + 1)
}

#[test]
fn a_one_page_document_shows_the_whole_page_with_its_margins_and_no_scrolling() {
    let Some(soffice) = libreoffice() else { return };
    let file =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("assets/samples/office/workshop-plan.docx");
    let cache = tempfile::tempdir().unwrap();
    let env: [(&str, &Path); 2] = [("XDG_CACHE_HOME", cache.path()), ("COSMIC_EXT_PREVIEWER_SOFFICE", &soffice)];
    let mut gui = Gui::open_with_env(&file, &env);
    wait_until("the converted page", Duration::from_secs(30), || white_share(&gui.capture()) > 0.3);
    gui.settle();
    let page = gui.capture();
    // This page's own margin is about 9% of its width; the width fit's
    // trimmed page keeps about 3%.
    let margin = left_margin(&page);
    assert!(
        margin > 0.06,
        "the page's own left margin shows, not {margin:.3} of the page"
    );
    // Nothing to scroll: the whole page is in the window.
    let (w, h) = page.dimensions();
    gui.wheel_down(w / 2, h / 2, 5);
    assert_eq!(
        diff_fraction(&page, &gui.capture()),
        0.0,
        "the wheel moves nothing"
    );
}

#[test]
fn down_to_a_document_takes_its_page_shape_at_once_while_it_converts() {
    let Some(soffice) = libreoffice() else { return };
    let dir = tempfile::tempdir().unwrap();
    let cache = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("a.csv"), "name,qty\nwidget,3\ngadget,12\n").unwrap();
    std::fs::copy(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("assets/samples/office/workshop-plan.docx"),
        dir.path().join("b.docx"),
    )
    .unwrap();
    // LibreOffice starts only once `go` exists, so the window is measured
    // before there is a converted page, however busy the machine is.
    let go = dir.path().join("go");
    let held = dir.path().join("held-soffice");
    std::fs::write(
        &held,
        format!(
            "#!/bin/sh\nwhile [ ! -e '{}' ]; do sleep 0.05; done\nexec '{}' \"$@\"\n",
            go.display(),
            soffice.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&held, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    let env: [(&str, &Path); 2] = [("XDG_CACHE_HOME", cache.path()), ("COSMIC_EXT_PREVIEWER_SOFFICE", &held)];
    let mut gui = Gui::open_on_screen(&dir.path().join("a.csv"), "1920x1080", &env);
    gui.settle();
    let table = gui.geometry();
    gui.key_no_settle("Down");
    wait_until("the page's shape", Duration::from_secs(10), || gui.geometry() != table);
    let converting = gui.geometry();
    std::fs::write(&go, "").unwrap();
    wait_until("the converted page", Duration::from_secs(30), || white_share(&gui.capture()) > 0.3);
    gui.settle();
    let converted = gui.geometry();
    assert_ne!(table, converted, "the table and the page differ in shape");
    assert!(
        converted.0 > 360 && converted.0 < converted.1,
        "a portrait page, got {converted:?}"
    );
    // The file's A4 page sizes the window before LibreOffice lays it out,
    // so the converted page needs no second resize.
    assert_eq!(
        converting, converted,
        "the window has the converted page's size before the conversion"
    );
}

/// Opens a DOCX with a cold LibreOffice profile and waits until LibreOffice
/// is running for it.
fn open_while_converting(dir: &Path, cache: &Path, soffice: &Path) -> Gui {
    let file = dir.join("a.docx");
    std::fs::write(&file, docx(3)).unwrap();
    std::fs::write(dir.join("b.txt"), "next file").unwrap();
    let gui = Gui::open_with_env(&file, &[("XDG_CACHE_HOME", cache), ("COSMIC_EXT_PREVIEWER_SOFFICE", soffice)]);
    wait_until("LibreOffice to start", Duration::from_secs(10), || libreoffice_running(cache) > 0);
    gui
}

#[test]
fn moving_to_the_next_file_kills_libreoffice() {
    let Some(soffice) = libreoffice() else { return };
    let dir = tempfile::tempdir().unwrap();
    let cache = tempfile::tempdir().unwrap();
    let mut gui = open_while_converting(dir.path(), cache.path(), &soffice);
    gui.key("Down");
    assert_eq!(gui.title(), "b.txt");
    wait_until("LibreOffice to be killed", Duration::from_millis(500), || {
        libreoffice_running(cache.path()) == 0
    });
}

#[test]
fn closing_the_window_kills_libreoffice() {
    let Some(soffice) = libreoffice() else { return };
    let dir = tempfile::tempdir().unwrap();
    let cache = tempfile::tempdir().unwrap();
    let mut gui = open_while_converting(dir.path(), cache.path(), &soffice);
    // Esc closes the window, so there is nothing left to settle on.
    gui.key_no_settle("Escape");
    wait_until("the previewer to exit", Duration::from_secs(5), || !gui.running());
    let office = cache.path().join("cosmic-ext-previewer/office");
    assert!(!office.join("profiles/slot0").exists(), "a half-written profile is deleted");
    let left = std::fs::read_dir(&office).unwrap().flatten().filter(|e| e.file_name().to_string_lossy().starts_with("work-"));
    assert_eq!(left.count(), 0, "no work folder is left");
    wait_until("LibreOffice to be killed", Duration::from_millis(500), || {
        libreoffice_running(cache.path()) == 0
    });
}


/// A one-sheet workbook of text cells.
fn xlsx_of(rows: &[&[&str]]) -> Vec<u8> {
    let cells: String = rows
        .iter()
        .enumerate()
        .map(|(r, row)| {
            let cells: String = row
                .iter()
                .enumerate()
                .map(|(c, text)| {
                    let column = char::from(b'A' + c as u8);
                    format!(
                        r#"<c r="{column}{}" t="inlineStr"><is><t>{text}</t></is></c>"#,
                        r + 1
                    )
                })
                .collect();
            format!(r#"<row r="{}">{cells}</row>"#, r + 1)
        })
        .collect();
    let sheet = format!(
        r#"<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetData>{cells}</sheetData></worksheet>"#
    );
    zip_of(&[
        ("[Content_Types].xml", br#"<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="xml" ContentType="application/xml"/><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/></Types>"#),
        ("_rels/.rels", br#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="xl/workbook.xml"/></Relationships>"#),
        ("xl/workbook.xml", br#"<workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><sheets><sheet name="One" sheetId="1" r:id="rId1"/></sheets></workbook>"#),
        ("xl/_rels/workbook.xml.rels", br#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet1.xml"/></Relationships>"#),
        ("xl/worksheets/sheet1.xml", sheet.as_bytes()),
    ])
}

#[test]
fn a_small_sheet_fits_its_window_without_scrolling() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("beds.xlsx");
    let rows: [&[&str]; 3] = [
        &["plot", "crop", "planted", "notes"],
        &["north", "beans", "in May", "sow after the last frost"],
        &["south", "squash", "in June", "needs compost"],
    ];
    std::fs::write(&file, xlsx_of(&rows)).unwrap();
    let mut gui = Gui::open(&file);
    crate::common::assert_nothing_along_the_bottom(&gui.capture());
}
