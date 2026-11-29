//! Notifications through `org.freedesktop.Notifications` on the session bus.

use std::collections::HashMap;
use std::path::Path;
use std::thread;

use mosspit_core::notify::{Notice, escape_markup};
use zbus::blocking::{Connection, Proxy};
use zbus::zvariant::Value;

use super::{Notifier, Signals};

const DESTINATION: &str = "org.freedesktop.Notifications";
const PATH: &str = "/org/freedesktop/Notifications";
const INTERFACE: &str = "org.freedesktop.Notifications";
const APP_NAME: &str = "Mosspit";
const APP_ICON: &str = "mosspit";
const DESKTOP_ENTRY: &str = "mosspit";
/// The only action. Clicking the notification invokes it.
const DEFAULT_ACTION: &str = "default";
const DEFAULT_LABEL: &str = "Open";
/// Lets the server choose how long a notification stays.
const DEFAULT_TIMEOUT: i32 = -1;

/// The desktop's notification server, reached over a session bus connection of our own.
pub struct Desktop {
    proxy: Result<Proxy<'static>, String>,
}

impl Desktop {
    /// Connects and starts listening for clicks and closes on a thread of its own.
    pub fn start(signals: Signals) -> Self {
        let proxy = Connection::session()
            .and_then(|connection| Proxy::new(&connection, DESTINATION, PATH, INTERFACE))
            .map_err(|error| format!("Mosspit couldn't reach the desktop's session bus. {error}"));
        match &proxy {
            Ok(proxy) => {
                let proxy = proxy.clone();
                let spawned = thread::Builder::new()
                    .name("notification-signals".into())
                    .spawn(move || {
                        if let Err(error) = listen(&proxy, &signals) {
                            eprintln!("stopped listening for notification clicks: {error}");
                        }
                    });
                if let Err(error) = spawned {
                    eprintln!("couldn't listen for notification clicks: {error}");
                }
            }
            Err(error) => eprintln!("notifications are off: {error}"),
        }
        Self { proxy }
    }

    fn proxy(&self) -> Result<&Proxy<'static>, String> {
        self.proxy.as_ref().map_err(Clone::clone)
    }
}

impl Notifier for Desktop {
    fn supported(&self) -> bool {
        true
    }

    fn show(
        &self,
        notice: &Notice,
        image: Option<&Path>,
        replaces: Option<u32>,
    ) -> Result<u32, String> {
        let mut hints: HashMap<&str, Value<'_>> = HashMap::new();
        hints.insert("desktop-entry", Value::from(DESKTOP_ENTRY));
        let image = image.and_then(Path::to_str);
        if let Some(image) = image {
            hints.insert("image-path", Value::from(image));
        }
        let body = escape_markup(&notice.body);
        self.proxy()?
            .call(
                "Notify",
                &(
                    APP_NAME,
                    replaces.unwrap_or(0),
                    APP_ICON,
                    notice.title.as_str(),
                    body.as_str(),
                    vec![DEFAULT_ACTION, DEFAULT_LABEL],
                    hints,
                    DEFAULT_TIMEOUT,
                ),
            )
            .map_err(|error| error.to_string())
    }

    fn close(&self, id: u32) {
        let closed = self.proxy().and_then(|proxy| {
            proxy
                .call::<_, _, ()>("CloseNotification", &(id,))
                .map_err(|error| error.to_string())
        });
        if let Err(error) = closed {
            eprintln!("couldn't close a notification: {error}");
        }
    }
}

/// Reports clicks and closes until the connection ends. The activation token arrives just
/// before the click it belongs to, so it is held until then.
fn listen(proxy: &Proxy<'static>, signals: &Signals) -> zbus::Result<()> {
    let mut tokens: HashMap<u32, String> = HashMap::new();
    for message in proxy.receive_all_signals()? {
        let header = message.header();
        let Some(member) = header.member() else {
            continue;
        };
        let body = message.body();
        match member.as_str() {
            "ActivationToken" => {
                if let Ok((id, token)) = body.deserialize::<(u32, String)>() {
                    tokens.insert(id, token);
                }
            }
            "ActionInvoked" => {
                if let Ok((id, action)) = body.deserialize::<(u32, String)>()
                    && action == DEFAULT_ACTION
                {
                    signals.activated(id, tokens.remove(&id));
                }
            }
            "NotificationClosed" => {
                if let Ok((id, _reason)) = body.deserialize::<(u32, u32)>() {
                    tokens.remove(&id);
                    signals.closed(id);
                }
            }
            _ => {}
        }
    }
    Ok(())
}
