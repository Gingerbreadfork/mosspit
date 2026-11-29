//! Desktop notifications: which to show, replace and close, and the thread that talks to the
//! desktop so the engine never waits on it.

mod faces;
#[cfg(target_os = "linux")]
mod linux;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;

use mosspit_core::engine::Sink;
use mosspit_core::ids::{BotId, RequestId};
use mosspit_core::log::NotificationKind;
use mosspit_core::notify::{Moment, Notice, NoticeKind, NotificationSettings, notice};
use mosspit_core::view::ViewUpdate;
use serde::Serialize;
use ts_rs::TS;

pub use faces::BotFaces;
use faces::Faces;

pub const UNSUPPORTED: &str = "Notifications aren't available on this system yet.";
/// Whether this platform has a notifier.
const SUPPORTED: bool = cfg!(target_os = "linux");
const TEST_TITLE: &str = "Notifications are working";

/// Shows and closes notifications on the desktop.
pub trait Notifier: Send {
    fn supported(&self) -> bool;
    /// Shows a notice, replacing the one with id `replaces` in place, and returns its id.
    fn show(
        &self,
        notice: &Notice,
        image: Option<&Path>,
        replaces: Option<u32>,
    ) -> Result<u32, String>;
    fn close(&self, id: u32);
}

/// The notifier for platforms that have none yet.
#[cfg(any(not(target_os = "linux"), test))]
pub struct Unsupported;

#[cfg(any(not(target_os = "linux"), test))]
impl Notifier for Unsupported {
    fn supported(&self) -> bool {
        false
    }

    fn show(&self, _: &Notice, _: Option<&Path>, _: Option<u32>) -> Result<u32, String> {
        Err(UNSUPPORTED.to_owned())
    }

    fn close(&self, _: u32) {}
}

/// The desktop's notifier on this platform.
pub fn platform_notifier(signals: Signals) -> Box<dyn Notifier> {
    #[cfg(target_os = "linux")]
    {
        Box::new(linux::Desktop::start(signals))
    }
    #[cfg(not(target_os = "linux"))]
    {
        drop(signals);
        Box::new(Unsupported)
    }
}

/// A notification the person clicked.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Opened {
    /// The bot it was about and why. None for the test notification.
    pub about: Option<(BotId, NoticeKind)>,
    /// The token the desktop sent so the window may take focus.
    pub activation_token: Option<String>,
}

/// What the UI hears when the person opens Mosspit from a notification.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, TS)]
#[ts(export)]
pub struct NotificationOpened {
    pub bot: BotId,
    pub kind: NoticeKind,
}

struct Shown {
    id: u32,
    kind: NoticeKind,
    request: Option<RequestId>,
}

/// Decides what is on the desktop: one notification per bot, kept only while it is true.
pub struct Bookkeeper {
    notifier: Box<dyn Notifier>,
    faces: Faces,
    settings: NotificationSettings,
    focused: bool,
    on_screen: Option<BotId>,
    shown: HashMap<BotId, Shown>,
    test: Option<u32>,
    announced: Option<u32>,
}

impl Bookkeeper {
    /// Starts as focused, since the app has just been opened.
    pub fn new(notifier: Box<dyn Notifier>, faces_dir: Option<PathBuf>) -> Self {
        Self {
            notifier,
            faces: Faces::new(faces_dir),
            settings: NotificationSettings::default(),
            focused: true,
            on_screen: None,
            shown: HashMap::new(),
            test: None,
            announced: None,
        }
    }

    pub fn moment(&mut self, moment: &Moment) {
        match moment {
            Moment::TurnStarted { bot } => {
                self.close_if(bot, |shown| shown.kind != NoticeKind::NeedsYou);
            }
            Moment::RequestClosed { bot, request } => {
                self.close_if(bot, |shown| shown.request.as_ref() == Some(request));
            }
            Moment::BotDeleted { bot } => self.close_if(bot, |_| true),
            _ => {}
        }
        let Some(notice) = notice(moment, self.settings, self.focused) else {
            return;
        };
        let request = match moment {
            Moment::RequestOpened { request, .. } => Some(request.clone()),
            _ => None,
        };
        let replaces = self.shown.get(&notice.bot).map(|shown| shown.id);
        let image = self.faces.path(&notice.bot, notice.kind.mood());
        match self.notifier.show(&notice, image.as_deref(), replaces) {
            Ok(id) => {
                self.shown.insert(
                    notice.bot,
                    Shown {
                        id,
                        kind: notice.kind,
                        request,
                    },
                );
            }
            Err(error) => {
                let what = NotificationKind::Bot(notice.kind);
                mosspit_core::log::notification_not_sent(what, error != UNSUPPORTED);
                eprintln!("couldn't show a notification: {error}");
            }
        }
    }

