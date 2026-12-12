// SPDX-License-Identifier: GPL-3.0-only

//! The office view: sheet tabs over a table, a document's text, or the
//! package's own picture, under a note line while LibreOffice works or when
//! it is missing.

use super::document::{Block, Document};
use super::sheet::{self, Sheet};
use super::{Shown, State};
use crate::viewers::table;
use cosmic::iced::Length;
use cosmic::iced::widget::scrollable::{Direction, Scrollbar};
use cosmic::{Element, widget};

/// "…and 1,234 more rows" for the parts of a sheet past the caps.
pub fn overflow_line(sheet: &Sheet) -> Option<String> {
    let plural = |n: u64, what: &str| {
        format!("{} more {what}{}", group_digits(n), if n == 1 { "" } else { "s" })
    };
    let mut parts = Vec::new();
    if sheet.more_rows > 0 {
        parts.push(plural(sheet.more_rows, "row"));
    }
    if sheet.more_cols > 0 {
        parts.push(plural(sheet.more_cols, "column"));
    }
    if parts.is_empty() {
        return None;
    }
    let lead = if sheet.counted { "…and " } else { "…and at least " };
    Some(format!("{lead}{}", parts.join(" and ")))
}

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

fn scroll_both<'a, M: 'a>(content: impl Into<Element<'a, M>>) -> Element<'a, M> {
    widget::scrollable(content)
        .direction(Direction::Both {
            vertical: Scrollbar::default(),
            horizontal: Scrollbar::default(),
        })
        .width(Length::Fill)
        .height(Length::Fill)
        .into()
}

fn sheets_view<'a, M: Clone + 'static>(
    book: &'a sheet::Workbook,
    current: usize,
    on_sheet: &impl Fn(usize) -> M,
) -> Element<'a, M> {
    let spacing = cosmic::theme::spacing();
    let mut column = widget::column::with_capacity(3).spacing(spacing.space_xxs);
    if book.sheets.len() > 1 || book.more_sheets > 0 {
        let mut tabs = widget::row::with_capacity(book.sheets.len() + 1).spacing(spacing.space_xxxs);
        for (i, s) in book.sheets.iter().enumerate() {
            let label = if s.name.is_empty() {
                format!("Sheet {}", i + 1)
            } else {
                s.name.clone()
            };
            let button = if i == current {
                widget::button::suggested(label)
            } else {
                widget::button::text(label)
            };
            tabs = tabs.push(button.on_press(on_sheet(i)));
        }
        if book.more_sheets > 0 {
            tabs = tabs.push(widget::text::caption(format!(
                "+{} more sheets",
                book.more_sheets
            )));
        }
        column = column.push(
            widget::scrollable(tabs.align_y(cosmic::iced::Alignment::Center))
                .direction(Direction::Horizontal(Scrollbar::default()))
                .width(Length::Fill),
        );
    }
    let Some(sheet) = book.sheets.get(current) else {
        return widget::container(widget::text("no sheets in this file"))
            .center(Length::Fill)
            .into();
    };
    if sheet.rows.is_empty() {
        column = column.push(
            widget::container(widget::text("this sheet is empty")).center(Length::Fill),
        );
        return column.into();
    }
    let options = table::Options {
        header: sheet::has_header(&sheet.rows),
        row_numbers: true,
    };
    column = column.push(scroll_both(table::view(&sheet.rows, options)));
    if let Some(line) = overflow_line(sheet) {
        column = column.push(widget::text::caption(line));
    }
    column.into()
}

fn document_view<'a, M: 'a>(doc: &Document) -> Element<'a, M> {
    let spacing = cosmic::theme::spacing();
    let mut column = widget::column::with_capacity(doc.blocks.len() + 1).spacing(spacing.space_xs);
    for block in &doc.blocks {
        let item: Element<'a, M> = match block {
            Block::Heading(0, t) => widget::text::title2(t.clone()).into(),
            Block::Heading(1, t) => widget::text::title3(t.clone()).into(),
            Block::Heading(2, t) => widget::text::title4(t.clone()).into(),
            Block::Heading(_, t) => widget::text::heading(t.clone()).into(),
            Block::Paragraph(t) => widget::text::body(t.clone()).into(),
            Block::ListItem(level, t) => widget::container(widget::text::body(format!("•  {t}")))
                .padding([0, 0, 0, spacing.space_m * (u16::from(*level) + 1)])
                .into(),
            Block::Table(rows) => scroll_both_horizontal(table::view(
                rows,
                table::Options {
                    header: sheet::has_header(rows),
                    row_numbers: false,
                },
            )),
        };
        column = column.push(item);
    }
    if doc.truncated {
        column = column.push(widget::text::caption("…the rest is not shown"));
    }
    widget::scrollable(
        widget::container(column)
            .padding(spacing.space_m)
            .width(Length::Fill)
            .max_width(900.0),
    )
    .width(Length::Fill)
    .height(Length::Fill)
    .into()
}

fn scroll_both_horizontal<'a, M: 'a>(content: Element<'a, M>) -> Element<'a, M> {
    widget::scrollable(content)
        .direction(Direction::Horizontal(Scrollbar::default()))
        .width(Length::Fill)
        .into()
}

fn centered<'a, M: 'a>(text: String) -> Element<'a, M> {
    widget::container(widget::text(text)).center(Length::Fill).into()
}

/// The whole office view; `on_sheet` makes the message that shows a sheet.
pub fn view<'a, M: Clone + 'static>(state: &'a State, on_sheet: impl Fn(usize) -> M) -> Element<'a, M> {
    let spacing = cosmic::theme::spacing();
    let body: Element<'a, M> = match &state.shown {
        Shown::Loading if state.conversion == super::Conversion::Running => {
            return centered("Converting…".to_string());
        }
        Shown::Loading => return centered("loading…".to_string()),
        Shown::Failed(_) => return centered("Converting…".to_string()),
        Shown::Sheets { book, current } => sheets_view(book, *current, &on_sheet),
        Shown::Document(doc) => document_view(doc),
        Shown::Picture(handle) => widget::container(
            widget::image(handle.clone())
                .width(Length::Fill)
                .height(Length::Fill)
                .content_fit(cosmic::iced::ContentFit::Contain),
        )
        .center(Length::Fill)
        .into(),
    };
    let mut column = widget::column::with_capacity(2)
        .spacing(spacing.space_xxs)
        .padding(spacing.space_xxs);
    if let Some(note) = state.note() {
        column = column.push(widget::container(widget::text::caption(note)).center_x(Length::Fill));
    }
    column
        .push(body)
        .width(Length::Fill)
        .height(Length::Fill)
        .into()
}
