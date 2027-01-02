//! One module per sidebar page.

use std::rc::Rc;

use ak_agent::ui::Page;

use crate::ctx::Ctx;

mod authorizations;
mod diagnostics;
mod domains;
mod mcp;
mod profiles;
mod settings;
mod ssh;

pub(crate) trait PageView {
    fn root(&self) -> gtk::Widget;

    /// Buttons for the header bar while the page is shown.
    fn actions(&self) -> Option<gtk::Widget> {
        None
    }

    /// Loads the page's data again and redraws it.
    fn refresh(self: Rc<Self>);
}

pub(crate) fn build(
    page: Page,
    ctx: &Rc<Ctx>,
    window: &adw::ApplicationWindow,
) -> Rc<dyn PageView> {
    match page {
        Page::Authorizations => authorizations::Authorizations::new(ctx, window),
        Page::Profiles => profiles::Profiles::new(ctx, window),
        Page::Ssh => ssh::Ssh::new(ctx),
        Page::Mcp => mcp::Mcp::new(),
        Page::Domains => domains::Domains::new(ctx, window),
        Page::Settings => settings::SettingsPage::new(ctx),
        Page::Diagnostics => diagnostics::Diagnostics::new(ctx),
    }
}

/// A header bar button with a label.
pub(crate) fn header_button(label: &str) -> gtk::Button {
    gtk::Button::builder().label(label).build()
}
