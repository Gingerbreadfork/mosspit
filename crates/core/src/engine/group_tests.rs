//! Groups of bots: their names, their order, and the bots kept in them.

use super::conversation_tests::invalid;
use super::tests::{Rig, at, done, rig, stub, text};
use super::*;
use crate::view::GroupView;

impl Rig {
    /// Adds a bot on a new stub Hermes backend, starting in `group`.
    fn grouped_bot(&self, backend: &str, name: &str, group: Option<&GroupId>) -> BotView {
        let (stub, _) = stub(0);
        let backend = self.stub_on(BackendKind::Hermes, backend, "Stub", stub);
        self.engine.new_bot(new_bot(backend, name, group)).unwrap()
    }

    fn group_of(&self, bot: &BotId) -> Option<GroupId> {
        self.engine
            .bots()
            .unwrap()
            .into_iter()
            .find(|row| &row.id == bot)
            .unwrap()
            .group
    }

    /// The kinds of update sent since the collector was last cleared, by their tags.
    fn kinds(&self) -> Vec<String> {
        lock(&self.sink.updates)
            .iter()
            .map(|update| serde_json::to_value(update).unwrap()["type"].to_string())
            .collect()
    }

    fn last_groups(&self) -> Vec<GroupView> {
        lock(&self.sink.updates)
            .iter()
            .rev()
            .find_map(|update| match update {
                ViewUpdate::Groups { groups } => Some(groups.clone()),
                _ => None,
            })
            .expect("a groups update")
    }
}

fn new_bot(backend: BackendId, name: &str, group: Option<&GroupId>) -> NewBot {
    NewBot {
        backend,
        handle: String::new(),
        name: name.into(),
        model: None,
        density: Density::Desk,
        role: String::new(),
        instructions: String::new(),
        look: String::new(),
        codex: None,
        agent: None,
        group: group.cloned(),
    }
}

fn names(groups: &[GroupView]) -> Vec<&str> {
    groups.iter().map(|group| group.name.as_str()).collect()
}

#[test]
fn a_group_needs_a_name_that_is_short_and_its_own() {
    let rig = rig();

    assert_eq!(
        invalid(rig.engine.new_group("   ").unwrap_err()),
        "Give the group a name."
    );
    let long = "é".repeat(41);
    assert_eq!(
        invalid(rig.engine.new_group(&long).unwrap_err()),
        "Keep the group's name to 40 characters or fewer."
    );
    // Counted in characters, so forty two-byte letters fit.
    let fits = rig.engine.new_group(&"é".repeat(40)).unwrap();
    assert_eq!(fits.name.chars().count(), 40);

    let garden = rig.engine.new_group("  Garden ").unwrap();
    assert_eq!(garden.name, "Garden");
    assert_eq!(
        invalid(rig.engine.new_group("gARDEN").unwrap_err()),
        "There is already a group called \"Garden\"."
    );
    assert_eq!(
        names(&rig.engine.groups().unwrap()),
        [fits.name.as_str(), "Garden"]
    );
}

#[test]
fn a_group_can_be_renamed_in_another_case_but_not_to_another_groups_name() {
    let rig = rig();
    let garden = rig.engine.new_group("Garden").unwrap();
    rig.engine.new_group("Work").unwrap();

    let renamed = rig.engine.rename_group(&garden.id, " GARDEN ").unwrap();
    assert_eq!(renamed.name, "GARDEN");
    assert_eq!(
        invalid(rig.engine.rename_group(&garden.id, "work").unwrap_err()),
        "There is already a group called \"Work\"."
    );
    assert_eq!(
        invalid(rig.engine.rename_group(&garden.id, "").unwrap_err()),
        "Give the group a name."
    );
    assert_eq!(
        invalid(
            rig.engine
                .rename_group(&garden.id, &"x".repeat(41))
                .unwrap_err()
        ),
        "Keep the group's name to 40 characters or fewer."
    );
    assert!(matches!(
        rig.engine.rename_group(&GroupId::new("nope"), "Yard"),
        Err(EngineError::NotFound(_))
    ));
    assert_eq!(names(&rig.last_groups()), ["GARDEN", "Work"]);
}

#[test]
fn groups_keep_the_order_they_are_put_in() {
    let rig = rig();
    let a = rig.engine.new_group("A").unwrap();
    let b = rig.engine.new_group("B").unwrap();
    let c = rig.engine.new_group("C").unwrap();
    assert!(
        rig.engine.inner.store.groups().unwrap()[0]
            .id
            .as_str()
            .starts_with("group-")
    );

    let ordered = rig
        .engine
        .order_groups(&[c.id.clone(), a.id.clone()])
        .unwrap();
    assert_eq!(names(&ordered), ["C", "A", "B"]);
    assert_eq!(rig.last_groups(), ordered);
    assert_eq!(rig.engine.groups().unwrap(), ordered);
    assert_eq!(ordered[2], b);
}

