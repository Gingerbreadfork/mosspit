use std::sync::{Mutex, PoisonError};

use mosspit_core::event::EndReason;
use tauri::ipc::{Channel, InvokeResponseBody};

use super::*;
use crate::engine::ChannelSink;

#[derive(Clone, Debug, PartialEq, Eq)]
enum Call {
    Show {
        id: u32,
        title: String,
        body: String,
        image: Option<PathBuf>,
        replaces: Option<u32>,
    },
    Close(u32),
}

#[derive(Default)]
struct Desk {
    calls: Vec<Call>,
    next_id: u32,
    refuse: bool,
}

/// Records what would reach the desktop.
#[derive(Clone, Default)]
struct Fake(Arc<Mutex<Desk>>);

impl Fake {
    fn desk(&self) -> std::sync::MutexGuard<'_, Desk> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn calls(&self) -> Vec<Call> {
        self.desk().calls.clone()
    }

    fn take(&self) -> Vec<Call> {
        std::mem::take(&mut self.desk().calls)
    }

    fn refuse(&self, refuse: bool) {
        self.desk().refuse = refuse;
    }
}

impl Notifier for Fake {
    fn supported(&self) -> bool {
        true
    }

    fn show(
        &self,
        notice: &Notice,
        image: Option<&Path>,
        replaces: Option<u32>,
    ) -> Result<u32, String> {
        let mut desk = self.desk();
        if desk.refuse {
            return Err("The notification service is not running.".into());
        }
        let id = replaces.unwrap_or_else(|| {
            desk.next_id += 1;
            desk.next_id
        });
        desk.calls.push(Call::Show {
            id,
            title: notice.title.clone(),
            body: notice.body.clone(),
            image: image.map(Path::to_path_buf),
            replaces,
        });
        Ok(id)
    }

    fn close(&self, id: u32) {
        self.desk().calls.push(Call::Close(id));
    }
}

fn book() -> (Bookkeeper, Fake) {
    let fake = Fake::default();
    let mut book = Bookkeeper::new(Box::new(fake.clone()), None);
    book.focus(false);
    (book, fake)
}

fn fern() -> BotId {
    BotId::new("bot-fern")
}

fn reed() -> BotId {
    BotId::new("bot-reed")
}

fn asks(bot: &BotId, request: &str) -> Moment {
    Moment::RequestOpened {
        bot: bot.clone(),
        name: "Fern".into(),
        request: RequestId::new(request),
        summary: "asks: Which colour?".into(),
        command: None,
        schedule: None,
    }
}

fn closed(bot: &BotId, request: &str) -> Moment {
    Moment::RequestClosed {
        bot: bot.clone(),
        request: RequestId::new(request),
    }
}

fn finished(bot: &BotId) -> Moment {
    Moment::TurnEnded {
        bot: bot.clone(),
        name: "Fern".into(),
        reason: EndReason::Completed,
        reply: "All **done**.".into(),
        schedule: None,
    }
}

fn stuck(bot: &BotId) -> Moment {
    Moment::Stuck {
        bot: bot.clone(),
        name: "Fern".into(),
        message: "The run failed.".into(),
        schedule: None,
    }
}

fn started(bot: &BotId) -> Moment {
    Moment::TurnStarted { bot: bot.clone() }
}

fn show(id: u32, title: &str, body: &str, replaces: Option<u32>) -> Call {
    Call::Show {
        id,
        title: title.into(),
        body: body.into(),
        image: None,
        replaces,
    }
}

#[test]
fn each_kind_is_shown_with_its_text() {
    let (mut book, fake) = book();
    book.moment(&asks(&fern(), "r1"));
    book.moment(&finished(&reed()));
    book.moment(&stuck(&BotId::new("bot-heath")));
    assert_eq!(
        fake.calls(),
        [
            show(1, "Fern is waiting on you", "Asks: Which colour?", None),
            show(2, "Fern finished", "All done.", None),
            show(3, "Fern is stuck", "The run failed.", None),
        ]
    );
}

#[test]
fn a_newer_notice_replaces_the_bots_older_one_in_place() {
    let (mut book, fake) = book();
    book.moment(&asks(&fern(), "r1"));
    book.moment(&asks(&fern(), "r2"));
    book.moment(&asks(&reed(), "r3"));
    let calls = fake.calls();
    assert!(matches!(
        calls[1],
        Call::Show {
            id: 1,
            replaces: Some(1),
            ..
        }
    ));
    // Another bot gets a notification of its own.
    assert!(matches!(
        calls[2],
        Call::Show {
            id: 2,
            replaces: None,
            ..
        }
    ));
    assert!(!calls.iter().any(|call| matches!(call, Call::Close(_))));
}

