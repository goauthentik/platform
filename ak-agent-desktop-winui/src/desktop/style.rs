//! Building blocks shared by the pages, after the Fluent type ramp and card layout.

use ak_agent::ui::{Badge, Tone};
use windows_reactor::{
    Border, Button, ButtonStyle, Callback, Color, CornerRadius, FontIcon, FontWeight, Grid,
    GridLength, HorizontalAlignment, Orientation, ScrollViewer, StackPanel, TextBlock,
    TextWrapping, ThemeBrush, Thickness, TooltipExt as _, VerticalAlignment, View,
};

pub(crate) const MONO: &str = "Cascadia Mono, Consolas";

/// Segoe Fluent Icons glyphs.
pub(crate) mod glyph {
    pub(crate) const SHIELD: &str = "\u{EA18}";
    pub(crate) const CONTACT: &str = "\u{E77B}";
    pub(crate) const KEY: &str = "\u{E8D7}";
    pub(crate) const ROBOT: &str = "\u{E99A}";
    pub(crate) const ORG: &str = "\u{E821}";
    pub(crate) const SETTINGS: &str = "\u{E713}";
    pub(crate) const BUG: &str = "\u{EBE8}";
    pub(crate) const COPY: &str = "\u{E8C8}";
    pub(crate) const CHECK: &str = "\u{E73E}";
    pub(crate) const CLOSE: &str = "\u{E711}";
    pub(crate) const WARNING: &str = "\u{E7BA}";
    pub(crate) const MORE: &str = "\u{E712}";
    pub(crate) const REFRESH: &str = "\u{E72C}";
    pub(crate) const ADD: &str = "\u{E710}";
    pub(crate) const OPEN: &str = "\u{E8A7}";
}

/// Colors for the current light or dark theme, from authentik's theme tokens.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Theme {
    pub(crate) dark: bool,
}

impl Theme {
    pub(crate) const fn tone(self, tone: Tone) -> Color {
        match (tone, self.dark) {
            (Tone::Success, false) => Color::rgb(0x3e, 0x86, 0x35),
            (Tone::Success, true) => Color::rgb(0x5b, 0xa3, 0x52),
            (Tone::Warning, false) => Color::rgb(0x79, 0x56, 0x00),
            (Tone::Warning, true) => Color::rgb(0xf4, 0xc1, 0x45),
            (Tone::Danger, false) => Color::rgb(0xc9, 0x19, 0x0b),
            (Tone::Danger, true) => Color::rgb(0xfe, 0x51, 0x42),
            (Tone::Muted, false) => Color::rgb(0x61, 0x61, 0x61),
            (Tone::Muted, true) => Color::rgb(0xc5, 0xc5, 0xc5),
            (Tone::Primary, false) => Color::rgb(0x00, 0x66, 0xcc),
            (Tone::Primary, true) => Color::rgb(0x1f, 0xa7, 0xf8),
        }
    }

    /// The tone at 15%, as badges and result icons use for their background.
    pub(crate) const fn tint(self, tone: Tone) -> Color {
        let c = self.tone(tone);
        Color::argb(0x26, c.r, c.g, c.b)
    }

    pub(crate) const fn muted(self) -> Color {
        self.tone(Tone::Muted)
    }

    /// The subtle fill behind code and empty avatars.
    pub(crate) const fn subtle(self) -> Color {
        if self.dark {
            Color::argb(0x0f, 0xff, 0xff, 0xff)
        } else {
            Color::argb(0x09, 0x00, 0x00, 0x00)
        }
    }

    pub(crate) const fn divider(self) -> Color {
        if self.dark {
            Color::argb(0x15, 0xff, 0xff, 0xff)
        } else {
            Color::argb(0x0f, 0x00, 0x00, 0x00)
        }
    }

    pub(crate) fn caption(self, text: impl Into<String>) -> TextBlock {
        TextBlock::new()
            .text(text.into())
            .font_size(12.0)
            .foreground(self.muted())
            .text_wrapping(TextWrapping::Wrap)
    }

