use std::{collections::BTreeMap, time::Duration};

use ak_agent::ui::{
    Tone,
    settings::{
        AGENT_TUNNEL, BUILTIN_PASSTHROUGH, DEBUG, Editor, FALLBACK_PATH, REMEMBER, SERVE_SSH,
        Toggle, UPDATE_CHECK, remember_path,
    },
};
use windows_reactor::{
    ComponentContext, ComponentTimer, Grid, GridLength, TextBlock, TextBox, TextWrapping,
    Thickness, ToggleSwitch, VerticalAlignment, View, ViewContext,
};

use crate::desktop::{
    style,
    window::{MainWindow, Msg},
};

/// A text setting, saved a moment after typing stops.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Field {
    Remember(&'static str, &'static str),
    FallbackSocket,
    FallbackHosts,
}

#[derive(Default)]
pub(crate) struct State {
    /// What's typed into text settings and not saved yet.
    drafts: BTreeMap<Field, String>,
    /// Saves waiting for typing to stop, by field.
    saves: BTreeMap<Field, ComponentTimer>,
    error: Option<String>,
}

impl State {
    pub(crate) fn drafts_reset(&mut self) {
        self.drafts.clear();
        self.saves.clear();
    }

    /// Saved values replace the drafts they came from, unless typing went on since.
    pub(crate) fn loaded(&mut self) {
        let saves = &self.saves;
        self.drafts.retain(|f, _| saves.contains_key(f));
    }
}

#[derive(Clone)]
pub(crate) enum SettingsMsg {
    Toggle(&'static Toggle, bool),
    Draft(Field, String),
    Commit(Field),
    Saved(Result<(), String>),
}

fn msg(m: SettingsMsg) -> Msg {
    Msg::Settings(m)
}

const MANAGED: &str = "Managed by your administrator.";
const SAVE_DELAY: Duration = Duration::from_millis(800);

impl MainWindow {
    pub(crate) fn settings_update(&mut self, m: SettingsMsg, ctx: &ComponentContext<Self>) {
        let Some(editor) = self.settings.as_ref() else {
            return;
        };
        let next = match m {
            SettingsMsg::Toggle(t, on) => editor.with_toggle(t, on),
            SettingsMsg::Draft(field, value) => {
                self.settings_page.drafts.insert(field, value);
                let timer = ctx.set_timeout(SAVE_DELAY, msg(SettingsMsg::Commit(field)));
                self.settings_page.saves.insert(field, timer);
                return;
            }
            SettingsMsg::Commit(field) => {
                self.settings_page.saves.remove(&field);
                let Some(draft) = self.settings_page.drafts.get(&field) else {
                    return;
                };
                match field {
                    Field::Remember(op, kind) => {
                        let draft = draft.trim();
                        let value = if draft.is_empty() {
                            None
                        } else if let Ok(n) = draft.parse::<u64>() {
                            Some(n.into())
                        } else {
                            self.settings_page.error =
                                Some("Enter a whole number of seconds.".into());
                            return;
                        };
                        editor.with(&remember_path(op, kind), value)
                    }
                    Field::FallbackSocket => editor.with_fallback(Some(draft.clone()), None),
                    Field::FallbackHosts => editor.with_fallback(None, Some(draft)),
                }
            }
            SettingsMsg::Saved(result) => {
                self.settings_page.error = result.err();
                self.reload(ctx);
                // The tray and other windows follow settings such as debug mode.
                ctx.input().on_reload.call(());
                return;
            }
        };
        match next {
            Ok(settings) => {
                let agent = self.shared.agent.clone();
                self.spawn(ctx, async move {
                    msg(SettingsMsg::Saved(
                        agent
                            .set_settings(settings)
                            .await
                            .map_err(|e| format!("{e:#}")),
                    ))
                });
            }
            Err(e) => self.settings_page.error = Some(format!("{e:#}")),
        }
    }