#[test]
fn nothing_is_shown_while_the_window_has_focus() {
    let (mut book, fake) = book();
    book.focus(true);
    book.moment(&asks(&fern(), "r1"));
    book.moment(&finished(&fern()));
    book.moment(&stuck(&fern()));
    assert_eq!(fake.calls(), []);
}

#[test]
fn the_app_starts_out_focused() {
    let fake = Fake::default();
    let mut book = Bookkeeper::new(Box::new(fake.clone()), None);
    book.moment(&finished(&fern()));
    assert_eq!(fake.calls(), []);
}

#[test]
fn nothing_is_shown_for_a_stopped_turn() {
    let (mut book, fake) = book();
    book.moment(&Moment::TurnEnded {
        bot: fern(),
        name: "Fern".into(),
        reason: EndReason::Stopped,
        reply: "Part".into(),
        schedule: None,
    });
    assert_eq!(fake.calls(), []);
}

#[test]
fn a_notice_closes_when_the_person_looks_at_that_bot() {
    let (mut book, fake) = book();
    book.on_screen(Some(fern()));
    book.moment(&finished(&fern()));
    book.moment(&finished(&reed()));
    fake.take();

    book.focus(true);
    assert_eq!(fake.take(), [Call::Close(1)]);

    // Moving to the other bot while focused closes its notice too.
    book.on_screen(Some(reed()));
    assert_eq!(fake.take(), [Call::Close(2)]);
}

#[test]
fn a_section_conversations_notice_closes_when_it_is_looked_at_again() {
    // A Hermes section conversation's moments carry the conversation's own id.
    let section = BotId::new("h-19ad2c4f-12");
    let (mut book, fake) = book();
    book.on_screen(Some(section.clone()));
    book.moment(&finished(&section));
    assert_eq!(fake.calls().len(), 1);
    fake.take();

    book.focus(true);
    assert_eq!(fake.take(), [Call::Close(1)]);

    // Told again on return, as the window does, it has nothing left to close.
    book.on_screen(Some(section));
    assert!(fake.take().is_empty());
}

#[test]
fn a_notice_stays_while_the_window_is_away_or_shows_another_bot() {
    let (mut book, fake) = book();
    book.moment(&finished(&fern()));
    book.on_screen(Some(fern()));
    book.on_screen(Some(reed()));
    book.focus(true);
    book.on_screen(None);
    assert_eq!(fake.calls().len(), 1);
}

#[test]
fn a_waiting_notice_closes_with_its_request() {
    let (mut book, fake) = book();
    book.moment(&asks(&fern(), "r1"));
    book.moment(&closed(&fern(), "other"));
    book.moment(&closed(&reed(), "r1"));
    assert_eq!(fake.calls().len(), 1);
    book.moment(&closed(&fern(), "r1"));
    assert_eq!(fake.calls().last(), Some(&Call::Close(1)));
}

#[test]
fn a_finished_or_stuck_notice_closes_when_the_bot_starts_again() {
    let (mut book, fake) = book();
    book.moment(&finished(&fern()));
    book.moment(&stuck(&reed()));
    book.moment(&started(&fern()));
    book.moment(&started(&reed()));
    assert_eq!(fake.calls()[2..], [Call::Close(1), Call::Close(2)]);

    // Once closed, the next notice is a new one rather than a replacement.
    book.moment(&finished(&fern()));
    assert!(matches!(
        fake.calls().last(),
        Some(Call::Show {
            id: 3,
            replaces: None,
            ..
        })
    ));
}

#[test]
fn a_new_turn_leaves_a_waiting_notice_to_its_request() {
    let (mut book, fake) = book();
    book.moment(&asks(&fern(), "r1"));
    book.moment(&started(&fern()));
    assert_eq!(fake.calls().len(), 1);
}

#[test]
fn closing_a_notice_while_focused_still_happens() {
    let (mut book, fake) = book();
    book.moment(&finished(&fern()));
    book.focus(true);
    book.moment(&started(&fern()));
    assert_eq!(fake.calls().last(), Some(&Call::Close(1)));
}

