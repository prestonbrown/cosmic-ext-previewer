// SPDX-License-Identifier: GPL-3.0-only

//! Tables of plain strings: the shared widget and its rules (which first
//! row is a header, which columns are numbers, what was left out), and the
//! delimited-text viewer (CSV, TSV and the semicolon/pipe variants) built on
//! them. Spreadsheets render through the same widget.

use crate::registry::{Rank, Viewer};
use mime::Mime;
use std::path::Path;

/// Body rows kept for display.
pub const MAX_ROWS: usize = 200;
/// Columns kept for display.
pub const MAX_COLS: usize = 40;
/// Longest cell shown, in characters.
pub const MAX_CELL_CHARS: usize = 60;

pub struct TableViewer;

impl Viewer for TableViewer {
    fn id(&self) -> &'static str {
        "table"
    }
    fn supports(&self, mime: &Mime, path: &Path) -> Rank {
        let ext = path
            .extension()
            .and_then(|e| e.to_str())
            .map(str::to_ascii_lowercase);
        if matches!(ext.as_deref(), Some("csv" | "tsv"))
            || matches!(mime.essence_str(), "text/csv" | "text/tab-separated-values")
        {
            Rank::Preferred
        } else {
            Rank::None
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct Table {
    /// Header row first, then up to `MAX_ROWS` body rows, every row padded
    /// to the same width.
    pub rows: Vec<Vec<String>>,
    /// Body rows past `MAX_ROWS`.
    pub more_rows: usize,
    /// Columns past `MAX_COLS`.
    pub more_cols: usize,
    pub delimiter: char,
    /// The file continues past the bytes that were read, so `more_rows` is a
    /// lower bound.
    pub input_truncated: bool,
    /// The first row names the columns; false when it is all numbers, so it
    /// is data and is not set in bold.
    pub has_header: bool,
    /// Per shown column: every body cell is a number, so it is right-aligned.
    pub numeric: Vec<bool>,
}

const CANDIDATES: [char; 4] = [',', '\t', ';', '|'];
/// Records inspected when sniffing.
const SNIFF_RECORDS: usize = 20;

/// Field counts of the first records of `text` when split on `delim`,
/// honoring double quotes (a quoted delimiter or newline does not count).
fn field_counts(text: &str, delim: char) -> Vec<usize> {
    let mut counts = Vec::new();
    let (mut fields, mut in_quotes, mut any) = (1usize, false, false);
    for c in text.chars() {
        match c {
            '"' => {
                in_quotes = !in_quotes;
                any = true;
            }
            '\n' if !in_quotes => {
                if any {
                    counts.push(fields);
                }
                fields = 1;
                any = false;
                if counts.len() == SNIFF_RECORDS {
                    return counts;
                }
            }
            c if c == delim && !in_quotes => {
                fields += 1;
                any = true;
            }
            '\r' => {}
            _ => any = true,
        }
    }
    if any && counts.len() < SNIFF_RECORDS {
        counts.push(fields);
    }
    counts
}

/// The delimiter that splits the first records into the same number of
/// fields most consistently; a comma when nothing does.
pub fn sniff_delimiter(text: &str) -> char {
    // Only the head decides; a bounded prefix keeps a giant first line cheap.
    let head: String = text.chars().take(64 * 1024).collect();
    let mut best = (',', 0usize, 0usize);
    for d in CANDIDATES {
        let counts = field_counts(&head, d);
        let Some(modal) = counts
            .iter()
            .copied()
            .max_by_key(|&m| counts.iter().filter(|&&c| c == m).count())
        else {
            continue;
        };
        if modal < 2 {
            continue;
        }
        let consistent = counts.iter().filter(|&&c| c == modal).count();
        if (consistent, modal) > (best.1, best.2) {
            best = (d, consistent, modal);
        }
    }
    best.0
}

/// `raw` on one line, cut to `MAX_CELL_CHARS` with an ellipsis.
pub fn clean_cell(raw: &str) -> String {
    let mut out = String::new();
    for (i, c) in raw.chars().enumerate() {
        if i == MAX_CELL_CHARS {
            out.push('…');
            break;
        }
        out.push(if c.is_control() { ' ' } else { c });
    }
    out
}

/// Whether a cell reads as a number: digits with an optional sign, decimal
/// point, exponent, thousands commas or trailing percent sign.
pub fn looks_numeric(cell: &str) -> bool {
    let t = cell.trim();
    let t = t.strip_suffix('%').unwrap_or(t).replace(',', "");
    t.starts_with(|c: char| c.is_ascii_digit() || matches!(c, '-' | '+' | '.'))
        && t.parse::<f64>().is_ok()
}

/// Whether the first row names the columns: no filled cell is a number and
/// they fill at least half the row (a lone title over a sheet is not one).
pub fn header_row(rows: &[Vec<String>]) -> bool {
    let Some(first) = rows.first() else {
        return false;
    };
    let filled: Vec<&String> = first.iter().filter(|c| !c.is_empty()).collect();
    !filled.is_empty()
        && filled.len() * 2 >= first.len()
        && filled.iter().all(|c| !looks_numeric(c))
}

/// Per column of `rows`: every filled body cell is a number, with at least
/// one, so the column aligns right.
pub fn numeric_columns(rows: &[Vec<String>], header: bool) -> Vec<bool> {
    let width = rows.iter().map(Vec::len).max().unwrap_or(0);
    (0..width)
        .map(|c| {
            let mut cells = rows
                .iter()
                .skip(usize::from(header))
                .filter_map(|r| r.get(c))
                .map(String::as_str)
                .filter(|s| !s.is_empty());
            let first = cells.next();
            first.is_some_and(looks_numeric) && cells.all(looks_numeric)
        })
        .collect()
}

/// The "…and N more" lines for rows and columns left out; `rows_exact` is
/// false when counting stopped early, so the row count is a lower bound.
pub fn overflow_notes(more_rows: u64, more_cols: u64, rows_exact: bool) -> Vec<String> {
    let plural = |n: u64| if n == 1 { "" } else { "s" };
    let mut notes = Vec::new();
    match (more_rows, rows_exact) {
        (0, true) => {}
        (0, false) => notes.push("…and more rows".to_string()),
        (n, false) => notes.push(format!("…and {}+ more rows", group_digits(n))),
        (n, true) => notes.push(format!("…and {} more row{}", group_digits(n), plural(n))),
    }
    if more_cols > 0 {
        notes.push(format!(
            "…and {} more column{}",
            group_digits(more_cols),
            plural(more_cols)
        ));
    }
    notes
}

/// `n` with commas between groups of three digits.
fn group_digits(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, ch) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

pub fn parse(text: &str, input_truncated: bool) -> Table {
    let text = if input_truncated {
        // The last line was cut mid-row; leave it out.
        text.rfind('\n').map_or(text, |i| &text[..=i])
    } else {
        text
    };
    let delimiter = sniff_delimiter(text);
    let mut reader = csv::ReaderBuilder::new()
        .has_headers(false)
        .flexible(true)
        .delimiter(delimiter as u8)
        .from_reader(text.as_bytes());
    let mut table = Table {
        delimiter,
        input_truncated,
        ..Table::default()
    };
    let mut widest = 0usize;
    let mut body_rows = 0usize;
    let mut record = csv::StringRecord::new();
    while let Ok(true) = reader.read_record(&mut record) {
        widest = widest.max(record.len());
        let is_header = table.rows.is_empty();
        if !is_header {
            body_rows += 1;
        }
        if is_header || body_rows <= MAX_ROWS {
            table
                .rows
                .push(record.iter().take(MAX_COLS).map(clean_cell).collect());
        }
    }
    table.more_rows = body_rows.saturating_sub(MAX_ROWS);
    table.more_cols = widest.saturating_sub(MAX_COLS);
    let width = widest.min(MAX_COLS);
    for row in &mut table.rows {
        row.resize(width, String::new());
    }
    table.has_header = header_row(&table.rows);
    table.numeric = numeric_columns(&table.rows, table.has_header);
    table
}

/// The "…and N more" lines under the table, if anything was left out.
pub fn notes(t: &Table) -> Vec<String> {
    overflow_notes(t.more_rows as u64, t.more_cols as u64, !t.input_truncated)
}

/// How the widget lays out its rows.
#[derive(Clone, Copy, Debug, Default)]
pub struct Options {
    /// The first row is column headings, set in bold.
    pub header: bool,
    /// A dimmed gutter of 1-based row numbers.
    pub row_numbers: bool,
}

fn dim(theme: &cosmic::Theme) -> cosmic::iced::widget::text::Style {
    let on = theme.cosmic().background(false).on;
    cosmic::iced::widget::text::Style {
        color: Some(cosmic::iced::Color {
            a: 0.55,
            ..on.into()
        }),
        selected_fill: theme.cosmic().accent.base.into(),
    }
}

/// Rows of strings as aligned columns: header in bold, numeric columns
/// right-aligned. Each column is one multi-line text, so rows line up and a
/// few hundred rows lay out as a few dozen widgets. Cells show through
/// `clean_cell`.
pub fn grid<'a, M: 'a>(rows: &[Vec<String>], options: Options) -> cosmic::Element<'a, M> {
    use cosmic::iced::alignment::Horizontal;
    use cosmic::iced::widget::text::Wrapping;
    use cosmic::widget;
    let spacing = cosmic::theme::spacing();
    let header = options.header && !rows.is_empty();
    let numeric = numeric_columns(rows, header);
    let body = &rows[usize::from(header).min(rows.len())..];
    let lines = |col: usize| -> String {
        let cells: Vec<String> = body
            .iter()
            .map(|r| r.get(col).map_or_else(String::new, |c| clean_cell(c)))
            .collect();
        cells.join("\n")
    };
    let mut columns = widget::row::with_capacity(numeric.len() + 1).spacing(spacing.space_m);
    if options.row_numbers {
        let first = usize::from(header) + 1;
        let numbers: Vec<String> = (first..first + body.len()).map(|n| n.to_string()).collect();
        let mut gutter = widget::column::with_capacity(2).align_x(Horizontal::Right);
        if header {
            gutter = gutter.push(widget::text::body(""));
        }
        columns = columns.push(
            gutter.push(
                widget::text::body(numbers.join("\n"))
                    .wrapping(Wrapping::None)
                    .class(cosmic::theme::Text::Custom(dim)),
            ),
        );
    }
    for (c, right) in numeric.iter().enumerate() {
        let align = if *right {
            Horizontal::Right
        } else {
            Horizontal::Left
        };
        let mut column = widget::column::with_capacity(2).align_x(align);
        if header {
            column = column.push(
                widget::text::body(clean_cell(rows[0].get(c).map_or("", String::as_str)))
                    .font(cosmic::font::bold())
                    .wrapping(Wrapping::None),
            );
        }
        columns = columns.push(
            column.push(
                widget::text::body(lines(c))
                    .wrapping(Wrapping::None)
                    .align_x(align),
            ),
        );
    }
    columns.into()
}

/// The size `grid` lays `rows` out at, measured with the renderer's fonts:
/// each column as wide as its widest cell, the columns `space_m` apart, and
/// one body line per row.
pub fn grid_extent(rows: &[Vec<String>], options: Options) -> cosmic::iced::Size {
    use crate::window_fit::measure;
    use cosmic::iced::Size;
    use cosmic::iced::widget::text::LineHeight;
    let spacing = cosmic::theme::spacing();
    let line = LineHeight::Absolute(measure::BODY_LINE_HEIGHT.into());
    let header = options.header && !rows.is_empty();
    let columns = numeric_columns(rows, header).len();
    let body = &rows[usize::from(header).min(rows.len())..];
    let measure_column = |cells: Vec<String>| {
        measure::block(
            &cells.join("\n"),
            cosmic::font::default(),
            measure::BODY_SIZE,
            line,
        )
    };
    let mut widths = Vec::with_capacity(columns + 1);
    if options.row_numbers {
        let first = usize::from(header) + 1;
        widths.push(measure_column(vec![(first + body.len()).to_string()]).width);
    }
    for c in 0..columns {
        let cells = body
            .iter()
            .map(|r| r.get(c).map_or_else(String::new, |cell| clean_cell(cell)))
            .collect();
        let mut width = measure_column(cells).width;
        if header {
            let title = clean_cell(rows[0].get(c).map_or("", String::as_str));
            width = width
                .max(measure::block(&title, cosmic::font::bold(), measure::BODY_SIZE, line).width);
        }
        widths.push(width);
    }
    let gaps = widths.len().saturating_sub(1) as f32 * f32::from(spacing.space_m);
    Size::new(
        widths.iter().sum::<f32>() + gaps,
        (body.len() + usize::from(header)) as f32 * measure::BODY_LINE_HEIGHT,
    )
}

/// The delimited-text table, scrolling both ways when it outgrows the
/// window, with the "…and N more" lines under it.
pub fn view<'a, M: 'a>(
    t: &'a Table,
    scroll_id: cosmic::iced::widget::Id,
) -> cosmic::Element<'a, M> {
    use cosmic::iced::Length;
    use cosmic::iced::widget::scrollable::{Direction, Scrollbar};
    use cosmic::widget;
    let spacing = cosmic::theme::spacing();
    let options = Options {
        header: t.has_header,
        row_numbers: false,
    };
    let mut body = widget::column::with_capacity(2)
        .spacing(spacing.space_s)
        .push(grid(&t.rows, options));
    for note in notes(t) {
        body = body.push(widget::text(note));
    }
    widget::scrollable(widget::container(body).padding(spacing.space_xxs))
        .id(scroll_id)
        .direction(Direction::Both {
            vertical: Scrollbar::default(),
            horizontal: Scrollbar::default(),
        })
        .width(Length::Fill)
        .height(Length::Fill)
        .into()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rank(name: &str) -> Rank {
        let p = Path::new(name);
        TableViewer.supports(&crate::filetype::detect(p), p)
    }

    #[test]
    fn claims_csv_and_tsv_files_only() {
        assert_eq!(rank("a.csv"), Rank::Preferred);
        assert_eq!(rank("a.TSV"), Rank::Preferred);
        assert_eq!(rank("a.txt"), Rank::None);
        assert_eq!(rank("a.json"), Rank::None);
    }

    #[test]
    fn sniffs_each_delimiter() {
        assert_eq!(sniff_delimiter("a,b,c\n1,2,3\n"), ',');
        assert_eq!(sniff_delimiter("a\tb\tc\n1\t2\t3\n"), '\t');
        assert_eq!(sniff_delimiter("a;b;c\n1;2;3\n"), ';');
        assert_eq!(sniff_delimiter("a|b|c\n1|2|3\n"), '|');
    }

    #[test]
    fn delimiters_inside_quotes_do_not_count() {
        let text = "\"h,h,h,h\"\tnote\nx\t\"a,b,c,d\"\ny\t\"e,f,g,h\"\n";
        assert_eq!(sniff_delimiter(text), '\t');
    }

    #[test]
    fn prose_defaults_to_comma() {
        assert_eq!(sniff_delimiter("just one column\nof words\n"), ',');
        assert_eq!(sniff_delimiter(""), ',');
    }

    #[test]
    fn the_first_row_is_the_header_and_quotes_are_unwrapped() {
        let t = parse("name,note\nann,\"hi, there\"\nbob,\"two\nlines\"\n", false);
        assert_eq!(t.delimiter, ',');
        assert_eq!(t.rows[0], ["name", "note"]);
        assert_eq!(t.rows[1], ["ann", "hi, there"]);
        // A newline inside a cell is shown as a space so rows stay one line.
        assert_eq!(t.rows[2], ["bob", "two lines"]);
        assert_eq!(t.more_rows, 0);
    }

    #[test]
    fn ragged_rows_are_padded_to_the_widest() {
        let t = parse("a,b,c\n1\n1,2,3,4\n", false);
        assert!(t.rows.iter().all(|r| r.len() == 4), "{:?}", t.rows);
    }

    #[test]
    fn rows_beyond_the_cap_are_counted() {
        let text: String = std::iter::once("h\n".to_string())
            .chain((0..MAX_ROWS + 37).map(|i| format!("{i}\n")))
            .collect();
        let t = parse(&text, false);
        assert_eq!(t.rows.len(), MAX_ROWS + 1);
        assert_eq!(t.more_rows, 37);
    }

    #[test]
    fn columns_beyond_the_cap_are_counted() {
        let line: Vec<String> = (0..MAX_COLS + 5).map(|i| format!("c{i}")).collect();
        let t = parse(&format!("{}\n{}\n", line.join(","), line.join(",")), false);
        assert_eq!(t.rows[0].len(), MAX_COLS);
        assert_eq!(t.more_cols, 5);
    }

    #[test]
    fn a_row_with_two_hundred_thousand_columns_is_handled_fast() {
        let line = ",".repeat(200_000);
        let text = format!("{line}\n{line}\n");
        let started = std::time::Instant::now();
        let t = parse(&text, false);
        assert!(started.elapsed() < std::time::Duration::from_secs(2));
        assert_eq!(t.rows[0].len(), MAX_COLS);
        assert_eq!(t.more_cols, 200_001 - MAX_COLS);
    }

    #[test]
    fn long_cells_are_shortened() {
        let t = parse(&format!("h\n{}\n", "x".repeat(500)), false);
        assert_eq!(t.rows[1][0].chars().count(), MAX_CELL_CHARS + 1);
        assert!(t.rows[1][0].ends_with('…'));
    }

    #[test]
    fn numeric_columns_are_detected_from_the_body() {
        let t = parse("name,qty,mixed\nann,3,1\nbob,-4.5,x\nzed,1e3,2\n", false);
        assert_eq!(t.numeric, [false, true, false]);
    }

    #[test]
    fn a_first_row_of_numbers_is_data_not_a_header() {
        let t = parse("1,2,3\n4,5,6\n", false);
        assert!(!t.has_header);
        assert_eq!(t.numeric, [true, true, true]);
        assert!(parse("a,b\n1,2\n", false).has_header);
    }

    #[test]
    fn a_header_only_file_has_no_numeric_columns() {
        let t = parse("a,b,c\n", false);
        assert_eq!(t.numeric, [false, false, false]);
    }

    #[test]
    fn a_cut_input_drops_its_partial_last_line() {
        let t = parse("a,b\n1,2\n3,", true);
        assert_eq!(t.rows.len(), 2);
        assert!(t.input_truncated);
    }

    #[test]
    fn notes_say_what_was_left_out() {
        let mut t = Table::default();
        assert!(notes(&t).is_empty());
        t.more_rows = 5;
        t.more_cols = 2;
        assert_eq!(notes(&t), ["…and 5 more rows", "…and 2 more columns"]);
        t.input_truncated = true;
        assert_eq!(notes(&t)[0], "…and 5+ more rows");
        t.more_rows = 0;
        assert_eq!(notes(&t)[0], "…and more rows");
        assert_eq!(
            overflow_notes(1234, 1, true),
            ["…and 1,234 more rows", "…and 1 more column"]
        );
        assert_eq!(overflow_notes(1, 0, false), ["…and 1+ more rows"]);
    }

    #[test]
    fn a_header_is_words_filling_most_of_the_first_row() {
        let rows = |r: &[&[&str]]| -> Vec<Vec<String>> {
            r.iter().map(|row| row.iter().map(|c| c.to_string()).collect()).collect()
        };
        assert!(header_row(&rows(&[&["Part", "Qty"], &["bolt", "4"]])));
        assert!(header_row(&rows(&[&["name"]])), "one column");
        assert!(!header_row(&rows(&[&["2024", "2025"], &["1", "2"]])), "numbers");
        assert!(!header_row(&rows(&[&["Title", "", "", ""], &["a", "b", "c", "d"]])), "a title row");
        assert!(!header_row(&rows(&[&["Name", "12"], &["a", "1"]])), "a number among the words");
        assert!(!header_row(&[]));
    }

    #[test]
    fn numbers_may_carry_thousands_commas_and_percent_signs() {
        assert!(looks_numeric("1,200"));
        assert!(looks_numeric("12.5%"));
        assert!(looks_numeric("-3e2"));
        assert!(!looks_numeric("inf"));
        assert!(!looks_numeric("12 apples"));
        assert!(!looks_numeric(""));
    }

    #[test]
    fn invalid_quoting_still_yields_rows() {
        let t = parse("a,b\n\"unterminated,1\n2,3\n", false);
        assert!(!t.rows.is_empty());
    }
}