    /// Label and hint on the left, the control on the right, as in Windows Settings.
    fn setting_row(&self, label: &str, hint: &str, locked: bool, control: View) -> View {
        let t = self.theme;
        let mut text: Vec<View> = vec![TextBlock::new().text(label).into()];
        if !hint.is_empty() {
            text.push(t.caption(hint).into());
        }
        if locked {
            text.push(t.caption(MANAGED).foreground(t.tone(Tone::Warning)).into());
        }
        Grid::new()
            .columns([GridLength::STAR, GridLength::Auto])
            .column_spacing(24.0)
            .margin(Thickness::xy(0.0, 12.0))
            .children((
                style::column(2.0, text).vertical_alignment(VerticalAlignment::Center),
                Grid::new()
                    .grid_column(1)
                    .vertical_alignment(VerticalAlignment::Center)
                    .children([control]),
            ))
            .into()
    }

    fn switch(&self, editor: &Editor, toggle: &'static Toggle, ctx: &ViewContext<Self>) -> View {
        let locked = editor.locked(toggle.path);
        self.setting_row(
            toggle.label,
            toggle.hint,
            locked,
            ToggleSwitch::new()
                .is_on(editor.toggle(toggle))
                .is_enabled(!locked)
                .automation_name(toggle.label)
                .on_toggled(ctx.callback(move |on| msg(SettingsMsg::Toggle(toggle, on))))
                .into(),
        )
    }

    fn text_setting(&self, field: Field, saved: String, ctx: &ViewContext<Self>) -> TextBox {
        let value = self
            .settings_page
            .drafts
            .get(&field)
            .cloned()
            .unwrap_or(saved);
        TextBox::new().text(value).on_text_changed(
            ctx.callback(move |v: std::rc::Rc<str>| msg(SettingsMsg::Draft(field, v.to_string()))),
        )
    }

    /// Rows of a card, with lines between them.
    fn rows(&self, rows: Vec<View>) -> Vec<View> {
        let mut out = Vec::new();
        for (i, r) in rows.into_iter().enumerate() {
            if i > 0 {
                out.push(style::divider_thin(self.theme));
            }
            out.push(r);
        }
        out
    }

    fn section(&self, title: &str, intro: Option<&str>, rows: Vec<View>) -> View {
        let mut children: Vec<View> = vec![style::card_title(title).into()];
        if let Some(intro) = intro {
            children.push(
                self.theme
                    .secondary(intro)
                    .margin(Thickness::new(0.0, 4.0, 0.0, 4.0))
                    .into(),
            );
        }
        children.extend(self.rows(rows));
        style::card(style::column(0.0, children)).into()
    }

    fn remember_section(&self, editor: &Editor, ctx: &ViewContext<Self>) -> View {
        let t = self.theme;
        let header = |text: &str, col: i32| -> View {
            t.caption(text)
                .font_weight(windows_reactor::FontWeight::SEMI_BOLD)
                .grid_column(col)
                .into()
        };
        let mut cells: Vec<View> = vec![
            header("Request", 0),
            header("Allowed", 1),
            header("Denied", 2),
        ];
        for (i, (op, label, allow, deny)) in REMEMBER.into_iter().enumerate() {
            let row = i32::try_from(i + 1).unwrap_or_default();
            cells.push(
                TextBlock::new()
                    .text(label)
                    .text_wrapping(TextWrapping::Wrap)
                    .vertical_alignment(VerticalAlignment::Center)
                    .grid_row(row)
                    .into(),
            );
            for (col, kind, default) in [(1_i32, "allow", allow), (2_i32, "deny", deny)] {
                let path = remember_path(op, kind);
                let saved = editor.user_u64(&path).map_or_default(|v| v.to_string());
                let mut cell: Vec<View> = vec![
                    self.text_setting(Field::Remember(op, kind), saved, ctx)
                        .placeholder_text(default.to_string())
                        .automation_name(format!("{label}, {kind}"))
                        .into(),
                ];
                if let Some(max) = editor.policy_u64(&path) {
                    cell.push(t.caption(format!("At most {max}s.")).into());
                }
                cells.push(
                    style::column(2.0, cell)
                        .grid_row(row)
                        .grid_column(col)
                        .into(),
                );
            }
        }
        let table = Grid::new()
            .columns([
                GridLength::STAR,
                GridLength::Pixel(160.0),
                GridLength::Pixel(160.0),
            ])
            .rows(vec![GridLength::Auto; REMEMBER.len() + 1])
            .column_spacing(16.0)
            .row_spacing(8.0)
            .margin(Thickness::new(0.0, 12.0, 0.0, 4.0))
            .children(cells);
        self.section(
            "Remember decisions",
            Some(
                "Seconds an answer to a prompt is reused for the same app. Leave empty for the \
                 default.",
            ),
            vec![table.into()],
        )
    }

