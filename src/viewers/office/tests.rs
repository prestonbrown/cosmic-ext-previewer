// SPDX-License-Identifier: GPL-3.0-only

use super::package::testing::{write, zip_of};
use super::*;
use std::time::Instant;

const CT: &str = r#"<?xml version="1.0" encoding="UTF-8"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/xl/workbook.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml"/><Override PartName="/xl/worksheets/sheet1.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml"/><Override PartName="/xl/worksheets/sheet2.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml"/><Override PartName="/xl/sharedStrings.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sharedStrings+xml"/></Types>"#;
const ROOT_RELS: &str = r#"<?xml version="1.0" encoding="UTF-8"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="xl/workbook.xml"/></Relationships>"#;
const WORKBOOK: &str = r#"<?xml version="1.0" encoding="UTF-8"?><workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><sheets><sheet name="Costs" sheetId="1" r:id="rId1"/><sheet name="Notes" sheetId="2" r:id="rId2"/></sheets></workbook>"#;
const WORKBOOK_RELS: &str = r#"<?xml version="1.0" encoding="UTF-8"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet1.xml"/><Relationship Id="rId2" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet2.xml"/><Relationship Id="rId3" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/sharedStrings" Target="sharedStrings.xml"/></Relationships>"#;

fn sheet_xml(rows: &str) -> String {
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?><worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetData>{rows}</sheetData></worksheet>"#
    )
}

fn shared(strings: &[&str]) -> String {
    let items: String = strings.iter().map(|s| format!("<si><t>{s}</t></si>")).collect();
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?><sst xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" count="{n}" uniqueCount="{n}">{items}</sst>"#,
        n = strings.len()
    )
}

fn xlsx(sheet1: &str, sheet2: &str, strings: &str) -> Vec<u8> {
    zip_of(&[
        ("[Content_Types].xml", CT.as_bytes()),
        ("_rels/.rels", ROOT_RELS.as_bytes()),
        ("xl/workbook.xml", WORKBOOK.as_bytes()),
        ("xl/_rels/workbook.xml.rels", WORKBOOK_RELS.as_bytes()),
        ("xl/worksheets/sheet1.xml", sheet1.as_bytes()),
        ("xl/worksheets/sheet2.xml", sheet2.as_bytes()),
        ("xl/sharedStrings.xml", strings.as_bytes()),
    ])
}

