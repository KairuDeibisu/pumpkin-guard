//! Chat components, written like WorldEdit's `TextComponent`.

use std::cell::Cell;

pub use pumpkin_plugin_api::common::NamedColor as Color;
use pumpkin_plugin_api::text::TextComponent;

/// The component changes by value, the `Cell` lets parts be pushed to a shared text.
pub struct Text(Cell<Option<TextComponent>>);

impl From<TextComponent> for Text {
    fn from(component: TextComponent) -> Self {
        Self(Cell::new(Some(component)))
    }
}

pub fn plain(text: &str) -> Text {
    TextComponent::text(text).into()
}

pub fn of(text: &str, color: Color) -> Text {
    TextComponent::text(text).color_named(color).into()
}

/// With `§` codes.
pub fn legacy(text: &str) -> Text {
    TextComponent::from_legacy_string(text).into()
}

pub fn error(text: &str) -> Text {
    of(text, Color::Red)
}
pub fn subtle(text: &str) -> Text {
    of(text, Color::Gray)
}

impl Text {
    fn with(self, change: impl FnOnce(TextComponent) -> TextComponent) -> Self {
        change(self.into_component()).into()
    }
    pub fn add(self, child: Self) -> Self {
        self.with(|text| text.add_child(child.into_component()))
    }
    pub fn push(&self, child: Self) {
        self.0.set(self.0.take().map(|text| text.add_child(child.into_component())));
    }
    pub fn line(&self) {
        self.push(plain("\n"));
    }
    pub fn bold(self) -> Self {
        self.with(|text| text.bold(true))
    }
    pub fn strikethrough(self) -> Self {
        self.with(|text| text.strikethrough(true))
    }
    pub fn underlined(self) -> Self {
        self.with(|text| text.underlined(true))
    }
    pub fn hover(self, hover: Self) -> Self {
        self.with(|text| text.hover_show_text(hover.into_component()))
    }
    pub fn run(self, command: &str) -> Self {
        self.with(|text| text.click_run_command(command))
    }
    pub fn suggest(self, command: &str) -> Self {
        self.with(|text| text.click_suggest_command(command))
    }
    pub fn copy(self, copied: &str) -> Self {
        self.with(|text| text.click_copy_to_clipboard(copied))
    }
    pub fn url(self, url: &str) -> Self {
        self.with(|text| text.click_open_url(url))
    }
    pub fn into_component(self) -> TextComponent {
        self.0.into_inner().unwrap_or_else(|| TextComponent::text(""))
    }
}

/// A line of 47 characters with the text in the middle.
fn center_and_border(text: Text, length: usize) -> Text {
    let side = 47_usize.saturating_sub(length) / 2;
    let border = || of(&"-".repeat(side - 1), Color::Yellow).strikethrough();
    let line = plain("");
    if side > 1 {
        line.push(border());
    }
    if side > 0 {
        line.push(plain(" "));
    }
    line.push(text);
    if side > 0 {
        line.push(plain(" "));
    }
    if side > 1 {
        line.push(border());
    }
    line
}

pub fn message_box(title: &str, contents: Text) -> Text {
    center_and_border(plain(title), title.chars().count()).add(plain("\n")).add(contents)
}

/// One page of lines. In `command`, `%page%` is the number of a page; the console has none.
pub fn pages(
    title: &str,
    command: Option<&str>,
    per_page: usize,
    page: usize,
    count: usize,
    line: impl Fn(usize) -> Text,
) -> Result<Text, String> {
    if page == 1 && count == 0 {
        return Ok(message_box(title, plain("No results found.")));
    }
    let page_count = count.div_ceil(per_page);
    if page < 1 || page > page_count {
        return Err("Invalid page number".into());
    }
    let contents = plain("");
    let last = count.min(page * per_page);
    for number in (page - 1) * per_page..last {
        contents.push(line(number));
        if number + 1 != last {
            contents.line();
        }
    }
    if page_count > 1 {
        contents.line();
        let mut length = format!("Page {page} of {page_count}").len();
        let navigation = plain("");
        let link = |text: &str, page: usize| {
            of(text, Color::Gold)
                .run(&command.unwrap_or_default().replace("%page%", &page.to_string()))
                .hover(plain("Click to navigate"))
        };
        if command.is_some() && page > 1 {
            navigation.push(link("<<< ", page - 1));
            length += 4;
        }
        navigation.push(
            of("Page ", Color::Yellow)
                .add(of(&page.to_string(), Color::Gold))
                .add(plain(" of "))
                .add(of(&page_count.to_string(), Color::Gold)),
        );
        if command.is_some() && page < page_count {
            navigation.push(link(" >>>", page + 1));
            length += 4;
        }
        contents.push(center_and_border(navigation, length));
    }
    Ok(message_box(title, contents))
}
