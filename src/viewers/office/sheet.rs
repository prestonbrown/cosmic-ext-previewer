// SPDX-License-Identifier: GPL-3.0-only

//! Spreadsheets as capped grids of display strings. XLSX and XLS go through
//! calamine; ODS through a streaming reader here, because calamine expands
//! repeated ODS rows and columns into up to 100 million cells.

use super::package::{self, Budget, Package};
use calamine::{DataRef, Reader, SheetType, SheetVisible};
use std::path::Path;

/// Rows and columns kept per sheet; the rest are counted, not stored.
pub const MAX_ROWS: usize = 200;
pub const MAX_COLS: usize = 40;
/// Sheets read from one workbook.
pub const MAX_SHEETS: usize = 32;
/// Characters kept per cell.
pub const MAX_CELL_CHARS: usize = 120;
/// Cells looked at per sheet when counting what lies past the caps.
const MAX_SCANNED_CELLS: u64 = 4_000_000;
/// Cells calamine may build for a whole XLS workbook (it reads every sheet).
const MAX_XLS_CELLS: usize = 4_000_000;
/// Spreadsheet limits on rows and columns.
const SHEET_ROWS: u64 = 1_048_576;
const SHEET_COLS: u64 = 16_384;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    Xlsx,
    Xls,
    Ods,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Sheet {
    pub name: String,
    /// Rows from A1, each `MAX_COLS` wide at most; trailing empty rows and
    /// columns are dropped.
    pub rows: Vec<Vec<String>>,
    /// Rows and columns holding data past the caps.
    pub more_rows: u64,
    pub more_cols: u64,
    /// False when counting stopped early, so the counts are lower bounds.
    pub counted: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Workbook {
    pub sheets: Vec<Sheet>,
    /// Sheets past `MAX_SHEETS`.
    pub more_sheets: usize,
}

/// Collects cells into the capped grid while tracking the data's extent.
struct Grid {
    cells: Vec<Vec<String>>,
    last_row: Option<u64>,
    last_col: Option<u64>,
    scanned: u64,
}

impl Grid {
    fn new() -> Self {
        Self {
            cells: Vec::new(),
            last_row: None,
            last_col: None,
            scanned: 0,
        }
    }

    /// Records a non-empty `text` at (`row`, `col`), zero-based.
    fn put(&mut self, row: u64, col: u64, text: String) {
        if text.is_empty() {
            return;
        }
        self.mark(row, col);
        if row < MAX_ROWS as u64 && col < MAX_COLS as u64 {
            let (r, c) = (row as usize, col as usize);
            if self.cells.len() <= r {
                self.cells.resize(r + 1, Vec::new());
            }
            let line = &mut self.cells[r];
            if line.len() <= c {
                line.resize(c + 1, String::new());
            }
            line[c] = text;
        }
    }

    /// Extends the data's extent to (`row`, `col`) without storing a cell.
    fn mark(&mut self, row: u64, col: u64) {
        self.last_row = Some(self.last_row.map_or(row, |r| r.max(row)));
        self.last_col = Some(self.last_col.map_or(col, |c| c.max(col)));
    }

    fn finish(self, name: String, counted: bool) -> Sheet {
        let rows_total = self.last_row.map_or(0, |r| r + 1);
        let cols_total = self.last_col.map_or(0, |c| c + 1);
        let width = cols_total.min(MAX_COLS as u64) as usize;
        let mut rows = self.cells;
        for row in &mut rows {
            row.resize(width, String::new());
        }
        Sheet {
            name,
            rows,
            more_rows: rows_total.saturating_sub(MAX_ROWS as u64),
            more_cols: cols_total.saturating_sub(MAX_COLS as u64),
            counted,
        }
    }
}

/// `text` cut to `MAX_CELL_CHARS`, on one line.
pub fn clip(text: &str) -> String {
    let mut out = String::with_capacity(text.len().min(MAX_CELL_CHARS * 4));
    for (n, ch) in text.chars().enumerate() {
        if n == MAX_CELL_CHARS {
            out.push('…');
            break;
        }
        out.push(if ch.is_control() { ' ' } else { ch });
    }
    out.trim_end().to_string()
}

/// A number as a spreadsheet shows it in a general format: integers
/// without a fraction, others to at most ten significant digits.
pub fn format_number(v: f64) -> String {
    if !v.is_finite() {
        return v.to_string();
    }
    if v.fract() == 0.0 && v.abs() < 1e15 {
        return format!("{}", v as i64);
    }
    let digits = (10 - v.abs().log10().floor() as i32 - 1).clamp(0, 15) as usize;
    let s = format!("{v:.digits$}");
    if s.contains('.') {
        s.trim_end_matches('0').trim_end_matches('.').to_string()
    } else {
        s
    }
}

fn format_datetime(dt: &calamine::ExcelDateTime) -> String {
    if dt.is_duration() {
        let secs = (dt.as_f64() * 86_400.0).round() as i64;
        let sign = if secs < 0 { "-" } else { "" };
        let secs = secs.abs();
        return format!("{sign}{}:{:02}:{:02}", secs / 3600, secs / 60 % 60, secs % 60);
    }
    let (y, mo, d, h, mi, s, _) = dt.to_ymd_hms_milli();
    let v = dt.as_f64();
    if v.fract() == 0.0 {
        format!("{y:04}-{mo:02}-{d:02}")
    } else if v < 1.0 {
        format!("{h:02}:{mi:02}:{s:02}")
    } else {
        format!("{y:04}-{mo:02}-{d:02} {h:02}:{mi:02}")
    }
}

/// A cell's value as text. Formula cells carry their cached result.
pub fn display(value: &DataRef<'_>) -> String {
    match value {
        DataRef::Int(i) => i.to_string(),
        DataRef::Float(f) => format_number(*f),
        DataRef::String(s) => clip(s),
        DataRef::SharedString(s) => clip(s),
        DataRef::Bool(b) => if *b { "TRUE" } else { "FALSE" }.to_string(),
        DataRef::DateTime(dt) => format_datetime(dt),
        DataRef::DateTimeIso(s) | DataRef::DurationIso(s) => clip(s),
        DataRef::Error(e) => e.to_string(),
        DataRef::Empty => String::new(),
    }
}

fn data_ref(value: &calamine::Data) -> DataRef<'_> {
    use calamine::Data;
    match value {
        Data::Int(i) => DataRef::Int(*i),
        Data::Float(f) => DataRef::Float(*f),
        Data::String(s) => DataRef::SharedString(s),
        Data::Bool(b) => DataRef::Bool(*b),
        Data::DateTime(d) => DataRef::DateTime(*d),
        Data::DateTimeIso(s) => DataRef::SharedString(s),
        Data::DurationIso(s) => DataRef::SharedString(s),
        Data::Error(e) => DataRef::Error(e.clone()),
        Data::Empty => DataRef::Empty,
    }
}

