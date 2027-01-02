use ak_agent::ui::mcp::{Inline, clients};
use windows_reactor::{
    Button, ButtonStyle, Expander, HorizontalAlignment, HyperlinkButton, RichText, RichTextBlock,
    RichTextInline, RichTextRun, SelectorBar, SelectorBarItem, TextBlock, TextWrapping, Thickness,
    View, ViewContext,
};

use crate::desktop::{
    style,
    window::{MainWindow, Msg},
};

#[derive(Clone)]
pub(crate) enum McpMsg {
    Select(usize),
}

impl MainWindow {
    pub(crate) fn mcp_view(&self, ctx: &ViewContext<Self>) -> View {
        let t = self.theme;
        let clients = clients();
        let selected = self.mcp_client.min(clients.len().saturating_sub(1));
        let Some(c) = clients.get(selected) else {
            return style::page(t, "MCP", "", Vec::new(), Vec::new());
        };
        let names: Vec<&str> = clients.iter().map(|c| c.name).collect();

        let mut body: Vec<View> = vec![
            t.caption("Make sure ak is on your PATH, then add it to your client:")
                .into(),
            t.caption(
                "To use a specific profile, add -p <profile> to the command (e.g. ak mcp -p \
                 work). Without -p, the currently active profile is used.",
            )
            .into(),
            SelectorBar::new()
                .items(
                    names
                        .iter()
                        .enumerate()
                        .map(|(i, n)| SelectorBarItem::new().text(*n).is_selected(i == selected))
                        .map(View::from)
                        .collect::<Vec<_>>(),
                )
                .on_selected_text_changed(ctx.callback(move |text: Option<std::rc::Rc<str>>| {
                    let i = text
                        .and_then(|t| names.iter().position(|n| **n == *t))
                        .unwrap_or(selected);
                    Msg::Mcp(McpMsg::Select(i))
                }))
                .into(),
        ];
        if let Some(install) = &c.install {
            body.push(
                Button::new()
                    .style(ButtonStyle::Accent)
                    .on_click(ctx.message(Msg::OpenUrl(install.clone())))
                    .content(format!("Install in {}", c.name))
                    .into(),
            );
        }
        for (i, step) in c.steps.iter().enumerate() {
            let mut runs = vec![RichTextInline::Run(RichTextRun {
                text: format!("{}.  ", i + 1),
                is_bold: true,
                is_italic: false,
            })];
            let mut snippets = Vec::new();
            for inline in step {
                match inline {
                    Inline::Text(s) => runs.push(RichTextInline::Run(RichTextRun::plain(s))),
                    // Runs can't change font, so code is set apart by quotes instead.
                    Inline::Code(s) => {
                        runs.push(RichTextInline::Run(RichTextRun::plain(format!("“{s}”"))));
                    }
                    Inline::Strong(s) => runs.push(RichTextInline::Run(RichTextRun {
                        text: s.clone(),
                        is_bold: true,
                        is_italic: false,
                    })),
                    Inline::Snippet(s) => snippets.push(s.clone()),
                }
            }
            body.push(
                RichTextBlock::new()
                    .paragraphs(RichText::single_paragraph(runs))
                    .text_wrapping(TextWrapping::Wrap)
                    .margin(Thickness::new(0.0, 4.0, 0.0, 0.0))
                    .into(),
            );
            for (j, s) in snippets.iter().enumerate() {
                body.push(self.snippet(&format!("mcp-{}-{i}-{j}", c.name), s, ctx));
            }
        }
        body.push(
            style::row(
                0.0,
                vec![
                    t.caption("For more details, see the ")
                        .vertical_alignment(windows_reactor::VerticalAlignment::Center)
                        .into(),
                    HyperlinkButton::new()
                        .on_click(ctx.message(Msg::OpenUrl(c.docs.to_owned())))
                        .content(
                            TextBlock::new()
                                .text(format!("{} MCP documentation", c.name))
                                .font_size(12.0),
                        )
                        .into(),
                ],
            )
            .into(),
        );

        let section = Expander::new()
            .is_expanded(true)
            .horizontal_alignment(HorizontalAlignment::Stretch)
            .horizontal_content_alignment(HorizontalAlignment::Stretch)
            .header(style::card_title("Connect a client"))
            .content(style::column(8.0, body));
        style::page(
            t,
            "MCP",
            "The authentik CLI includes an MCP server (ak mcp) that lets AI agents access your \
             applications on your behalf.",
            Vec::new(),
            vec![section.into()],
        )
    }
}