fn sample_xlsx() -> Vec<u8> {
    let s1 = sheet_xml(concat!(
        r#"<row r="1"><c r="A1" t="s"><v>0</v></c><c r="B1" t="s"><v>1</v></c><c r="C1" t="s"><v>2</v></c></row>"#,
        r#"<row r="2"><c r="A2" t="s"><v>3</v></c><c r="B2"><v>42</v></c><c r="C2"><f>B2*2</f><v>84</v></c></row>"#,
        r#"<row r="3"><c r="A3" t="inlineStr"><is><t>inline</t></is></c><c r="B3"><v>0.1</v></c><c r="C3" t="b"><v>1</v></c></row>"#,
    ));
    let s2 = sheet_xml(r#"<row r="2"><c r="B2" t="s"><v>4</v></c></row>"#);
    xlsx(&s1, &s2, &shared(&["Item", "Count", "Double", "bolts", "second sheet"]))
}

fn cancel() -> CancelToken {
    CancelToken::default()
}

fn sheets(p: &Path, kind: Kind) -> sheet::Workbook {
    match load(p, kind, &cancel()) {
        Ok(Preview::Sheets(b)) => b,
        other => panic!("not sheets: {other:?}"),
    }
}

const XLSX: Kind = Kind::Spreadsheet(sheet::Format::Xlsx);
const ODS: Kind = Kind::Spreadsheet(sheet::Format::Ods);

#[test]
fn xlsx_shows_every_sheet_with_cached_formula_values() {
    let (_d, p) = write("t.xlsx", &sample_xlsx());
    let book = sheets(&p, XLSX);
    assert_eq!(book.sheets.len(), 2);
    let s = &book.sheets[0];
    assert_eq!(s.name, "Costs");
    assert_eq!(
        s.rows,
        vec![
            vec!["Item", "Count", "Double"],
            vec!["bolts", "42", "84"],
            vec!["inline", "0.1", "TRUE"],
        ]
    );
    assert!(sheet::has_header(&s.rows));
    assert_eq!((s.more_rows, s.more_cols), (0, 0));
    // A sheet whose data starts at B2 keeps its A1 origin.
    assert_eq!(book.sheets[1].rows, vec![vec!["", ""], vec!["", "second sheet"]]);
}

#[test]
fn xlsx_counts_what_lies_past_the_caps_without_building_it() {
    // A1 and the last cell of the sheet: a dense range would be 17 billion
    // cells.
    let s1 = sheet_xml(concat!(
        r#"<row r="1"><c r="A1"><v>1</v></c></row>"#,
        r#"<row r="1048576"><c r="XFD1048576"><v>2</v></c></row>"#,
    ));
    let (_d, p) = write("far.xlsx", &xlsx(&s1, &sheet_xml(""), &shared(&[])));
    let start = Instant::now();
    let book = sheets(&p, XLSX);
    assert!(start.elapsed().as_secs() < 5);
    let s = &book.sheets[0];
    assert_eq!(s.rows.len(), 1);
    assert_eq!(s.rows[0].len(), sheet::MAX_COLS);
    assert_eq!(s.more_rows, 1_048_576 - sheet::MAX_ROWS as u64);
    assert_eq!(s.more_cols, 16_384 - sheet::MAX_COLS as u64);
    assert!(s.counted);
}

#[test]
fn xlsx_whose_shared_strings_inflate_past_the_cap_is_refused() {
    let mut huge = String::from(r#"<sst xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">"#);
    let item = format!("<si><t>{}</t></si>", "a".repeat(1000));
    while huge.len() as u64 <= package::MAX_ENTRY_BYTES {
        huge.push_str(&item);
    }
    huge.push_str("</sst>");
    let (_d, p) = write("bomb.xlsx", &xlsx(&sheet_xml(""), &sheet_xml(""), &huge));
    assert!(std::fs::metadata(&p).unwrap().len() < 2_000_000, "the bomb is small on disk");
    let err = load(&p, XLSX, &cancel()).unwrap_err();
    assert!(err.contains("too large"), "{err}");
}

#[test]
fn malformed_spreadsheets_are_errors_not_panics() {
    let broken = xlsx("<worksheet><sheetData><row r=\"1\"><c r=\"A1\"", "", "");
    let (_d, p) = write("broken.xlsx", &broken);
    assert!(load(&p, XLSX, &cancel()).is_err());
    let (_d2, junk) = write("junk.xls", b"\xd0\xcf\x11\xe0 not a real compound file");
    assert!(load(&junk, Kind::Spreadsheet(sheet::Format::Xls), &cancel()).is_err());
    let (_d3, ods) = write("broken.ods", &zip_of(&[("content.xml", b"<office:document-content><table:table")]));
    assert!(load(&ods, ODS, &cancel()).is_err());
}

fn ods(body: &str) -> Vec<u8> {
    let content = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?><office:document-content xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0" xmlns:table="urn:oasis:names:tc:opendocument:xmlns:table:1.0" xmlns:text="urn:oasis:names:tc:opendocument:xmlns:text:1.0"><office:body><office:spreadsheet>{body}</office:spreadsheet></office:body></office:document-content>"#
    );
    zip_of(&[
        ("mimetype", b"application/vnd.oasis.opendocument.spreadsheet"),
        ("content.xml", content.as_bytes()),
    ])
}

#[test]
fn ods_reads_text_values_repeats_and_sheets() {
    let body = concat!(
        r#"<table:table table:name="Plan">"#,
        r#"<table:table-row><table:table-cell office:value-type="string"><text:p>Part</text:p></table:table-cell><table:table-cell office:value-type="string"><text:p>Qty</text:p></table:table-cell></table:table-row>"#,
        r#"<table:table-row table:number-rows-repeated="2"><table:table-cell office:value-type="string"><text:p>M3<text:s text:c="2"/>bolt &amp; nut</text:p></table:table-cell><table:table-cell office:value-type="float" office:value="4"/></table:table-row>"#,
        r#"<table:table-row><table:table-cell table:number-columns-repeated="3"/><table:table-cell office:value-type="float" office:value="1.5"><text:p>1.50</text:p></table:table-cell></table:table-row>"#,
        r#"<table:table-row table:number-rows-repeated="1048570"><table:table-cell table:number-columns-repeated="1024"/></table:table-row>"#,
        r#"</table:table><table:table table:name="Empty"/>"#,
    );
    let (_d, p) = write("t.ods", &ods(body));
    let book = sheets(&p, ODS);
    assert_eq!(book.sheets.len(), 2);
    let s = &book.sheets[0];
    assert_eq!(s.name, "Plan");
    assert_eq!(
        s.rows,
        vec![
            vec!["Part", "Qty", "", ""],
            vec!["M3  bolt & nut", "4", "", ""],
            vec!["M3  bolt & nut", "4", "", ""],
            vec!["", "", "", "1.50"],
        ]
    );
    assert_eq!((s.more_rows, s.more_cols), (0, 0), "trailing empty rows are not data");
    assert_eq!(book.sheets[1].name, "Empty");
    assert!(book.sheets[1].rows.is_empty());
}

#[test]
fn an_ods_repeat_bomb_stays_within_the_caps() {
    // Every cell of the sheet filled through repeats: calamine would expand
    // this to 100 million cells.
    let body = r#"<table:table table:name="Bomb"><table:table-row table:number-rows-repeated="1048576"><table:table-cell table:number-columns-repeated="16384" office:value-type="float" office:value="7"/></table:table-row></table:table>"#;
    let (_d, p) = write("bomb.ods", &ods(body));
    let start = Instant::now();
    let book = sheets(&p, ODS);
    assert!(start.elapsed().as_secs() < 2, "{:?}", start.elapsed());
    let s = &book.sheets[0];
    assert_eq!(s.rows.len(), sheet::MAX_ROWS);
    assert!(s.rows.iter().all(|r| r.len() == sheet::MAX_COLS && r.iter().all(|c| c == "7")));
    assert_eq!(s.more_rows, 1_048_576 - sheet::MAX_ROWS as u64);
    assert_eq!(s.more_cols, 16_384 - sheet::MAX_COLS as u64);
}

#[test]
fn ods_with_more_sheets_than_the_cap_counts_the_rest() {
    let body: String = (0..sheet::MAX_SHEETS + 3)
        .map(|i| format!(r#"<table:table table:name="S{i}"><table:table-row><table:table-cell office:value-type="string"><text:p>x</text:p></table:table-cell></table:table-row></table:table>"#))
        .collect();
    let (_d, p) = write("many.ods", &ods(&body));
    let book = sheets(&p, ODS);
    assert_eq!(book.sheets.len(), sheet::MAX_SHEETS);
    assert_eq!(book.more_sheets, 3);
}

const W_NS: &str = r#"xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main""#;

fn docx(body: &str, styles: Option<&str>) -> Vec<u8> {
    let doc = format!(r#"<?xml version="1.0" encoding="UTF-8"?><w:document {W_NS}><w:body>{body}</w:body></w:document>"#);
    let mut entries: Vec<(&str, &[u8])> = vec![("word/document.xml", doc.as_bytes())];
    let styles = styles.map(|s| format!(r#"<?xml version="1.0"?><w:styles {W_NS}>{s}</w:styles>"#));
    if let Some(s) = &styles {
        entries.push(("word/styles.xml", s.as_bytes()));
    }
    zip_of(&entries)
}

fn para(style: Option<&str>, text: &str) -> String {
    let ppr = style.map_or(String::new(), |s| format!(r#"<w:pPr><w:pStyle w:val="{s}"/></w:pPr>"#));
    format!("<w:p>{ppr}<w:r><w:t>{text}</w:t></w:r></w:p>")
}

#[test]
fn docx_keeps_headings_lists_tables_and_content_controls() {
    use document::Block;
    let body = [
        para(Some("Title"), "Report"),
        // A localized style id resolved through styles.xml.
        para(Some("berschrift1"), "Intro"),
        r#"<w:p><w:r><w:t xml:space="preserve">Hello </w:t></w:r><w:r><w:tab/><w:t>world</w:t></w:r></w:p>"#.to_string(),
        r#"<w:p><w:pPr><w:numPr><w:ilvl w:val="1"/><w:numId w:val="3"/></w:numPr></w:pPr><w:r><w:t>nested item</w:t></w:r></w:p>"#.to_string(),
        r#"<w:tbl><w:tr><w:tc><w:p><w:r><w:t>Name</w:t></w:r></w:p></w:tc><w:tc><w:p><w:r><w:t>Qty</w:t></w:r></w:p></w:tc></w:tr><w:tr><w:tc><w:p><w:r><w:t>a</w:t></w:r></w:p></w:tc><w:tc><w:p><w:r><w:t>1</w:t></w:r></w:p></w:tc></w:tr></w:tbl>"#.to_string(),
        format!("<w:sdt><w:sdtContent>{}</w:sdtContent></w:sdt>", para(None, "inside a control")),
        para(None, ""),
    ]
    .concat();
    let styles = r#"<w:style w:type="paragraph" w:styleId="berschrift1"><w:name w:val="heading 1"/></w:style>"#;
    let (_d, p) = write("t.docx", &docx(&body, Some(styles)));
    let Ok(Preview::Document(doc)) = load(&p, Kind::Docx, &cancel()) else {
        panic!("not a document");
    };
    assert_eq!(
        doc.blocks,
        vec![
            Block::Heading(0, "Report".into()),
            Block::Heading(1, "Intro".into()),
            Block::Paragraph("Hello  world".into()),
            Block::ListItem(1, "nested item".into()),
            Block::Table(vec![vec!["Name".into(), "Qty".into()], vec!["a".into(), "1".into()]]),
            Block::Paragraph("inside a control".into()),
        ]
    );
    assert!(!doc.truncated);
}

#[test]
fn a_huge_docx_is_cut_at_the_block_cap() {
    let body = para(None, "line").repeat(document::MAX_BLOCKS + 10);
    let (_d, p) = write("long.docx", &docx(&body, None));
    let Ok(Preview::Document(doc)) = load(&p, Kind::Docx, &cancel()) else {
        panic!("not a document");
    };
    assert_eq!(doc.blocks.len(), document::MAX_BLOCKS);
    assert!(doc.truncated);
}

#[test]
fn hostile_docx_xml_is_refused() {
    let lol = r#"<?xml version="1.0"?><!DOCTYPE d [<!ENTITY a "aaaaaaaaaa"><!ENTITY b "&a;&a;&a;&a;&a;&a;&a;&a;&a;&a;"><!ENTITY c "&b;&b;&b;&b;&b;&b;&b;&b;&b;&b;">]><w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:body><w:p><w:r><w:t>&c;</w:t></w:r></w:p></w:body></w:document>"#;
    let (_d, p) = write("lol.docx", &zip_of(&[("word/document.xml", lol.as_bytes())]));
    assert!(load(&p, Kind::Docx, &cancel()).is_err());
    let (_d2, p2) = write("bad.docx", &zip_of(&[("word/document.xml", b"<w:document><w:body><w:p>")]));
    assert!(load(&p2, Kind::Docx, &cancel()).is_err());
    let (_d3, p3) = write("empty.docx", &zip_of(&[("other.xml", b"<a/>")]));
    assert!(load(&p3, Kind::Docx, &cancel()).is_err());
}

fn png(w: u32, h: u32) -> Vec<u8> {
    let img = image::RgbaImage::from_pixel(w, h, image::Rgba([10, 200, 30, 255]));
    let mut out = Vec::new();
    img.write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Png)
        .unwrap();
    out
}

fn jpeg(w: u32, h: u32) -> Vec<u8> {
    let img = image::RgbImage::from_pixel(w, h, image::Rgb([200, 30, 10]));
    let mut out = Vec::new();
    img.write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Jpeg)
        .unwrap();
    out
}

#[test]
fn odf_documents_show_their_embedded_thumbnail() {
    let (_d, p) = write("t.odt", &zip_of(&[("Thumbnails/thumbnail.png", &png(181, 256))]));
    match load(&p, Kind::Odt, &cancel()) {
        Ok(Preview::Picture(img)) => assert_eq!((img.width(), img.height()), (181, 256)),
        other => panic!("{other:?}"),
    }
    let (_d2, bare) = write("bare.odp", &zip_of(&[("content.xml", b"<a/>")]));
    assert!(load(&bare, Kind::Odp, &cancel()).is_err());
    let (_d3, big) = write("big.odt", &zip_of(&[("Thumbnails/thumbnail.png", &png(package::MAX_PICTURE_SIDE + 1, 1))]));
    assert!(load(&big, Kind::Odt, &cancel()).is_err(), "an oversized picture is refused");
}

const P_NS: &str = r#"xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main""#;

fn slide(title: &str, body: &str) -> String {
    format!(
        r#"<p:sld {P_NS}><p:cSld><p:spTree><p:sp><p:nvSpPr><p:nvPr><p:ph type="title"/></p:nvPr></p:nvSpPr><p:txBody><a:p><a:r><a:t>{title}</a:t></a:r></a:p></p:txBody></p:sp><p:sp><p:txBody><a:p><a:r><a:t>{body}</a:t></a:r></a:p></p:txBody></p:sp></p:spTree></p:cSld></p:sld>"#
    )
}

#[test]
fn pptx_prefers_its_thumbnail_and_falls_back_to_slide_text_in_order() {
    use document::Block;
    let s1 = slide("First", "one");
    let s2 = slide("Second", "two");
    let s10 = slide("Tenth", "ten");
    let slides: Vec<(&str, &[u8])> = vec![
        ("ppt/slides/slide10.xml", s10.as_bytes()),
        ("ppt/slides/slide2.xml", s2.as_bytes()),
        ("ppt/slides/slide1.xml", s1.as_bytes()),
    ];
    let (_d, p) = write("t.pptx", &zip_of(&slides));
    let Ok(Preview::Document(doc)) = load(&p, Kind::Pptx, &cancel()) else {
        panic!("not slide text");
    };
    assert_eq!(
        doc.blocks,
        vec![
            Block::Heading(1, "Slide 1".into()),
            Block::Heading(2, "First".into()),
            Block::Paragraph("one".into()),
            Block::Heading(1, "Slide 2".into()),
            Block::Heading(2, "Second".into()),
            Block::Paragraph("two".into()),
            Block::Heading(1, "Slide 3".into()),
            Block::Heading(2, "Tenth".into()),
            Block::Paragraph("ten".into()),
        ]
    );
    let thumb = jpeg(64, 48);
    let mut with_thumb = slides.clone();
    with_thumb.push(("docProps/thumbnail.jpeg", &thumb));
    let (_d2, p2) = write("thumb.pptx", &zip_of(&with_thumb));
    assert!(matches!(load(&p2, Kind::Pptx, &cancel()), Ok(Preview::Picture(_))));
}

#[test]
fn binary_documents_have_nothing_built_in() {
    let (_d, p) = write("old.doc", b"\xd0\xcf\x11\xe0");
    assert!(matches!(load(&p, Kind::Doc, &cancel()), Ok(Preview::Nothing)));
}

#[test]
fn kinds_come_from_extension_then_mime() {
    assert_eq!(Kind::of("application/octet-stream", Path::new("/x/A.XLSM")), Some(XLSX));
    assert_eq!(Kind::of("application/octet-stream", Path::new("/x/a.odp")), Some(Kind::Odp));
    assert_eq!(
        Kind::of("application/vnd.openxmlformats-officedocument.wordprocessingml.document", Path::new("/x/noext")),
        Some(Kind::Docx)
    );
    assert_eq!(Kind::of("application/zip", Path::new("/x/a.zip")), None);
    assert_eq!(Kind::of("model/3mf", Path::new("/x/a.3mf")), None);
    assert!(!XLSX.wants_conversion());
    assert!(Kind::Rtf.wants_conversion());
}

fn state(kind: Kind, converting: bool) -> State {
    let converter = converting.then(|| convert::Converter {
        soffice: PathBuf::from("/nonexistent/soffice"),
        cache: PathBuf::from("/nonexistent/cache"),
        limit: convert::TIME_LIMIT,
    });
    State::new(Path::new("/x/a.docx"), kind, converter)
}

#[test]
fn the_view_gives_up_only_when_neither_job_has_anything() {
    // Reader failed, LibreOffice still working: keep waiting.
    let mut s = state(Kind::Docx, true);
    s.loaded(Err("bad".into()));
    assert_eq!(s.give_up(), None);
    s.conversion_failed("crashed".into());
    assert_eq!(s.give_up().as_deref(), Some("LibreOffice could not convert this file: crashed"));
    // No LibreOffice: a binary document says how to get a preview.
    let mut s = state(Kind::Doc, false);
    s.loaded(Ok(Preview::Nothing));
    assert_eq!(s.give_up().as_deref(), Some(missing_libreoffice_note(in_flatpak())));
    // A built-in preview stays up when the conversion fails, with a note.
    let mut s = state(Kind::Docx, true);
    s.loaded(Ok(Preview::Document(document::Document::default())));
    assert_eq!(s.note().as_deref(), Some("Converting with LibreOffice…"));
    s.conversion_failed("crashed".into());
    assert_eq!(s.give_up(), None);
    assert!(s.note().unwrap().contains("crashed"));
    // Spreadsheets never convert and carry no note.
    let s = state(XLSX, true);
    assert_eq!(s.conversion, Conversion::Off);
    assert_eq!(s.note(), None);
    assert_eq!(
        state(Kind::Docx, false).note().as_deref(),
        Some(missing_libreoffice_note(in_flatpak()))
    );
}

#[test]
fn the_flatpak_does_not_ask_for_libreoffice() {
    assert!(missing_libreoffice_note(false).starts_with("Install LibreOffice"));
    let sandboxed = missing_libreoffice_note(true);
    assert!(!sandboxed.contains("Install"), "{sandboxed}");
    assert!(sandboxed.contains("Flatpak"), "{sandboxed}");
}

#[test]
fn sheet_steps_stay_inside_the_workbook() {
    let (_d, p) = write("t.xlsx", &sample_xlsx());
    let mut s = State::new(&p, XLSX, None);
    s.loaded(load(&p, XLSX, &cancel()));
    let current = |s: &State| match &s.shown {
        Shown::Sheets { current, .. } => *current,
        _ => panic!(),
    };
    s.step_sheet(-1);
    assert_eq!(current(&s), 0);
    s.step_sheet(1);
    s.step_sheet(1);
    assert_eq!(current(&s), 1);
    s.show_sheet(7);
    assert_eq!(current(&s), 1);
    s.show_sheet(0);
    assert_eq!(current(&s), 0);
}

#[test]
fn numbers_read_as_a_spreadsheet_shows_them() {
    assert_eq!(sheet::format_number(84.0), "84");
    assert_eq!(sheet::format_number(0.1 + 0.2), "0.3");
    assert_eq!(sheet::format_number(-2.5), "-2.5");
    assert_eq!(sheet::format_number(1234567.891), "1234567.891");
    assert_eq!(sheet::format_number(1e20), "100000000000000000000");
}

#[test]
fn thumbnails_use_the_embedded_picture_or_draw_the_first_rows() {
    let lim = Duration::from_secs(5);
    let (_d, odt) = write("t.odt", &zip_of(&[("Thumbnails/thumbnail.png", &png(100, 140))]));
    let img = thumb::render(&odt, Kind::Odt, 64, &cancel(), lim).unwrap();
    assert_eq!((img.width(), img.height()), (46, 64));
    let (_d2, x) = write("t.xlsx", &sample_xlsx());
    let grid = thumb::render(&x, XLSX, 128, &cancel(), lim).unwrap();
    assert_eq!((grid.width(), grid.height()), (128, 128));
    // The header band is shaded, the paper below it white.
    assert_ne!(grid.get_pixel(1, 1), grid.get_pixel(1, 128 - 2));
    let (_d3, docx_file) = write("t.docx", &docx(&para(None, "x"), None));
    assert!(thumb::render(&docx_file, Kind::Docx, 64, &cancel(), lim).is_err());
    assert!(thumb::render(&docx_file, Kind::Doc, 64, &cancel(), lim).is_err());
}

#[test]
fn a_header_row_is_words_over_more_rows() {
    let rows = |r: &[&[&str]]| -> Vec<Vec<String>> {
        r.iter().map(|row| row.iter().map(|c| c.to_string()).collect()).collect()
    };
    assert!(sheet::has_header(&rows(&[&["Part", "Qty"], &["bolt", "4"]])));
    assert!(!sheet::has_header(&rows(&[&["Part", "Qty"]])), "nothing under it");
    assert!(!sheet::has_header(&rows(&[&["2024", "2025"], &["1", "2"]])), "numbers");
    assert!(!sheet::has_header(&rows(&[&["Title", "", "", ""], &["a", "b", "c", "d"]])), "a title row");
}

#[test]
fn an_ods_cell_repeated_across_columns_fills_each_column() {
    let body = r#"<table:table table:name="R"><table:table-row><table:table-cell table:number-columns-repeated="3" office:value-type="string"><text:p>x</text:p></table:table-cell><table:table-cell office:value-type="float" office:value="2"/></table:table-row></table:table>"#;
    let (_d, p) = write("rep.ods", &ods(body));
    assert_eq!(sheets(&p, ODS).sheets[0].rows, vec![vec!["x", "x", "x", "2"]]);
}

#[test]
fn text_documents_have_letter_pages_and_presentations_slides() {
    for kind in [Kind::Docx, Kind::Doc, Kind::Odt, Kind::Rtf] {
        assert!(kind.has_letter_pages(), "{kind:?}");
    }
    for kind in [Kind::Pptx, Kind::Ppt, Kind::Odp] {
        assert!(!kind.has_letter_pages(), "{kind:?}");
    }
}