#[test]
fn a_deleted_bots_notice_closes() {
    let (mut book, fake) = book();
    book.moment(&asks(&fern(), "r1"));
    book.moment(&Moment::BotDeleted { bot: fern() });
    assert_eq!(fake.calls().last(), Some(&Call::Close(1)));
}

#[test]
fn a_notice_the_desktop_closed_is_forgotten() {
    let (mut book, fake) = book();
    book.moment(&finished(&fern()));
    book.closed(1);
    book.moment(&started(&fern()));
    book.moment(&stuck(&fern()));
    let calls = fake.calls();
    assert_eq!(calls.len(), 2, "{calls:?}");
    assert!(matches!(calls[1], Call::Show { replaces: None, .. }));
}

#[test]
fn a_click_says_which_bot_and_kind_and_closes_the_notice() {
    let (mut book, fake) = book();
    book.moment(&asks(&fern(), "r1"));
    book.moment(&finished(&reed()));
    assert_eq!(
        book.activated(1),
        Some(Some((fern(), NoticeKind::NeedsYou)))
    );
    assert_eq!(fake.calls().last(), Some(&Call::Close(1)));
    assert_eq!(book.activated(1), None);
    assert_eq!(book.activated(99), None);
    assert_eq!(
        book.activated(2),
        Some(Some((reed(), NoticeKind::Finished)))
    );
}

#[test]
fn a_click_on_the_test_notice_is_ours_but_about_no_bot() {
    let (mut book, fake) = book();
    book.test("Fern", Some(&fern())).unwrap();
    assert_eq!(book.activated(1), Some(None));
    assert_eq!(fake.calls().last(), Some(&Call::Close(1)));
    assert_eq!(book.activated(1), None);
}

#[test]
fn a_switched_off_kind_is_not_shown() {
    let (mut book, fake) = book();
    book.settings(NotificationSettings {
        needs_you: false,
        finished: true,
        stuck: false,
    });
    book.moment(&asks(&fern(), "r1"));
    book.moment(&stuck(&reed()));
    book.moment(&finished(&fern()));
    assert_eq!(fake.calls(), [show(1, "Fern finished", "All done.", None)]);
}

#[test]
fn a_refused_notice_changes_nothing_and_the_next_one_still_shows() {
    let (mut book, fake) = book();
    fake.refuse(true);
    book.moment(&finished(&fern()));
    fake.refuse(false);
    book.moment(&finished(&fern()));
    assert_eq!(fake.calls(), [show(1, "Fern finished", "All done.", None)]);
}

fn face_set(bot: &BotId, tag: &str) -> BotFaces {
    BotFaces {
        bot: bot.clone(),
        needs: format!("<svg>{tag} needs</svg>"),
        happy: format!("<svg>{tag} happy</svg>"),
        error: format!("<svg>{tag} error</svg>"),
    }
}

#[test]
fn a_notice_carries_the_face_for_its_kind() {
    let dir = tempfile::tempdir().unwrap();
    let faces = dir.path().join("faces");
    let fake = Fake::default();
    let mut book = Bookkeeper::new(Box::new(fake.clone()), Some(faces.clone()));
    book.focus(false);
    book.faces(&[face_set(&fern(), "fern")]);

    book.moment(&asks(&fern(), "r1"));
    book.moment(&started(&reed()));
    book.moment(&finished(&reed()));
    let images: Vec<Option<PathBuf>> = fake
        .calls()
        .into_iter()
        .filter_map(|call| match call {
            Call::Show { image, .. } => Some(image),
            Call::Close(_) => None,
        })
        .collect();
    // A bot with no face file gets a notification with no image.
    assert_eq!(images, [Some(faces.join("bot-fern.needs.svg")), None]);
}

#[test]
fn faces_are_rewritten_only_when_changed_and_removed_with_their_bot() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("faces");
    let faces = Faces::new(Some(path.clone()));
    faces
        .write(&[face_set(&fern(), "one"), face_set(&reed(), "one")])
        .unwrap();
    let fern_happy = path.join("bot-fern.happy.svg");
    assert_eq!(
        std::fs::read_to_string(&fern_happy).unwrap(),
        "<svg>one happy</svg>"
    );
    let written = std::fs::metadata(&fern_happy).unwrap().modified().unwrap();
    // A stray file left in the folder is not one of ours to keep.
    std::fs::write(path.join("stray.svg"), "<svg/>").unwrap();

    std::thread::sleep(std::time::Duration::from_millis(20));
    faces.write(&[face_set(&fern(), "one")]).unwrap();
    assert_eq!(
        std::fs::metadata(&fern_happy).unwrap().modified().unwrap(),
        written
    );
    let mut names: Vec<String> = std::fs::read_dir(&path)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    assert_eq!(
        names,
        [
            "bot-fern.error.svg",
            "bot-fern.happy.svg",
            "bot-fern.needs.svg"
        ]
    );

    faces.write(&[face_set(&fern(), "two")]).unwrap();
    assert_eq!(
        std::fs::read_to_string(&fern_happy).unwrap(),
        "<svg>two happy</svg>"
    );
}