    fn ssh_section(&self, editor: &Editor, ctx: &ViewContext<Self>) -> View {
        let t = self.theme;
        let locked = editor.locked(FALLBACK_PATH);
        let socket = editor.fallback_socket();
        let has_socket = !socket.is_empty();
        let system_socket = self
            .ssh_config
            .as_ref()
            .and_then(|c| c.system_socket_path.clone())
            .unwrap_or_default();
        let stacked = |label: &str, hint: &str, control: View| -> View {
            let mut children: Vec<View> =
                vec![TextBlock::new().text(label).into(), t.caption(hint).into()];
            if locked {
                children.push(t.caption(MANAGED).foreground(t.tone(Tone::Warning)).into());
            }
            children.push(control);
            style::column(4.0, children)
                .margin(Thickness::xy(0.0, 12.0))
                .into()
        };
        self.section(
            "SSH agent",
            None,
            vec![
                self.switch(editor, &SERVE_SSH, ctx),
                self.switch(editor, &AGENT_TUNNEL, ctx),
                stacked(
                    "Fallback agent socket",
                    "Hosts not managed by authentik, such as github.com, are forwarded to this \
                     agent. Leave empty to not forward them.",
                    self.text_setting(Field::FallbackSocket, socket, ctx)
                        .placeholder_text(system_socket)
                        .is_enabled(!locked)
                        .automation_name("Fallback agent socket")
                        .margin(Thickness::new(0.0, 4.0, 0.0, 0.0))
                        .into(),
                ),
                stacked(
                    "Extra passthrough hosts",
                    "One known_hosts line per host, e.g. the output of ssh-keyscan \
                     host.example.com.",
                    self.text_setting(Field::FallbackHosts, editor.extra_passthrough_hosts(), ctx)
                        .accepts_return(true)
                        .text_wrapping(TextWrapping::Wrap)
                        .min_height(80.0)
                        .is_enabled(!locked && has_socket)
                        .automation_name("Extra passthrough hosts")
                        .margin(Thickness::new(0.0, 4.0, 0.0, 0.0))
                        .into(),
                ),
                self.switch(editor, &BUILTIN_PASSTHROUGH, ctx),
            ],
        )
    }

    pub(crate) fn settings_view(&self, ctx: &ViewContext<Self>) -> View {
        let t = self.theme;
        let mut actions = Vec::new();
        if let Some(e) = &self.settings_page.error {
            actions.push(
                TextBlock::new()
                    .text(e.clone())
                    .foreground(t.tone(Tone::Danger))
                    .text_wrapping(TextWrapping::Wrap)
                    .max_width(420.0)
                    .into(),
            );
        }
        let Some(editor) = self.settings.as_ref() else {
            return style::page(
                t,
                "Settings",
                "These settings apply to all profiles on this device.",
                actions,
                Vec::new(),
            );
        };
        let content = vec![
            self.remember_section(editor, ctx),
            self.ssh_section(editor, ctx),
            self.section(
                "General",
                None,
                vec![
                    self.switch(editor, &UPDATE_CHECK, ctx),
                    self.switch(editor, &DEBUG, ctx),
                ],
            ),
            self.section(
                "Experimental",
                Some("These features may change or go away in any release."),
                vec![
                    t.caption("None on this platform.")
                        .margin(Thickness::xy(0.0, 8.0))
                        .into(),
                ],
            ),
        ];
        style::page(
            t,
            "Settings",
            "These settings apply to all profiles on this device.",
            actions,
            content,
        )
    }
}