    pub(crate) fn secondary(self, text: impl Into<String>) -> TextBlock {
        TextBlock::new()
            .text(text.into())
            .foreground(self.muted())
            .text_wrapping(TextWrapping::Wrap)
    }

    pub(crate) fn badge(self, badge: &Badge) -> View {
        Border::new()
            .background(self.tint(badge.tone))
            .corner_radius(CornerRadius::uniform(10.0))
            .padding(Thickness::xy(8.0, 1.0))
            .vertical_alignment(VerticalAlignment::Center)
            .horizontal_alignment(HorizontalAlignment::Left)
            .content(
                TextBlock::new()
                    .text(badge.label.clone())
                    .font_size(12.0)
                    .font_weight(FontWeight::SEMI_BOLD)
                    .foreground(self.tone(badge.tone)),
            )
            .into()
    }

    /// A badge with a tooltip, unless it's empty.
    pub(crate) fn badge_tip(self, badge: &Badge, tip: &str) -> View {
        let view = self.badge(badge);
        if tip.is_empty() {
            view
        } else {
            view.tooltip(tip)
        }
    }

    /// A code block with a copy button. `copied` swaps the icon for a checkmark.
    pub(crate) fn code(self, text: &str, copied: bool, on_copy: Callback<()>) -> View {
        Border::new()
            .background(self.subtle())
            .border_brush(ThemeBrush::CardStroke)
            .border_thickness(1.0)
            .corner_radius(CornerRadius::uniform(4.0))
            .margin(Thickness::new(0.0, 4.0, 0.0, 8.0))
            .content(
                Grid::new()
                    .columns([GridLength::STAR, GridLength::Auto])
                    .children((
                        ScrollViewer::new()
                            .horizontal_scroll_bar_visibility(
                                windows_reactor::ScrollBarVisibility::Auto,
                            )
                            .vertical_scroll_bar_visibility(
                                windows_reactor::ScrollBarVisibility::Disabled,
                            )
                            .content(
                                TextBlock::new()
                                    .text(text)
                                    .font_family(MONO)
                                    .font_size(12.0)
                                    .padding(Thickness::xy(12.0, 8.0))
                                    .is_text_selection_enabled(true),
                            ),
                        Button::new()
                            .style(ButtonStyle::Subtle)
                            .grid_column(1)
                            .margin(2.0)
                            .vertical_alignment(VerticalAlignment::Top)
                            .automation_name(if copied {
                                "Copied"
                            } else {
                                "Copy to clipboard"
                            })
                            .on_click(on_copy)
                            .content(
                                FontIcon::new()
                                    .glyph(if copied { glyph::CHECK } else { glyph::COPY })
                                    .font_size(14.0)
                                    .foreground(if copied {
                                        self.tone(Tone::Success)
                                    } else {
                                        self.muted()
                                    }),
                            )
                            .tooltip(if copied {
                                "Copied"
                            } else {
                                "Copy to clipboard"
                            }),
                    )),
            )
            .into()
    }

    /// Icon, title, text and an optional action, centered in its card.
    pub(crate) fn empty_state(
        self,
        icon: &str,
        title: &str,
        text: &str,
        action: Option<View>,
    ) -> View {
        let mut children: Vec<View> = vec![
            FontIcon::new()
                .glyph(icon)
                .font_size(40.0)
                .foreground(self.muted())
                .into(),
            TextBlock::new()
                .text(title)
                .font_size(20.0)
                .font_weight(FontWeight::SEMI_BOLD)
                .text_alignment(windows_reactor::TextAlignment::Center)
                .into(),
            self.secondary(text)
                .text_alignment(windows_reactor::TextAlignment::Center)
                .max_width(448.0)
                .into(),
        ];
        children.extend(action);
        StackPanel::new()
            .spacing(8.0)
            .horizontal_alignment(HorizontalAlignment::Center)
            .margin(Thickness::xy(24.0, 40.0))
            .children(children)
            .into()
    }
}