#[test]
fn face_file_names_keep_only_safe_characters() {
    assert_eq!(
        faces::file_name(&BotId::new("bot-19a_7"), "needs").as_deref(),
        Some("bot-19a_7.needs.svg")
    );
    assert_eq!(
        faces::file_name(&BotId::new("../../etc/passwd"), "happy").as_deref(),
        Some("etcpasswd.happy.svg")
    );
    assert_eq!(faces::file_name(&BotId::new("/.."), "error"), None);

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("faces");
    Faces::new(Some(path.clone()))
        .write(&[face_set(&BotId::new("../escape"), "x")])
        .unwrap();
    assert!(path.join("escape.needs.svg").is_file());
    assert!(!dir.path().join("escape.needs.svg").exists());
}

#[test]
fn the_test_notice_ignores_focus_and_switches_and_replaces_itself() {
    let dir = tempfile::tempdir().unwrap();
    let faces = dir.path().join("faces");
    let fake = Fake::default();
    let mut book = Bookkeeper::new(Box::new(fake.clone()), Some(faces.clone()));
    book.settings(NotificationSettings {
        needs_you: false,
        finished: false,
        stuck: false,
    });
    book.faces(&[face_set(&fern(), "fern")]);

    book.test("Fern", Some(&fern())).unwrap();
    book.test("Mosspit", None).unwrap();
    assert_eq!(
        fake.calls(),
        [
            Call::Show {
                id: 1,
                title: "Notifications are working".into(),
                body: "This is what Fern will look like when it needs you.".into(),
                image: Some(faces.join("bot-fern.needs.svg")),
                replaces: None,
            },
            Call::Show {
                id: 1,
                title: "Notifications are working".into(),
                body: "This is what Mosspit will look like when it needs you.".into(),
                image: None,
                replaces: Some(1),
            },
        ]
    );
}

#[test]
fn the_test_notice_reports_why_the_desktop_refused_it() {
    let (mut book, fake) = book();
    fake.refuse(true);
    assert_eq!(
        book.test("Fern", None),
        Err("The notification service is not running.".into())
    );
    let mut unsupported = Bookkeeper::new(Box::new(Unsupported), None);
    assert_eq!(unsupported.test("Fern", None), Err(UNSUPPORTED.into()));
}

#[test]
fn a_note_from_the_app_ignores_focus_and_switches_and_a_click_is_about_no_bot() {
    let fake = Fake::default();
    let mut book = Bookkeeper::new(Box::new(fake.clone()), None);
    book.settings(NotificationSettings {
        needs_you: false,
        finished: false,
        stuck: false,
    });
    book.announce("Mosspit is still running", "Open it from your apps.")
        .unwrap();
    assert_eq!(
        fake.take(),
        [show(
            1,
            "Mosspit is still running",
            "Open it from your apps.",
            None
        )]
    );
    assert_eq!(book.activated(1), Some(None));
    assert_eq!(fake.calls(), [Call::Close(1)]);
    assert_eq!(book.activated(1), None);
}

#[test]
fn a_note_from_the_app_the_desktop_closed_is_forgotten() {
    let (mut book, _fake) = book();
    book.announce("Mosspit is still running", "").unwrap();
    book.closed(1);
    assert_eq!(book.activated(1), None);
}

#[test]
fn a_note_from_the_app_reports_why_it_was_not_shown() {
    let (mut book, fake) = book();
    fake.refuse(true);
    assert_eq!(
        book.announce("Mosspit is still running", ""),
        Err("The notification service is not running.".into())
    );
    let mut unsupported = Bookkeeper::new(Box::new(Unsupported), None);
    assert_eq!(
        unsupported.announce("Mosspit is still running", ""),
        Err(UNSUPPORTED.into())
    );
}

// The thread and the sink

