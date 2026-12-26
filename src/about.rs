//! The header bar's menu and the two pages it opens in the context drawer:
//! the keyboard shortcuts and About.

use crate::app::Message;
use crate::quick_switch::Switch;
use crate::shortcuts;
use cosmic::Element;
use cosmic::iced::Length;
use cosmic::iced::widget::text::Wrapping;
use cosmic::widget::{self, about::About, settings};

pub const NAME: &str = "Previewer";
const REPOSITORY: &str = env!("CARGO_PKG_REPOSITORY");
const MENU_WIDTH: f32 = 240.0;
const DRAWER_MAX_WIDTH: f32 = 480.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Drawer {
    Shortcuts,
    About,
}

impl Drawer {
    pub fn title(self) -> &'static str {
        match self {
            Self::Shortcuts => "Keyboard shortcuts",
            // The page shows the app's name itself.
            Self::About => "",
        }
    }
}

pub fn about() -> About {
    About::default()
        .name(NAME)
        .icon(widget::icon::from_name(crate::APP_ID))
        .version(env!("CARGO_PKG_VERSION"))
        .author("Preston Brown")
        .comments("Quick file previews for the COSMIC™ desktop")
        .license("GPL-3.0-only")
        .license_url("https://spdx.org/licenses/GPL-3.0-only")
        .links([
            ("Source code", REPOSITORY.to_owned()),
            ("Support", format!("{REPOSITORY}/issues")),
        ])
}

/// How wide the drawer may be in a window this wide.
pub fn drawer_width(window: f32) -> f32 {
    window.min(DRAWER_MAX_WIDTH)
}

/// The header bar's button and, while open, the menu under it. `open_file`
/// lists Open…; `switch` is the quick preview switch, where there is one.
pub fn menu_button(
    open: bool,
    open_file: bool,
    switch: Option<&Switch>,
) -> Element<'static, Message> {
    let button = widget::button::icon(widget::icon::from_name("view-more-symbolic"))
        .on_press(Message::ToggleMenu);
    let popover = widget::popover(button);
    if !open {
        return popover.into();
    }
    let item = |label: String, message: Message| {
        widget::button::custom(widget::text::body(label))
            .class(cosmic::theme::Button::MenuItem)
            .width(Length::Fill)
            .padding([8, 16])
            .on_press(message)
    };
    let mut items: Vec<Element<'static, Message>> = Vec::new();
    if open_file {
        items.push(item("Open…".to_owned(), Message::OpenDialog).into());
    }
    if let Some(switch) = switch {
        items.push(crate::start::menu_switch(switch));
    }
    if !items.is_empty() {
        items.push(widget::divider::horizontal::light().into());
    }
    items.extend([
        item(
            "Keyboard shortcuts…".to_owned(),
            Message::ToggleDrawer(Drawer::Shortcuts),
        )
        .into(),
        widget::divider::horizontal::light().into(),
        item(
            format!("About {NAME}…"),
            Message::ToggleDrawer(Drawer::About),
        )
        .into(),
    ]);
    let menu = widget::column::with_children(items)
        .padding([8, 0])
        .spacing(4)
        .width(Length::Fixed(MENU_WIDTH));
    popover
        .popup(widget::container(menu).class(cosmic::theme::Container::Dropdown))
        .position(widget::popover::Position::Bottom)
        .on_close(Message::CloseMenu)
        .into()
}

/// What the drawer shows for `page`.
pub fn page(page: Drawer, about: &About) -> Element<'_, Message> {
    match page {
        Drawer::About => widget::about(about, |url| Message::OpenUrl(url.to_owned())),
        Drawer::Shortcuts => {
            let sections = shortcuts::groups().into_iter().map(|(title, rows)| {
                let mut section = settings::section().title(title);
                for (label, keys) in rows {
                    // The keys keep their width and the label wraps, so a
                    // narrow drawer cuts neither off.
                    section = section.add(settings::item_row(vec![
                        widget::text::body(label)
                            .wrapping(Wrapping::Word)
                            .width(Length::Fill)
                            .into(),
                        widget::text::body(keys).wrapping(Wrapping::None).into(),
                    ]));
                }
                section.into()
            });
            settings::view_column(sections.collect()).into()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn about_shows_the_version_in_cargo_toml() {
        let manifest = include_str!("../Cargo.toml");
        let package = manifest.split("[package]").nth(1).unwrap();
        let version = package
            .lines()
            .find_map(|l| l.strip_prefix("version = "))
            .unwrap();
        let shown = format!("{:?}", about());
        assert!(
            shown.contains(&format!("version: Some({version})")),
            "{shown}"
        );
    }
}