    pub fn focus(&mut self, focused: bool) {
        self.focused = focused;
        self.close_looked_at();
    }

    pub fn on_screen(&mut self, bot: Option<BotId>) {
        self.on_screen = bot;
        self.close_looked_at();
    }

    pub fn settings(&mut self, settings: NotificationSettings) {
        self.settings = settings;
    }

    pub fn faces(&mut self, set: &[BotFaces]) {
        if let Err(error) = self.faces.write(set) {
            eprintln!("couldn't save the bots' faces for notifications: {error}");
        }
    }

    /// The desktop closed a notification, so there is nothing left to replace or close.
    pub fn closed(&mut self, id: u32) {
        self.shown.retain(|_, shown| shown.id != id);
        for own in [&mut self.test, &mut self.announced] {
            if *own == Some(id) {
                *own = None;
            }
        }
    }

    /// The person clicked a notification. Returns what it was about when it was a bot's,
    /// nothing inside when it was the test one or a note from the app, and None when it
    /// wasn't ours.
    pub fn activated(&mut self, id: u32) -> Option<Option<(BotId, NoticeKind)>> {
        for own in [&mut self.test, &mut self.announced] {
            if *own == Some(id) {
                *own = None;
                self.notifier.close(id);
                return Some(None);
            }
        }
        let bot = self
            .shown
            .iter()
            .find(|(_, shown)| shown.id == id)
            .map(|(bot, _)| bot.clone())?;
        let shown = self.shown.remove(&bot)?;
        self.notifier.close(shown.id);
        Some(Some((bot, shown.kind)))
    }

    /// Shows what a waiting bot looks like, whatever the focus and the switches say.
    pub fn test(&mut self, name: &str, bot: Option<&BotId>) -> Result<(), String> {
        if !self.notifier.supported() {
            mosspit_core::log::notification_not_sent(NotificationKind::Test, false);
            return Err(UNSUPPORTED.to_owned());
        }
        let notice = Notice {
            bot: bot.cloned().unwrap_or_else(|| BotId::new("")),
            kind: NoticeKind::NeedsYou,
            title: TEST_TITLE.to_owned(),
            body: format!("This is what {name} will look like when it needs you."),
        };
        let image = bot.and_then(|bot| self.faces.path(bot, NoticeKind::NeedsYou.mood()));
        let id = self
            .notifier
            .show(&notice, image.as_deref(), self.test)
            .inspect_err(|error| {
                let supported = error != UNSUPPORTED;
                mosspit_core::log::notification_not_sent(NotificationKind::Test, supported);
            })?;
        self.test = Some(id);
        Ok(())
    }

    /// Shows a note from the app itself, about no bot, whatever the focus and the switches say.
    pub fn announce(&mut self, title: &str, body: &str) -> Result<(), String> {
        if !self.notifier.supported() {
            return Err(UNSUPPORTED.to_owned());
        }
        let notice = Notice {
            bot: BotId::new(""),
            kind: NoticeKind::Finished,
            title: title.to_owned(),
            body: body.to_owned(),
        };
        let id = self.notifier.show(&notice, None, self.announced)?;
        self.announced = Some(id);
        Ok(())
    }

    /// Closes the notification of the bot the person is looking at.
    fn close_looked_at(&mut self) {
        if !self.focused {
            return;
        }
        if let Some(bot) = self.on_screen.clone() {
            self.close_if(&bot, |_| true);
        }
    }

    fn close_if(&mut self, bot: &BotId, close: impl Fn(&Shown) -> bool) {
        if self.shown.get(bot).is_some_and(close)
            && let Some(shown) = self.shown.remove(bot)
        {
            self.notifier.close(shown.id);
        }
    }
}

enum Message {
    Moment(Moment),
    Focus(bool),
    OnScreen(Option<BotId>),
    Settings(NotificationSettings),
    Faces(Vec<BotFaces>),
    Activated {
        id: u32,
        activation_token: Option<String>,
    },
    Closed(u32),
    Test {
        name: String,
        bot: Option<BotId>,
        reply: Sender<Result<(), String>>,
    },
    Announce {
        title: String,
        body: String,
        reply: Sender<Result<(), String>>,
    },
    #[cfg(test)]
    Flush(Sender<()>),
}

/// What a notifier reports back from the desktop.
pub struct Signals(Sender<Message>);

impl Signals {
    pub fn activated(&self, id: u32, activation_token: Option<String>) {
        let _ = self.0.send(Message::Activated {
            id,
            activation_token,
        });
    }

    pub fn closed(&self, id: u32) {
        let _ = self.0.send(Message::Closed(id));
    }
}