fn started_thread(fake: &Fake) -> (Notifications, Arc<Mutex<Vec<Opened>>>) {
    let opened = Arc::new(Mutex::new(Vec::new()));
    let notifier = fake.clone();
    let seen = opened.clone();
    let notifications = Notifications::start(
        move |_| Box::new(notifier),
        None,
        move |click| seen.lock().unwrap().push(click),
    );
    (notifications, opened)
}

#[test]
fn moments_reach_the_notifications_before_the_ui_has_subscribed() {
    let fake = Fake::default();
    let (notifications, _) = started_thread(&fake);
    notifications.focus(false);
    let sink = NotifySink::new(Arc::new(ChannelSink::default()), notifications.clone());
    sink.send(ViewUpdate::Moment {
        moment: finished(&fern()),
    });
    notifications.flush();
    assert_eq!(fake.calls(), [show(1, "Fern finished", "All done.", None)]);
}

#[test]
fn every_update_still_reaches_the_ui_unchanged() {
    let fake = Fake::default();
    let (notifications, _) = started_thread(&fake);
    let received = Arc::new(Mutex::new(Vec::new()));
    let channel = {
        let received = received.clone();
        Channel::new(move |body: InvokeResponseBody| {
            if let InvokeResponseBody::Json(json) = body {
                received.lock().unwrap().push(json);
            }
            Ok(())
        })
    };
    let ui = Arc::new(ChannelSink::default());
    ui.set(channel);
    let sink = NotifySink::new(ui, notifications);
    let updates = [
        ViewUpdate::Pending {
            requests: Vec::new(),
        },
        ViewUpdate::Moment {
            moment: started(&fern()),
        },
    ];
    for update in &updates {
        sink.send(update.clone());
    }
    let expected: Vec<String> = updates
        .iter()
        .map(|update| serde_json::to_string(update).unwrap())
        .collect();
    assert_eq!(*received.lock().unwrap(), expected);
}

#[test]
fn a_click_on_the_thread_reports_the_bot_and_the_token() {
    let fake = Fake::default();
    let (notifications, opened) = started_thread(&fake);
    notifications.focus(false);
    notifications.moment(asks(&fern(), "r1"));
    notifications.flush();
    let signals = Signals(notifications.tx.clone());
    signals.activated(1, Some("token-1".into()));
    signals.activated(7, None);
    notifications.flush();
    assert_eq!(
        *opened.lock().unwrap(),
        [Opened {
            about: Some((fern(), NoticeKind::NeedsYou)),
            activation_token: Some("token-1".into()),
        }]
    );
}

#[test]
fn the_test_command_gets_its_answer_from_the_thread() {
    let fake = Fake::default();
    let (notifications, _) = started_thread(&fake);
    assert!(notifications.supported());
    assert_eq!(notifications.test("Fern".into(), None).recv(), Ok(Ok(())));
    fake.refuse(true);
    assert_eq!(
        notifications.test("Fern".into(), None).recv(),
        Ok(Err("The notification service is not running.".into()))
    );
}

#[test]
fn a_note_from_the_app_gets_its_answer_from_the_thread_and_a_click_opens_the_window() {
    let fake = Fake::default();
    let (notifications, opened) = started_thread(&fake);
    assert_eq!(
        notifications
            .announce("Mosspit is still running", "")
            .recv(),
        Ok(Ok(()))
    );
    let signals = Signals(notifications.tx.clone());
    signals.activated(1, Some("token-1".into()));
    notifications.flush();
    assert_eq!(
        *opened.lock().unwrap(),
        [Opened {
            about: None,
            activation_token: Some("token-1".into()),
        }]
    );
}

#[test]
fn a_schedule_that_pauses_itself_replaces_its_last_run_s_stuck_notice() {
    let (mut book, fake) = book();
    let run = BotId::new("s-run-3");
    book.moment(&Moment::Stuck {
        bot: run.clone(),
        name: "Reed".into(),
        message: "The run failed.".into(),
        schedule: Some("Morning build check".into()),
    });
    book.moment(&Moment::SchedulePaused {
        bot: run.clone(),
        schedule: "Morning build check".into(),
        failures: 3,
    });
    assert_eq!(
        fake.calls(),
        [
            show(
                1,
                "Reed is stuck on Morning build check",
                "The run failed.",
                None
            ),
            show(
                1,
                "Morning build check is paused",
                "It failed 3 times in a row. Open Mosspit to resume it.",
                Some(1)
            ),
        ]
    );
}
