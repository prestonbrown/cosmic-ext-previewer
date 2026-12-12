// SPDX-License-Identifier: GPL-3.0-only

//! A read-only table of plain strings: row numbers, aligned columns, an
//! optional bold header row, scrolling both ways. Any viewer with rows of
//! text (spreadsheets, CSV, tables inside documents) can show it.

use cosmic::iced::Length;
use cosmic::iced::alignment::Horizontal;
use cosmic::iced::widget::text::Wrapping;
use cosmic::{Element, widget};

/// Characters of a cell shown before it is cut with an ellipsis.
pub const SHOWN_CELL_CHARS: usize = 40;

/// How the caller wants the rows laid out.
#[derive(Clone, Copy, Debug, Default)]
pub struct Options {
    /// The first row is column headings: bold, apart from the rows below.
    pub header: bool,
    /// A gutter with 1-based row numbers.
    pub row_numbers: bool,
}

/// Whether every filled cell of column `col` below the header is a number,
/// with at least one filled: such columns align right.
pub fn is_numeric_column(rows: &[Vec<String>], col: usize, header: bool) -> bool {
    let mut any = false;
    for row in rows.iter().skip(usize::from(header)) {
        let Some(cell) = row.get(col).filter(|c| !c.is_empty()) else {
            continue;
        };
        if cell.replace(',', "").trim_end_matches('%').parse::<f64>().is_err() {
            return false;
        }
        any = true;
    }
    any
}

/// `cell` on one line, cut to `SHOWN_CELL_CHARS`.
pub fn shown(cell: &str) -> String {
    let mut out: String = cell
        .chars()
        .take(SHOWN_CELL_CHARS)
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    if cell.chars().nth(SHOWN_CELL_CHARS).is_some() {
        out.push('…');
    }
    out
}

/// Text of the lines of one column, one per row.
fn column_lines<'r>(rows: impl Iterator<Item = &'r Vec<String>>, col: usize) -> String {
    let lines: Vec<String> = rows
        .map(|row| row.get(col).map_or_else(String::new, |c| shown(c)))
        .collect();
    lines.join("\n")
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

/// The table as one element. Each column is a single multi-line text, so
/// the rows line up and a few hundred rows lay out as a few dozen widgets.
pub fn view<'a, M: 'a>(rows: &[Vec<String>], options: Options) -> Element<'a, M> {
    let spacing = cosmic::theme::spacing();
    let width = rows.iter().map(Vec::len).max().unwrap_or(0);
    let header = options.header && !rows.is_empty();
    let body_rows = || rows.iter().skip(usize::from(header));
    let mut columns = widget::row::with_capacity(width + 1).spacing(spacing.space_m);
    if options.row_numbers {
        let first = usize::from(header) + 1;
        let numbers: Vec<String> = (first..first + body_rows().count())
            .map(|n| n.to_string())
            .collect();
        let mut gutter = widget::column::with_capacity(2);
        if header {
            gutter = gutter.push(widget::text::body(""));
        }
        gutter = gutter.push(
            widget::text::body(numbers.join("\n"))
                .wrapping(Wrapping::None)
                .align_x(Horizontal::Right)
                .class(cosmic::theme::Text::Custom(dim)),
        );
        columns = columns.push(gutter);
    }
    for col in 0..width {
        let align = if is_numeric_column(rows, col, header) {
            Horizontal::Right
        } else {
            Horizontal::Left
        };
        let mut column = widget::column::with_capacity(2);
        if header {
            column = column.push(
                widget::text::body(shown(rows[0].get(col).map_or("", String::as_str)))
                    .font(cosmic::font::bold())
                    .wrapping(Wrapping::None)
                    .align_x(align),
            );
        }
        column = column.push(
            widget::text::body(column_lines(body_rows(), col))
                .wrapping(Wrapping::None)
                .align_x(align),
        );
        columns = columns.push(column.align_x(match align {
            Horizontal::Right => cosmic::iced::Alignment::End,
            _ => cosmic::iced::Alignment::Start,
        }));
    }
    widget::container(columns)
        .padding(spacing.space_xxs)
        .width(Length::Shrink)
        .into()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rows(cells: &[&[&str]]) -> Vec<Vec<String>> {
        cells
            .iter()
            .map(|r| r.iter().map(|c| c.to_string()).collect())
            .collect()
    }

    #[test]
    fn numeric_columns_ignore_the_header_and_blanks() {
        let t = rows(&[&["Name", "Total"], &["a", "1,200"], &["b", ""], &["c", "12.5%"]]);
        assert!(is_numeric_column(&t, 1, true));
        assert!(!is_numeric_column(&t, 0, true));
        assert!(!is_numeric_column(&t, 1, false), "the header word is not a number");
        assert!(!is_numeric_column(&t, 5, true), "a column with nothing in it");
    }

    #[test]
    fn long_cells_are_cut_with_an_ellipsis() {
        let long = "é".repeat(SHOWN_CELL_CHARS + 5);
        let s = shown(&long);
        assert_eq!(s.chars().count(), SHOWN_CELL_CHARS + 1);
        assert!(s.ends_with('…'));
        assert_eq!(shown("short"), "short");
        assert_eq!(shown("two\nlines"), "two lines");
    }

    #[test]
    fn column_lines_keep_one_line_per_row_even_when_empty() {
        let t = rows(&[&["a", "b"], &["c"], &["", "d"]]);
        assert_eq!(column_lines(t.iter(), 1), "b\n\nd");
    }
}