/// A handle to the notification thread. Every call returns at once.
#[derive(Clone)]
pub struct Notifications {
    tx: Sender<Message>,
    supported: bool,
}

impl Notifications {
    /// Starts the thread. `notifier` is built on it, so connecting never holds up the caller,
    /// and `on_open` runs there for each click.
    pub fn start(
        notifier: impl FnOnce(Signals) -> Box<dyn Notifier> + Send + 'static,
        faces_dir: Option<PathBuf>,
        on_open: impl Fn(Opened) + Send + 'static,
    ) -> Self {
        let (tx, rx) = mpsc::channel();
        let signals = Signals(tx.clone());
        let spawned = thread::Builder::new()
            .name("notifications".into())
            .spawn(move || run(Bookkeeper::new(notifier(signals), faces_dir), &rx, &on_open));
        if let Err(error) = &spawned {
            eprintln!("couldn't start the notification thread: {error}");
        }
        Self {
            tx,
            supported: SUPPORTED && spawned.is_ok(),
        }
    }

    pub fn supported(&self) -> bool {
        self.supported
    }

    pub fn moment(&self, moment: Moment) {
        self.send(Message::Moment(moment));
    }

    pub fn focus(&self, focused: bool) {
        self.send(Message::Focus(focused));
    }

    pub fn on_screen(&self, bot: Option<BotId>) {
        self.send(Message::OnScreen(bot));
    }

    pub fn settings(&self, settings: NotificationSettings) {
        self.send(Message::Settings(settings));
    }

    pub fn faces(&self, set: Vec<BotFaces>) {
        self.send(Message::Faces(set));
    }

    /// Sends the test notification. The answer arrives on the returned receiver.
    pub fn test(&self, name: String, bot: Option<BotId>) -> Receiver<Result<(), String>> {
        let (reply, answer) = mpsc::channel();
        let message = Message::Test { name, bot, reply };
        if let Err(mpsc::SendError(Message::Test { reply, .. })) = self.tx.send(message) {
            let _ = reply.send(Err(UNSUPPORTED.to_owned()));
        }
        answer
    }

    /// Shows a note from the app. Whether the desktop took it arrives on the returned receiver.
    pub fn announce(&self, title: &str, body: &str) -> Receiver<Result<(), String>> {
        let (reply, answer) = mpsc::channel();
        let message = Message::Announce {
            title: title.to_owned(),
            body: body.to_owned(),
            reply,
        };
        if let Err(mpsc::SendError(Message::Announce { reply, .. })) = self.tx.send(message) {
            let _ = reply.send(Err(UNSUPPORTED.to_owned()));
        }
        answer
    }

    /// Waits until every message sent so far has been handled.
    #[cfg(test)]
    pub fn flush(&self) {
        let (done, wait) = mpsc::channel();
        self.send(Message::Flush(done));
        let _ = wait.recv();
    }

    fn send(&self, message: Message) {
        // The thread only stops when the app does.
        let _ = self.tx.send(message);
    }
}

fn run(mut book: Bookkeeper, rx: &Receiver<Message>, on_open: &dyn Fn(Opened)) {
    while let Ok(message) = rx.recv() {
        match message {
            Message::Moment(moment) => book.moment(&moment),
            Message::Focus(focused) => book.focus(focused),
            Message::OnScreen(bot) => book.on_screen(bot),
            Message::Settings(settings) => book.settings(settings),
            Message::Faces(set) => book.faces(&set),
            Message::Activated {
                id,
                activation_token,
            } => {
                if let Some(about) = book.activated(id) {
                    on_open(Opened {
                        about,
                        activation_token,
                    });
                }
            }
            Message::Closed(id) => book.closed(id),
            Message::Test { name, bot, reply } => {
                let _ = reply.send(book.test(&name, bot.as_ref()));
            }
            Message::Announce { title, body, reply } => {
                let _ = reply.send(book.announce(&title, &body));
            }
            #[cfg(test)]
            Message::Flush(done) => {
                let _ = done.send(());
            }
        }
    }
}

/// Passes every update on to the UI's sink unchanged, and hands moments to the notifications.
pub struct NotifySink {
    ui: Arc<dyn Sink>,
    notifications: Notifications,
}

impl NotifySink {
    pub fn new(ui: Arc<dyn Sink>, notifications: Notifications) -> Self {
        Self { ui, notifications }
    }
}

impl Sink for NotifySink {
    fn send(&self, update: ViewUpdate) {
        if let ViewUpdate::Moment { moment } = &update {
            self.notifications.moment(moment.clone());
        }
        self.ui.send(update);
    }
}

#[cfg(test)]
mod tests;