/// The sheets a reader should show: visible worksheets, or every worksheet
/// when none is visible.
fn shown_sheets(meta: &[calamine::Sheet]) -> Vec<String> {
    let work: Vec<&calamine::Sheet> = meta
        .iter()
        .filter(|s| s.typ == SheetType::WorkSheet)
        .collect();
    let visible: Vec<String> = work
        .iter()
        .filter(|s| s.visible == SheetVisible::Visible)
        .map(|s| s.name.clone())
        .collect();
    if visible.is_empty() {
        work.iter().map(|s| s.name.clone()).collect()
    } else {
        visible
    }
}

pub fn load(path: &Path, format: Format, budget: &Budget) -> Result<Workbook, String> {
    match format {
        Format::Xlsx => load_xlsx(path, budget),
        Format::Xls => load_xls(path, budget),
        Format::Ods => load_ods(path, budget),
    }
}

/// Whether calamine reads the zip entry `name` whole when it opens an XLSX
/// (everything but the worksheets, which it streams, and binary media).
fn read_whole_by_calamine(name: &str) -> bool {
    let xml = name.ends_with(".xml") || name.ends_with(".rels");
    let worksheet = name.starts_with("xl/worksheets/") && !name.contains("_rels");
    xml && !worksheet
}

fn load_xlsx(path: &Path, budget: &Budget) -> Result<Workbook, String> {
    package::check_inflated_sizes(path, budget, read_whole_by_calamine)?;
    let reader = package::open_file(path, budget)?;
    let mut book: calamine::Xlsx<_> =
        calamine::open_workbook_from_rs(reader).map_err(|e: calamine::XlsxError| e.to_string())?;
    let names = shown_sheets(book.sheets_metadata());
    let mut out = Workbook {
        more_sheets: names.len().saturating_sub(MAX_SHEETS),
        ..Workbook::default()
    };
    for name in names.into_iter().take(MAX_SHEETS) {
        budget.check()?;
        let mut cells = match book.worksheet_cells_reader(&name) {
            Ok(c) => c,
            Err(e) => return Err(format!("sheet {name}: {e}")),
        };
        let mut grid = Grid::new();
        let mut counted = true;
        while let Some(cell) = cells.next_cell().map_err(|e| e.to_string())? {
            grid.scanned += 1;
            if grid.scanned > MAX_SCANNED_CELLS {
                counted = false;
                break;
            }
            let (r, c) = cell.get_position();
            grid.put(u64::from(r), u64::from(c), display(cell.get_value()));
        }
        drop(cells);
        out.sheets.push(grid.finish(name, counted));
    }
    Ok(out)
}

