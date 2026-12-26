// SPDX-License-Identifier: GPL-3.0-only

//! The window shown without a file, and the quick preview switch it shares
//! with the header bar's menu.

use crate::app::Message;
use crate::quick_switch::{Problem, Switch};
use cosmic::app::Task;
use cosmic::iced::alignment::Horizontal;
use cosmic::iced::{Alignment, Length};
use cosmic::{Element, widget};
use std::path::PathBuf;

const URI_LIST: &str = "text/uri-list";

/// The file chooser, answered through the desktop portal.
pub fn choose_file() -> Task<Message> {
    cosmic::task::future(async {
        use cosmic::dialog::file_chooser;
        let picked = file_chooser::open::Dialog::new()
            .title("Open a file")
            .open_file()
            .await;
        match picked {
            Ok(response) => Message::OpenPaths(response.url().to_file_path().into_iter().collect()),
            Err(file_chooser::Error::Cancelled) => Message::None,
            Err(e) => {
                say!("{}: cannot choose a file: {e}", crate::BIN_NAME);
                Message::None
            }
        }
    })
}

/// The local files a dropped `text/uri-list` names.
fn dropped_paths(data: &[u8]) -> Vec<PathBuf> {
    String::from_utf8_lossy(data)
        .lines()
        .filter_map(|line| crate::dbus::uri_to_path(line.trim()))
        .collect()
}

pub fn view(switch: Option<&Switch>) -> Element<'static, Message> {
    let spacing = cosmic::theme::spacing();
    let mut column = widget::column::with_capacity(3)
        .push(widget::button::suggested("Open a file…").on_press(Message::OpenDialog))
        .push(widget::text::body("or drop one here"))
        .spacing(spacing.space_s)
        .align_x(Horizontal::Center)
        .width(Length::Fill);
    if let Some(switch) = switch {
        let key = switch.key.as_deref().unwrap_or("Alt+Space");
        let row = widget::settings::item::builder("Quick preview")
            .description(format!("Press {key} on a file in COSMIC Files"))
            .toggler(switch.key.is_some(), Message::QuickSwitch);
        let mut section = widget::settings::section().add(row);
        if let Some(problem) = &switch.problem {
            section = section.add(problem_view(problem));
        }
        column = column.push(widget::container(section).padding([spacing.space_l, 0, 0, 0]));
    }
    let content = widget::container(column)
        .center(Length::Fill)
        .padding(spacing.space_s);
    widget::dnd_destination(content, vec![URI_LIST.into()])
        .on_finish(|_, data, _, _, _| Message::OpenPaths(dropped_paths(&data)))
        .into()
}

/// The switch as a menu entry, with what kept it from turning under it.
pub fn menu_switch(switch: &Switch) -> Element<'static, Message> {
    let spacing = cosmic::theme::spacing();
    let row = widget::row::with_capacity(2)
        .push(widget::text::body("Quick preview").width(Length::Fill))
        .push(widget::toggler(switch.key.is_some()).on_toggle(Message::QuickSwitch))
        .align_y(Alignment::Center)
        .spacing(spacing.space_xs);
    let mut column = widget::column::with_capacity(2)
        .push(row)
        .spacing(spacing.space_xxs);
    if let Some(problem) = &switch.problem {
        column = column.push(problem_view(problem));
    }
    widget::container(column).padding([4, 16]).into()
}

fn problem_view(problem: &Problem) -> Element<'static, Message> {
    let spacing = cosmic::theme::spacing();
    let mut column = widget::column::with_capacity(3).spacing(spacing.space_xxs);
    match problem {
        Problem::Taken { key, by, others } => {
            column = column.push(widget::text::body(format!("{key} is used by: {by}")));
            if others.is_empty() {
                column = column.push(widget::text::body("Change it in COSMIC Settings."));
            }
            for other in others {
                column = column.push(
                    widget::button::standard(format!("Use {other}"))
                        .on_press(Message::QuickKey(other.clone())),
                );
            }
        }
        Problem::Failed(why) => column = column.push(widget::text::body(why.clone())),
    }
    column.into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_uri_list_gives_the_local_files() {
        let data = b"# c\r\nfile:///home/a/My%20pic.png\r\nhttps://example.org/x\r\n";
        assert_eq!(
            dropped_paths(data),
            vec![PathBuf::from("/home/a/My pic.png")]
        );
    }
}
