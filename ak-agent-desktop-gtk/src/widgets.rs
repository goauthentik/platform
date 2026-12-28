//! Small widgets every page uses.

use std::time::Duration;

use adw::prelude::*;
use ak_agent::ui::{Badge, Tone};
use gtk::glib;

pub(crate) fn badge(b: &Badge) -> gtk::Label {
    let l = gtk::Label::builder()
        .label(&b.label)
        .valign(gtk::Align::Center)
        .css_classes(["badge", tone_class(b.tone)])
        .build();
    l.set_halign(gtk::Align::Start);
    l
}

/// libadwaita's stock color class for a tone.
pub(crate) const fn tone_class(t: Tone) -> &'static str {
    match t {
        Tone::Success => "success",
        Tone::Warning => "warning",
        Tone::Danger => "error",
        Tone::Muted => "dim-label",
        Tone::Primary => "accent",
    }
}

/// Badges in a row, each with its tooltip.
pub(crate) fn badges(list: &[(Badge, String)]) -> gtk::Box {
    let b = gtk::Box::builder()
        .spacing(4)
        .valign(gtk::Align::Center)
        .build();
    for (item, tooltip) in list {
        let l = badge(item);
        l.set_tooltip_text(Some(tooltip).filter(|t| !t.is_empty()).map(String::as_str));
        b.append(&l);
    }
    b
}

pub(crate) fn tone_badge(label: &str, tone: Tone) -> gtk::Label {
    badge(&Badge::new(label, tone))
}

/// A wrapping, left-aligned label with `classes`.
pub(crate) fn text(label: &str, classes: &[&str]) -> gtk::Label {
    gtk::Label::builder()
        .label(label)
        .wrap(true)
        .wrap_mode(gtk::pango::WrapMode::WordChar)
        .xalign(0.0)
        .css_classes(classes.to_vec())
        .build()
}

/// Like [`text`], with markup.
pub(crate) fn markup(markup: &str, classes: &[&str]) -> gtk::Label {
    let l = text("", classes);
    l.set_markup(markup);
    l
}

/// Pango markup from the shared texts' small markup: `` `code` `` and `**bold**`.
pub(crate) fn rich(text: &str) -> String {
    let mut out = String::new();
    let mut code = false;
    let mut bold = false;
    let mut rest = text;
    while let Some(c) = rest.chars().next() {
        if rest.starts_with("**") {
            out.push_str(if bold { "</b>" } else { "<b>" });
            bold = !bold;
            rest = &rest[2..];
            continue;
        }
        if c == '`' {
            out.push_str(if code { "</tt>" } else { "<tt>" });
            code = !code;
        } else {
            out.push_str(&glib::markup_escape_text(&c.to_string()));
        }
        rest = &rest[c.len_utf8()..];
    }
    out
}

/// A row showing a value under a small title, like a definition list entry.
pub(crate) fn property(title: &str, value: &str) -> adw::ActionRow {
    let row = adw::ActionRow::builder()
        .title(glib::markup_escape_text(title))
        .subtitle(glib::markup_escape_text(if value.is_empty() {
            "-"
        } else {
            value
        }))
        .subtitle_selectable(true)
        .build();
    row.add_css_class("property");
    row
}

/// Removes every child of `b`.
pub(crate) fn clear(b: &gtk::Box) {
    while let Some(c) = b.first_child() {
        b.remove(&c);
    }
}

pub(crate) fn boxed_list() -> gtk::ListBox {
    gtk::ListBox::builder()
        .selection_mode(gtk::SelectionMode::None)
        .css_classes(["boxed-list"])
        .build()
}

pub(crate) fn status_page(
    icon: &str,
    title: &str,
    description: &str,
    child: Option<&gtk::Widget>,
) -> adw::StatusPage {
    let p = adw::StatusPage::builder()
        .icon_name(icon)
        .title(title)
        .description(glib::markup_escape_text(description))
        .css_classes(["compact"])
        .build();
    if let Some(c) = child {
        p.set_child(Some(c));
    }
    p
}

/// A centered, pill shaped call to action.
pub(crate) fn pill(label: &str) -> gtk::Button {
    gtk::Button::builder()
        .label(label)
        .halign(gtk::Align::Center)
        .css_classes(["pill", "suggested-action"])
        .build()
}

pub(crate) fn open_uri(uri: &str) {
    gtk::UriLauncher::new(uri).launch(
        None::<&gtk::Window>,
        None::<&gtk::gio::Cancellable>,
        |res| {
            if let Err(e) = res {
                tracing::warn!("failed to open URI: {e}");
            }
        },
    );
}

/// Code with a copy button, like the web UI's clipboard copy.
pub(crate) fn code_block(code: &str) -> gtk::Box {
    let b = gtk::Box::builder().css_classes(["code-block"]).build();
    let label = gtk::Label::builder()
        .label(code)
        .selectable(true)
        .xalign(0.0)
        .yalign(0.0)
        .css_classes(["monospace", "caption"])
        .build();
    let scroll = gtk::ScrolledWindow::builder()
        .child(&label)
        .hexpand(true)
        .vscrollbar_policy(gtk::PolicyType::Never)
        .propagate_natural_height(true)
        .build();
    let copy = gtk::Button::builder()
        .icon_name("ak-copy-symbolic")
        .tooltip_text("Copy to clipboard")
        .valign(gtk::Align::Start)
        .margin_top(4)
        .margin_end(4)
        .css_classes(["flat"])
        .build();
    let text = code.to_owned();
    copy.connect_clicked(move |btn| {
        btn.clipboard().set_text(&text);
        btn.set_icon_name("ak-checkmark-symbolic");
        btn.set_tooltip_text(Some("Copied"));
        btn.add_css_class("success");
        glib::timeout_add_local_once(
            Duration::from_millis(1500),
            glib::clone!(
                #[weak]
                btn,
                move || {
                    btn.set_icon_name("ak-copy-symbolic");
                    btn.set_tooltip_text(Some("Copy to clipboard"));
                    btn.remove_css_class("success");
                }
            ),
        );
    });
    b.append(&scroll);
    b.append(&copy);
    b
}

/// Scrolling page body: the page's description, then what [`Self::body`] holds.
pub(crate) struct PageFrame {
    pub(crate) root: gtk::ScrolledWindow,
    pub(crate) body: gtk::Box,
}

impl PageFrame {
    pub(crate) fn new(description: &str) -> Self {
        let body = gtk::Box::new(gtk::Orientation::Vertical, 24);
        let outer = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(24)
            .margin_top(18)
            .margin_bottom(36)
            .margin_start(12)
            .margin_end(12)
            .build();
        outer.append(&markup(&rich(description), &["dim-label"]));
        outer.append(&body);
        let clamp = adw::Clamp::builder()
            .maximum_size(1000)
            .tightening_threshold(800)
            .child(&outer)
            .build();
        let root = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .vexpand(true)
            .child(&clamp)
            .build();
        Self { root, body }
    }

    pub(crate) fn clear(&self) {
        clear(&self.body);
    }

    pub(crate) fn add(&self, w: &impl IsA<gtk::Widget>) {
        self.body.append(w);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rich_markup() {
        assert_eq!(
            rich("Run `ak mcp` in **Settings → MCP** & <go>"),
            "Run <tt>ak mcp</tt> in <b>Settings → MCP</b> &amp; &lt;go&gt;"
        );
    }
}