fn load_xls(path: &Path, budget: &Budget) -> Result<Workbook, String> {
    let reader = package::open_file(path, budget)?;
    let mut options = calamine::XlsOptions::default();
    options.max_cells = MAX_XLS_CELLS;
    let mut book =
        calamine::Xls::new_with_options(reader, options).map_err(|e| e.to_string())?;
    let names = shown_sheets(book.sheets_metadata());
    let mut out = Workbook {
        more_sheets: names.len().saturating_sub(MAX_SHEETS),
        ..Workbook::default()
    };
    for name in names.into_iter().take(MAX_SHEETS) {
        budget.check()?;
        let range = book.worksheet_range(&name).map_err(|e| e.to_string())?;
        let mut grid = Grid::new();
        if let Some((r0, c0)) = range.start() {
            for (r, c, v) in range.used_cells() {
                grid.put(
                    u64::from(r0) + r as u64,
                    u64::from(c0) + c as u64,
                    display(&data_ref(v)),
                );
            }
        }
        out.sheets.push(grid.finish(name, true));
    }
    Ok(out)
}

/// The ODS reader's position inside `content.xml`.
#[derive(Default)]
struct OdsCursor {
    /// Depth of `table:table` elements; cells of nested tables are text.
    tables: usize,
    row: u64,
    col: u64,
    row_repeat: u64,
    /// The current row's non-empty cells: (column, repeat, text).
    row_cells: Vec<(u64, u64, String)>,
    cell: Option<OdsCell>,
}

struct OdsCell {
    repeat: u64,
    /// `office:value` and friends, used when the cell has no text.
    value: String,
    text: String,
    paragraphs: usize,
}

impl OdsCell {
    fn push_text(&mut self, s: &str) {
        let room = (MAX_CELL_CHARS + 1).saturating_sub(self.text.chars().count());
        self.text.extend(s.chars().take(room));
    }
}

fn attr(e: &quick_xml::events::BytesStart<'_>, key: &str) -> Option<String> {
    e.attributes()
        .flatten()
        .find(|a| a.key.as_ref() == key)
        .and_then(|a| a.normalized_value(quick_xml::XmlVersion::Implicit1_0).ok())
        .map(|v| v.into_owned())
}