/// A card: the Fluent card background and stroke with rounded corners.
pub(crate) fn card(content: impl Into<View>) -> Border {
    Border::new()
        .background(ThemeBrush::CardBackground)
        .border_brush(ThemeBrush::CardStroke)
        .border_thickness(1.0)
        .corner_radius(CornerRadius::uniform(8.0))
        .padding(Thickness::xy(20.0, 16.0))
        .content(content)
}

/// "Subtitle" in the Fluent type ramp, used for card titles.
pub(crate) fn card_title(text: impl Into<String>) -> TextBlock {
    TextBlock::new()
        .text(text.into())
        .font_size(16.0)
        .font_weight(FontWeight::SEMI_BOLD)
        .text_wrapping(TextWrapping::Wrap)
}

pub(crate) fn strong(text: impl Into<String>) -> TextBlock {
    TextBlock::new()
        .text(text.into())
        .font_weight(FontWeight::SEMI_BOLD)
        .text_wrapping(TextWrapping::Wrap)
}

pub(crate) fn row(spacing: f64, children: Vec<View>) -> StackPanel {
    StackPanel::new()
        .orientation(Orientation::Horizontal)
        .spacing(spacing)
        .children(children)
}

pub(crate) fn column(spacing: f64, children: Vec<View>) -> StackPanel {
    StackPanel::new().spacing(spacing).children(children)
}

/// A button with an icon before its label.
pub(crate) fn icon_button(icon: &str, label: &str) -> Button {
    Button::new().content(row(
        8.0,
        vec![
            FontIcon::new().glyph(icon).font_size(14.0).into(),
            TextBlock::new().text(label).into(),
        ],
    ))
}

/// A page: title, description and actions above the content, scrolling as a whole.
pub(crate) fn page(
    theme: Theme,
    title: &str,
    description: &str,
    actions: Vec<View>,
    content: Vec<View>,
) -> View {
    let header = Grid::new()
        .columns([GridLength::STAR, GridLength::Auto])
        .column_spacing(24.0)
        .children((
            column(
                4.0,
                vec![
                    TextBlock::new()
                        .text(title)
                        .font_size(28.0)
                        .font_weight(FontWeight::SEMI_BOLD)
                        .into(),
                    theme.secondary(description).into(),
                ],
            ),
            row(8.0, actions)
                .grid_column(1)
                .vertical_alignment(VerticalAlignment::Bottom),
        ));
    let mut children: Vec<View> = vec![header.into()];
    children.extend(content);
    ScrollViewer::new()
        .content(
            StackPanel::new()
                .spacing(16.0)
                .margin(Thickness::new(40.0, 28.0, 40.0, 40.0))
                .max_width(1100.0)
                .children(children),
        )
        .into()
}

/// Label above value, for the facts below a profile or domain.
pub(crate) fn facts(theme: Theme, items: Vec<(&str, String)>) -> View {
    let columns = items.len();
    Grid::new()
        .columns(vec![GridLength::STAR; columns])
        .column_spacing(16.0)
        .children(
            items
                .into_iter()
                .enumerate()
                .map(|(i, (label, value))| {
                    column(
                        2.0,
                        vec![
                            theme.caption(label).into(),
                            TextBlock::new()
                                .text(value)
                                .text_wrapping(TextWrapping::Wrap)
                                .is_text_selection_enabled(true)
                                .into(),
                        ],
                    )
                    .grid_column(i32::try_from(i).unwrap_or_default())
                    .into()
                })
                .collect::<Vec<View>>(),
        )
        .into()
}

/// A 1px line between list rows.
pub(crate) fn divider_thin(theme: Theme) -> View {
    Border::new().height(1.0).background(theme.divider()).into()
}

/// A 1px line between parts of a card.
pub(crate) fn divider(theme: Theme) -> View {
    Border::new()
        .height(1.0)
        .background(theme.divider())
        .margin(Thickness::xy(0.0, 12.0))
        .into()
}
