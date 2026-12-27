//! The polkit side: registering, and the `AuthenticationAgent` interface polkitd calls.

use std::{cell::RefCell, collections::HashMap, rc::Rc};

use ak_platform_authz::sys::linux::PromptRequest;
use eyre::{Result, WrapErr as _};
use gtk::{
    gio::{self, DBusMethodInvocation},
    glib::{self, prelude::*},
};

use crate::authentication::Authentication;

const POLKIT: &str = "org.freedesktop.PolicyKit1";
const PATH: &str = "/io/goauthentik/platform/PolkitAgent";
const INTERFACE: &str = r#"
<node>
  <interface name="org.freedesktop.PolicyKit1.AuthenticationAgent">
    <method name="BeginAuthentication">
      <arg type="s" name="action_id" direction="in"/>
      <arg type="s" name="message" direction="in"/>
      <arg type="s" name="icon_name" direction="in"/>
      <arg type="a{ss}" name="details" direction="in"/>
      <arg type="s" name="cookie" direction="in"/>
      <arg type="a(sa{sv})" name="identities" direction="in"/>
    </method>
    <method name="CancelAuthentication">
      <arg type="s" name="cookie" direction="in"/>
    </method>
  </interface>
</node>"#;

/// Errors polkitd understands; `Cancelled` means that the user dismissed the prompt.
pub(crate) const ERROR_FAILED: &str = "org.freedesktop.PolicyKit1.Error.Failed";
pub(crate) const ERROR_CANCELLED: &str = "org.freedesktop.PolicyKit1.Error.Cancelled";

type Identity = (String, HashMap<String, glib::Variant>);
type BeginArgs = (
    String,
    String,
    String,
    HashMap<String, String>,
    String,
    Vec<Identity>,
);

pub(crate) struct Agent {
    request: PromptRequest,
    /// Unique bus name of polkitd, the only one that may call us.
    polkitd: String,
    current: RefCell<Option<Rc<Authentication>>>,
}

impl Agent {
    /// Ends with the returned connection.
    pub(crate) fn register(request: PromptRequest) -> Result<gio::DBusConnection> {
        let conn = gio::bus_get_sync(gio::BusType::System, gio::Cancellable::NONE)
            .wrap_err("failed to connect to the system bus")?;
        let subject = HashMap::from([
            ("pid", request.pid.to_variant()),
            ("start-time", request.start_time.to_variant()),
        ]);
        let locale = glib::language_names()
            .first()
            .map_or_default(ToString::to_string);

        let call = |dest, path, iface, method, args: &glib::Variant| {
            conn.call_sync(
                Some(dest),
                path,
                iface,
                method,
                Some(args),
                None,
                gio::DBusCallFlags::NONE,
                -1,
                gio::Cancellable::NONE,
            )
        };
        // Starts polkitd if it isn't running, so it has an owner below.
        call(
            POLKIT,
            "/org/freedesktop/PolicyKit1/Authority",
            "org.freedesktop.PolicyKit1.Authority",
            "RegisterAuthenticationAgent",
            &(("unix-process", subject), locale, PATH).to_variant(),
        )
        .wrap_err("failed to register with polkit")?;
        let (polkitd,) = call(
            "org.freedesktop.DBus",
            "/org/freedesktop/DBus",
            "org.freedesktop.DBus",
            "GetNameOwner",
            &(POLKIT,).to_variant(),
        )?
        .try_get::<(String,)>()
        .wrap_err("unexpected GetNameOwner reply")?;

        let agent = Rc::new(Self {
            request,
            polkitd,
            current: RefCell::default(),
        });
        let interface = gio::DBusNodeInfo::for_xml(INTERFACE)?
            .lookup_interface("org.freedesktop.PolicyKit1.AuthenticationAgent")
            .ok_or_else(|| eyre::eyre!("interface is not in its own XML"))?;
        conn.register_object(PATH, &interface)
            .method_call(move |_, sender, _, _, method, args, invocation| {
                if sender != Some(agent.polkitd.as_str()) {
                    invocation.return_dbus_error(ERROR_FAILED, "only polkitd may call this");
                    return;
                }
                if method == "BeginAuthentication" {
                    agent.begin(&args, invocation);
                    return;
                }
                // CancelAuthentication. Only one runs at a time, so there's no cookie to match.
                if let Some(current) = agent.current.take() {
                    current.cancel();
                }
                invocation.return_value(None);
            })
            .build()?;
        Ok(conn)
    }

    fn begin(&self, args: &glib::Variant, invocation: DBusMethodInvocation) {
        let Ok((action_id, _, _, _, cookie, identities)) = args.try_get::<BeginArgs>() else {
            invocation.return_dbus_error(ERROR_FAILED, "invalid arguments");
            return;
        };
        // The window describes one request; approving another one with it would mislead the user.
        if action_id != self.request.action_id || self.current.borrow().is_some() {
            tracing::warn!(action_id, "refusing a request other than the one to show");
            invocation.return_dbus_error(ERROR_FAILED, "not the request this agent is for");
            return;
        }
        let uids: Vec<u32> = identities
            .iter()
            .filter(|(kind, _)| kind == "unix-user")
            .filter_map(|(_, details)| details.get("uid")?.get())
            .collect();
        // An administrator's rule can ask for someone else, e.g. root.
        let own_uid = gio::Credentials::new().unix_user().ok();
        let Some(uid) = own_uid
            .filter(|uid| uids.contains(uid))
            .or_else(|| uids.first().copied())
        else {
            invocation.return_dbus_error(ERROR_FAILED, "no user to authenticate");
            return;
        };
        self.current.replace(Some(Authentication::start(
            &self.request.prompt,
            uid,
            cookie,
            invocation,
        )));
    }
}