#[test]
fn a_new_bot_starts_in_its_group() {
    let rig = rig();
    let garden = rig.engine.new_group("Garden").unwrap();

    let fern = rig.grouped_bot("b1", "Fern", Some(&garden.id));
    assert_eq!(fern.group, Some(garden.id.clone()));
    assert_eq!(rig.group_of(&fern.id), Some(garden.id));
    let reed = rig.grouped_bot("b2", "Reed", None);
    assert_eq!(reed.group, None);
}

#[test]
fn a_new_bot_in_an_unknown_group_is_refused() {
    let rig = rig();
    let (stub, _) = stub(0);
    let backend = rig.stub_on(BackendKind::Hermes, "b1", "Stub", stub);

    let refused = rig
        .engine
        .new_bot(new_bot(backend, "Fern", Some(&GroupId::new("nope"))));
    assert!(matches!(refused, Err(EngineError::NotFound(_))));
    assert!(rig.engine.bots().unwrap().is_empty());
}

#[test]
fn editing_or_moving_a_bot_keeps_its_group() {
    let rig = rig();
    let garden = rig.engine.new_group("Garden").unwrap();
    let fern = rig.grouped_bot("b1", "Fern", Some(&garden.id));
    let (other, _) = stub(0);
    let elsewhere = rig.stub_on(BackendKind::Hermes, "b2", "Elsewhere", other);

    let edited = rig
        .engine
        .edit_bot(
            &fern.id,
            EditBot {
                backend: None,
                handle: String::new(),
                name: "Fern the second".into(),
                model: None,
                role: "Reads the news".into(),
                instructions: String::new(),
                look: String::new(),
                codex: None,
                agent: None,
            },
        )
        .unwrap();
    assert_eq!(edited.group, Some(garden.id.clone()));

    let moved = rig
        .engine
        .move_bot(
            &fern.id,
            MoveBot {
                backend: elsewhere.clone(),
                handle: None,
                model: None,
                options: None,
            },
        )
        .unwrap();
    assert_eq!(moved.backend, elsewhere);
    assert_eq!(moved.group, Some(garden.id.clone()));
    assert_eq!(rig.bot_record(&fern.id).group, Some(garden.id));
}

#[test]
fn deleting_a_group_sends_the_rows_first_and_keeps_its_bots() {
    let rig = rig();
    let garden = rig.engine.new_group("Garden").unwrap();
    let work = rig.engine.new_group("Work").unwrap();
    let fern = rig.grouped_bot("b1", "Fern", Some(&garden.id));
    let reed = rig.grouped_bot("b2", "Reed", Some(&work.id));
    lock(&rig.sink.updates).clear();

    rig.engine.delete_group(&garden.id).unwrap();

    assert_eq!(rig.kinds(), ["\"bots\"", "\"groups\""]);
    let first = lock(&rig.sink.updates)[0].clone();
    let ViewUpdate::Bots { bots } = first else {
        panic!("the rows come first");
    };
    assert_eq!(bots.len(), 2);
    let row = |id: &BotId| bots.iter().find(|row| &row.id == id).unwrap().group.clone();
    assert_eq!(row(&fern.id), None);
    assert_eq!(row(&reed.id), Some(work.id.clone()));
    assert_eq!(rig.last_groups(), [work]);
    assert!(matches!(
        rig.engine.delete_group(&garden.id),
        Err(EngineError::NotFound(_))
    ));
}

#[test]
fn a_bot_moves_between_groups_and_out_of_them() {
    let rig = rig();
    let garden = rig.engine.new_group("Garden").unwrap();
    let work = rig.engine.new_group("Work").unwrap();
    let fern = rig.grouped_bot("b1", "Fern", Some(&garden.id));
    lock(&rig.sink.updates).clear();

    let row = rig.engine.set_bot_group(&fern.id, Some(&work.id)).unwrap();
    assert_eq!(row.group, Some(work.id.clone()));
    assert_eq!(rig.kinds(), ["\"bots\""]);
    let row = rig.engine.set_bot_group(&fern.id, None).unwrap();
    assert_eq!(row.group, None);
    assert_eq!(rig.group_of(&fern.id), None);

    assert!(matches!(
        rig.engine
            .set_bot_group(&fern.id, Some(&GroupId::new("nope"))),
        Err(EngineError::NotFound(_))
    ));
    assert!(matches!(
        rig.engine
            .set_bot_group(&BotId::new("nope"), Some(&work.id)),
        Err(EngineError::NotFound(_))
    ));
}

#[tokio::test]
async fn a_bot_can_change_group_while_it_works() {
    let rig = rig();
    let garden = rig.engine.new_group("Garden").unwrap();
    let (stub, feeds) = stub(1);
    let session = rig.stub_bot(stub);
    let bot = rig.bot_of(&session);

    rig.engine.send(&session, "Go").await.unwrap();
    feeds[0].send(at(0, text("Working"))).unwrap();
    rig.wait_for_text(&session, "Bot: Working").await;

    let row = rig.engine.set_bot_group(&bot, Some(&garden.id)).unwrap();
    assert_eq!(row.group, Some(garden.id.clone()));
    assert_eq!(row.state, RunState::Thinking);

    feeds[0].send(at(1, done())).unwrap();
    rig.wait_for(&session, RunState::Done).await;
    assert_eq!(rig.group_of(&bot), Some(garden.id));
}