/// A repeat-count attribute, 1 when absent, at most `max`.
fn repeat(e: &quick_xml::events::BytesStart<'_>, key: &str, max: u64) -> u64 {
    attr(e, key)
        .and_then(|v| v.parse::<u64>().ok())
        .unwrap_or(1)
        .clamp(1, max)
}

fn is_cell(name: &str) -> bool {
    matches!(name, "table:table-cell" | "table:covered-table-cell")
}

/// Stores the finished row's cells, repeats included, and moves down.
fn end_ods_row(grid: &mut Grid, cur: &mut OdsCursor) {
    let rows_stored = cur
        .row_repeat
        .min((MAX_ROWS as u64).saturating_sub(cur.row));
    for (col, rep, text) in cur.row_cells.drain(..) {
        let cols_stored = rep.min((MAX_COLS as u64).saturating_sub(col));
        for r in 0..rows_stored {
            for c in 0..cols_stored {
                grid.put(cur.row + r, col + c, text.clone());
            }
        }
        grid.mark(cur.row + cur.row_repeat - 1, col + rep - 1);
        grid.scanned += 1;
    }
    cur.row = (cur.row + cur.row_repeat).min(SHEET_ROWS);
}

fn load_ods(path: &Path, budget: &Budget) -> Result<Workbook, String> {
    use quick_xml::events::Event;
    let mut pkg = Package::open(path, budget)?;
    let entry = pkg
        .stream("content.xml")?
        .ok_or("no content.xml in this file")?;
    let mut xml = quick_xml::Reader::from_reader(std::io::BufReader::new(entry));
    let mut buf = Vec::new();
    let mut book = Workbook::default();
    // The sheet being read, or None past MAX_SHEETS.
    let mut sheet: Option<(String, Grid)> = None;
    let mut cur = OdsCursor::default();
    loop {
        buf.clear();
        let event = xml
            .read_event_into(&mut buf)
            .map_err(|e| format!("bad XML in content.xml: {e}"))?;
        let top = cur.tables == 1;
        match event {
            Event::Start(e) if e.name().as_ref() == "table:table" => {
                cur.tables += 1;
                if cur.tables == 1 {
                    cur.row = 0;
                    if book.sheets.len() < MAX_SHEETS {
                        sheet = Some((attr(&e, "table:name").unwrap_or_default(), Grid::new()));
                    } else {
                        book.more_sheets += 1;
                    }
                }
            }
            Event::Empty(e) if cur.tables == 0 && e.name().as_ref() == "table:table" => {
                if book.sheets.len() < MAX_SHEETS {
                    let name = attr(&e, "table:name").unwrap_or_default();
                    book.sheets.push(Grid::new().finish(name, true));
                } else {
                    book.more_sheets += 1;
                }
            }
            Event::End(e) if e.name().as_ref() == "table:table" => {
                if top && let Some((name, grid)) = sheet.take() {
                    book.sheets.push(grid.finish(name, true));
                }
                cur.tables = cur.tables.saturating_sub(1);
            }
            Event::Start(e) if top && e.name().as_ref() == "table:table-row" => {
                cur.row_repeat = repeat(&e, "table:number-rows-repeated", SHEET_ROWS);
                cur.col = 0;
                cur.row_cells.clear();
            }
            Event::Empty(e) if top && e.name().as_ref() == "table:table-row" => {
                let rows = repeat(&e, "table:number-rows-repeated", SHEET_ROWS);
                cur.row = (cur.row + rows).min(SHEET_ROWS);
            }
            Event::End(e) if top && e.name().as_ref() == "table:table-row" => {
                match sheet.as_mut() {
                    Some((_, grid)) => {
                        end_ods_row(grid, &mut cur);
                        if grid.scanned > MAX_SCANNED_CELLS {
                            return Err("too many cells".to_string());
                        }
                    }
                    None => cur.row_cells.clear(),
                }
            }
            Event::Start(e) if top && cur.cell.is_none() && is_cell(e.name().as_ref()) => {
                cur.cell = Some(OdsCell {
                    repeat: repeat(&e, "table:number-columns-repeated", SHEET_COLS),
                    value: ods_value(&e),
                    text: String::new(),
                    paragraphs: 0,
                });
            }
            Event::Empty(e) if top && cur.cell.is_none() && is_cell(e.name().as_ref()) => {
                let rep = repeat(&e, "table:number-columns-repeated", SHEET_COLS);
                let value = clip(&ods_value(&e));
                if !value.is_empty() {
                    cur.row_cells.push((cur.col, rep, value));
                }
                cur.col = (cur.col + rep).min(SHEET_COLS);
            }
            Event::End(e) if top && is_cell(e.name().as_ref()) => {
                if let Some(cell) = cur.cell.take() {
                    let text = if cell.text.trim().is_empty() {
                        clip(&cell.value)
                    } else {
                        clip(&cell.text)
                    };
                    if !text.is_empty() {
                        cur.row_cells.push((cur.col, cell.repeat, text));
                    }
                    cur.col = (cur.col + cell.repeat).min(SHEET_COLS);
                }
            }
            Event::Start(e) if e.name().as_ref() == "text:p" => {
                if let Some(cell) = cur.cell.as_mut() {
                    if cell.paragraphs > 0 {
                        cell.push_text(" ");
                    }
                    cell.paragraphs += 1;
                }
            }
            Event::Empty(e) if e.name().as_ref() == "text:s" => {
                if let Some(cell) = cur.cell.as_mut() {
                    let n = repeat(&e, "text:c", MAX_CELL_CHARS as u64) as usize;
                    cell.push_text(&" ".repeat(n));
                }
            }
            Event::Empty(e) if matches!(e.name().as_ref(), "text:tab" | "text:line-break") => {
                if let Some(cell) = cur.cell.as_mut() {
                    cell.push_text(" ");
                }
            }
            Event::Text(t) => {
                if let Some(cell) = cur.cell.as_mut() {
                    cell.push_text(&t.xml10_content());
                }
            }
            Event::CData(t) => {
                if let Some(cell) = cur.cell.as_mut() {
                    cell.push_text(&t.xml10_content());
                }
            }
            Event::GeneralRef(r) => {
                if let Some(cell) = cur.cell.as_mut()
                    && let Ok(s) = quick_xml::escape::unescape(&format!("&{};", r.xml10_content()))
                {
                    cell.push_text(&s);
                }
            }
            Event::Eof => break,
            _ => {}
        }
    }
    Ok(book)
}

/// The typed value an ODS cell carries in its attributes.
fn ods_value(e: &quick_xml::events::BytesStart<'_>) -> String {
    let kind = attr(e, "office:value-type").unwrap_or_default();
    let key: &str = match kind.as_str() {
        "float" | "percentage" | "currency" => "office:value",
        "date" => "office:date-value",
        "time" => "office:time-value",
        "boolean" => "office:boolean-value",
        "string" => "office:string-value",
        _ => return String::new(),
    };
    let raw = attr(e, key).unwrap_or_default();
    match kind.as_str() {
        "float" | "percentage" | "currency" => raw
            .parse::<f64>()
            .map(format_number)
            .unwrap_or(raw),
        "boolean" => raw.to_ascii_uppercase(),
        _ => raw,
    }
}

/// Whether the first row reads as column headings: at least two filled
/// cells, none of them a number, above at least one more row.
pub fn has_header(rows: &[Vec<String>]) -> bool {
    let Some(first) = rows.first() else {
        return false;
    };
    let filled: Vec<&String> = first.iter().filter(|c| !c.is_empty()).collect();
    rows.len() > 1
        && filled.len() >= 2
        && filled.len() * 2 >= first.len()
        && filled.iter().all(|c| c.parse::<f64>().is_err())
}
